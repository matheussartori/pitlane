//! Talking to and stopping sessions, and the Performance governor's waits.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use pit_core::runs::{self, RunEvent, RunMeta, SessionKind};

use super::launch::EFFORTS;
use pit_core::engine::{Agent, Engine};
use super::Supervisor;

/// Stop all's escalation: SIGTERM this many seconds after SIGINT, SIGKILL as many after that.
const ESCALATE_AFTER_SECS: u64 = 4;
/// Closing waits for the sessions to go in this many polls of `SHUTDOWN_POLL` (9 s in all: Stop
/// all's SIGKILL lands at 8 s).
const SHUTDOWN_POLLS: u32 = 90;
const SHUTDOWN_POLL: Duration = Duration::from_millis(100);
/// How long a stopped agent has to end its turn before its group gets SIGTERM.
const STOP_GRACE: Duration = Duration::from_secs(10);
/// How long a group gets between SIGTERM and SIGKILL in `end_group`.
const GROUP_KILL_AFTER: Duration = Duration::from_secs(2);

impl Supervisor {
    /// Old session records are deleted once as the daemon starts and then once a day.
    pub fn start_housekeeping(self: &Arc<Self>) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let m = Arc::clone(&me);
                let gone = tokio::task::spawn_blocking(move || m.prune_records()).await.unwrap_or(0);
                if gone > 0 {
                    eprintln!("pitd: deleted {gone} session record(s) that ended more than {} days ago", pit_core::runs::prune::KEEP_DAYS);
                }
                tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
            }
        });
    }

    /// The Performance governor: samples the Mac every 2 s and pauses, resumes and throttles
    /// the agents to fit the mode (see `perf`).
    pub fn start_perf(self: &Arc<Self>) {
        self.perf.enable();
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let sessions: Vec<crate::perf::LiveSession> = me.live()
                    .values()
                    .map(|l| crate::perf::LiveSession {
                        meta: l.meta.clone(),
                        up_since: l.up_since,
                    })
                    .collect();
                let m = Arc::clone(&me);
                let step = tokio::task::spawn_blocking(move || m.perf.tick(&sessions))
                    .await
                    .unwrap_or_default();
                for (id, text) in step.notes {
                    me.emit(&id, RunEvent::Note { text });
                }
                step.park.iter().for_each(|id| me.park(id, true));
                step.keep.iter().for_each(|id| me.park(id, false));
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }

    /// Pauses (`hold`) or resumes a session by hand, from the Performance screen.
    pub fn perf_hold(&self, id: &str, hold: bool) -> Result<bool> {
        let (pid, card, title) = {
            let live = self.live();
            let m = &live
                .get(id)
                .with_context(|| format!("run {id} is not running"))?
                .meta;
            (m.pid, m.card, m.card_title.clone())
        };
        if hold {
            let pid = pid.context("its agent has not started yet")?;
            let done = self.perf.hold(id, pid);
            if done {
                self.perf.log_manual("paused_you", card, &title);
                self.emit(id, RunEvent::Note { text: "Paused by you from Performance. Nothing is lost; Resume continues where it was.".into() });
            }
            Ok(done)
        } else {
            let done = self.perf.release(id, pid);
            if done {
                self.perf.log_manual("resumed_you", card, &title);
                self.emit(
                    id,
                    RunEvent::Note {
                        text: "Resumed by you from Performance.".into(),
                    },
                );
            }
            Ok(done)
        }
    }

    /// Asks a card's session to leave at the end of its current step, to free what it holds (or,
    /// memory being back, lets it stay). `drive` picks it up again when there is room.
    pub fn park(&self, id: &str, on: bool) {
        if let Some(l) = self.live().get_mut(id) {
            l.parking = on && l.meta.kind == SessionKind::Run;
        }
    }

    /// Between two steps, a session asked to leave leaves: no tool is running, nothing it left in
    /// the background would be lost and nobody is being waited for. Claude Code has its
    /// conversation saved up to here, so nothing of the work is.
    pub(super) fn leave_between_steps(&self, id: &str) {
        let pid = {
            let mut live = self.live();
            let Some(l) = live.get_mut(id) else { return };
            if !l.parking || l.stop_requested || l.parked.is_some() || !l.tools.is_empty() || l.background > 0 || !l.pending.is_empty() {
                return;
            }
            let Some(pid) = l.meta.pid else { return };
            l.parking = false;
            l.parked = Some(Vec::new());
            pid
        };
        signal(pid, pit_core::sys::SIGINT);
        let (live, run) = (Arc::clone(&self.live), id.to_owned());
        tokio::spawn(async move {
            tokio::time::sleep(STOP_GRACE).await;
            let same = live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&run).is_some_and(|l| l.meta.pid == Some(pid));
            if same {
                end_group(pid);
            }
        });
    }

    /// A session waits here, before its process starts, while the mode or the memory has no room
    /// for one more. You never wait for what you open yourself (`Side::yours`). What finishes work already begun (a judge, a round of fixes, a session that
    /// left to free memory) goes first, then the others as they came. Stop ends the wait.
    pub(super) async fn wait_room(&self, id: &str) {
        if !self.perf.enabled() {
            return;
        }
        let Ok(m) = self.get(id) else { return };
        let back = self.live().get(id).is_some_and(|l| l.parked.is_some());
        // A round of fixes goes on from work already begun, whose place another card may have taken
        // while the judge read: it goes in over the limit, one at most.
        let extra = u32::from(m.fix);
        let new = crate::perf::Need { id: id.to_owned(), repo: m.repo.clone(), kind: m.kind };
        let after = !(back || m.fix || m.kind == SessionKind::Judge);
        let _line = Leaving(self, id);
        self.line.lock().unwrap().push(InLine { id: id.to_owned(), after, by_count: false });
        let mut said = false;
        loop {
            if self.stop_requested(id) {
                break;
            }
            // Read before taking the list: Performance's own lock is never taken under it.
            let held = self.perf.held_ids();
            let allowed = self.perf.allowed() + extra;
            let room = self.perf.room();
            let by_count = {
                // Counted and claimed under one lock: sessions waiting together never all go in.
                let mut live = self.live();
                let working = live
                    .values()
                    .filter(|l| {
                        l.meta.id != id
                            && l.meta.kind == SessionKind::Run
                            && (l.meta.pid.is_some() || l.admitted)
                            && !l.meta.judging
                            && !held.contains(&l.meta.id)
                    })
                    .count() as u32;
                let by_count = m.kind == SessionKind::Run && working >= allowed;
                let mut line = self.line.lock().unwrap();
                let at = line.iter().position(|w| w.id == id).unwrap_or_default();
                if let Some(w) = line.get_mut(at) {
                    w.by_count = by_count;
                }
                // Who is ahead and waits only for a card's place holds back no one else.
                let my_turn = !line.iter().enumerate().any(|(i, w)| w.id != id && !w.by_count && (!w.after && after || w.after == after && i < at));
                drop(line);
                if !by_count && my_turn {
                    let others: Vec<crate::perf::Need> = live
                        .values()
                        .filter(|l| l.meta.id != id && (l.meta.pid.is_some() || l.admitted))
                        .map(|l| crate::perf::Need { id: l.meta.id.clone(), repo: l.meta.repo.clone(), kind: l.meta.kind })
                        .collect();
                    if room.fits(&others, &new) {
                        if let Some(l) = live.get_mut(id) {
                            l.admitted = true;
                        }
                        break;
                    }
                }
                by_count
            };
            if !said {
                said = true;
                self.perf.set_waiting(id, true);
                let text = if by_count {
                    format!("Waiting for room: Performance lets {allowed} card(s) work at once right now. It starts as soon as one ends or there is room.")
                } else {
                    "Waiting for memory: it starts as soon as what it usually takes fits in what is free.".to_owned()
                };
                self.emit(id, RunEvent::Note { text });
            }
            self.room_or(Duration::from_secs(2)).await;
        }
        self.perf.set_waiting(id, false);
    }

    /// Waits until a place may be free, `at_most` this long (memory and Stop free nothing by
    /// themselves, so they are looked at again anyway).
    pub(super) async fn room_or(&self, at_most: Duration) {
        let _ = tokio::time::timeout(at_most, self.room.notified()).await;
    }

    /// A message to the agent while it works: it reads it after its current step.
    pub async fn say(&self, id: &str, text: &str) -> Result<()> {
        let (stdin, mid_turn) = {
            let mut live = self.live();
            let l = live
                .get_mut(id)
                .with_context(|| format!("run {id} is not running; resume it to continue"))?;
            // Away to free memory: it reads this as soon as it is back.
            if let Some(kept) = l.parked.as_mut() {
                kept.push(text.to_owned());
                drop(live);
                self.emit(id, RunEvent::Said { text: text.to_owned() });
                return Ok(());
            }
            if !l.stdin.is_open() {
                bail!("the agent already finished this session; resume it to continue");
            }
            // Mid-turn, Claude Code may fold it into the turn or answer it right after.
            let mid_turn = l.turn;
            l.said = l.turn;
            l.turn = true;
            (l.stdin.clone(), mid_turn)
        };
        let line = if mid_turn { mid_turn_message(text) } else { text.to_owned() };
        if !stdin.write(&format!("{}\n", runs::claude_user_line(&line))).await? {
            bail!("the agent already finished this session; resume it to continue");
        }
        self.emit(
            id,
            RunEvent::Said {
                text: text.to_owned(),
            },
        );
        Ok(())
    }

    /// `/model` and `/effort` while the session lives: Claude Code's own control requests on
    /// stdin (`set_model`, `apply_flag_settings`), as its SDK sends them. Not a message: the
    /// turn count that closes stdin does not move.
    pub async fn tune(&self, id: &str, model: Option<&str>, effort: Option<&str>) -> Result<()> {
        let agent = self.get(id)?.engine();
        if let Some(e) = effort
            && agent == Agent::Claude
            && !EFFORTS.contains(&e)
        {
            bail!("effort is one of {}", EFFORTS.join(", "));
        }
        Engine { agent, model: model.map(str::to_owned), effort: effort.map(str::to_owned) }.check()?;
        let mut lines = String::new();
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        if let Some(m) = model {
            let req = serde_json::json!({ "type": "control_request", "request_id": format!("pit-model-{id}-{n}"),
                "request": { "subtype": "set_model", "model": m } });
            lines.push_str(&format!("{req}\n"));
        }
        if let Some(e) = effort {
            let req = serde_json::json!({ "type": "control_request", "request_id": format!("pit-effort-{id}-{n}"),
                "request": { "subtype": "apply_flag_settings", "settings": { "effortLevel": e } } });
            lines.push_str(&format!("{req}\n"));
        }
        if lines.is_empty() {
            return Ok(());
        }
        let stdin = {
            let live = self.live();
            let l = live.get(id).with_context(|| format!("run {id} is not running"))?;
            l.stdin.clone()
        };
        if !stdin.write(&lines).await? {
            bail!("the agent already finished this session");
        }
        // The model shows once Claude Code answers with the one it resolved (`opus` is
        // claude-opus-5-5); the effort has nothing to resolve, so it shows now.
        if let Some(e) = effort.map(str::to_owned) {
            self.emit(id, RunEvent::Tuned { model: None, effort: Some(e.clone()) });
            self.update(id, move |meta| meta.effort = Some(e));
        }
        Ok(())
    }

    pub(super) fn stop_requested(&self, id: &str) -> bool {
        self.live()
            .get(id)
            .is_some_and(|l| l.stop_requested)
    }

    /// Stops every session (runs, analyses, judges) and every analysis still waiting for a slot.
    /// SIGINT first, SIGTERM after 4 s, SIGKILL after 8 s, always to the whole process group.
    pub fn stop_all(self: &Arc<Self>) -> usize {
        self.stop_batches();
        self.stop_where(|_| true)
    }

    /// Stops the sessions that match (and the analyses still waiting for a slot).
    pub fn stop_where(self: &Arc<Self>, which: impl Fn(&RunMeta) -> bool) -> usize {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.stop_matching(which)
    }

    /// The process groups of the sessions on now: each agent leads its own group.
    pub fn session_groups(&self) -> std::collections::HashSet<i32> {
        let mut groups: std::collections::HashSet<i32> = self.live().values().filter_map(|l| l.meta.pid).map(|p| p as i32).collect();
        groups.extend(self.one_shots.lock().unwrap().iter().map(|p| *p as i32));
        groups
    }

    /// Stops the live sessions that match; what waits for a slot keeps waiting.
    pub(super) fn stop_matching(self: &Arc<Self>, which: impl Fn(&RunMeta) -> bool) -> usize {
        let pids: Vec<(String, u32)> = {
            let mut live = self.live();
            live.iter_mut()
                .filter(|(_, l)| which(&l.meta))
                .filter_map(|(id, l)| {
                    l.stop_requested = true;
                    l.meta.pid.map(|p| (id.clone(), p))
                })
                .collect()
        };
        let n = pids.len();
        for (id, pid) in &pids {
            // A paused session hears nothing until it runs again.
            self.perf.release(id, Some(*pid));
            signal(*pid, pit_core::sys::SIGINT);
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            for (after, sig) in [(ESCALATE_AFTER_SECS, pit_core::sys::SIGTERM), (ESCALATE_AFTER_SECS, pit_core::sys::SIGKILL)] {
                tokio::time::sleep(Duration::from_secs(after)).await;
                // Only a session still on the same process: a run that moved on to its checks has
                // no agent any more, and its old group id may belong to someone else by now.
                let still: Vec<(String, u32)> = {
                    let live = me.live();
                    pids.iter().filter(|(id, pid)| live.get(id).is_some_and(|l| l.meta.pid == Some(*pid))).cloned().collect()
                };
                for (_, pid) in &still {
                    signal_tree(*pid, sig);
                }
            }
        });
        n
    }

    /// Closes, then ends the daemon. Nothing it started outlives it.
    pub async fn shutdown(self: &Arc<Self>) {
        self.close().await;
        std::process::exit(0)
    }

    /// Stops everything the daemon started and waits for it to go: at most
    /// `runs::DAEMON_CLOSES_WITHIN`, which the app's wait on quitting is sized by. From its first
    /// line nothing new starts (`still_open`). Asked a second time while it runs (the app asks,
    /// then its connection drops), it only waits: the first one ends the daemon.
    pub async fn close(self: &Arc<Self>) {
        if self.closing.swap(true, Ordering::SeqCst) {
            return std::future::pending().await;
        }
        // The bot says goodbye and stops listening before anything else goes.
        self.telegram.close().await;
        if tokio::time::timeout(runs::DAEMON_CLOSES_WITHIN, self.stop_everything()).await.is_err() {
            eprintln!("pitd: closing took longer than {} s; ending anyway", runs::DAEMON_CLOSES_WITHIN.as_secs());
        }
        let _ = fs::remove_file(runs::socket_path(&self.cfg.home));
    }

    async fn stop_everything(self: &Arc<Self>) {
        // Work left in the merge queue waits for a person to resume it.
        if self.queue.lock().unwrap().iter().any(|j| j.state.is_open()) {
            let _ = pit_core::queue::set_paused(&self.cfg.home, true);
        }
        self.stop_all();
        for _ in 0..SHUTDOWN_POLLS {
            if self.live().is_empty() {
                break;
            }
            tokio::time::sleep(SHUTDOWN_POLL).await;
        }
        // Whatever is still there goes now, with what it started, in its group or out of it.
        let left: Vec<u32> = self.live().values().filter_map(|l| l.meta.pid).collect();
        // Exiting skips the drops that would end the one-shot calls still in flight.
        let one_shots: Vec<u32> = self.one_shots.lock().unwrap().drain().collect();
        let _ = tokio::task::spawn_blocking(move || {
            for pid in left.into_iter().chain(one_shots) {
                pit_core::procs::signal_all(&pit_core::procs::reach(pid), pit_core::sys::SIGKILL);
            }
        })
        .await;
        // A proof, a worktree's setup or a ship's check still running.
        pit_core::procs::end_shells();
        self.perf.release_all();
        // The app's code-server, when the app went without closing it (a crash, a force quit).
        let home = self.cfg.home.clone();
        let _ = tokio::task::spawn_blocking(move || pit_core::procs::end_code_server(&home)).await;
    }

    /// SIGINT ends the current turn cleanly; if the agent is still there after 10 s, SIGTERM.
    pub fn stop(self: &Arc<Self>, id: &str) -> Result<()> {
        let pid = {
            let mut live = self.live();
            let l = live
                .get_mut(id)
                .with_context(|| format!("run {id} is not running"))?;
            l.stop_requested = true;
            l.meta.pid
        };
        // Sessions it opened (its judge) stop with it.
        let children: Vec<String> = self.live()
            .values()
            .filter(|l| l.meta.parent.as_deref() == Some(id))
            .map(|l| l.meta.id.clone())
            .collect();
        for c in children {
            let _ = self.stop(&c);
        }
        // Still preparing its worktree, or being checked: `drive` and `verify` see the request.
        let Some(pid) = pid else { return Ok(()) };
        self.perf.release(id, Some(pid));
        signal(pid, pit_core::sys::SIGINT);
        let me = Arc::clone(self);
        let run = id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(STOP_GRACE).await;
            let same = me.live()
                .get(&run)
                .is_some_and(|l| l.meta.pid == Some(pid));
            if same {
                end_group(pid);
            }
        });
        Ok(())
    }
}

/// A session waiting for room.
pub(super) struct InLine {
    id: String,
    /// It starts something new: what finishes work already begun goes first.
    after: bool,
    /// It waits for a card's place, not for memory.
    by_count: bool,
}

/// Leaves the line of the sessions waiting for room when dropped.
struct Leaving<'a>(&'a Supervisor, &'a str);
impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        self.0.line.lock().unwrap().retain(|w| w.id != self.1);
    }
}

/// Removes its key from the set when dropped.
pub(super) struct Release<'a>(
    pub(super) &'a Mutex<std::collections::HashSet<(PathBuf, u32)>>,
    pub(super) (PathBuf, u32),
);
impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

/// Whether `pid` is still the agent of session `session`: its command line names that session
/// (`--session-id` or `--resume`). After a reboot the number may belong to anything, your own
/// Claude Code included, and its whole group would be ended.
pub(super) fn still_agent(pid: u32, session: &str) -> bool {
    !session.is_empty()
        && pit_core::sys::command_line(pid).contains(session)
}

/// Ends the agent `pid` and everything it started, in its group or out of it (a server run with
/// `setsid` or `nohup`): SIGTERM, SIGKILL a moment later, off the async threads.
pub(super) fn end_group(pid: u32) {
    tokio::task::spawn_blocking(move || pit_core::procs::end_group(pid, GROUP_KILL_AFTER));
}

/// `sig` to the agent `pid` and everything it started, in its group or out of it, off the async
/// threads. For the signals that end it; Ctrl-C (`signal`) goes to the group alone.
pub(super) fn signal_tree(pid: u32, sig: i32) {
    tokio::task::spawn_blocking(move || pit_core::procs::signal_all(&pit_core::procs::reach(pid), sig));
}

/// Signals the agent's whole process group, like Ctrl-C in a terminal: the agent and the
/// command it is running both hear it.
pub(super) fn signal(pid: u32, sig: i32) {
    // A process we spawned with its own group; a stale id only yields ESRCH.
    pit_core::sys::kill(-(pid as i32), sig);
}

/// What the agent gets for a message sent while its turn runs. Claude Code folds it into the
/// turn beside the next tool result, and the agent tended to answer it in its thinking, which
/// the person never sees, and go on as if nothing was asked. So it is told where to answer.
fn mid_turn_message(text: &str) -> String {
    format!(
        "{text}\n\n(Sent from Pitlane while you work. The person reads only your text replies, \
         never your thinking: answer this in a short text reply now, before your next tool \
         call, then go on with the work.)"
    )
}

#[cfg(test)]
mod tests {
    use super::mid_turn_message;

    #[test]
    fn a_mid_turn_message_asks_for_a_visible_answer() {
        let m = mid_turn_message("e o resumo?");
        assert!(m.starts_with("e o resumo?\n\n"));
        assert!(m.contains("text reply now"));
    }
}
