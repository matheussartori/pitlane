//! The plans' usage, kept fresh: whoever asks gets the last reading at once, and a new one starts
//! behind it when that is old. Nobody waits on a CLI, and no provider is asked more than once in
//! a few minutes unless you ask for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use pit_core::accounts::Routing;
use pit_core::protocol::UsageReply;
use pit_core::time::now_secs;
use pit_core::usage::{self, Source};

use super::Supervisor;

/// A reading older than this is read again when somebody looks.
const OLD: u64 = 5 * 60;
/// After a run ends, and when you ask yourself, sooner.
const AFTER_RUN: u64 = 60;
const ASKED: u64 = 10;

#[derive(Default)]
pub(super) struct Usage {
    /// Only the daemon proper asks the CLIs (tests build supervisors without it).
    on: AtomicBool,
    reading: AtomicBool,
    last: Mutex<u64>,
    /// None until read from disk.
    seen: Mutex<Option<Vec<Source>>>,
}

impl Supervisor {
    pub fn start_usage(self: &Arc<Self>) {
        self.usage.on.store(true, Ordering::SeqCst);
        self.read_usage(OLD);
    }

    /// The last reading, now; `refresh` (you asked) reads again behind it.
    pub fn plans(self: &Arc<Self>, refresh: bool) -> UsageReply {
        self.read_usage(if refresh { ASKED } else { OLD });
        UsageReply { sources: self.usage_seen(), reading: self.usage.reading.load(Ordering::SeqCst) }
    }

    /// What was last read of each login, without asking again.
    pub(super) fn usage_seen(&self) -> Vec<Source> {
        self.usage.seen.lock().unwrap().get_or_insert_with(|| usage::load(&self.cfg.home)).clone()
    }

    /// A run spent some of a plan: its meters moved.
    pub(super) fn usage_moved(self: &Arc<Self>) {
        self.read_usage(AFTER_RUN);
    }

    /// Asks every provider at once, unless that was done less than `older` seconds ago or is
    /// being done. Each shows as soon as it answers.
    fn read_usage(self: &Arc<Self>, older: u64) {
        let u = &self.usage;
        if !u.on.load(Ordering::SeqCst) || self.closing.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut last = u.last.lock().unwrap();
            if now_secs().saturating_sub(*last) < older || u.reading.swap(true, Ordering::SeqCst) {
                return;
            }
            *last = now_secs();
        }
        let me = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let home = me.cfg.home.clone();
            let accounts = Routing::load(&home).map(|r| r.accounts).unwrap_or_default();
            std::thread::scope(|s| {
                for a in accounts.iter().filter(|a| !a.kind.is_api_key()) {
                    let (me, home) = (&me, &home);
                    s.spawn(move || me.take_usage(usage::claude(a, home, &me.cfg.claude_bin)));
                }
                s.spawn(|| me.take_usage(usage::codex(&usage::Provider::Codex.bin())));
                s.spawn(|| me.take_usage(usage::antigravity(&usage::Provider::Antigravity.bin())));
            });
            {
                // A login taken out of the routes leaves with it.
                let mut seen = me.usage.seen.lock().unwrap();
                let all = seen.get_or_insert_default();
                all.retain(|s| s.provider != usage::Provider::Claude || accounts.iter().any(|a| a.id == s.account));
                let _ = usage::save(&home, all);
            }
            me.usage.reading.store(false, Ordering::SeqCst);
        });
    }

    fn take_usage(&self, new: Source) {
        let mut seen = self.usage.seen.lock().unwrap();
        usage::take(seen.get_or_insert_with(|| usage::load(&self.cfg.home)), new);
    }
}
