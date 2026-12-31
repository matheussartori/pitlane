//! What a run does to its card: the worktree it prepares, the checkpoints and where the card goes
//! when the run ends.

use std::path::{Path, PathBuf};

use anyhow::Result;
use pit_core::Repo;
use pit_core::time::now_secs;
use pit_core::actions::{self, NewOptions};
use pit_core::cards::{self, CardPatch, CardState, NewQuestion};
use pit_core::flow::RUN_BASE_TOOLS;
use pit_core::runs::{self, RunEvent, RunMeta, RunState, SessionKind};
use serde_json::Value;


pub(super) struct Prepared {
    pub(super) branch: String,
    pub(super) worktree: PathBuf,
    pub(super) briefing: String,
    pub(super) brief: Option<pit_core::brief::BriefStats>,
    pub(super) tools: Vec<String>,
    pub(super) max_turns: u32,
    pub(super) model: Option<String>,
    /// The repository turned the headless browser on (`[run] browser`).
    pub(super) browser: bool,
    /// The run gets Claude in Chrome (`[run] chrome`, else the card's analysis).
    pub(super) chrome: bool,
    /// Your own MCP servers this repository's sessions also get (`[run] mcp`).
    pub(super) mcp: Vec<String>,
    /// The card's images, sent with the briefing.
    pub(super) images: Vec<(&'static str, Vec<u8>)>,
    /// The same branch in the project's related repositories.
    pub(super) related: Vec<pit_core::related::RelatedLane>,
    /// The setup commands still due in its worktrees: they run beside the agent.
    pub(super) setups: Vec<super::setup::Due>,
    /// The repository keeps its runs' commands in the sandbox (`[run] sandbox`).
    pub(super) sandbox: bool,
    /// More folders the sandbox lets the agent write to (`[run] write`).
    pub(super) write: Vec<String>,
    /// The agent may ask to run a command outside the sandbox (`[run] ask_unsandboxed`).
    pub(super) ask_unsandboxed: bool,
}

/// The card's lane and worktree, made when missing, and what the agent is launched with.
/// Commits whatever is uncommitted in the worktree, so the next agent starts from it.
pub(super) fn checkpoint(worktree: &Path, card: u32) -> Result<Option<String>> {
    let g = pit_core::git::Git::new(worktree).without_hooks();
    if g.lines(&["status", "--porcelain"])?.is_empty() {
        return Ok(None);
    }
    g.run(&["add", "-A"])?;
    g.run(&[
        "commit",
        "-q",
        "-m",
        &format!("pitlane: checkpoint of card #{card} at a usage limit"),
    ])?;
    Ok(Some(g.run(&["rev-parse", "--short", "HEAD"])?))
}

/// The agent's last words in a run: its handoff summary if any, else its last two messages.
pub(super) fn last_words(timeline: &[(usize, RunEvent)]) -> String {
    if let Some(s) = timeline.iter().rev().find_map(|(_, e)| match e {
        RunEvent::Finished {
            handoff: Some(h), ..
        } => h.get("summary").and_then(|s| s.as_str()).map(str::to_owned),
        _ => None,
    }) {
        return s;
    }
    let texts: Vec<&str> = timeline
        .iter()
        .filter_map(|(_, e)| match e {
            RunEvent::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    texts
        .iter()
        .rev()
        .take(2)
        .rev()
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The line that closes a briefing: what Pitlane adds to one goes in before it.
const HANDOFF_END: &str = "\nWhen you finish, end with the handoff.\n";

/// Adds `text` to a briefing before its closing line, or at its end when it has none.
pub(super) fn add_to_briefing(briefing: &mut String, text: &str) {
    let at = briefing.rfind(HANDOFF_END).unwrap_or(briefing.len());
    briefing.insert_str(at, text);
}

/// Run all's Into branch is Pitlane's to make: a delivery's next round can find it gone (shipped
/// and cleaned), so a missing one starts again from a freshly fetched base, as on its first round.
/// One at a time, since a round starts all its cards together.
fn ensure_into(r: &Repo, into: &str, note: &impl Fn(String)) -> Result<()> {
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    let exists = |r: &Repo| -> Result<bool> {
        Ok(r.git.rev_parse(&format!("refs/heads/{into}"))?.is_some() || r.git.rev_parse(&r.remote_ref(into))?.is_some())
    };
    if exists(r)? {
        return Ok(());
    }
    r.fetch()?;
    if exists(r)? {
        return Ok(());
    }
    note(format!("Creating {into} from {}/{}", r.flow.flow.remote, r.flow.flow.base));
    pit_core::related::ensure_branch(r, into, None)?;
    Ok(())
}

/// The cards at work at the same time as `card`, for its briefing: what each does and where, so
/// its agent can tell them what its work changes for them (the `tell` tool). And, when it works in
/// another card's lane, that it goes on from that card's work.
/// `with`: the cards of the same session, which are told of in the briefing itself.
pub(super) fn beside_briefing(r: &Repo, card: &cards::Card, with: &[u32]) -> String {
    let Ok((mut all, _)) = cards::list(r) else { return String::new() };
    all.retain(|c| !with.contains(&c.id));
    let mut b = String::new();
    if let Some(lane) = &card.lane {
        let mates: Vec<String> = all.iter().filter(|c| c.id != card.id && c.lane.as_deref() == Some(lane) && !c.direct()).map(|c| format!("#{} {}", c.id, c.title)).collect();
        if !mates.is_empty() {
            b.push_str(&format!(
                "\n## This lane carries other cards too\n\n{} also {} worked in {lane}: they change the same code as this card, so one branch carries them and they land together. Their commits on this branch are their work: build on it, never undo it, and keep your commits to this card.\n",
                mates.join(", "),
                if mates.len() == 1 { "is" } else { "are" }
            ));
        }
    }
    let others: Vec<&cards::Card> = all
        .iter()
        .filter(|c| c.id != card.id && matches!(c.state, CardState::Running | CardState::Verifying | CardState::Queued | CardState::Review))
        .filter(|c| card.lane.is_none() || c.lane != card.lane)
        .take(20)
        .collect();
    if others.is_empty() {
        return b;
    }
    b.push_str("\n## Cards at work at the same time\n\nEach on a branch of its own; every branch merges into its target later, where Claude resolves what conflicts. Never wait for them and never do their work. When your work changes something one of them relies on (a shared function or type you rename or change, a shared file you restructure, a schema), tell its agent with the tell tool, short and concrete; what they tell you comes into this conversation.\n\n");
    let mine: std::collections::BTreeSet<&String> = card.areas.iter().collect();
    for c in others {
        let what: String = c.summary.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| c.body.split("\n\n").next().unwrap_or("").chars().take(240).collect());
        let shared: Vec<&String> = c.areas.iter().filter(|a| mine.contains(a)).collect();
        let shared = if shared.is_empty() { String::new() } else { format!(" Shares with you: {}.", shared.iter().map(|a| a.as_str()).collect::<Vec<_>>().join(", ")) };
        b.push_str(&format!("- #{} {} ({}): {}{shared}\n", c.id, c.title, c.state.as_str(), what.trim().replace('\n', " ")));
    }
    b
}

/// The lane `c` joins (its `joins`, followed while the card joined has no lane of its own yet
/// but joins another): with that card's target and id. None when that card already landed, works
/// directly in a branch, or its lane is gone.
pub(super) fn lane_to_join(r: &Repo, c: &cards::Card) -> Option<(String, Option<String>, u32)> {
    let (all, _) = cards::list(r).ok()?;
    let mut seen = vec![c.id];
    let mut next = c.joins;
    while let Some(id) = next {
        if seen.contains(&id) {
            return None;
        }
        seen.push(id);
        let other = all.iter().find(|x| x.id == id)?;
        if matches!(other.state, CardState::Done | CardState::InDev) || other.direct() {
            return None;
        }
        match &other.lane {
            Some(lane) => {
                let there = r.git.rev_parse(&format!("refs/heads/{lane}")).ok().flatten().is_some();
                return (there && !r.flow.flow.is_trunk(lane)).then(|| (lane.clone(), other.target.clone(), other.id));
            }
            None => next = other.joins,
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    repo: &Path,
    card: u32,
    with: &[u32],
    home: &Path,
    continues: Option<(&RunMeta, &str)>,
    brief: bool,
    into: Option<&str>,
    direct: bool,
    note: impl Fn(String),
) -> Result<Prepared> {
    let r = super::open_repo(repo, home)?;
    let mut c = cards::get(&r, card)?;
    let into = into.filter(|b| !b.trim().is_empty());
    // It changes the same code as another card (the analysis said so): one lane carries both,
    // and this run goes on from that card's work there. The worktree takes one agent at a time,
    // so it starts once that card's run ends.
    if c.lane.is_none()
        && !direct
        && let Some((lane, target, with)) = lane_to_join(&r, &c)
    {
        note(format!("Working in #{with}'s lane {lane}: both change the same code"));
        cards::update(&r, card, CardPatch { lane: Some(Some(lane.clone())), target: Some(target.clone()), ..Default::default() })?;
        c.lane = Some(lane);
        c.target = target;
    }
    let branch = match (&c.lane, into) {
        (Some(b), _) => b.clone(),
        (None, Some(t)) if direct => {
            note(format!("Working directly in {t}"));
            cards::update(
                &r,
                card,
                CardPatch {
                    lane: Some(Some(t.to_owned())),
                    target: Some(Some(t.to_owned())),
                    ..Default::default()
                },
            )?;
            t.to_owned()
        }
        (None, _) => {
            // The card has no lane: a branch left by an earlier lane of it (its work landed and
            // the card was reopened) is not this run's, so the new one takes the next free name.
            let branch = actions::free_branch(
                &r,
                &format!("{}{}-{}", r.flow.run.branch_prefix, c.id, cards::slug(&c.title)),
            )?;
            let from = into.filter(|t| !r.flow.flow.is_trunk(t));
            // Where it lands is the card's before anything can fail (a fetch with the network
            // down, say): a retry then still starts from it, never from the trunk.
            if into.is_some() && c.target.as_deref() != into {
                cards::update(&r, card, CardPatch { target: Some(into.map(str::to_owned)), ..Default::default() })?;
            }
            if let Some(f) = from {
                ensure_into(&r, f, &note)?;
            }
            match from {
                Some(f) => note(format!("Creating lane {branch} from {f}")),
                None => note(format!(
                    "Creating lane {branch} from {}/{}",
                    r.flow.flow.remote, r.flow.flow.base
                )),
            }
            actions::new_lane_from(
                &r,
                &branch,
                NewOptions {
                    fetch: true,
                    setup: false,
                },
                from,
            )?;
            actions::defer_setup(&r, &branch)?;
            cards::update(
                &r,
                card,
                CardPatch {
                    lane: Some(Some(branch.clone())),
                    target: Some(into.map(str::to_owned)),
                    ..Default::default()
                },
            )?;
            if let Some(t) = into {
                note(format!("It lands in {t} once you approve it"));
            }
            branch
        }
    };
    let worktree = if r.git.rev_parse(&format!("refs/heads/{branch}"))?.is_some() {
        actions::ensure_worktree(&r, &branch)?
    } else {
        // The lane went (it landed, and was dropped) and the card is worked again: it comes back
        // from the remote when it is there, else from the branch it lands in, which holds its
        // earlier work; from the trunk only when it lands there.
        let from = c.target.as_deref().or(into).filter(|t| !r.flow.flow.is_trunk(t) && *t != branch);
        match from {
            Some(f) => {
                ensure_into(&r, f, &note)?;
                note(format!("Checking out {branch} from {}, else from {f}", r.flow.flow.remote));
            }
            None => note(format!("Checking out {branch} from {}", r.flow.flow.remote)),
        }
        let path = actions::new_lane_from(
            &r,
            &branch,
            NewOptions {
                fetch: true,
                setup: false,
            },
            from,
        )?
        .path;
        actions::defer_setup(&r, &branch)?;
        path
    };
    note(format!("Working in {}", worktree.display()));
    let mut tools: Vec<String> = RUN_BASE_TOOLS.iter().map(|s| s.to_string()).collect();
    tools.push("mcp__pitlane_run__note".into());
    tools.push("mcp__pitlane_run__ask".into());
    tools.push("mcp__pitlane_run__tell".into());
    tools.push("mcp__pitlane_run__setup".into());
    tools.push("mcp__pitlane_run__decisions".into());
    tools.extend(r.flow.run.allow.iter().cloned());
    let the_card = cards::get(&r, card)?;
    // The others of this session are worked in the same lane and land with it.
    let mut group = vec![the_card.clone()];
    for id in with {
        group.push(cards::update(&r, *id, CardPatch { lane: Some(the_card.lane.clone()), target: Some(the_card.target.clone()), ..Default::default() })?);
    }
    // What the map is looked up by: everything the session is about.
    let about = cards::Card {
        title: group.iter().map(|c| c.title.as_str()).collect::<Vec<_>>().join("; "),
        body: group.iter().map(|c| c.body.as_str()).collect::<Vec<_>>().join("\n\n"),
        ..the_card.clone()
    };
    // The same branch in each related repository, made and landed like this one.
    let related = pit_core::related::prepare(
        &r,
        &branch,
        the_card.target.as_deref(),
        the_card.direct(),
        &note,
    );
    let setups = super::setup::due(&r, &branch, &worktree, &related);
    // Where to look, from the index. A failure here never stops the run; it runs without the map.
    let map = if brief && r.flow.run.brief {
        match pit_core::brief::compile(&r, home, &about, pit_core::brief::DEFAULT_BUDGET) {
            Ok(b) if !b.text.is_empty() => {
                note(format!(
                    "Briefed with {} from the index (~{} tokens)",
                    plural(b.stats.files, "file"),
                    b.stats.chars / 4
                ));
                Some(b)
            }
            Ok(_) => {
                note("Nothing in the index matches this card; running without a map".into());
                None
            }
            Err(e) => {
                note(format!(
                    "Could not compile the map ({e:#}); running without it"
                ));
                None
            }
        }
    } else {
        None
    };
    Ok(Prepared {
        images: group.iter().flat_map(|c| cards::image_bytes(&r, c)).collect(),
        related: related.clone(),
        setups: setups.clone(),
        branch,
        worktree: worktree.clone(),
        brief: map.as_ref().map(|b| b.stats.clone()),
        briefing: {
            let mut b = runs::group_briefing(&r, &group);
            let also = pit_core::related::briefing(&related);
            if !also.is_empty() {
                add_to_briefing(&mut b, &also);
            }
            let beside = beside_briefing(&r, &the_card, with);
            if !beside.is_empty() {
                add_to_briefing(&mut b, &beside);
            }
            if let Some(m) = &map {
                add_to_briefing(&mut b, &format!("\n{}", m.text));
            }
            if !setups.is_empty() {
                add_to_briefing(&mut b, &super::setup::briefing(&setups));
            }
            if let Some((prev, words)) = continues {
                let g = pit_core::git::Git::new(&worktree);
                // Production as the yard resolves it: the remote branch, or the local one without a remote.
                let base = pit_core::lanes::Target::resolve(&r, &r.flow.flow.production)
                    .ok()
                    .flatten()
                    .map(|t| t.sha);
                let log = match base {
                    Some(b) => g
                        .run(&["log", "--oneline", "-20", &format!("{b}..HEAD")])
                        .unwrap_or_default(),
                    None => g.run(&["log", "--oneline", "-5"]).unwrap_or_default(),
                };
                let status = g.run(&["status", "--short"]).unwrap_or_default();
                b.push_str(&format!(
                    "\n## You are continuing run {}\n\nIt stopped at a usage limit on another account or model. Its work is committed on this branch; carry on from there, do not redo it.\n",
                    prev.id
                ));
                if !words.trim().is_empty() {
                    b.push_str(&format!("\nWhere it was:\n\n{}\n", words.trim()));
                }
                if !log.is_empty() {
                    b.push_str(&format!("\nCommits so far:\n\n{log}\n"));
                }
                if !status.is_empty() {
                    b.push_str(&format!("\nUncommitted:\n\n{status}\n"));
                }
            }
            b
        },
        tools,
        max_turns: r.flow.run.max_turns.saturating_mul(group.len() as u32),
        model: r.flow.run.model.clone(),
        browser: r.flow.run.browser,
        chrome: match r.flow.run.chrome.as_str() {
            "always" => true,
            "never" => false,
            _ => group.iter().any(|c| c.chrome),
        },
        mcp: r.flow.run.mcp.clone(),
        sandbox: r.flow.run.sandbox,
        write: r.flow.run.write.clone(),
        ask_unsandboxed: r.flow.run.ask_unsandboxed,
    })
}

/// Blocks the run's card, saying why, and when Pitlane tries it again by itself.
pub(super) fn block_card(m: &RunMeta, reason: cards::BlockReason, detail: &str, home: &Path) -> Result<()> {
    let r = super::open_repo(&m.repo, home)?;
    let retries = cards::get(&r, m.card).map(|c| c.retries).unwrap_or_default();
    cards::update(
        &r,
        m.card,
        CardPatch {
            state: Some(CardState::Blocked),
            blocked: Some(cards::Block::new(reason, short(detail), Some(m.id.clone())).retry_at(retry_policy(reason, retries, m))),
            ..Default::default()
        },
    )?;
    release_mates(&r, m);
    Ok(())
}

/// The other cards of a session that did not get through go back to the queue: only its first
/// card says what went wrong. One you moved meanwhile stays where you put it.
pub(super) fn release_mates(r: &Repo, m: &RunMeta) {
    for id in &m.with {
        if cards::get(r, *id).is_ok_and(|c| matches!(c.state, CardState::Running | CardState::Verifying)) {
            let _ = cards::update(r, *id, CardPatch { state: Some(CardState::Queued), ..Default::default() });
        }
    }
}

/// Runs that failed are tried again by themselves this many times before the card waits for you.
const FAILED_RETRIES: u32 = 2;
/// The first wait before a failed run is tried again; each try after waits one more of these.
const FAILED_WAIT_SECS: u64 = 120;
/// With no account free and no reset time known, how long before trying again.
const NO_ROUTE_WAIT_SECS: u64 = 600;

/// When Pitlane tries a blocked card again by itself, if it does: a failed run a couple of
/// times, a card with no account free once one frees up. The others wait for an answer or for
/// you (an API key's cost, a conflict, checks that fail after their rounds).
pub(super) fn retry_policy(reason: cards::BlockReason, retries: u32, m: &RunMeta) -> Option<u64> {
    let now = now_secs();
    match reason {
        cards::BlockReason::Failed => (retries < FAILED_RETRIES).then(|| now + FAILED_WAIT_SECS * u64::from(retries + 1)),
        cards::BlockReason::NoRoute => Some(m.resets_at.filter(|t| *t > now).map_or(now + NO_ROUTE_WAIT_SECS, |t| t + 60)),
        _ => None,
    }
}

/// What a run that handed off part of the card asked you to look at (`check`), if it did.
/// In a session of several cards it belongs to the first one left partial.
pub(super) fn check_of(m: &RunMeta, card: u32) -> Option<NewQuestion> {
    let h = m.handoff.as_ref()?;
    if m.cards().find(|c| m.status_of(*c) == Some("partial")) != Some(card) {
        return None;
    }
    serde_json::from_value::<NewQuestion>(h.get("check")?.clone()).ok().filter(|q| !q.text.trim().is_empty()).map(|q| q.sound().rooted(&m.worktree))
}

/// Puts a run's check on its card as an open question, for the Inbox; returns the block that
/// keeps the card waiting for the answer.
pub(super) fn ask_check(r: &Repo, m: &RunMeta, card: u32) -> Result<Option<cards::Block>> {
    let Some(q) = check_of(m, card) else { return Ok(None) };
    let detail = short(&q.text);
    cards::ask(r, card, vec![q])?;
    Ok(Some(cards::Block::new(cards::BlockReason::Check, detail, Some(m.id.clone()))))
}

/// The first line of a reason, cut to fit a board tile and a card's header.
pub(super) fn short(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default().trim();
    if line.chars().count() <= 200 { line.to_owned() } else { format!("{}…", line.chars().take(199).collect::<String>()) }
}

pub(super) fn set_card_state(m: &RunMeta, state: CardState, home: &Path) -> Result<()> {
    let r = super::open_repo(&m.repo, home)?;
    for card in m.cards() {
        cards::update(&r, card, CardPatch { state: Some(state), ..Default::default() })?;
    }
    Ok(())
}

/// The first message of a run that resumes a stopped one: carry on, plus what the card got
/// while the agent was away (notes, answers), which its session has not seen.
pub(super) fn resume_message(c: &cards::Card, prev: &RunMeta) -> String {
    let since = pit_core::time::timestamp(prev.ended_at.unwrap_or(prev.started_at));
    let mut news: Vec<String> = c
        .notes
        .iter()
        .filter(|n| n.at >= since)
        .map(|n| format!("- Note ({}): {}", n.by, n.text.trim()))
        .collect();
    news.extend(c.questions.iter().filter(|q| {
        q.answered_at.as_deref().is_some_and(|a| a >= since.as_str())
    }).map(|q| {
        format!(
            "- Answered: {} → {}",
            q.text.trim(),
            q.decision.as_deref().or(q.answer.as_deref()).unwrap_or_default().trim()
        )
    }));
    let asked = prev.status_of(c.id) == Some("blocked");
    let checked = check_of(prev, c.id).is_some();
    let mut text = if asked {
        "You ended blocked on your questions; they are answered now, and you are resumed in the same session: carry on with the answers below. End with the handoff."
    } else if checked {
        "You handed off part of the card and asked the person to look at what you made. They answered below, and you are resumed in the same session: redo what they did not like, else go on with what is left. End with the handoff."
    } else {
        "You were stopped and are resumed in the same session: carry on from where you stopped (check the worktree first, a step may have been cut short). End with the handoff."
    }
    .to_owned();
    if !news.is_empty() {
        text.push_str(if asked || checked { "\n\nSince you stopped, the card got:\n" } else { "\n\nWhile you were stopped, the card got:\n" });
        text.push_str(&news.join("\n"));
    }
    text
}

/// Where each card of a run goes when it ends. `ran`: the agent got to start (it has a session).
/// One that cannot be moved keeps none of the others from it.
pub(super) fn settle_card(m: &RunMeta, home: &Path, ran: bool) -> Result<()> {
    let r = super::open_repo(&m.repo, home)?;
    let done: Vec<Result<()>> = m.cards().map(|card| settle_one(&r, m, card, ran)).collect();
    done.into_iter().collect()
}

fn settle_one(r: &Repo, m: &RunMeta, card: u32, ran: bool) -> Result<()> {
    let first = card == m.card;
    let status = m.status_of(card);
    // The handoff stays on the card as a note: the next session starts from it.
    if let Some(summary) = m.summary_of(card) {
        let mut text = format!("Run {} ended {}: {summary}", m.id, status.unwrap_or("done"));
        let next = m.left_of(card);
        if !next.is_empty() {
            text.push_str("\n\nLeft to do:\n");
            for n in next {
                text.push_str(&format!("- {n}\n"));
            }
        }
        let _ = cards::note(r, card, "claude", &text);
    }
    let mut asked = false;
    if let Some(qs) = m
        .handoff
        .as_ref()
        .and_then(|h| h.get("questions"))
        .and_then(Value::as_array)
    {
        // One that names no card is the first blocked one's.
        let whose = m.cards().find(|c| m.status_of(*c) == Some("blocked")).unwrap_or(m.card);
        let qs: Vec<NewQuestion> = qs
            .iter()
            .filter_map(|q| serde_json::from_value::<NewQuestion>(q.clone()).ok())
            .filter(|q| q.card.filter(|c| m.works(*c)).unwrap_or(whose) == card)
            .filter(|q| !q.text.trim().is_empty())
            .map(|q| q.sound().rooted(&m.worktree))
            .collect();
        if status == Some("blocked") {
            if !qs.is_empty() {
                asked = true;
                cards::ask(r, card, qs)?;
            }
        } else {
            // A run that finished does not get to ask: what it would have asked is on the card, for the review.
            for q in qs {
                let _ = cards::note(r, card, "claude", &unasked(&q));
            }
        }
    }
    // A costly call it asked while working and nobody answered stays open on the card: it stopped on that.
    if status == Some("blocked") && !asked {
        asked = cards::get(r, card).is_ok_and(|c| c.questions.iter().any(|q| q.is_open() && q.run.as_deref() == Some(m.id.as_str())));
    }
    let summary = m.summary_of(card).unwrap_or_default();
    // It handed off part of the card and wants your look first. Under Run all its work lands
    // first, and the card waits for the answer instead of going back to the queue (autopilot.rs).
    let check = if m.state == RunState::Done && !m.autopilot { ask_check(r, m, card)? } else { None };
    let (next, block) = match (m.state, status) {
        (RunState::Done, _) if check.is_some() => (CardState::Blocked, check),
        // It stopped to ask: once you answer, Pitlane rechecks the card and frees it.
        (RunState::Done, Some("blocked")) if asked => (CardState::Blocked, Some(cards::Block::new(cards::BlockReason::Questions, short(summary), Some(m.id.clone())))),
        (RunState::Done, Some("blocked")) => (CardState::Blocked, Some(cards::Block::new(cards::BlockReason::Stuck, short(summary), Some(m.id.clone())))),
        (RunState::Done, _) => (CardState::Review, None),
        // Moved by hand while it stopped: where it was moved stands. Else a Run all card waits in
        // the queue for the next Start, and any other card goes back to the Backlog.
        (RunState::Stopped, _) => match cards::get(r, card).map(|c| c.state) {
            Ok(s) if !matches!(s, CardState::Running | CardState::Verifying) => (s, None),
            _ if m.autopilot => (CardState::Queued, None),
            _ => (CardState::Ready, None),
        },
        // Out of turns under Run all: the same session goes on at once, so the card never waits on you.
        _ if super::autopilot::goes_on(m, r.flow.run.max_turns) => (CardState::Running, None),
        // It says what went wrong on its first card; the others go back to the queue.
        _ if !first => match cards::get(r, card).map(|c| c.state) {
            Ok(s) if !matches!(s, CardState::Running | CardState::Verifying) => (s, None),
            _ => (CardState::Queued, None),
        },
        _ => {
            let retries = cards::get(r, card).map(|c| c.retries).unwrap_or_default();
            // Out of turns is not tried again by itself: another run would spend as much again.
            let out_of_turns = super::autopilot::out_of_turns(m, r.flow.run.max_turns);
            let detail = if out_of_turns { "Ran out of turns before finishing." } else { m.error.as_deref().unwrap_or("The run ended without finishing.") };
            let b = cards::Block::new(cards::BlockReason::Failed, short(detail), Some(m.id.clone()));
            let at = if out_of_turns { None } else { retry_policy(cards::BlockReason::Failed, retries, m) };
            (CardState::Blocked, Some(b.retry_at(at)))
        }
    };
    // Stopped once the agent had started: the next Run resumes its session, not a new one.
    // Stopped before it started: the session it was going to resume is still the one to resume.
    // Blocked on its questions: the next Run resumes it too, with your answers.
    let paused = if m.kind != SessionKind::Run {
        None
    } else if m.state == RunState::Stopped {
        // Its first card holds the session; the others go along when it resumes (`Supervisor::start`).
        if !first { None } else if ran { Some(m.id.clone()) } else { m.resumed_from.clone() }
    } else if block.as_ref().is_some_and(|b| matches!(b.reason, cards::BlockReason::Questions | cards::BlockReason::Check)) && ran {
        Some(m.id.clone())
    } else {
        None
    };
    cards::update(
        r,
        card,
        CardPatch {
            state: Some(next),
            paused: Some(paused),
            blocked: block,
            ..Default::default()
        },
    )?;
    Ok(())
}

/// A question a finished run raised anyway, as a note: what it asked and what it went with.
fn unasked(q: &NewQuestion) -> String {
    let went = q.recommended.and_then(|i| q.options.get(i));
    match went {
        Some(o) => format!("Decided without asking: {} Went with: {o}", q.text.trim()),
        None => format!("Left for the review: {}", q.text.trim()),
    }
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}
