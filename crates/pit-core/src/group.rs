//! Which cards share a session under Run all. A session of its own costs each card a start: a
//! worktree, reading the code again, its tests, a judge. So the ones that change the same code,
//! and any that fit while more are waiting than agents may work, are worked together in one
//! lane, up to what one session does well. The cards stay apart on the board: each has its
//! commits and its outcome, and one that gets stuck holds none of the others.

use crate::cards::{Card, CardState, Size};

/// Cards in one session, at most.
pub const MOST: usize = 4;
/// Work in one session, at most: a small card weighs 1, a medium one 2, a large one fills it.
const ROOM: u32 = 4;

fn weight(c: &Card) -> u32 {
    match c.size {
        Some(Size::Small) => 1,
        // One analysed before sizes were asked for.
        Some(Size::Medium) | None => 2,
        Some(Size::Large) => ROOM,
    }
}

/// One is worked with the other because of the code, not only to save a start.
fn related(a: &Card, b: &Card) -> bool {
    a.joins == Some(b.id) || b.joins == Some(a.id) || a.after.contains(&b.id) || b.after.contains(&a.id) || a.areas.iter().any(|x| b.areas.contains(x))
}

/// The cards of `beside` (ids that could start now, in board order) that go in `lead`'s session,
/// in the order to work them. `board` is every card. `crowded`: more are ready than agents may
/// work; otherwise unrelated cards are faster side by side, each in its own session.
pub fn pick(lead: &Card, beside: &[u32], board: &[Card], crowded: bool) -> Vec<u32> {
    let mut taken: Vec<&Card> = vec![lead];
    let mut room = ROOM.saturating_sub(weight(lead));
    let fits = |c: &Card| {
        c.id != lead.id
            && c.state == CardState::Queued
            && c.analyzed.is_some()
            && c.open_questions() == 0
            // A stopped session of its own picks that one up; a lane of its own holds its work.
            && c.paused.is_none()
            // One session is one agent's.
            && c.engine == lead.engine
            && (c.lane.is_none() || c.lane == lead.lane)
    };
    // What it builds on has landed, or is worked just before it here.
    let free = |c: &Card, taken: &[&Card]| {
        c.after.iter().chain(&c.joins).all(|a| {
            taken.iter().any(|t| t.id == *a) || board.iter().find(|x| x.id == *a).is_none_or(|x| matches!(x.state, CardState::Done | CardState::InDev))
        })
    };
    let waiting: Vec<&Card> = beside.iter().filter_map(|id| board.iter().find(|c| c.id == *id)).filter(|c| fits(c)).collect();
    // The related ones first, as long as each brings more; then, with agents
    // short, whatever fits.
    for only_related in [true, false] {
        if !only_related && !crowded {
            break;
        }
        while taken.len() < MOST {
            let next = waiting.iter().find(|c| {
                !taken.iter().any(|t| t.id == c.id)
                    && weight(c) <= room
                    && free(c, &taken)
                    && (!only_related || taken.iter().any(|t| related(t, c)))
            });
            let Some(c) = next else { break };
            room -= weight(c);
            taken.push(c);
        }
    }
    taken.iter().skip(1).map(|c| c.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u32, size: Size) -> Card {
        let text = format!("+++\nid = {id}\ntitle = \"c{id}\"\nstate = \"queued\"\nanalyzed = \"2026-12-01T00:00:00Z\"\ncreated = \"\"\nupdated = \"\"\n+++\n");
        Card { size: Some(size), ..Card::parse(&text, std::path::Path::new("x.md")).unwrap() }
    }
    fn go(board: &[Card], crowded: bool) -> Vec<u32> {
        let ids: Vec<u32> = board.iter().map(|c| c.id).collect();
        pick(&board[0], &ids, board, crowded)
    }

    #[test]
    fn unrelated_ones_share_a_session_only_when_agents_are_short() {
        let b: Vec<Card> = (1..=6).map(|i| card(i, Size::Small)).collect();
        assert_eq!(go(&b, true), [2, 3, 4], "four at most");
        assert!(go(&b, false).is_empty(), "with agents to spare, each on its own is faster");
        let b = [card(1, Size::Medium), card(2, Size::Medium), card(3, Size::Small), card(4, Size::Large)];
        assert_eq!(go(&b, true), [2], "two medium ones fill it");
        let b = [card(1, Size::Large), card(2, Size::Small)];
        assert!(go(&b, true).is_empty(), "a large one is a session's work");
    }

    #[test]
    fn related_ones_go_together_up_to_the_room() {
        let mut b = [card(1, Size::Medium), card(2, Size::Small), card(3, Size::Medium), card(4, Size::Medium), card(5, Size::Large)];
        for c in &mut b[2..] {
            c.areas = vec!["engine".into()];
        }
        b[0].areas = vec!["engine".into()];
        assert_eq!(go(&b, false), [3]);
        b[4].joins = Some(1);
        assert_eq!(go(&b, false), [3], "a large card is worked by itself, after");
    }

    #[test]
    fn what_a_card_builds_on_comes_first_or_it_waits() {
        let mut b = [card(1, Size::Small), card(2, Size::Small), card(3, Size::Small), card(4, Size::Small)];
        b[1].after = vec![3];
        b[2].after = vec![1];
        assert_eq!(go(&b, false), [3, 2], "in the order they build on each other");
        b[2].after = vec![9];
        let mut nine = card(9, Size::Small);
        nine.state = CardState::Running;
        let mut all = b.to_vec();
        all.push(nine);
        assert_eq!(go(&all, true), [4], "3 waits for 9, and 2 for 3");
    }

    #[test]
    fn a_card_with_a_session_or_lane_of_its_own_keeps_it() {
        let mut b = [card(1, Size::Small), card(2, Size::Small), card(3, Size::Small)];
        b[1].paused = Some("2-x".into());
        b[2].lane = Some("feat/3".into());
        assert!(go(&b, true).is_empty());
        let mut b = [card(1, Size::Small), card(2, Size::Small), card(3, Size::Small)];
        b[1].engine = Some(crate::engine::Engine { agent: crate::engine::Agent::Codex, ..Default::default() });
        assert_eq!(go(&b, true), [3], "a card for another agent is worked by that one");
    }
}
