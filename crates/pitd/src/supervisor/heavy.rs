//! The heavy commands Pitlane itself starts (a worktree's setup, a repository's checks), taken in
//! turn: one at a time, first come first served, and a second beside it only while the Mac has
//! room to spare. Cards that finish together would otherwise build and test all at once.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Heavy(Mutex<Line>);

#[derive(Default)]
struct Line {
    running: u32,
    waiting: VecDeque<u64>,
    next: u64,
}

/// A command's turn, over when dropped.
pub(super) struct Turn<'a>(&'a Heavy);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.line().running -= 1;
    }
}

impl Heavy {
    fn line(&self) -> std::sync::MutexGuard<'_, Line> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Waits for a turn (it blocks the thread); none when `cancelled` first. `slack` says whether
    /// a second one fits now, and `wait` is called once when the turn does not come at once.
    pub(super) fn turn(&self, slack: &dyn Fn() -> bool, cancelled: &dyn Fn() -> bool, wait: impl FnOnce()) -> Option<Turn<'_>> {
        let me = {
            let mut l = self.line();
            l.next += 1;
            let me = l.next;
            l.waiting.push_back(me);
            me
        };
        let mut wait = Some(wait);
        loop {
            if cancelled() {
                self.line().waiting.retain(|w| *w != me);
                return None;
            }
            // Asked before the line is locked: it reads Performance, which has a lock of its own.
            let room = slack();
            {
                let mut l = self.line();
                if l.waiting.front() == Some(&me) && (l.running == 0 || (l.running == 1 && room)) {
                    l.waiting.pop_front();
                    l.running += 1;
                    return Some(Turn(self));
                }
            }
            if let Some(w) = wait.take() {
                w();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    fn most_at_once(slack: bool) -> u32 {
        let (h, now, most) = (Arc::new(Heavy::default()), Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let all: Vec<_> = (0..5)
            .map(|_| {
                let (h, now, most) = (Arc::clone(&h), Arc::clone(&now), Arc::clone(&most));
                std::thread::spawn(move || {
                    let _turn = h.turn(&|| slack, &|| false, || {}).unwrap();
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(150));
                    now.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        all.into_iter().for_each(|t| t.join().unwrap());
        most.load(Ordering::SeqCst)
    }

    #[test]
    fn one_at_a_time_and_two_with_room_to_spare() {
        assert_eq!(most_at_once(false), 1);
        assert_eq!(most_at_once(true), 2);
    }

    #[test]
    fn one_that_gives_up_leaves_the_line() {
        let h = Heavy::default();
        let first = h.turn(&|| false, &|| false, || {}).unwrap();
        let said = AtomicBool::new(false);
        assert!(h.turn(&|| false, &|| said.load(Ordering::SeqCst), || said.store(true, Ordering::SeqCst)).is_none());
        drop(first);
        assert!(h.turn(&|| false, &|| false, || panic!("nobody is ahead")).is_some());
    }
}
