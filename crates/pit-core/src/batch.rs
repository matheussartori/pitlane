//! Run all: what holds a queued card back, and what the daemon says of a batch at work. The loop
//! itself is the daemon's (`pitd::supervisor::batch`), so the app, the CLI and the phone see and
//! control the same one.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::cards::{Card, CardState};

/// What a person asks of a repository's Run all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Act {
    /// The cards move to Queued, and the agents work that column until it is empty.
    Start {
        cards: Vec<u32>,
        /// The branch the work lands in; none: a lane per card, through the repository's flow.
        #[serde(default)]
        into: Option<String>,
        #[serde(default)]
        direct: bool,
        #[serde(default)]
        instructions: String,
    },
    /// Yes to the paid API key, for these cards of this batch only.
    AllowKey { cards: Vec<u32> },
    /// It ends now, and what it took joins its delivery's report.
    Finish,
    /// It starts nothing more; the runs at work go on.
    Stop,
}

/// Cards only the paid API key can take now: they wait for a yes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NeedsKey {
    pub cards: Vec<u32>,
    pub why: String,
}

/// A batch at work, as the daemon tells it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub repo: PathBuf,
    pub name: String,
    /// When it started (Unix seconds).
    pub since: u64,
    pub into: Option<String>,
    pub direct: bool,
    pub delivery: Option<String>,
    /// Every card it took so far.
    pub cards: Vec<u32>,
    /// Queued cards Claude reads before the batch takes them.
    pub joining: Vec<u32>,
    /// Its part of the agents, and how many may work at once on the whole computer.
    pub share: u32,
    pub total: u32,
    pub needs_key: Option<NeedsKey>,
}

/// Something a batch did, for whoever watches: each has a number, so nothing is told twice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub seq: u64,
    pub at: u64,
    pub repo: PathBuf,
    pub name: String,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum What {
    /// Cards that stayed in the Backlog when it began.
    Stayed { cards: Vec<u32>, why: String },
    /// It works without a delivery: the report could not be opened.
    NoDelivery { why: String },
    Started { cards: Vec<u32>, left: usize },
    /// Cards that came to Queued while it works; `asking` of them have questions open.
    Joined { cards: Vec<u32>, asking: usize },
    Unread { cards: Vec<u32>, why: String },
    NeedsKey { cards: Vec<u32>, why: String },
    Failed { card: u32, why: String },
    Blocked { cards: Vec<u32> },
    /// More than one repository works now: each one's part of the agents.
    Split { parts: Vec<Part>, total: u32 },
    /// `cards` in this round; `all` and `cost_usd` are the whole delivery's.
    Done { cards: usize, into: Option<String>, all: usize, cost_usd: f64, error: Option<String> },
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    pub share: u32,
    /// It works more than its share now, and starts nothing until it is down to it.
    pub over: bool,
}

/// The daemon's answer: the batches at work, and what was told after the number asked for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Batches {
    pub batches: Vec<View>,
    pub told: Vec<Told>,
    pub seq: u64,
}

fn landed(c: &Card) -> bool {
    matches!(c.state, CardState::Done | CardState::InDev)
}

fn find(cards: &[Card], id: u32) -> Option<&Card> {
    cards.iter().find(|c| c.id == id)
}

/// Which cards are on their way to landing: at work (`busy`), being checked, landing in this
/// `batch`, or `queued` and about to start. A card that joins another's lane waits only for these.
pub fn on_its_way(cards: &[Card], busy: &[u32], queued: &[u32], batch: &[u32]) -> HashSet<u32> {
    struct Look<'a> {
        cards: &'a [Card],
        busy: &'a [u32],
        queued: &'a [u32],
        batch: &'a [u32],
        known: HashMap<u32, bool>,
    }
    impl Look<'_> {
        fn check(&mut self, id: u32, seen: &mut Vec<u32>) -> bool {
            if let Some(&k) = self.known.get(&id) {
                return k;
            }
            if seen.contains(&id) {
                return true; // waiting on each other: the board order decides
            }
            let cards = self.cards;
            let on = match find(cards, id) {
                None => false,
                Some(c) if self.busy.contains(&id) || matches!(c.state, CardState::Running | CardState::Verifying) => true,
                Some(c) if c.state == CardState::Review => self.batch.contains(&id),
                // It starts once what it builds on lands: that has to be on its way too.
                Some(c) if self.queued.contains(&id) && c.open_questions() == 0 => {
                    seen.push(id);
                    let on = c.after.iter().all(|&a| find(cards, a).is_none_or(|d| landed(d) || d.after.contains(&id) || self.check(a, seen)));
                    seen.pop();
                    on
                }
                Some(_) => false,
            };
            self.known.insert(id, on);
            on
        }
    }
    let mut look = Look { cards, busy, queued, batch, known: HashMap::new() };
    cards.iter().map(|c| c.id).filter(|&id| look.check(id, &mut Vec::new())).collect()
}

/// Why a queued card is held back: something it builds on has not landed, or it goes on in the
/// lane of a card still at work. Never for sharing files with another card: each works on its own
/// branch, and the merge resolves what clashes.
pub fn held(id: u32, cards: &[Card], busy: &[u32], on_way: &HashSet<u32>) -> Option<String> {
    let c = find(cards, id)?;
    for &a in &c.after {
        // A dependency both ways is the analysts disagreeing: the board order decides.
        if let Some(d) = find(cards, a).filter(|d| !landed(d) && !d.after.contains(&id)) {
            return Some(format!("After #{} {} lands: it builds on it", d.id, d.title));
        }
    }
    let lead = c.joins.filter(|_| c.lane.is_none()).and_then(|j| find(cards, j))?;
    if lead.joins == Some(id) || landed(lead) || (lead.lane.is_some() && lead.lane == lead.target) {
        return None;
    }
    let working = |x: &Card| busy.contains(&x.id) || matches!(x.state, CardState::Running | CardState::Verifying);
    let waits = if lead.lane.is_some() { cards.iter().any(|x| x.lane == lead.lane && working(x)) } else { on_way.contains(&lead.id) };
    waits.then(|| format!("Goes on in #{} {}'s branch once its run ends: both change the same code", lead.id, lead.title))
}

/// The part of `total` agents of the batch at `i` among `n` (in the order they started): an even
/// split, the odd ones to those that started first.
pub fn share(total: u32, n: usize, i: usize) -> u32 {
    if n <= 1 {
        return total;
    }
    total / n as u32 + u32::from((i as u32) < total % n as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u32, state: CardState) -> Card {
        serde_json::from_value(serde_json::json!({ "id": id, "title": format!("Card {id}"), "state": state, "created": "", "updated": "" })).unwrap()
    }

    #[test]
    fn a_card_waits_for_what_it_builds_on_and_not_for_a_loop() {
        let mut v = vec![card(1, CardState::Queued), card(2, CardState::Queued), card(3, CardState::Done)];
        v[1].after = vec![1, 3];
        assert!(held(2, &v, &[], &HashSet::new()).unwrap().starts_with("After #1 Card 1"));
        assert_eq!(held(1, &v, &[], &HashSet::new()), None);
        // Each says it builds on the other: neither waits for ever.
        v[0].after = vec![2];
        assert_eq!((held(1, &v, &[], &HashSet::new()), held(2, &v, &[], &HashSet::new())), (None, None));
    }

    #[test]
    fn a_card_that_joins_a_lane_waits_only_while_its_lead_moves() {
        let mut v = vec![card(1, CardState::Queued), card(2, CardState::Queued)];
        v[1].joins = Some(1);
        let way = on_its_way(&v, &[], &[1, 2], &[]);
        assert!(way.contains(&1) && held(2, &v, &[], &way).is_some());
        // The lead is blocked: it will not move by itself, so the other starts on its own.
        v[0].state = CardState::Blocked;
        let way = on_its_way(&v, &[], &[2], &[]);
        assert_eq!(held(2, &v, &[], &way), None);
    }

    #[test]
    fn a_card_behind_a_blocked_one_is_not_on_its_way() {
        let mut v = vec![card(1, CardState::Blocked), card(2, CardState::Queued), card(3, CardState::Review)];
        v[1].after = vec![1];
        assert!(on_its_way(&v, &[], &[2], &[]).is_empty());
        assert_eq!(on_its_way(&v, &[], &[2], &[3]), HashSet::from([3]));
    }

    #[test]
    fn the_agents_split_evenly_with_the_odd_ones_to_the_oldest() {
        assert_eq!((share(7, 1, 0), share(7, 2, 0), share(7, 2, 1), share(1, 2, 1)), (7, 4, 3, 0));
    }
}
