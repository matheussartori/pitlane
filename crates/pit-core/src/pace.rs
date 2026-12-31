//! How far a card is and how long it should take. Both are estimates: before it starts, from what
//! the project's cards took; while it works, from what its agent says at the end of each step.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::cards::Size;

/// Where the bar stops until the checks and the review pass.
pub const WORKED: f64 = 90.0;
/// A medium card with no history to go by.
const UNKNOWN: u64 = 15 * 60;
/// The cards looked at, newest first, and how few of them are too few.
const RECENT: usize = 40;
const FEW: usize = 5;

/// How far a run is. `percent` was true at `at`, with `left` seconds to go; between two reports
/// it moves on by itself, ever slower, and never past `WORKED`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub percent: f64,
    pub left: u64,
    pub at: u64,
    /// Its clock stopped here: it waits for you, for memory, or its agent is not up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<u64>,
    /// The step it is on, in the agent's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// The agent said so; else it is only what the project's cards usually take.
    #[serde(default)]
    pub told: bool,
}

impl Progress {
    /// A run about to start, which should take `expected` seconds, going on from `before`.
    pub fn begin(expected: u64, before: Option<f64>, now: u64) -> Self {
        let percent = before.unwrap_or(0.0).clamp(0.0, 85.0);
        let left = (expected as f64 * (WORKED - percent) / WORKED) as u64;
        Self { percent, left: left.max(180), at: now, held: Some(now), ..Default::default() }
    }

    pub fn shown(&self, now: u64) -> f64 {
        let t = self.held.unwrap_or(now).saturating_sub(self.at) as f64;
        let x = if self.left == 0 { 0.0 } else { t / self.left as f64 };
        let gone = if x <= 0.8 { x } else { 1.0 - 0.2 * (-(x - 0.8) / 0.2).exp() };
        self.percent + (WORKED - self.percent).max(0.0) * gone
    }

    /// What the agent says: `percent` of its own work, and the minutes it has left. The bar never
    /// goes back; a lower number only slows it down.
    pub fn tell(&mut self, percent: f64, minutes: Option<f64>, doing: Option<String>, now: u64) {
        let now = self.held.unwrap_or(now);
        let was = self.left.saturating_sub(now.saturating_sub(self.at));
        self.percent = self.shown(now).max(percent.clamp(0.0, 100.0) * WORKED / 100.0);
        self.left = minutes.filter(|m| m.is_finite() && *m >= 0.0).map_or(was, |m| (m.min(24.0 * 60.0) * 60.0) as u64);
        self.at = now;
        self.told = true;
        if let Some(d) = doing.map(|d| d.trim().chars().take(80).collect::<String>()).filter(|d| !d.is_empty()) {
            self.doing = Some(d);
        }
    }

    /// Stops or restarts its clock.
    pub fn hold(&mut self, still: bool, now: u64) {
        match self.held {
            None if still => self.held = Some(now),
            Some(since) if !still => {
                self.at += now.saturating_sub(since);
                self.held = None;
            }
            _ => {}
        }
    }
}

/// How much of a medium card's time a card takes.
fn share(size: Option<Size>) -> f64 {
    match size {
        Some(Size::Small) => 0.5,
        Some(Size::Medium) | None => 1.0,
        Some(Size::Large) => 2.0,
    }
}

/// The seconds a medium card of this repository usually takes: the middle one of its last cards,
/// as the reports of its deliveries tell it (they outlive the runs' own records).
pub fn typical(repo: &Path, pitlane_home: &Path) -> u64 {
    let mut took: Vec<u64> = Vec::new();
    for r in crate::report::list(pitlane_home, repo) {
        took.extend(r.cards.iter().filter(|c| c.runs > 0 && c.duration_ms >= 30_000).map(|c| c.duration_ms / 1000));
        if took.len() >= RECENT {
            break;
        }
    }
    middle(took)
}

fn middle(mut took: Vec<u64>) -> u64 {
    took.truncate(RECENT);
    if took.len() < FEW {
        return UNKNOWN;
    }
    took.sort_unstable();
    took[took.len() / 2]
}

/// The seconds a session on cards of these sizes should take.
pub fn expected(typical: u64, sizes: impl IntoIterator<Item = Option<Size>>) -> u64 {
    (typical as f64 * sizes.into_iter().map(share).sum::<f64>()) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_moves_on_by_itself_and_never_ends_alone() {
        let mut p = Progress::begin(1000, None, 100);
        assert_eq!(p.shown(5000), 0.0, "its agent is not up yet");
        p.hold(false, 200);
        assert_eq!(p.shown(200), 0.0);
        assert!((p.shown(700) - 45.0).abs() < 0.1, "{}", p.shown(700));
        assert!(p.shown(1200) > 80.0 && p.shown(100_000) <= WORKED);
    }

    #[test]
    fn what_the_agent_says_counts_and_the_bar_never_goes_back() {
        let mut p = Progress::begin(1000, None, 0);
        p.hold(false, 0);
        p.tell(50.0, Some(10.0), Some("  Writing the tests ".into()), 100);
        assert_eq!((p.percent, p.left, p.doing.as_deref()), (45.0, 600, Some("Writing the tests")));
        let at = p.shown(300);
        p.tell(20.0, Some(30.0), None, 300);
        assert!((p.shown(300) - at).abs() < 1e-9 && p.shown(360) > at);
        assert_eq!((p.left, p.doing.as_deref()), (1800, Some("Writing the tests")));
        p.tell(100.0, None, None, 360);
        assert_eq!((p.shown(360), p.left), (WORKED, 1740));
        p.tell(f64::NAN, Some(f64::NAN), None, 361);
        assert_eq!(p.shown(361), WORKED);
    }

    #[test]
    fn waiting_does_not_count() {
        let mut p = Progress::begin(1000, None, 0);
        p.hold(false, 0);
        p.hold(true, 300);
        let at = p.shown(300);
        assert_eq!(p.shown(9000), at);
        p.hold(true, 5000);
        p.hold(false, 9000);
        assert_eq!(p.shown(9000), at);
        // A new round goes on from where the card was.
        assert_eq!(Progress::begin(1000, Some(at), 0).percent, at);
        assert_eq!(Progress::begin(1000, Some(100.0), 0).percent, 85.0);
    }

    #[test]
    fn from_what_cards_took() {
        assert_eq!(middle(vec![60; 4]), UNKNOWN);
        assert_eq!(middle(vec![600, 100, 300, 90_000, 200]), 300);
        assert_eq!(expected(600, [Some(Size::Small), None, Some(Size::Large)]), 2100);
    }
}
