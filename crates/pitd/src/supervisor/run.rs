//! A card's run: starting it, driving its Claude Code session, and reading what the agent says.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use anyhow::{Result, bail};
use pit_core::accounts::{self, Choice};
use pit_core::cards::{self, CardPatch, CardState};
use pit_core::engine::Agent;
use pit_core::time::now_secs;
use pit_core::runs::{self, RunEvent, RunMeta, RunState, SessionKind};
use serde_json::Value;

use super::card::{add_to_briefing, last_words, prepare, resume_message, set_card_state, settle_card, block_card};
use super::control::{Release, end_group, signal};
use super::launch::{claude_dir, session_saved};
use super::{StartOpts, Supervisor};

impl Supervisor {
    /// Starts a run of `card` in `repo`. Returns at once; preparing the worktree and the agent's
    /// work show up as events.
    pub fn start(
        self: &Arc<Self>,
        repo: PathBuf,
        card: u32,
        resume: Option<String>,
        opts: StartOpts,
    ) -> Result<RunMeta> {
        self.still_open()?;
        let r = self.repo(&repo)?;
        let c = cards::get(&r, card)?;
        if c.open_questions() > 0 {
            bail!(
                "task #{card} has {} open question(s); answer them in Questions first",
                c.open_questions()
            );
        }
        {
            let live = self.live();
            if let Some(l) = live.values().find(|l| {
                l.meta.kind == SessionKind::Run && l.meta.repo == r.root && l.meta.works(card)
            }) {
                bail!("task #{card} is already running ({})", l.meta.id);
            }
            // Claimed under the same lock as the check, released once the run is in `live`.
            if !self.starting.lock().unwrap().insert((r.root.clone(), card)) {
                bail!("task #{card} is already starting");
            }
        }
        let claim = (r.root.clone(), card);
        let _claim = Release(&self.starting, claim);
        let mut opts = opts;
        // A card in Run all's queue stays Run all's when you start it by hand: a partial handoff
        // puts it back in the queue for what is left, instead of in Review with nothing to do.
        // So does one Run all already worked, started again by hand (from Blocked, Review, or by
        // the assistant): its last run was Run all's, and without this a partial handoff sent it
        // to Review with nothing to decide, and a stop to the Backlog. Only a card you put back in
        // the Backlog yourself has left Run all.
        opts.autopilot |= c.state == CardState::Queued
            || (c.state != CardState::Ready && self.latest_run(&r.root, card).is_some_and(|m| m.autopilot));
        // A card aimed at the branch of a Run all still open is that Run all's, however it is
        // started again (reopened by a review, asked for changes, retried after a failure): it
        // lands there by itself, its fix rounds and conflicts are its agent's, and a lane made
        // again starts from that branch, never from the trunk.
        if let Some(t) = open_delivery_branch(&self.cfg.home, &r.root, c.target.as_deref()) {
            opts.autopilot = true;
            if opts.into.is_none() && !opts.direct {
                opts.into = Some(t);
            }
        }
        let mut resume = resume;
        // A card stopped mid-work picks its session up where it was left: the agent keeps all it
        // did and said. Unless the person starts over, or the session is gone.
        let paused = c
            .paused
            .as_deref()
            .filter(|_| resume.is_none() && opts.handoff_from.is_none() && !opts.fresh)
            .and_then(|p| self.get(p).ok())
            // Another AI does not know that conversation: it starts from the card and the lane.
            .filter(|p| c.engine.as_ref().is_none_or(|e| e.agent == p.engine()))
            .filter(|p| self.resumable(p, &r.root, card));
        if let Some(p) = &paused {
            resume = Some(p.id.clone());
            if opts.message.is_none() {
                opts.message = Some(resume_message(&c, p));
            }
        }
        let mut prev = resume.as_deref().map(|p| self.get(p)).transpose()?;
        let (choice, reason, exhausted) = match self.choose(&r, &c, prev.as_ref(), &opts) {
            // Its account is gone: a new session, which starts from the card.
            Err(_) if paused.is_some() => {
                (prev, resume, opts.message) = (None, None, None);
                self.choose(&r, &c, None, &opts)?
            }
            x => x?,
        };
        // The other cards of the session, claimed like this one until the run is in `live`.
        let with = self.claim_mates(&r, &c, prev.as_ref(), paused.is_some(), &opts);
        let _mates: Vec<Release> = with.iter().map(|id| Release(&self.starting, (r.root.clone(), *id))).collect();
        if let (Some(p), Some(m)) = (&prev, opts.message.as_mut())
            && (!p.with.is_empty() || p.card != card)
        {
            let now: Vec<String> = std::iter::once(card).chain(with.iter().copied()).map(|i| format!("#{i}")).collect();
            m.push_str(&format!("\n\nThis session works {} now; leave any other card it had as it is.", now.join(", ")));
        }
        if c.paused.is_some() {
            let _ = cards::update(
                &r,
                card,
                CardPatch {
                    paused: Some(None),
                    ..Default::default()
                },
            );
        }
        let (session_id, resumed_from) = match &prev {
            Some(p) => (p.session_id.clone(), Some(p.id.clone())),
            None => (uuid::Uuid::new_v4().to_string(), None),
        };
        let now = now_secs();
        // The bar of a card goes on from where its last run left it, whatever ended that one.
        let before = opts.handoff_from.as_deref().and_then(|p| self.get(p).ok()).or_else(|| prev.clone());
        let sizes = with.iter().map(|id| cards::get(&r, *id).ok().and_then(|c| c.size)).chain([c.size]);
        let expected = pit_core::pace::expected(pit_core::pace::typical(&r.root, &self.cfg.home), sizes.collect::<Vec<_>>());
        let progress = pit_core::pace::Progress::begin(expected, before.and_then(|m| Some(m.progress?.shown(m.ended_at.unwrap_or(now)))), now);
        let id = format!(
            "{card}-{now}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..4]
        );
        let meta = RunMeta {
            card_title: c.title.clone(),
            branch: c.lane.clone().unwrap_or_default(),
            agent: choice.agent.id().into(),
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            session_id,
            account: choice.account.clone(),
            reason: Some(reason),
            resumed_from,
            handoff_from: opts.handoff_from.clone(),
            exhausted,
            round: opts.round,
            autopilot: opts.autopilot,
            extensions: opts.extensions,
            fix: opts.fix,
            conflicts: opts.conflicts,
            with,
            progress: Some(progress),
            ..RunMeta::new(id.clone(), r.root.clone(), card, SessionKind::Run, now)
        };
        self.register(meta.clone())?;
        // In progress from here, while its lane is made and its agent comes up: a card that sat in
        // the Backlog, or in review between two rounds, never shows there meanwhile.
        let _ = set_card_state(&meta, CardState::Running, &self.cfg.home);
        if let (true, Some(_), Some(text)) = (opts.said, &resume, &opts.message) {
            self.emit(&id, RunEvent::Said { text: text.clone() });
        }
        let me = Arc::clone(self);
        let run = id.clone();
        tokio::spawn(async move {
            if let Err(e) = me
                .clone()
                .drive(run.clone(), repo, card, resume.is_some(), choice, opts)
                .await
            {
                me.fail(&run, &format!("{e:#}"));
            }
        });
        Ok(meta)
    }

    /// The cards that share `c`'s session, claimed in `starting`: for a new Run all session, the
    /// ones waiting beside it that fit (`group::pick`); for one that goes on from `prev` (or from
    /// `handoff_from`), those it had that are still with it, in the same lane.
    fn claim_mates(&self, r: &pit_core::Repo, c: &cards::Card, prev: Option<&RunMeta>, paused: bool, opts: &StartOpts) -> Vec<u32> {
        let from = prev.cloned().or_else(|| opts.handoff_from.as_deref().and_then(|p| self.get(p).ok()));
        if from.as_ref().map_or(!opts.autopilot || opts.beside.is_empty(), |p| p.cards().count() < 2) {
            return Vec::new();
        }
        let Ok((all, _)) = cards::list(r) else { return Vec::new() };
        let picked: Vec<u32> = match &from {
            None => pit_core::group::pick(c, &opts.beside, &all, opts.crowded),
            Some(p) => p
                .cards()
                .filter(|id| *id != c.id)
                .filter(|id| {
                    all.iter().find(|x| x.id == *id).is_some_and(|x| {
                        x.lane == c.lane
                            && x.open_questions() == 0
                            && match x.state {
                                CardState::Running | CardState::Verifying => true,
                                // Stopped or out of accounts, they went back to the queue meanwhile.
                                CardState::Queued => paused || opts.handoff_from.is_some(),
                                CardState::Review => !paused,
                                // Held back with the lane by the same checks or the same conflict.
                                CardState::Blocked => {
                                    !paused
                                        && x.blocked.as_ref().is_some_and(|b| {
                                            b.run.as_deref() == Some(p.id.as_str()) && matches!(b.reason, cards::BlockReason::Checks | cards::BlockReason::Conflict)
                                        })
                                }
                                _ => false,
                            }
                    })
                })
                .collect(),
        };
        let live = self.live();
        let mut starting = self.starting.lock().unwrap();
        picked
            .into_iter()
            .filter(|id| !live.values().any(|l| l.meta.kind == SessionKind::Run && l.meta.repo == r.root && l.meta.works(*id)))
            .filter(|id| starting.insert((r.root.clone(), *id)))
            .collect()
    }

    /// A stopped run of this card whose session can be picked up: its worktree is there and the
    /// agent has the conversation (Claude Code's is a file in its account's directory; the
    /// others name theirs once it started).
    fn resumable(&self, p: &RunMeta, repo: &Path, card: u32) -> bool {
        p.kind == SessionKind::Run
            && p.repo == repo
            && p.works(card)
            && matches!(p.state, RunState::Stopped | RunState::Interrupted)
            && !self.live().contains_key(&p.id)
            && p.worktree.is_dir()
            && match p.engine() {
                Agent::Claude => session_saved(&accounts::profile_dir(&p.account, &self.cfg.home).unwrap_or_else(claude_dir), &p.session_id),
                _ => self.read_timeline(&p.id, 0).iter().any(|(_, e)| matches!(e, RunEvent::Started { .. })),
            }
    }

    fn fail(&self, id: &str, why: &str) {
        let live_pid = self.live().get(id).map(|l| l.meta.pid);
        let Some(pid) = live_pid else {
            // It went wrong after the run ended (moving its card, say): the run keeps the state it
            // ended in and the card stays where it went; the error is kept on the run.
            eprintln!("pitd: run {id}, after it ended: {why}");
            self.update_disk(id, |m| {
                m.error.get_or_insert_with(|| why.to_owned());
            });
            return;
        };
        // A process that started is never left behind by a failure.
        if let Some(pid) = pid {
            end_group(pid);
        }
        // The card first, as when a run ends: whoever sees the run failed finds the card blocked.
        // Written from a copy, without holding the list.
        if let Ok(m) = self.get(id) {
            let _ = block_card(&m, pit_core::cards::BlockReason::Failed, why, &self.cfg.home);
        }
        self.emit(
            id,
            RunEvent::Note {
                text: why.to_owned(),
            },
        );
        self.end_session(id, RunState::Failed, None, |m| m.error = Some(why.to_owned()));
    }

    async fn drive(
        self: Arc<Self>,
        id: String,
        repo: PathBuf,
        card: u32,
        resuming: bool,
        choice: Choice,
        opts: StartOpts,
    ) -> Result<()> {
        let StartOpts {
            handoff_from,
            message,
            no_brief,
            into,
            direct,
            instructions,
            ..
        } = opts;
        // Worktree and branch: blocking git work, off the async threads.
        let home = self.cfg.home.clone();
        let me = Arc::clone(&self);
        let rid = id.clone();
        let prev = handoff_from.as_deref().map(|p| self.get(p)).transpose()?;
        let prev_texts = handoff_from
            .as_deref()
            .map(|p| last_words(&self.read_timeline(p, 0)))
            .unwrap_or_default();
        let repo_for_prep = repo.clone();
        let with = self.get(&id)?.with;
        if !with.is_empty() {
            let ids: Vec<String> = with.iter().map(|i| format!("#{i}")).collect();
            self.emit(&id, RunEvent::Note { text: format!("Worked together with {}: one session, one branch, one review.", ids.join(", ")) });
        }
        let prep = tokio::task::spawn_blocking(move || {
            // The lane's setup command ends when the run is stopped, and with the daemon.
            let (watcher, watched_id) = (me.clone(), rid.clone());
            pit_core::procs::watched(Arc::new(move || watcher.stop_requested(&watched_id)), || {
                prepare(
                    &repo_for_prep,
                    card,
                    &with,
                    &home,
                    prev.as_ref().map(|p| (p, prev_texts.as_str())),
                    !no_brief,
                    into.as_deref(),
                    direct,
                    |t| me.emit(&rid, RunEvent::Note { text: t }),
                )
            })
        })
        .await??;
        // One agent per worktree: two in the same checkout would edit over each other. Checked
        // and claimed under one lock, so two runs starting together never both get in; the one
        // that finds it taken waits for it (Stop ends the wait).
        let mut said = false;
        loop {
            let other = {
                let mut live = self.live();
                let other = live
                    .values()
                    .find(|l| l.meta.id != id && l.meta.kind == SessionKind::Run && l.meta.worktree == prep.worktree)
                    .map(|l| l.meta.card);
                if other.is_none()
                    && let Some(l) = live.get_mut(&id)
                {
                    l.meta.worktree = prep.worktree.clone();
                }
                other
            };
            let Some(other) = other else { break };
            if self.stopped_before_start(&id).await? {
                return Ok(());
            }
            if !said {
                said = true;
                self.emit(&id, RunEvent::Note { text: format!("#{other} is already working in {}; this task starts when it ends.", prep.worktree.display()) });
            }
            self.room_or(Duration::from_secs(2)).await;
        }
        let mut prep = prep;
        // The worktree is this run's now: its setup goes on while the agent starts and reads.
        let setup = self.begin_setup(&id, std::mem::take(&mut prep.setups));
        if let Some(i) = instructions
            .as_deref()
            .map(str::trim)
            .filter(|i| !i.is_empty())
        {
            add_to_briefing(&mut prep.briefing, &format!("\n## What the person asked for this whole batch\n\nFollow what applies while you work this card (what is for the very end is done later, not by you):\n\n{i}\n"));
        }
        let base_sha = pit_core::git::Git::new(&prep.worktree)
            .run(&["rev-parse", "HEAD"])
            .ok();
        self.update(&id, |m| {
            m.branch = prep.branch.clone();
            m.worktree = prep.worktree.clone();
            m.base_sha = base_sha;
            m.brief = prep.brief.clone();
            m.related = prep.related.clone();
        });

        if self.stopped_before_start(&id).await? {
            return Ok(());
        }
        self.wait_room(&id).await;
        if self.stopped_before_start(&id).await? {
            return Ok(());
        }
        let mut cmd = self.run_command(&id, &repo, resuming, &prep, &choice)?;
        if !resuming {
            fs::write(self.dir(&id).join("briefing.md"), &prep.briefing)?;
        }
        let mut first = if resuming {
            runs::claude_user_line(
                &message.clone().unwrap_or_else(|| "Continue where you stopped. End with the handoff.".to_owned()),
            )
        } else {
            runs::claude_user_line_with(&self.in_their_language(&prep.briefing), &prep.images)
        };
        let ended = loop {
            let (child, stopped_meanwhile) = self.spawn_session(&id, &mut cmd, &first).await?;
            // A stop that came while the agent was starting found no process to signal: send it now.
            if stopped_meanwhile {
                let _ = self.stop(&id);
            }
            let _ = set_card_state(&self.get(&id)?, CardState::Running, &self.cfg.home);
            let ended = self.read_to_end(&id, child).await?;
            // It left to free memory: the same run goes on, in the same conversation, once there
            // is room. The card never moves.
            let Some(said) = self.back_from_parking(&id, ended.ok).await else { break ended };
            cmd = self.run_command(&id, &repo, true, &prep, &choice)?;
            first = runs::claude_user_line(&said);
        };
        // The checks need what the setup installs; any other end leaves it due for the next run.
        if ended.ok != Some(true) || self.stop_requested(&id) {
            setup.cancel().await;
        }
        let (status, tail, finished_ok) = (ended.status, ended.stderr, ended.ok);
        let stopped = self.stop_requested(&id);
        // A window that refused it mid-run does not undo a session that went on (extra usage, a
        // model fallback) and ended with its handoff: only an unfinished one moves to the next option.
        let limited = !stopped
            && finished_ok != Some(true)
            && self.live()
                .get(&id)
                .is_some_and(|l| l.limited);
        if limited {
            return self.hand_off(id, repo, card, status.code()).await;
        }
        let state = if stopped {
            RunState::Stopped
        } else if finished_ok == Some(true) {
            RunState::Done
        } else {
            RunState::Failed
        };
        let error = (state == RunState::Failed).then(|| {
            if tail.is_empty() {
                format!("the agent exited with {status}")
            } else {
                tail.join("\n")
            }
        });
        // Finished work is checked before anyone reviews it: the repository's proofs, then the judge.
        let blocked = self.get(&id)?.all_blocked();
        if state == RunState::Done && !blocked {
            self.verify(&id, card).await;
        }
        // Stopped while it was being checked: back to ready, not to review.
        let state = if self.stop_requested(&id) {
            RunState::Stopped
        } else {
            state
        };
        // The card follows the run first (a handoff moves it to review, its questions go to the
        // Inbox), so anyone who sees the run ended also sees where the card went.
        let mut settled = self.get(&id)?;
        settled.state = state;
        let home = self.cfg.home.clone();
        // Out of turns under Run all goes on in the same session: said on the run before it ends,
        // so nobody is told it stopped.
        let goes_on = super::open_repo(&settled.repo, &home)
            .is_ok_and(|r| super::autopilot::goes_on(&settled, r.flow.run.max_turns));
        // The related repositories the work never touched keep no branch of it.
        if state == RunState::Done && !goes_on && !settled.related.is_empty() {
            let (m, h) = (settled.clone(), home.clone());
            let gone = tokio::task::spawn_blocking(move || {
                let Ok(r) = super::open_repo(&m.repo, &h) else { return Vec::new() };
                let into = cards::get(&r, m.card).ok().and_then(|c| c.target);
                pit_core::related::prune_untouched(&r, &m.related, into.as_deref())
            })
            .await
            .unwrap_or_default();
            if !gone.is_empty() {
                self.emit(&id, RunEvent::Note { text: format!("{} had no changes in {}, so it went there (Branches › Undo brings it back)", settled.branch, gone.join(", ")) });
            }
        }
        let card_result = tokio::task::spawn_blocking(move || settle_card(&settled, &home, true)).await?;
        // Said while the run is still live: once it leaves the list, nothing more is recorded.
        match &card_result {
            Err(e) => self.emit(&id, RunEvent::Note { text: format!("The task could not be moved: {e:#}") }),
            Ok(()) => {
                if let Ok(m) = self.get(&id) {
                    for c in m.cards() {
                        self.after_settle(&m.repo, c);
                    }
                }
            }
        }
        self.end_session(&id, state, status.code(), |m| {
            m.goes_on = goes_on;
            if m.error.is_none() {
                m.error = error;
            }
        });
        self.usage_moved();
        card_result?;
        if self.get(&id).is_ok_and(|m| m.autopilot) {
            self.autopilot(&id).await;
        } else {
            self.after_review(&id).await;
        }
        Ok(())
    }

    /// For a session that left to free memory (see `leave_between_steps`): waits for room and
    /// returns what it is told when it comes back. None when it ended for any other reason, or was
    /// stopped while away (its session is kept, as for any stopped run).
    async fn back_from_parking(&self, id: &str, ok: Option<bool>) -> Option<String> {
        {
            let mut live = self.live();
            let l = live.get_mut(id)?;
            l.parked.as_ref()?;
            if ok == Some(true) || l.limited || l.stop_requested {
                l.parked = None;
                return None;
            }
            l.stdin = Default::default();
            (l.turn, l.said, l.background) = (false, false, 0);
            l.tools.clear();
        }
        // What it printed on its way out was no failure.
        self.update(id, |m| m.error = None);
        let (card, title) = self.get(id).map(|m| (m.card, m.card_title)).ok()?;
        self.perf.log_parked(card, &title, None);
        self.emit(id, RunEvent::Note { text: "Memory is tight: its session ended at the end of a step to free it, and goes on by itself as soon as there is room.".into() });
        self.room.notify_waiters();
        self.wake_batches();
        let left = std::time::Instant::now();
        self.wait_room(id).await;
        let kept = self.live().get_mut(id).and_then(|l| l.parked.take()).unwrap_or_default();
        if self.stop_requested(id) {
            return None;
        }
        self.perf.log_parked(card, &title, Some(left.elapsed().as_secs()));
        self.emit(id, RunEvent::Note { text: "There is room again: the same session goes on.".into() });
        let mut said = "Pitlane ended this session for a moment to free the computer's memory, and picked it up again. Nothing changed in the worktree meanwhile. Go on exactly from where you stopped.".to_owned();
        if !kept.is_empty() {
            said.push_str(&format!("\n\nThe person wrote meanwhile:\n\n{}", kept.join("\n\n")));
        }
        Some(said)
    }

    /// Keeps the run record in step with what the agent reports.
    pub(super) async fn absorb(&self, id: &str, ev: &RunEvent, finished_ok: &mut Option<bool>) {
        // The agent is at work: a turn somebody asked for, or one it started by itself (a
        // background task reported back after the last result). Either ends with a result.
        if matches!(
            ev,
            RunEvent::Started { .. }
                | RunEvent::Text { .. }
                | RunEvent::Tool { .. }
                | RunEvent::ToolDone { .. }
        ) && let Some(l) = self.live().get_mut(id)
        {
            l.turn = true;
        }
        match ev {
            RunEvent::Tool { id: tool, parent: None, .. } => {
                if let Some(l) = self.live().get_mut(id) {
                    l.tools.insert(tool.clone());
                }
            }
            RunEvent::ToolDone { id: tool, parent: None, .. } => {
                if let Some(l) = self.live().get_mut(id) {
                    l.tools.remove(tool);
                }
                self.leave_between_steps(id);
            }
            RunEvent::Started { model, session } => {
                let (model, session) = (model.clone(), session.clone());
                self.update(id, move |m| {
                    m.model = Some(model);
                    if !session.is_empty() {
                        m.session_id = session;
                    }
                });
            }
            RunEvent::Tuned { model, effort } => {
                let (model, effort) = (model.clone(), effort.clone());
                self.update(id, move |m| {
                    if model.is_some() {
                        m.model = model;
                    }
                    if effort.is_some() {
                        m.effort = effort;
                    }
                });
            }
            RunEvent::Quota { window, .. } => {
                let account = self.live()
                    .get(id)
                    .map(|l| l.meta.account.clone())
                    .unwrap_or_default();
                let mut all = self.quota.lock().unwrap();
                let q = all.entry(account).or_default();
                q.retain(|e| !matches!(e, RunEvent::Quota { window: w, .. } if w == window));
                q.push(ev.clone());
            }
            RunEvent::Limited { resets_at, .. } => {
                if let Some(l) = self.live().get_mut(id) {
                    l.limited = true;
                }
                let at = (*resets_at > 0).then_some(*resets_at);
                self.update(id, move |m| m.resets_at = at);
            }
            RunEvent::Finished {
                ok,
                cost_usd,
                duration_ms,
                turns,
                tokens,
                handoff,
                denied,
                limited,
            } => {
                *finished_ok = Some(*ok);
                let handed_off = handoff.is_some();
                if *limited && let Some(l) = self.live().get_mut(id) {
                    l.limited = true;
                }
                let (ok, cost, dur, turns, tokens, handoff, denied) = (
                    *ok,
                    *cost_usd,
                    *duration_ms,
                    *turns,
                    tokens.clone(),
                    handoff.clone(),
                    denied.clone(),
                );
                self.update(id, move |m| {
                    m.cost_usd = Some(m.cost_usd.unwrap_or(0.0) + cost);
                    m.duration_ms = Some(m.duration_ms.unwrap_or(0) + dur);
                    m.turns = Some(m.turns.unwrap_or(0) + turns);
                    m.tokens.input += tokens.input;
                    m.tokens.output += tokens.output;
                    m.tokens.cache_read += tokens.cache_read;
                    m.tokens.cache_write += tokens.cache_write;
                    if handoff.is_some() {
                        m.handoff = handoff;
                    }
                    m.denied.extend(denied);
                    if !ok {
                        m.error
                            .get_or_insert_with(|| "the agent stopped with an error".into());
                    }
                });
                if let Some(h) = self.get(id).ok().and_then(|m| m.handoff) {
                    let _ = fs::write(
                        self.dir(id).join("handoff.json"),
                        serde_json::to_string_pretty(&h).unwrap_or_default(),
                    );
                }
                let said = match self.live().get_mut(id) {
                    Some(l) => {
                        l.results += 1;
                        l.turn = false;
                        std::mem::take(&mut l.said)
                    }
                    None => false,
                };
                self.close_when_idle(id, handed_off, said);
            }
            _ => {}
        }
    }

    /// Tracks the background tasks Claude Code reports, and lets the session end once the last
    /// one is done and nothing else is pending.
    pub(super) fn note_background(&self, id: &str, v: &Value) {
        if v.get("type").and_then(Value::as_str) != Some("system")
            || v.get("subtype").and_then(Value::as_str) != Some("background_tasks_changed")
        {
            return;
        }
        let n = v.get("tasks").and_then(Value::as_array).map_or(0, Vec::len);
        if let Some(l) = self.live().get_mut(id) {
            l.background = n;
        }
        if n == 0 {
            self.close_when_idle(id, false, false);
        }
    }

    /// Ends the session once its work is over: closes stdin, which is how a stream-json session
    /// ends, when no turn is in flight and none starts for a moment. Claude Code can start a turn
    /// by itself right after a result (a task it waited on reported back, or a message that came
    /// too late to be folded into the turn); closing at once would leave that turn unable to hear
    /// the person.
    ///
    /// A background task the agent left running keeps the session open until it reports back,
    /// for at most a quarter of an hour. A card's handoff is the end of its work, though: what
    /// still runs then (a push finishing, a server nobody stopped) gets two minutes, not a
    /// quarter of an hour of a card that looks at work.
    ///
    /// Closing stdin is a request. An agent still there half a minute later, with no turn in
    /// flight, is ended: a session whose work is in never stays behind as a run that looks alive.
    fn close_when_idle(&self, id: &str, handed_off: bool, said: bool) {
        const GRACE: Duration = Duration::from_secs(2);
        const DONE_GRACE: Duration = Duration::from_millis(250);
        const SAID_GRACE: Duration = Duration::from_secs(6);
        const BACKGROUND_WAIT: Duration = Duration::from_secs(15 * 60);
        let leave = Duration::from_millis(self.leave_ms.load(Ordering::Relaxed));
        let left_running = Duration::from_millis(self.left_running_ms.load(Ordering::Relaxed));
        let (live, id) = (Arc::clone(&self.live), id.to_owned());
        tokio::spawn(async move {
            let since = tokio::time::Instant::now();
            // Work handed in, or a one-answer session (the judge, an analysis), with nothing left
            // running: no turn comes after it, and the next step need not wait.
            let over = !said && live.lock().unwrap_or_else(PoisonError::into_inner).get(&id).is_some_and(|l| {
                l.background == 0 && (handed_off || matches!(l.meta.kind, SessionKind::Judge | SessionKind::Analysis))
            });
            let mut grace = if over { DONE_GRACE } else { GRACE };
            if said {
                tokio::time::sleep(SAID_GRACE - GRACE).await;
            }
            loop {
                tokio::time::sleep(grace).await;
                grace = GRACE;
                let (stdin, pid) = {
                    let mut live = live.lock().unwrap_or_else(PoisonError::into_inner);
                    let Some(l) = live.get_mut(&id) else { return };
                    if l.results == 0 || l.turn {
                        return; // working again: its next result checks once more
                    }
                    let wait = if handed_off && l.meta.kind == SessionKind::Run {
                        left_running
                    } else {
                        BACKGROUND_WAIT
                    };
                    if l.background > 0 && since.elapsed() < wait {
                        continue;
                    }
                    // Closed for anyone who writes from now on, before the lock is let go.
                    l.stdin.mark_closed();
                    (l.stdin.clone(), l.meta.pid)
                };
                stdin.close().await;
                // Paused by Performance, it would not hear the end.
                if let Some(pid) = pid {
                    signal(pid, pit_core::sys::SIGCONT);
                }
                tokio::time::sleep(leave).await;
                let lingering = live
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&id)
                    // Still the process that was closed: a message since then reopened the
                    // session under the same id, and that one is not this watcher's to end.
                    .filter(|l| !l.turn && l.meta.pid == pid)
                    .and_then(|l| l.meta.pid);
                if let Some(pid) = lingering {
                    end_group(pid);
                }
                return;
            }
        });
    }

    /// A run whose stop came before its agent started: it ends Stopped, and its card is settled
    /// as if it never ran. Asked before and after waiting for room, so a stop while waiting
    /// never starts the agent.
    async fn stopped_before_start(&self, id: &str) -> Result<bool> {
        if !self.stop_requested(id) {
            return Ok(false);
        }
        self.emit(
            id,
            RunEvent::Note {
                text: "Stopped before the agent started".into(),
            },
        );
        let mut settled = self.get(id)?;
        settled.state = RunState::Stopped;
        let home = self.cfg.home.clone();
        let _ = tokio::task::spawn_blocking(move || settle_card(&settled, &home, false)).await;
        self.end_session(id, RunState::Stopped, None, |_| {});
        Ok(true)
    }
}

/// `target`, when it is the branch of a Run all (a delivery) of `root` that is still open.
pub(super) fn open_delivery_branch(home: &Path, root: &Path, target: Option<&str>) -> Option<String> {
    let t = target.filter(|t| !t.trim().is_empty())?;
    pit_core::delivery::of_repo(home, root)
        .iter()
        .any(|d| d.closed_at.is_none() && d.branch == t)
        .then(|| t.to_owned())
}
