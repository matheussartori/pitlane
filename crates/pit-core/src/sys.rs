//! What differs between the systems Pitlane runs on (macOS, Linux, Windows): signals, process
//! groups, the process table, the shell, the local time offset and the daemon's connection.
//! The rest of the code speaks Unix (a pid, a negative pid for a group, SIGTERM then SIGKILL);
//! on Windows each of those is mapped onto what is there: a process tree for a group, ending a
//! tree (`taskkill /T /F`) for a signal that ends, a loopback socket with a secret for the
//! Unix socket.

pub use imp::*;

/// A shell command line run as a person would in a terminal: `sh -c` on Unix, `cmd /C` on
/// Windows.
pub fn shell_command(command: &str) -> std::process::Command {
    #[cfg(unix)]
    {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").raw_arg(command);
        c
    }
}

/// Puts a command in a process group of its own, so the group can be ended whole and a Ctrl+C
/// in the terminal that started it does not reach it. On Windows: a new process group and no
/// console window of its own.
pub trait OwnGroup {
    fn own_group(&mut self) -> &mut Self;
}

impl OwnGroup for std::process::Command {
    fn own_group(&mut self) -> &mut Self {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            self.process_group(0)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            self.creation_flags(OWN_GROUP_FLAGS)
        }
    }
}

/// `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW`: what `own_group` sets on Windows.
#[cfg(windows)]
pub const OWN_GROUP_FLAGS: u32 = 0x0000_0200 | 0x0800_0000;

#[cfg(unix)]
mod imp {
    pub use libc::{SIGCONT, SIGHUP, SIGINT, SIGKILL, SIGSTOP, SIGTERM};

    /// kill(2): `target` a pid, or a negative pid for a group; signal 0 asks whether it is there.
    /// 0 when it was sent.
    pub fn kill(target: i32, sig: i32) -> i32 {
        // SAFETY: kill takes no pointers.
        unsafe { libc::kill(target, sig) }
    }

    /// The group `pid` is in (-1 when it is gone).
    pub fn getpgid(pid: i32) -> i32 {
        // SAFETY: getpgid takes no pointers.
        unsafe { libc::getpgid(pid) }
    }

    /// `(pid, parent, group)` of every process, as `ps` gives them. Empty when it cannot be run.
    pub fn process_table() -> Vec<(i32, i32, i32)> {
        let out = std::process::Command::new("ps")
            .args(["-axo", "pid=,ppid=,pgid="])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        out.lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace().map(str::parse::<i32>);
                Some((f.next()?.ok()?, f.next()?.ok()?, f.next()?.ok()?))
            })
            .collect()
    }

    /// The command line of `pid`, empty when it is gone.
    pub fn command_line(pid: u32) -> String {
        std::process::Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    /// Seconds east of UTC where you are, at `secs`.
    pub fn utc_offset(secs: u64) -> i64 {
        let t = secs as libc::time_t;
        // SAFETY: localtime_r writes into the zeroed tm we own and reads only `t`.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
        }
    }

    /// A file only this user may read or write, created with those permissions.
    pub fn private_mode(o: &mut std::fs::OpenOptions, mode: u32) {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(mode);
    }

    /// Makes `path` readable and writable by this user only.
    pub fn make_private(path: &std::path::Path) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }

    /// Links `link` to the folder `target`.
    pub fn link_dir(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    /// Takes an exclusive lock on `f` without waiting; false when another process holds it.
    pub fn try_lock(f: &std::fs::File) -> bool {
        use std::os::fd::AsRawFd as _;
        // SAFETY: flock on a descriptor the caller owns; it takes no pointers.
        unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }

    /// The daemon's connection: a Unix socket only this user can open.
    pub type Stream = std::os::unix::net::UnixStream;

    /// Connects to the daemon listening at `sock`.
    pub fn connect(sock: &std::path::Path) -> std::io::Result<Stream> {
        Stream::connect(sock)
    }
}

#[cfg(windows)]
mod imp {
    use std::io::{Read, Write};
    use std::os::windows::process::CommandExt as _;

    // Unix numbers, so the callers read the same; what each does here is in `kill`.
    pub const SIGHUP: i32 = 1;
    pub const SIGINT: i32 = 2;
    pub const SIGKILL: i32 = 9;
    pub const SIGTERM: i32 = 15;
    pub const SIGSTOP: i32 = 17;
    pub const SIGCONT: i32 = 19;

    /// Windows has no signals: 0 asks whether the process is there, SIGSTOP and SIGCONT are not
    /// sent (-1), and every other one ends the process with everything it started
    /// (`taskkill /T /F`). A negative `target` (a group) is its leader's tree.
    pub fn kill(target: i32, sig: i32) -> i32 {
        let pid = target.unsigned_abs();
        if pid <= 4 {
            return -1;
        }
        match sig {
            0 => {
                if alive(pid) {
                    0
                } else {
                    -1
                }
            }
            SIGSTOP | SIGCONT => -1,
            _ => {
                let ok = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .creation_flags(super::OWN_GROUP_FLAGS)
                    .status()
                    .is_ok_and(|s| s.success());
                if ok { 0 } else { -1 }
            }
        }
    }

    fn alive(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: a handle we open, read and close; the exit code goes into a local.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code) != 0 && code == STILL_ACTIVE as u32;
            CloseHandle(h);
            ok
        }
    }

    /// Every process leads its own tree here: its "group" is itself.
    pub fn getpgid(pid: i32) -> i32 {
        if alive(pid.unsigned_abs()) { pid } else { -1 }
    }

    /// `(pid, parent, group)` of every process, from a Toolhelp snapshot; the group is the pid.
    pub fn process_table() -> Vec<(i32, i32, i32)> {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
        let mut out = Vec::new();
        // SAFETY: a snapshot we own and close; each entry is read into a local of the size we set.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return out;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut e) != 0;
            while more {
                let pid = e.th32ProcessID as i32;
                out.push((pid, e.th32ParentProcessID as i32, pid));
                more = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
        }
        out
    }

    /// The command line of `pid`, empty when it is gone.
    pub fn command_line(pid: u32) -> String {
        let script = format!("(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine");
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(super::OWN_GROUP_FLAGS)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    /// Seconds east of UTC where you are now (Windows gives the current bias, not one at `secs`).
    pub fn utc_offset(_secs: u64) -> i64 {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        // SAFETY: fills a struct we own.
        unsafe {
            let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
            let r = GetTimeZoneInformation(&mut tz);
            let dst = if r == 2 { tz.DaylightBias } else { 0 };
            -i64::from(tz.Bias + dst) * 60
        }
    }

    /// Files in the user's profile are theirs alone already.
    pub fn private_mode(_o: &mut std::fs::OpenOptions, _mode: u32) {}

    pub fn make_private(_path: &std::path::Path) -> std::io::Result<()> {
        Ok(())
    }

    /// A junction: unlike a symbolic link it needs no special privilege.
    pub fn link_dir(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
        let ok = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .creation_flags(super::OWN_GROUP_FLAGS)
            .status()?
            .success();
        if ok { Ok(()) } else { Err(std::io::Error::other("mklink /J failed")) }
    }

    pub fn try_lock(f: &std::fs::File) -> bool {
        f.try_lock().is_ok()
    }

    /// The daemon's connection on Windows: a loopback TCP socket. The daemon writes its port and
    /// a secret into the socket file (`port secret`, in the user's own profile), and a client
    /// proves it could read that file by sending the secret as its first line.
    pub type Stream = std::net::TcpStream;

    pub fn connect(sock: &std::path::Path) -> std::io::Result<Stream> {
        let text = std::fs::read_to_string(sock)?;
        let (port, secret) = text.trim().split_once(' ').ok_or_else(|| std::io::Error::other("no daemon address"))?;
        let port: u16 = port.parse().map_err(std::io::Error::other)?;
        let mut s = Stream::connect(("127.0.0.1", port))?;
        s.set_nodelay(true)?;
        writeln!(s, "{secret}")?;
        s.flush()?;
        // The daemon answers "ok" once it took the secret; nothing when it did not.
        let mut b = [0u8; 3];
        s.read_exact(&mut b)?;
        if &b != b"ok\n" {
            return Err(std::io::Error::other("the daemon refused the connection"));
        }
        Ok(s)
    }
}
/// Clones folder `src` as `dst` (which must not exist) copy-on-write, in one system call. False
/// when the system or the disk cannot; nothing is left behind then.
#[cfg(target_os = "macos")]
pub fn clone_dir(src: &std::path::Path, dst: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let c = |p: &std::path::Path| std::ffi::CString::new(p.as_os_str().as_bytes()).ok();
    let (Some(from), Some(to)) = (c(src), c(dst)) else { return false };
    // SAFETY: two NUL-terminated paths that outlive the call, and no flags.
    unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) == 0 }
}

#[cfg(not(target_os = "macos"))]
pub fn clone_dir(_: &std::path::Path, _: &std::path::Path) -> bool {
    false
}

