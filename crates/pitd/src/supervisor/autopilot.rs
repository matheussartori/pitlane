//! Run all's next step for a finished run, with nobody watching.

use std::path::Path;
use std::sync::Arc;

use pit_core::actions;
use pit_core::cards::{self, CardPatch, CardState};
use pit_core::runs::{RunEvent, RunMeta, RunState};

use super::{StartOpts, Supervisor};
use super::verify::fix_request;

/// Conflict rounds in a row before a card waits for you: a branch that moved under it this many
/// times needs a look.
const MAX_CONFLICTS: u32 = 5;

/// Times a run that ran out of turns goes on in the same session.
const MAX_EXTENSIONS: u32 = 2;

/// Stages in a row a card that keeps handing off part of its work runs by itself before it waits.
const MAX_STAGES: usize = 8;

/// The run stopped at its turn limit without a handoff.
pub(super) fn out_of_turns(m: &RunMeta, max_turns: u32) -> bool {
    m.handoff.is_none() && m.turns.is_some_and(|t| t + 1 >= m.turn_limit(max_turns))
}

/// A Run all run that failed only for running out of turns, with extensions left: the same
/// session goes on by itself, so the failure is nobody's to look at, and the card stays in progress.
pub(super) fn goes_on(m: &RunMeta, max_turns: u32) -> bool {
    m.autopilot && m.state == RunState::Failed && m.extensions < MAX_EXTENSIONS && out_of_turns(m, max_turns)
}

impl Supervisor {
    /// Run all's next step for a finished run, with nobody watching: more turns for a run that ran
    /// out of them, a fix round for what the proofs or the judge found, else the work lands in its
    /// Into branch. Only a card that cannot go on (proofs still failing, a blocked handoff, an
    /// error) stays behind; the rest of the batch never waits on it.
    pub(super) async fn autopilot(self: &Arc<Self>, id: &str) {
        let Ok(m) = self.get(id) else { return };
        let home = self.cfg.home.clone();
        let Ok(r) = super::open_repo(&m.repo, &home) else {
            return;
        };
        let next = StartOpts {
            autopilot: true,
            round: m.round,
            extensions: m.extensions,
            ..Default::default()
        };
        let say = |text: String| {
            let _ = cards::note(&r, m.card, "pitlane", &text);
        };
        match m.state {
            // Out of turns: the same session goes on, twice at most.
            RunState::Failed if out_of_turns(&m, r.flow.run.max_turns) => {
                if m.extensions >= MAX_EXTENSIONS {
                    say(format!(
                        "Run {} ran out of turns a third time; the task waits for you.",
                        m.id
                    ));
                    return;
                }
                let msg = "You ran out of turns before finishing. Carry on from where you stopped: commit what works, \
                           finish the card, and end with the handoff. Skip anything you already did.";
                match self.start(
                    m.repo.clone(),
                    m.card,
                    Some(m.id.clone()),
                    StartOpts {
                        message: Some(msg.into()),
                        extensions: m.extensions + 1,
                        ..next
                    },
                ) {
                    // The run has left the live list by now: `record` still writes to its timeline.
                    Ok(n) => self.record(
                        id,
                        RunEvent::Note {
                            text: format!("Out of turns: continues as run {}.", n.id),
                        },
                    ),
                    Err(e) => {
                        // The card stayed in progress for the run that was to go on: it waits for you now.
                        let text = format!("Run {} ran out of turns and could not continue: {e:#}", m.id);
                        let block = cards::Block::new(cards::BlockReason::Failed, text.clone(), Some(m.id.clone()));
                        let _ = cards::update(
                            &r,
                            m.card,
                            CardPatch {
                                state: Some(CardState::Blocked),
                                blocked: Some(block),
                                ..Default::default()
                            },
                        );
                        super::card::release_mates(&r, &m);
                        say(text);
                    }
                }
            }
            RunState::Done if !m.all_blocked() => {
                // The ones that got through; one that got stuck stays behind alone.
                let through = in_review(&r, &m);
                let Some(c) = through.first().cloned() else { return };
                let say = |text: String| {
                    for c in &through {
                        let _ = cards::note(&r, c.id, "pitlane", &text);
                    }
                };
                let proofs_failed = m.proofs_ok == Some(false);
                let changes = m.verdict == Some(pit_core::verify::Verdict::Changes);
                let spent = match self.fix_round(id, &m, &r, next) {
                    Round::Started | Round::Waits => return,
                    Round::Spent => true,
                    Round::NotNeeded => false,
                };
                if proofs_failed {
                    let block = cards::Block::new(cards::BlockReason::Checks, format!("The checks still fail after {} rounds.", m.round + 1), Some(m.id.clone()));
                    block_all(&r, &through, &block);
                    say(format!(
                        "The checks still fail after {} rounds, so this task did not land. The rest of the batch went on.",
                        m.round + 1
                    ));
                    return;
                }
                if changes && spent {
                    say(format!(
                        "Landed after {} rounds; the judge still asked for changes. See its findings in the run.",
                        m.round + 1
                    ));
                }
                if c.direct() {
                    // Worked in its target, the work is already there. Done, unless the agent
                    // said more is needed: then the card is back in the backlog for the rest.
                    for c in &through {
                        if unfinished(&m, c.id) {
                            self.reopen_unfinished(&m.repo, c.id);
                            continue;
                        }
                        let _ = cards::update(&r, c.id, CardPatch { state: Some(CardState::Done), ..Default::default() });
                    }
                    return;
                }
                if let Err(e) = self.land_card(&m.repo, &c, &m.related) {
                    say(format!(
                        "Could not put this task's work in line to land: {e:#}"
                    ));
                }
            }
            _ => {}
        }
    }

    /// A Run all card whose work landed, but whose agent said more is needed (a partial handoff):
    /// it is not done. Its next stage starts at once, by itself, with what is left on the card;
    /// nobody has to open it and press Run. Only when it cannot start (no account free, say) does
    /// it go back to the queue, where the batch takes it; and past `MAX_STAGES` stages in a row it
    /// waits for you, so a card that never finishes does not run forever.
    pub(super) fn reopen_unfinished(self: &Arc<Self>, repo: &Path, card: u32) {
        let Ok(r) = self.repo(repo) else {
            return;
        };
        let Some(last) = self.latest_run(&r.root, card) else {
            return;
        };
        if !unfinished(&last, card) {
            return;
        }
        // It asked for your look at what it made before the next stage builds on it: the card
        // waits for that answer, and its next run picks the session up with it.
        if let Ok(Some(block)) = super::card::ask_check(&r, &last, card) {
            let _ = cards::update(
                &r,
                card,
                CardPatch {
                    state: Some(CardState::Blocked),
                    blocked: Some(block),
                    paused: Some(Some(last.id.clone())),
                    ..Default::default()
                },
            );
            let _ = cards::note(
                &r,
                card,
                "pitlane",
                &format!(
                    "Run {} landed what it did and asked you to look at it before the task goes on: answer in Questions, and the task goes back to the queue with your answer.",
                    last.id
                ),
            );
            return;
        }
        let stages = self
            .list(Some(&r.root))
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.works(card) && m.kind == pit_core::runs::SessionKind::Run && m.state != RunState::Running)
            .take_while(|m| unfinished(m, card))
            .count();
        if stages >= MAX_STAGES {
            let text = format!("Run {} landed what it did and said more is needed, {stages} stages in a row: the task waits for you to look at what is left.", last.id);
            let _ = cards::update(
                &r,
                card,
                CardPatch {
                    state: Some(CardState::Blocked),
                    blocked: Some(cards::Block::new(cards::BlockReason::Stuck, text.clone(), Some(last.id.clone()))),
                    ..Default::default()
                },
            );
            let _ = cards::note(&r, card, "pitlane", &text);
            return;
        }
        // Never Done meanwhile: in the queue until the next stage's agent is up.
        let _ = cards::update(
            &r,
            card,
            CardPatch {
                state: Some(CardState::Queued),
                ..Default::default()
            },
        );
        let into = super::run::open_delivery_branch(&self.cfg.home, &r.root, cards::get(&r, card).ok().and_then(|c| c.target).as_deref());
        let opts = StartOpts { autopilot: true, into, ..Default::default() };
        match self.start(r.root.clone(), card, None, opts) {
            Ok(n) => {
                let _ = cards::note(
                    &r,
                    card,
                    "pitlane",
                    &format!(
                        "Run {} landed what it did and said more is needed, so this task is not done: run {} goes on with what is left (see the note above).",
                        last.id, n.id
                    ),
                );
            }
            Err(e) => {
                let _ = cards::note(
                    &r,
                    card,
                    "pitlane",
                    &format!(
                        "Run {} landed what it did and said more is needed, so this task is not done. Its next stage could not start now ({e:#}): it is back in the queue for what is left.",
                        last.id
                    ),
                );
            }
        }
    }

    /// A card whose lane conflicts with the branch it lands in: its agent brings the branch in and
    /// resolves the conflicts itself, then the card lands as usual. That is never yours to do; only
    /// a conflict that comes back `MAX_CONFLICTS` times in a row waits for you.
    pub(super) fn conflict_round(self: &Arc<Self>, job: &pit_core::queue::ShipJob, files: &[String]) {
        let Some(card) = job.card else { return };
        let board_repo = job.card_repo.clone().unwrap_or_else(|| job.repo.clone());
        let Ok(r) = self.repo(&board_repo) else {
            return;
        };
        let Some(last) = self.latest_run(&r.root, card) else {
            return;
        };
        // A stage (dev, main) is never merged into a lane: Lanes ships there, and says what conflicts.
        if self.repo(&job.repo).is_ok_and(|rr| rr.flow.flow.is_trunk(&job.target)) {
            return;
        }
        // The cards that were landing: one of the session's that stayed behind is not in this.
        let through = in_review(&r, &last);
        let card = through.first().map_or(card, |c| c.id);
        if last.conflicts >= MAX_CONFLICTS {
            let text = format!("{} still conflicts with {} in {} after {MAX_CONFLICTS} tries in a row; it waits for you.", job.branch, job.target, files.join(", "));
            let stopped = if through.is_empty() { cards::get(&r, card).into_iter().collect() } else { through };
            for c in &stopped {
                let _ = cards::note(&r, c.id, "pitlane", &text);
            }
            let block = cards::Block::new(cards::BlockReason::Conflict, format!("{} conflicts with {}.", job.branch, job.target), Some(last.id.clone()));
            block_all(&r, &stopped, &block);
            return;
        }
        // In a related repository the merge happens in that repository's worktree.
        let place = match &job.card_repo {
            Some(_) => self.repo(&job.repo)
                .and_then(|rr| actions::ensure_worktree(&rr, &job.branch))
                .map(|w| format!(" (in `{}`, use `git -C` there)", w.display()))
                .unwrap_or_default(),
            None => String::new(),
        };
        let msg = format!(
            "Your work could not land: {} changed meanwhile and conflicts with it in {}. Pitlane asks you to \
             bring it in now{place}: run `git merge {}`, resolve every conflict keeping both sides' intent, run the narrowest \
             checks for what you touched, commit the merge, and end with the handoff.",
            job.target,
            files.join(", "),
            job.target
        );
        let opts = StartOpts {
            autopilot: last.autopilot,
            round: last.round,
            conflicts: last.conflicts + 1,
            message: Some(msg),
            ..Default::default()
        };
        if let Err(e) = self.start(board_repo.clone(), card, Some(last.id.clone()), opts) {
            let _ = cards::note(
                &r,
                card,
                "pitlane",
                &format!("The conflict round did not start: {e:#}"),
            );
        }
    }
}

/// What a finished run's checks lead to.
pub(super) enum Round {
    /// Another round started on its own, in the same session.
    Started,
    /// A question of the judge's, costly to undo, waits on the person: the card is blocked on it.
    Waits,
    /// Something is still wrong, but every round is used.
    Spent,
    /// Nothing calls for another round.
    NotNeeded,
}

impl Supervisor {
    /// Another round on what the checks and the judge found, for any finished run in review
    /// (Run all or not): you decide before a run, then it works until its rounds are used. The
    /// judge's questions were settled while it judged (asked or taken for you, as Presence says);
    /// one costly to undo, still open, blocks the card instead.
    pub(super) fn fix_round(self: &Arc<Self>, id: &str, m: &RunMeta, r: &pit_core::Repo, next: StartOpts) -> Round {
        let judge = read_verification(&self.dir(id)).and_then(|v| v.judge);
        // The round is for the cards that got through (one that got stuck waits by itself).
        let through = in_review(r, m);
        let lead = through.first().map_or(m.card, |c| c.id);
        let judgement = judge.as_ref().and_then(|j| j.judgement.as_ref());
        let proofs_failed = m.proofs_ok == Some(false);
        if !proofs_failed && !judgement.is_some_and(|j| j.needs_round()) {
            // Only minor findings and nits: they land with the work, written on the card.
            if let Some(j) = judgement.filter(|j| j.verdict == pit_core::verify::Verdict::Changes) {
                let later: Vec<String> = j
                    .left_for_later()
                    .iter()
                    .map(|f| {
                        let at = f.file.as_deref().map(|file| match f.line { Some(l) => format!(" ({file}:{l})"), None => format!(" ({file})") }).unwrap_or_default();
                        format!("- [{}]{at} {}", f.severity, f.text.trim())
                    })
                    .collect();
                if !later.is_empty() {
                    let _ = cards::note(r, lead, "judge", &format!("Left for later (minor, not worth a round of fixes):\n{}", later.join("\n")));
                }
            }
            return Round::NotNeeded;
        }
        let said = judgement
            .filter(|j| j.verdict == pit_core::verify::Verdict::Changes)
            .map(|j| format!("The judge asks for changes ({}): {} ", counts(&j.findings), j.summary.trim()))
            .unwrap_or_default();
        let note = |text: String| {
            let _ = cards::note(r, lead, "pitlane", &text);
        };
        if let Some(open) = judge.as_ref().and_then(|j| j.left_open()) {
            let block = cards::Block::new(cards::BlockReason::Checks, format!("The judge asks you: {}", open.question), Some(m.id.clone()));
            block_all(r, &through, &block);
            note(format!("{said}It waits on one call costly to undo, open on this task: {}. Answer it, then Another round.", open.question));
            return Round::Waits;
        }
        let max = rounds(r, lead);
        if m.round >= max {
            if !m.autopilot {
                note(format!("{said}All {max} rounds are used: it waits for your review."));
            }
            return Round::Spent;
        }
        let first = format!(
            "Pitlane checked your work and it needs another pass:\n\n{}\n\nFix it, commit, and end with the handoff.",
            fix_request(&self.dir(id), cards::get(r, m.card).ok().as_ref())
        );
        let round = m.round + 1;
        match self.start(m.repo.clone(), lead, Some(m.id.clone()), StartOpts { message: Some(first), round, extensions: 0, fix: true, ..next }) {
            Ok(n) => {
                self.record(id, RunEvent::Note { text: format!("Round {round} starts on its own: run {}.", n.id) });
                note(format!("{said}Round {round} of {max} starts on its own: run {}.", n.id));
                Round::Started
            }
            Err(e) => {
                note(format!("{said}The fix round for run {} did not start: {e:#}", m.id));
                Round::Spent
            }
        }
    }

    /// A run you started, finished and in review: another round on what was found, like Run all
    /// does, instead of stopping for you while rounds are left.
    /// With nothing left to fix, checked, and all its cards done, it is approved for you: approving
    /// never ships to a stage, so there is nothing to decide. What nobody checked, and what still
    /// fails, waits for your look.
    pub(super) async fn after_review(self: &Arc<Self>, id: &str) {
        let Ok(m) = self.get(id) else { return };
        if m.autopilot || m.state != RunState::Done || m.all_blocked() {
            return;
        }
        let Ok(r) = super::open_repo(&m.repo, &self.cfg.home) else { return };
        if in_review(&r, &m).is_empty() {
            return;
        }
        let next = StartOpts { round: m.round, ..Default::default() };
        if !matches!(self.fix_round(id, &m, &r, next), Round::NotNeeded) {
            return;
        }
        let checked = (m.proofs_ok == Some(true) || r.flow.verify.commands.is_empty()) && (m.verdict.is_some() || !r.flow.verify.judge);
        let nothing = r.flow.verify.commands.is_empty() && !r.flow.verify.judge;
        if nothing || !checked || m.cards().any(|c| m.status_of(c) != Some("done")) {
            return;
        }
        for c in in_review(&r, &m) {
            let _ = cards::note(&r, c.id, "pitlane", "It passed its verification, so it finished by itself.");
            if let Err(e) = self.review(m.repo.clone(), c.id, super::ReviewAction::Approve, None).await {
                let _ = cards::note(&r, c.id, "pitlane", &format!("It could not finish by itself ({e:#}): approve it in Review."));
            }
        }
    }
}

/// The judge's findings counted by severity, worst first: "2 major, 1 nit".
fn counts(findings: &[pit_core::verify::Finding]) -> String {
    let n: Vec<String> = ["blocker", "major", "minor", "nit"]
        .iter()
        .map(|s| (s, findings.iter().filter(|f| f.severity == *s).count()))
        .filter(|(_, n)| *n > 0)
        .map(|(s, n)| format!("{n} {s}"))
        .collect();
    if n.is_empty() { "no findings listed".into() } else { n.join(", ") }
}

/// The rounds of fixes each run of `card` may take: its own, when you set them, else the repository's.
pub(super) fn rounds(r: &pit_core::Repo, card: u32) -> u32 {
    let default = r.flow.verify.max_rounds;
    cards::get(r, card).map_or(default, |c| c.max_rounds(default))
}

pub(super) fn read_verification(dir: &Path) -> Option<pit_core::verify::Verification> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("verify.json")).ok()?).ok()
}

/// A Run all run that ended well but handed off as partial: the card still has work left.
fn unfinished(m: &RunMeta, card: u32) -> bool {
    m.autopilot
        && m.state == RunState::Done
        && m.status_of(card) == Some("partial")
}

/// The cards of a run that got through and wait in review, in the order it works them.
fn in_review(r: &pit_core::Repo, m: &RunMeta) -> Vec<cards::Card> {
    m.cards().filter_map(|c| cards::get(r, c).ok()).filter(|c| c.state == CardState::Review).collect()
}

/// What holds a lane holds every card in it: the next round on any of them takes the others along.
fn block_all(r: &pit_core::Repo, held: &[cards::Card], block: &cards::Block) {
    for c in held {
        let _ = cards::update(r, c.id, CardPatch { state: Some(CardState::Blocked), blocked: Some(block.clone()), ..Default::default() });
    }
}
