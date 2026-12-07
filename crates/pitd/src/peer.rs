//! Who is on the other end of the socket. Anything an agent runs (a test, a build script, a git
//! hook) runs as you and can reach the daemon's socket, so a request from inside a session the
//! daemon started may only read and ask (`Request::agent_safe`): it never decides an approval, starts or reviews work,
//! or ends the daemon. The sandbox the runs get keeps their commands off the socket in the first
//! place; this is the check behind it, for whatever runs outside the sandbox.

use std::collections::HashSet;

/// How far up the process tree to look: deeper than any real chain, short of a loop.
const MAX_DEPTH: usize = 64;

/// Whether `peer` is one of the daemon's sessions or something they started: the daemon is among
/// its ancestors, or it is still in the process group of a session (a command that left the tree
/// by letting its parent end stays in its group unless it makes a new one).
pub fn from_agent(peer: i32, daemon: i32, groups: &HashSet<i32>) -> bool {
    let group = pit_core::sys::getpgid(peer);
    if group > 1 && groups.contains(&group) {
        return true;
    }
    let mut pid = peer;
    for _ in 0..MAX_DEPTH {
        match parent(pid) {
            Some(p) if p == daemon => return true,
            Some(p) if p > 1 => pid = p,
            _ => return false,
        }
    }
    false
}

/// Which of `sessions` (their pids, each its own process group) `peer` belongs to: it is in that
/// session's process group, or the session is among its ancestors.
pub fn session_of(peer: i32, sessions: &HashSet<i32>) -> Option<i32> {
    let group = pit_core::sys::getpgid(peer);
    if group > 1 && sessions.contains(&group) {
        return Some(group);
    }
    let mut pid = peer;
    for _ in 0..MAX_DEPTH {
        if sessions.contains(&pid) {
            return Some(pid);
        }
        match parent(pid) {
            Some(p) if p > 1 => pid = p,
            _ => return None,
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn parent(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: proc_pidinfo writes at most `size` bytes into `info`, which we own.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (n == size).then_some(info.pbi_ppid as i32)
}

#[cfg(windows)]
fn parent(pid: i32) -> Option<i32> {
    pit_core::sys::process_table().into_iter().find(|p| p.0 == pid).map(|p| p.1)
}

/// The pid of the process on the other end of a loopback connection, from the system's table of
/// TCP connections and the processes that own them.
#[cfg(windows)]
pub fn tcp_peer_pid(stream: &tokio::net::TcpStream) -> Option<i32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS};
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    let (ours, theirs) = (stream.local_addr().ok()?.port(), stream.peer_addr().ok()?.port());
    let mut size = 0u32;
    // SAFETY: the first call only asks for the size; the second fills a buffer of that size,
    // read as the table it is, within the row count it gives.
    unsafe {
        GetExtendedTcpTable(std::ptr::null_mut(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_CONNECTIONS, 0);
        let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
        if GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_CONNECTIONS, 0) != 0 {
            return None;
        }
        let table = &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
        let rows = std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
        let port = |p: u32| u16::from_be(p as u16);
        rows.iter()
            .find(|r: &&MIB_TCPROW_OWNER_PID| port(r.dwLocalPort) == theirs && port(r.dwRemotePort) == ours)
            .map(|r| r.dwOwningPid as i32)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parent(pid: i32) -> Option<i32> {
    // /proc/<pid>/stat: "pid (comm) state ppid ...", where comm may hold spaces and parens.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn a_child_of_the_daemon_is_an_agent_and_a_stranger_is_not() {
        let me = std::process::id() as i32;
        let child = Command::new("sleep").arg("5").spawn().unwrap();
        let pid = child.id() as i32;
        assert!(from_agent(pid, me, &HashSet::new()), "a child is one of ours");
        assert!(!from_agent(pid, 999_999, &HashSet::new()), "not a child of someone else");
        assert!(!from_agent(me, me + 1, &HashSet::new()));
        let mut child = child;
        child.kill().unwrap();
        child.wait().unwrap();
    }
    #[test]
    fn a_process_belongs_to_the_session_it_was_started_under() {
        let me = std::process::id() as i32;
        let mut child = Command::new("sleep").arg("5").spawn().unwrap();
        let pid = child.id() as i32;
        assert_eq!(session_of(pid, &HashSet::from([me])), Some(me), "started under it");
        assert_eq!(session_of(pid, &HashSet::from([999_999])), None, "not under another");
        assert_eq!(session_of(pid, &HashSet::new()), None);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
