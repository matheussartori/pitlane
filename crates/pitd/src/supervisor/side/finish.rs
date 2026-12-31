//! Concluding a delivery: Pitlane carries out its steps itself (merges, the merge queue) as a
//! conclusion the app shows among the agents, and opens the Claude Code sessions some steps take
//! (what must pass, a conflict, what was asked for the end) under it.

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::supervisor::open_repo;
use pit_core::report::{Closing, Finish, Report};
use crate::supervisor::Concluding;

/// The steps of a conclusion, as its timeline shows them.
struct Steps<'a> {
    sup: &'a Supervisor,
    id: &'a str,
    n: AtomicUsize,
}

impl Steps<'_> {
    /// A step begins; its id, to say how it went.
    fn begin(&self, what: &str, branch: &str, to: &str, session: Option<&str>) -> String {
        let id = format!("s{}", self.n.fetch_add(1, Ordering::Relaxed));
        self.sup.emit(self.id, RunEvent::Step { id: id.clone(), what: what.into(), branch: branch.into(), to: to.into(), session: session.map(str::to_owned) });
        id
    }

    /// How step `step` went: `ok`, `conflict`, `fail` or `stopped`.
    fn end(&self, step: &str, state: &str, detail: impl Into<String>) {
        self.sup.emit(self.id, RunEvent::StepDone { id: step.into(), state: state.into(), detail: detail.into() });
    }

    /// Someone stopped the conclusion: nothing further starts.
    fn stopped(&self) -> bool {
        self.sup.stop_requested(self.id)
    }
}

impl Supervisor {
    /// Concludes delivery `delivery` (see `Request::Conclude`), recorded as a conclusion; closes
    /// it when everything got where it goes (unless `how.keep_open`), or says why it stays open.
    /// Every repository of the project goes along: the cards' lanes join the delivery's branch in
    /// each, and each ships to the stages. Once it is in production, what it leaves behind is
    /// cleaned and production goes into integration, as `how` and the flow say.
    #[allow(clippy::too_many_arguments)]
    pub async fn conclude(self: &Arc<Self>, repo: PathBuf, delivery: String, targets: Vec<String>, merge: bool, before: String, instructions: String, how: Concluding) -> Result<Report> {
        let r = self.repo(&repo)?;
        let home = self.cfg.home.clone();
        let own = pit_core::report::get(&home, &delivery)?.into.ok_or_else(|| anyhow::anyhow!("this delivery has no branch"))?;
        if self.live().values().any(|l| l.meta.kind == SessionKind::Conclude && l.meta.delivery.as_deref() == Some(delivery.as_str())) {
            bail!("this delivery is being concluded already: see Terminal › Agents");
        }
        let plan = if merge {
            let (r2, h2, d2, t2) = (r.clone(), home.clone(), delivery.clone(), targets.clone());
            tokio::task::spawn_blocking(move || pit_core::delivery::conclusion(&r2, &h2, &d2, &t2)).await??
        } else {
            Default::default()
        };
        let lanes: Vec<String> = plan.lanes.into_iter().map(|p| p.branch).collect();
        let related: Vec<(PathBuf, Vec<String>)> =
            plan.repos.iter().skip(1).filter(|p| !p.lanes.is_empty()).map(|p| (p.root.clone(), p.lanes.iter().map(|l| l.branch.clone()).collect())).collect();
        let to = plan.to;
        let gate = before.trim().to_owned();
        let prod = r.flow.flow.production.clone();
        // Concluded into production: tidy up after it, as asked or as the flow says.
        let last = !how.keep_open && targets.contains(&prod);
        let clean = last && how.clean.unwrap_or(r.flow.delivery.clean);
        let sync = last && how.sync.unwrap_or(r.flow.delivery.sync) && r.flow.flow.integration().is_some();
        if lanes.is_empty() && related.is_empty() && to.is_empty() && gate.is_empty() && instructions.trim().is_empty() && !clean && !sync {
            return if how.keep_open { pit_core::delivery::report_of(&home, &delivery) } else { pit_core::delivery::close(&r, &home, &delivery, None) };
        }
        let cards = pit_core::delivery::cards_of(&home, &delivery)?;
        let cid = self.open_conclusion(&r.root, Some(&own), &to, Some(&delivery))?;
        let steps = Steps { sup: self, id: &cid, n: AtomicUsize::new(0) };
        let out = self.carry_out(&steps, r.root.clone(), cards, instructions, Some(own.clone()), lanes, related, gate.clone(), to.clone()).await;
        let out = match out {
            Ok(v) if why_open(&v, &own, &to).is_none() && !steps.stopped() => {
                if clean {
                    self.clean_delivery(&steps, &r, &delivery).await;
                }
                if sync {
                    self.sync_stages(&steps, &r).await;
                }
                Ok(v)
            }
            other => other,
        };
        let closed = out.and_then(|v| {
            if let Some(w) = why_open(&v, &own, &to) {
                let why = v["summary"].as_str().map(|s| format!("\n\n{s}")).unwrap_or_default();
                bail!("{w}{why}");
            }
            let list = |k: &str| -> Vec<String> { serde_json::from_value(v[k].clone()).unwrap_or_default() };
            let shipped: Vec<String> = v["went"].as_array().into_iter().flatten().filter(|w| w["ok"].as_bool() == Some(true)).filter_map(|w| w["to"].as_str().map(str::to_owned)).collect();
            if how.keep_open {
                let stages: Vec<String> = shipped.iter().filter(|s| r.flow.flow.is_trunk(s)).cloned().collect();
                pit_core::delivery::record_sent(&home, &delivery, &stages)?;
                return pit_core::delivery::report_of(&home, &delivery);
            }
            let f = Finish {
                run: v["run"].as_str().map(str::to_owned),
                ok: v["ok"].as_bool().unwrap_or(false),
                summary: v["summary"].as_str().map(str::to_owned),
                cost_usd: v["cost_usd"].as_f64(),
                merged: list("merged"),
                left: list("left"),
                shipped,
                before: Some(gate).filter(|g| !g.is_empty()),
            };
            pit_core::delivery::close(&r, &home, &delivery, Some(f))
        });
        // Only the first paragraph: the closing session's own words are in its log.
        self.end_conclusion(&cid, closed.as_ref().err().map(|e| format!("{e:#}").split("\n\n").next().unwrap_or_default().to_owned()));
        closed
    }

    /// The delivery is in production: its branches and worktrees go in every repository, as a
    /// step of the conclusion that says what went and what stayed (and why).
    async fn clean_delivery(&self, steps: &Steps<'_>, r: &Repo, delivery: &str) {
        let home = self.cfg.home.clone();
        let own = pit_core::delivery::branches_of(r, &home, delivery).unwrap_or_default();
        let st = steps.begin("clean", own.first().map(String::as_str).unwrap_or_default(), "", None);
        let busy: Vec<String> = own.iter().filter(|b| self.lane_at_work(&r.root, b)).cloned().collect();
        let (r2, d2) = (r.clone(), delivery.to_owned());
        match tokio::task::spawn_blocking(move || pit_core::delivery::clean(&r2, &home, &d2, &busy)).await {
            Ok(Ok(done)) => {
                let gone: usize = done.iter().map(|c| c.deleted.len()).sum();
                let mut said: Vec<String> = done.iter().filter(|c| !c.deleted.is_empty()).map(|c| format!("{}: {}", c.name, c.deleted.join(", "))).collect();
                said.extend(done.iter().flat_map(|c| c.kept.iter().map(move |(b, why)| format!("{} kept {b}: {why}", c.name))));
                let kept = done.iter().any(|c| !c.kept.is_empty());
                let head = if gone == 0 && !kept { "nothing left to delete".to_owned() } else { said.join("; ") };
                steps.end(&st, if kept { "fail" } else { "ok" }, head);
            }
            Ok(Err(e)) => steps.end(&st, "fail", format!("{e:#}")),
            Err(e) => steps.end(&st, "fail", e.to_string()),
        }
    }

    /// Production goes into every stage before it, in every repository of the project (main into
    /// dev), so they match again; one step per repository and stage.
    async fn sync_stages(&self, steps: &Steps<'_>, r: &Repo) {
        use pit_core::actions::StageSync;
        let prod = r.flow.flow.production.clone();
        for rr in pit_core::delivery::project(r) {
            for integ in r.flow.flow.stages().map(str::to_owned) {
                let st = steps.begin("sync", &format!("{} {prod}", rr.name), &integ, None);
                let (rr, name, stage) = (rr.clone(), rr.name.clone(), integ.clone());
                match tokio::task::spawn_blocking(move || pit_core::actions::sync_stage(&rr, &stage)).await {
                    Ok(Ok(StageSync::Merged { sha })) => steps.end(&st, "ok", sha.chars().take(9).collect::<String>()),
                    Ok(Ok(StageSync::Already)) => steps.end(&st, "ok", format!("{integ} has all of {prod} already")),
                    Ok(Ok(StageSync::NoStage)) => steps.end(&st, "ok", format!("{name} has no {integ} on the remote")),
                    Ok(Ok(StageSync::Conflict { files })) => steps.end(&st, "fail", format!("{prod} conflicts with {integ} in {}: merge it by hand", files.join(", "))),
                    Ok(Err(e)) => steps.end(&st, "fail", format!("{e:#}")),
                    Err(e) => steps.end(&st, "fail", e.to_string()),
                }
            }
        }
    }

    /// Run all's closing step, as a conclusion of no delivery: see `carry_out`.
    #[allow(clippy::too_many_arguments)]
    pub async fn finish(
        self: &Arc<Self>,
        repo: PathBuf,
        ids: Vec<u32>,
        instructions: String,
        into: Option<String>,
        merge: Vec<String>,
        before: String,
        to: Vec<String>,
    ) -> Result<Value> {
        let root = self.repo(&repo)?.root.clone();
        let cid = self.open_conclusion(&root, into.as_deref(), &to, None)?;
        let steps = Steps { sup: self, id: &cid, n: AtomicUsize::new(0) };
        let out = self.carry_out(&steps, root, ids, instructions, into.clone(), merge, Vec::new(), before, to.clone()).await;
        let why = match &out {
            Ok(v) => why_open(v, into.as_deref().unwrap_or_default(), &to),
            Err(e) => Some(format!("{e:#}")),
        };
        self.end_conclusion(&cid, why);
        out
    }

    /// Records a conclusion about to begin and returns its id.
    fn open_conclusion(&self, root: &Path, into: Option<&str>, to: &[String], delivery: Option<&str>) -> Result<String> {
        let now = now_secs();
        let id = format!("0-conclude-{now}-{}", &uuid::Uuid::new_v4().simple().to_string()[..4]);
        let t = into.unwrap_or_default();
        let meta = RunMeta {
            card_title: if to.is_empty() { t.to_owned() } else { format!("{t} → {}", to.join(", ")) },
            branch: t.to_owned(),
            worktree: root.to_path_buf(),
            agent: "pitlane".into(),
            state: RunState::Running,
            delivery: delivery.map(str::to_owned),
            ..RunMeta::new(id.clone(), root.to_path_buf(), 0, SessionKind::Conclude, now)
        };
        self.register(meta)?;
        Ok(id)
    }

    /// Ends a conclusion's record: stopped, failed with `why` (also the last line of its log), or done.
    fn end_conclusion(&self, id: &str, why: Option<String>) {
        let state = if self.stop_requested(id) {
            RunState::Stopped
        } else if why.is_some() {
            RunState::Failed
        } else {
            RunState::Done
        };
        if let Some(w) = &why {
            self.emit(id, RunEvent::Note { text: w.clone() });
        }
        self.end_session(id, state, None, |m| m.error = why);
    }

    /// What concluding does, step by step in the conclusion's timeline. One Claude Code session
    /// at a time, each under the conclusion, does what needs one; the rest is git and the queue.
    ///
    /// `merge`: branches to merge into `into` (a lane, never a stage) first. Each is merged on this
    /// machine in that lane's worktree, as the queue lands a card there; the ones that conflict are
    /// merged by the session, which resolves them before doing what was asked. The answer lists
    /// what got in (`merged`) and what did not (`left`); each card whose lane got in is Landed.
    ///
    /// `before`: what must pass in `into` before it goes anywhere (say, the E2E tests until they
    /// all pass); the session that resolves the conflicts does it, and keeps at it until it passes.
    /// `to`: where `into` then goes, in order: a stage through the merge queue (what of it conflicts
    /// with the stage is resolved in `into` first, by merging the stage's remote branch there), a
    /// lane by a merge on this machine (a session resolves it there when it conflicts). Nothing goes
    /// anywhere when a branch was left out, the session failed or said `into` is not ready, or the
    /// conclusion was stopped (`held` says why); the first target that fails stops the rest. `went`
    /// says how each one went. What the person asked for the end (`instructions`) runs last, once
    /// `into` is everywhere.
    #[allow(clippy::too_many_arguments)]
    async fn carry_out(
        self: &Arc<Self>,
        steps: &Steps<'_>,
        repo: PathBuf,
        ids: Vec<u32>,
        instructions: String,
        into: Option<String>,
        merge: Vec<String>,
        related: Vec<(PathBuf, Vec<String>)>,
        before: String,
        to: Vec<String>,
    ) -> Result<Value> {
        let r = self.repo(&repo)?;
        if !to.is_empty() {
            match into.as_deref() {
                Some(t) if !r.flow.flow.is_trunk(t) => {
                    if to.iter().any(|x| x == t) {
                        bail!("{t} cannot go into itself");
                    }
                }
                _ => bail!("there is no branch to take into {}", to.join(", ")),
            }
        }
        let mut merged: Vec<String> = Vec::new();
        let mut left: Vec<String> = Vec::new();
        let mut conflicted: Vec<String> = Vec::new();
        // The step that shows each conflict, to say how it ended once the session is done.
        let mut step_of: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        // The related repositories' lanes join the branch there first, each on this machine. What
        // conflicts there gets a session of its own, in that repository's worktree of the branch.
        let mut rel_sessions: Vec<Value> = Vec::new();
        for (root, lanes) in &related {
            let mut clashed: Vec<(String, String, String)> = Vec::new();
            let Some(t) = into.clone() else { bail!("there is no branch to merge into") };
            let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.hold_line(steps, root, &t, lanes).await?;
            for b in lanes {
                let label = format!("{name}: {b}");
                if steps.stopped() {
                    left.push(label);
                    continue;
                }
                let st = steps.begin("merge", &label, &t, None);
                if self.lane_at_work(&r.root, b) {
                    steps.end(&st, "fail", "a task is being worked in it");
                    left.push(label);
                    continue;
                }
                let (root2, ph, b2, t2) = (root.clone(), self.cfg.home.clone(), b.clone(), t.clone());
                let out = tokio::task::spawn_blocking(move || -> Result<Result<(), Vec<String>>> {
                    let rr = open_repo(&root2, &ph)?;
                    if rr.git.rev_parse(&format!("refs/heads/{t2}"))?.is_none() {
                        pit_core::related::ensure_branch(&rr, &t2, None)?;
                    }
                    if merged_in(&rr, &b2, &t2) {
                        return Ok(Ok(()));
                    }
                    if let Some(m) = actions::merge_in_progress(&actions::ensure_worktree(&rr, &t2)?) {
                        return Ok(Err(vec![format!("waits for the merge of {m} left in progress")]));
                    }
                    Ok(actions::land_local(&rr, &b2, &t2)?.map(drop))
                })
                .await?;
                match out {
                    Ok(Ok(())) => {
                        merged.push(label);
                        steps.end(&st, "ok", "");
                    }
                    Ok(Err(files)) => {
                        steps.end(&st, "conflict", files.join(", "));
                        clashed.push((b.clone(), label, st));
                    }
                    Err(e) => {
                        steps.end(&st, "fail", format!("{e:#}"));
                        left.push(label);
                    }
                }
            }
            if clashed.is_empty() {
                continue;
            }
            let rr = if steps.stopped() { None } else { open_repo(root, &self.cfg.home).ok() };
            let mut went: Vec<String> = Vec::new();
            if let Some(rr) = rr.as_ref() {
                let bs: Vec<String> = clashed.iter().map(|(b, ..)| b.clone()).collect();
                let (w, s) = self.resolve_lanes(steps, &r, Some(rr), &ids, &t, &bs).await?;
                went = w;
                rel_sessions.extend(s);
            }
            // What the sessions merged is checked in git, not taken from their words.
            for (b, label, st) in clashed {
                match rr.as_ref() {
                    Some(_) if went.contains(&b) => {
                        steps.end(&st, "ok", "resolved by Claude");
                        merged.push(label);
                    }
                    _ => {
                        steps.end(&st, "fail", format!("{b} is not in {t}: merge it by hand in {name}, then conclude again"));
                        left.push(label);
                    }
                }
            }
        }
        if !merge.is_empty() {
            let Some(t) = into.clone() else { bail!("there is no branch to merge into") };
            if r.flow.flow.is_trunk(&t) {
                bail!("{t} is a stage: it gets the work when you ship the branch from Branches");
            }
            self.hold_line(steps, &r.root, &t, &merge).await?;
            for b in &merge {
                if steps.stopped() {
                    left.push(b.clone());
                    continue;
                }
                let st = steps.begin("merge", b, &t, None);
                if self.lane_at_work(&r.root, b) {
                    steps.end(&st, "fail", "a task is being worked in it");
                    left.push(b.clone());
                    continue;
                }
                let (root, ph, b2, t2) = (r.root.clone(), self.cfg.home.clone(), b.clone(), t.clone());
                let out = tokio::task::spawn_blocking(move || -> Result<Result<(), Vec<String>>> {
                    let r = open_repo(&root, &ph)?;
                    if merged_in(&r, &b2, &t2) {
                        return Ok(Ok(()));
                    }
                    if let Some(m) = actions::merge_in_progress(&actions::ensure_worktree(&r, &t2)?) {
                        return Ok(Err(vec![format!("waits for the merge of {m} left in progress")]));
                    }
                    Ok(actions::land_local(&r, &b2, &t2)?.map(drop))
                })
                .await?;
                match out {
                    Ok(Ok(())) => {
                        self.landed_by_hand(&r.root, b, &t);
                        merged.push(b.clone());
                        steps.end(&st, "ok", "");
                    }
                    Ok(Err(files)) => {
                        steps.end(&st, "conflict", files.join(", "));
                        step_of.insert(b.clone(), st);
                        conflicted.push(b.clone());
                    }
                    Err(e) => {
                        steps.end(&st, "fail", format!("{e:#}"));
                        return Err(e);
                    }
                }
            }
            // The lanes that conflicted are resolved here, round by round, before anything else.
            if !conflicted.is_empty() && !steps.stopped() {
                let lanes = std::mem::take(&mut conflicted);
                let (went, s) = self.resolve_lanes(steps, &r, None, &ids, &t, &lanes).await?;
                rel_sessions.extend(s);
                for b in lanes {
                    let st = step_of.remove(&b).unwrap_or_default();
                    if went.contains(&b) {
                        steps.end(&st, "ok", "resolved by Claude");
                        self.landed_by_hand(&r.root, &b, &t);
                        merged.push(b);
                    } else {
                        steps.end(&st, "fail", format!("{b} is not in {t}: merge it by hand, then conclude again"));
                        left.push(b);
                    }
                }
            }
        }
        // Stages take the branch by the queue: what of it conflicts there is resolved here first.
        let mut upstream: Vec<String> = Vec::new();
        let mut blocked: Vec<String> = Vec::new();
        if let (Some(t), true, false) = (into.as_deref(), left.is_empty(), steps.stopped()) {
            for s in to.iter().filter(|s| r.flow.flow.is_trunk(s)) {
                let st = steps.begin("check", t, s, None);
                let (root, ph, t2, s2) = (r.root.clone(), self.cfg.home.clone(), t.to_owned(), s.to_owned());
                let plan = match tokio::task::spawn_blocking(move || actions::plan_ship(&open_repo(&root, &ph)?, &t2, Some(&s2), true)).await? {
                    Ok(p) => p,
                    Err(e) => {
                        steps.end(&st, "fail", format!("{e:#}"));
                        return Err(e);
                    }
                };
                if plan.dirty > 0 {
                    let e = format!("{t} has {} uncommitted change(s) in its worktree: commit or stash them, then conclude again", plan.dirty);
                    steps.end(&st, "fail", e.clone());
                    bail!(e);
                }
                let up = format!("{}/{s}", r.flow.flow.remote);
                if plan.already.is_none() && !plan.conflicts.is_empty() {
                    steps.end(&st, "conflict", plan.conflicts.join(", "));
                    if !upstream.contains(&up) {
                        step_of.insert(up.clone(), st);
                        conflicted.push(up.clone());
                        upstream.push(up);
                    }
                } else {
                    steps.end(&st, "ok", "");
                }
                // The related repositories ship with it. One with nothing of its own to ship stays
                // out; what conflicts with the stage there is resolved there by Claude, as here.
                for root in pit_core::related::roots(&r) {
                    let (ph, t2, s2, root2) = (self.cfg.home.clone(), t.to_owned(), s.to_owned(), root.clone());
                    let seen = tokio::task::spawn_blocking(move || -> Result<Option<RelatedShip>> {
                        let rr = open_repo(&root2, &ph)?;
                        if rr.git.rev_parse(&format!("refs/heads/{t2}"))?.is_none() {
                            return Ok(None);
                        }
                        let Some(at) = pit_core::related::stage_for(&rr, &t2, &s2)? else { return Ok(None) };
                        let p = actions::plan_ship(&rr, &t2, Some(&s2), true)?;
                        Ok(Some((rr.name.clone(), at, if p.already.is_some() { Vec::new() } else { p.conflicts }, p.dirty)))
                    })
                    .await?;
                    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    match seen {
                        Ok(Some((name, _, _, dirty))) if dirty > 0 => {
                            let st = steps.begin("check", &format!("{name}: {t}"), s, None);
                            steps.end(&st, "fail", format!("{dirty} uncommitted change(s) in its worktree: commit or stash them"));
                            blocked.push(format!("{name} ({t} into {s})"));
                        }
                        Ok(Some((name, at, conflicts, _))) if !conflicts.is_empty() => {
                            let st = steps.begin("check", &format!("{name}: {t}"), s, None);
                            steps.end(&st, "conflict", conflicts.join(", "));
                            let rr = if steps.stopped() { None } else { open_repo(&root, &self.cfg.home).ok() };
                            let up = at.strip_prefix("refs/remotes/").unwrap_or(&at).to_owned();
                            if let Some(rr) = rr.as_ref() {
                                rel_sessions.push(self.closing_session(steps, "resolve", &r, Some(rr), &ids, "", Some(t), std::slice::from_ref(&up), Closing::Done { went: &[] }).await?);
                            }
                            match rr.as_ref() {
                                Some(rr) if merged_in(rr, &up, t) => steps.end(&st, "ok", "resolved by Claude"),
                                _ => {
                                    steps.end(&st, "fail", format!("{up} conflicts with {t} in {name} and was not resolved"));
                                    blocked.push(format!("{name} ({t} into {s})"));
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            let st = steps.begin("check", &format!("{name}: {t}"), s, None);
                            steps.end(&st, "fail", format!("{e:#}"));
                            blocked.push(format!("{name} ({t} into {s})"));
                        }
                    }
                }
            }
        }
        // A gate (or a branch going further) gets a session of its own; otherwise one session
        // resolves the conflicts and does what was asked for the end, as before.
        let gated = !before.trim().is_empty() || !to.is_empty();
        let mut sessions: Vec<Value> = Vec::new();
        let mut ended = false;
        if !steps.stopped() && (!before.trim().is_empty() || !conflicted.is_empty() || (!gated && !instructions.trim().is_empty())) {
            let (text, step) = if gated { (&before, Closing::Gate { next: &to }) } else { (&instructions, Closing::Done { went: &[] }) };
            let what = if !before.trim().is_empty() {
                "gate"
            } else if !conflicted.is_empty() {
                "resolve"
            } else {
                "closing"
            };
            ended = !gated;
            sessions.push(self.closing_session(steps, what, &r, None, &ids, text, into.as_deref(), &conflicted, step).await?);
        }
        // What the session merged is checked in git, not taken from its words.
        if let Some(t) = into.as_deref() {
            for b in std::mem::take(&mut conflicted) {
                let st = step_of.get(&b).cloned().unwrap_or_default();
                if !merged_in(&r, &b, t) {
                    steps.end(&st, "fail", format!("{b} is not in {t}"));
                    left.push(b);
                } else {
                    steps.end(&st, "ok", "resolved by Claude");
                    if !upstream.contains(&b) {
                        self.landed_by_hand(&r.root, &b, t);
                        merged.push(b);
                    }
                }
            }
        }
        let first = sessions.first();
        let t = into.clone().unwrap_or_default();
        let held = if steps.stopped() {
            Some("it was stopped".to_owned())
        } else if !left.is_empty() {
            Some(format!("{} did not get into {t}", left.join(", ")))
        } else if !blocked.is_empty() {
            Some(format!("{} cannot ship as it is", blocked.join(", ")))
        } else if first.is_some_and(|v| !v["ok"].as_bool().unwrap_or(false)) {
            Some("the closing session did not finish".to_owned())
        } else if gated && first.and_then(|v| v["summary"].as_str()).is_some_and(not_ready) {
            Some(if before.trim().is_empty() { format!("the closing session found {t} not ready") } else { format!("what had to pass in {t} did not") })
        } else {
            None
        };
        let mut went: Vec<Value> = Vec::new();
        if held.is_none() && !t.is_empty() {
            for s in &to {
                if steps.stopped() {
                    break;
                }
                let mut v = if r.flow.flow.is_trunk(s) { self.ship_and_wait(steps, &r.root, &t, s).await } else { self.merge_into_lane(steps, &r, &ids, &t, s).await };
                if let Some(x) = v.as_object_mut().and_then(|o| o.remove("session")) {
                    sessions.push(x);
                }
                let ok = v["ok"].as_bool() == Some(true);
                went.push(v);
                if !ok {
                    break;
                }
            }
        }
        let everywhere = held.is_none() && went.len() == to.len() && went.iter().all(|v| v["ok"].as_bool() == Some(true));
        if everywhere && !ended && !instructions.trim().is_empty() && !steps.stopped() {
            sessions.push(self.closing_session(steps, "closing", &r, None, &ids, &instructions, into.as_deref(), &[], Closing::Done { went: &to }).await?);
        }
        // The related repositories' sessions came first.
        let sessions: Vec<Value> = rel_sessions.into_iter().chain(sessions).collect();
        let summary: Vec<&str> = sessions.iter().filter_map(|v| v["summary"].as_str()).filter(|x| !x.trim().is_empty()).collect();
        let cost: Vec<f64> = sessions.iter().filter_map(|v| v["cost_usd"].as_f64()).collect();
        Ok(serde_json::json!({
            "run": sessions.iter().rev().find_map(|v| v["run"].as_str()),
            "ok": sessions.iter().all(|v| v["ok"].as_bool().unwrap_or(false)),
            "summary": if summary.is_empty() { None } else { Some(summary.join("\n\n")) },
            "cost_usd": if cost.is_empty() { None } else { Some(cost.iter().sum::<f64>()) },
            "merged": merged,
            "left": left,
            "held": held,
            "went": went,
            "stopped": steps.stopped(),
        }))
    }

    /// `branch` merged into lane `lane` on this machine, in its worktree; a session resolves it
    /// there when it conflicts. Says how it went as `{to, ok, error}`, with that `session`.
    async fn merge_into_lane(self: &Arc<Self>, steps: &Steps<'_>, r: &Repo, ids: &[u32], branch: &str, lane: &str) -> Value {
        let st = steps.begin("lane", branch, lane, None);
        let fail = |e: String| {
            steps.end(&st, "fail", e.clone());
            serde_json::json!({ "to": lane, "ok": false, "error": e })
        };
        if merged_in(r, branch, lane) {
            steps.end(&st, "ok", "");
            return serde_json::json!({ "to": lane, "ok": true });
        }
        if self.lane_at_work(&r.root, lane) {
            return fail(format!("a task is being worked in {lane}"));
        }
        if let Err(e) = self.hold_line(steps, &r.root, lane, &[branch.to_owned()]).await {
            return fail(format!("{e:#}"));
        }
        let (root, ph, b2, l2) = (r.root.clone(), self.cfg.home.clone(), branch.to_owned(), lane.to_owned());
        let out = tokio::task::spawn_blocking(move || -> Result<Result<String, Vec<String>>> { actions::land_local(&open_repo(&root, &ph)?, &b2, &l2) }).await;
        match out {
            Ok(Ok(Ok(_))) => {
                self.landed_by_hand(&r.root, branch, lane);
                steps.end(&st, "ok", "");
                serde_json::json!({ "to": lane, "ok": true })
            }
            Ok(Ok(Err(files))) => {
                steps.end(&st, "conflict", files.join(", "));
                if steps.stopped() {
                    return fail("it was stopped".into());
                }
                let session = match self.closing_session(steps, "resolve", r, None, ids, "", Some(lane), &[branch.to_owned()], Closing::Done { went: &[] }).await {
                    Ok(v) => v,
                    Err(e) => return fail(format!("{e:#}")),
                };
                if merged_in(r, branch, lane) {
                    self.landed_by_hand(&r.root, branch, lane);
                    steps.end(&st, "ok", "resolved by Claude");
                    serde_json::json!({ "to": lane, "ok": true, "session": session })
                } else {
                    let e = format!("{branch} conflicts with {lane} and was not resolved");
                    steps.end(&st, "fail", e.clone());
                    serde_json::json!({ "to": lane, "ok": false, "error": e, "session": session })
                }
            }
            Ok(Err(e)) => fail(format!("{e:#}")),
            Err(e) => fail(e.to_string()),
        }
    }

    /// Lanes that conflicted with lane `into` join it, here or in related repository `at`. Each
    /// round first retries their merges by hand (one that got in may let the next merge cleanly),
    /// then a session resolves what still conflicts. A session that runs out of turns leaves the
    /// rest, even a merge it left halfway, to the next one; two rounds in a row that get no
    /// further end it. The lanes that went in, and the sessions.
    #[allow(clippy::too_many_arguments)]
    async fn resolve_lanes(self: &Arc<Self>, steps: &Steps<'_>, r: &Repo, at: Option<&Repo>, ids: &[u32], into: &str, lanes: &[String]) -> Result<(Vec<String>, Vec<Value>)> {
        let w = at.unwrap_or(r);
        let mut sessions: Vec<Value> = Vec::new();
        let mut last: Option<(Vec<String>, Option<String>)> = None;
        let mut idle = 0;
        for _ in 0..12 {
            if steps.stopped() {
                break;
            }
            let (root, ph, t, ls) = (w.root.clone(), self.cfg.home.clone(), into.to_owned(), lanes.to_vec());
            let state = tokio::task::spawn_blocking(move || -> Result<(Vec<String>, Option<String>)> {
                let rr = open_repo(&root, &ph)?;
                let wt = actions::ensure_worktree(&rr, &t)?;
                let mid = actions::merge_in_progress(&wt);
                let mut retry = mid.is_none();
                let mut pending = Vec::new();
                for b in ls {
                    if merged_in(&rr, &b, &t) {
                        continue;
                    }
                    if retry {
                        match actions::land_local(&rr, &b, &t) {
                            Ok(Ok(_)) => continue,
                            Ok(Err(_)) => {}
                            Err(_) => retry = false,
                        }
                    }
                    pending.push(b);
                }
                Ok((pending, mid))
            })
            .await??;
            if state.0.is_empty() {
                break;
            }
            if last.as_ref() == Some(&state) {
                idle += 1;
                if idle > 1 {
                    break;
                }
            } else {
                idle = 0;
            }
            let pending = state.0.clone();
            last = Some(state);
            sessions.push(self.closing_session(steps, "resolve", r, at, ids, "", Some(into), &pending, Closing::Done { went: &[] }).await?);
        }
        Ok((lanes.iter().filter(|b| merged_in(w, b, into)).cloned().collect(), sessions))
    }

    /// The closing session itself, under the conclusion, as its step `what`: waits for it; its
    /// `run`, `ok`, `summary` and `cost_usd`.
    #[allow(clippy::too_many_arguments)]
    async fn closing_session(self: &Arc<Self>, steps: &Steps<'_>, what: &str, r: &Repo, at: Option<&Repo>, ids: &[u32], instructions: &str, into: Option<&str>, conflicted: &[String], step: Closing<'_>) -> Result<Value> {
        // `at`: a related repository it works in instead of `r` (its worktree of `into`); the
        // cards, the account and the session itself stay `r`'s.
        let w = at.unwrap_or(r);
        let cwd = match into {
            Some(t) if !w.flow.flow.is_trunk(t) => {
                actions::ensure_worktree(w, t).unwrap_or_else(|_| w.root.clone())
            }
            _ => w.root.clone(),
        };
        let choice = self.side_choice(&r.root)?;
        let gate = matches!(step, Closing::Gate { .. }) && !instructions.trim().is_empty();
        let mut tools: Vec<String> = RUN_BASE_TOOLS.iter().map(|s| s.to_string()).collect();
        tools.extend(r.flow.run.allow.iter().cloned());
        if at.is_some() {
            tools.extend(w.flow.run.allow.iter().filter(|a| !r.flow.run.allow.contains(a)).cloned());
        }
        if !conflicted.is_empty() {
            tools.extend(["Bash(git merge:*)", "Bash(git rm:*)"].map(String::from));
        }
        let args: Vec<String> = vec![
            "--setting-sources".into(),
            "project,local".into(),
            "--permission-mode".into(),
            mode_for(&r.root),
            "--allowedTools".into(),
            tools.join(","),
            "--disallowedTools".into(),
            "AskUserQuestion".into(),
            "--max-turns".into(),
            if gate { GATE_MAX_TURNS } else { FINISH_MAX_TURNS }.into(),
        ];
        let mut prompt = pit_core::report::finish_prompt(r, ids, instructions, into, conflicted, step);
        // A session that ran out of turns mid-merge left it in progress: the next one finishes it
        // (what was resolved so far stays), instead of finding the worktree unusable.
        if let Some(b) = (!conflicted.is_empty()).then(|| actions::merge_in_progress(&cwd)).flatten() {
            prompt = format!(
                "A merge of {b} into this worktree is already in progress, left by an earlier session that ran out of turns: some of its conflicts may be resolved already. Finish that merge first (resolve what is left, `git add`, `git commit --no-edit`), then go on with the list below, leaving out any branch already merged.\n\n{prompt}"
            );
        }
        if let Some(a) = at {
            prompt = format!("You work in {}, a repository related to {}: the branches named here are its own.\n\n{prompt}", a.name, r.name);
        }
        let side = Side {
            kind: SessionKind::Finish,
            yours: false,
            repo: r.root.clone(),
            cwd,
            card: 0,
            card_title: if gate { "Before concluding" } else { "When it is all done" }.into(),
            parent: Some(steps.id.to_owned()),
            account: choice
                .as_ref()
                .map(|c| c.account.clone())
                .unwrap_or_else(|| accounts::DEFAULT_ACCOUNT.into()),
            config_dir: choice.as_ref().and_then(|c| c.config_dir.clone()),
            model: None,
            args,
            prompt,
            limit: if gate { GATE_LIMIT } else { FINISH_LIMIT },
            board: false,
            images: Vec::new(),
            resume: false,
            fork: None,
        };
        let run = self.open_side(&side)?;
        let (branch, to) = if conflicted.is_empty() { (into.unwrap_or_default().to_owned(), String::new()) } else { (conflicted.iter().map(|b| if at.is_some() { format!("{}: {b}", w.name) } else { b.clone() }).collect::<Vec<_>>().join(", "), into.unwrap_or_default().to_owned()) };
        let st = steps.begin(what, &branch, &to, Some(&run));
        let out = self.drive_side(run.clone(), side).await;
        Ok(match out {
            Ok(line) => {
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                let ok = !v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                let summary = v.get("result").and_then(Value::as_str);
                if !ok {
                    steps.end(&st, "fail", "");
                } else if what == "gate" && summary.is_some_and(not_ready) {
                    steps.end(&st, "fail", "it did not pass");
                } else {
                    steps.end(&st, "ok", "");
                }
                serde_json::json!({
                    "run": run,
                    "ok": ok,
                    "summary": summary,
                    "cost_usd": v.get("total_cost_usd").and_then(Value::as_f64),
                })
            }
            Err(e) => {
                steps.end(&st, if steps.stopped() { "stopped" } else { "fail" }, format!("{e:#}"));
                serde_json::json!({ "run": run, "ok": false, "summary": format!("{e:#}") })
            }
        })
    }

    /// `branch` goes to `stage` through the merge queue (fetch, merge, push), waited for. Stopped
    /// meanwhile, a job still in line comes out of it; one shipping already ends there.
    async fn ship_and_wait(&self, steps: &Steps<'_>, root: &Path, branch: &str, stage: &str) -> Value {
        use pit_core::queue::JobState;
        let st = steps.begin("ship", branch, stage, None);
        let fail = |state: &str, e: String| {
            steps.end(&st, state, e.clone());
            serde_json::json!({ "to": stage, "ok": false, "error": e })
        };
        if pit_core::queue::paused(&self.cfg.home) {
            return fail("fail", "the merge queue is paused: resume it in Branches, then conclude again".into());
        }
        let job = match self.enqueue(root, branch, Some(stage)) {
            Ok(j) => j,
            Err(e) => return fail("fail", format!("{e:#}")),
        };
        // The related repositories' jobs went in line ahead of it: waited for too, so the stage
        // gets the whole change or the conclusion says which part did not go.
        let related = self.repo(root).map(|r| pit_core::related::roots(&r)).unwrap_or_default();
        let mut ids = vec![job.id.clone()];
        ids.extend(self.queue.lock().unwrap().iter().filter(|j| related.contains(&j.repo) && j.branch == branch && j.target == stage && j.state.is_open()).map(|j| j.id.clone()));
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Shipping runs the flow's ship check, which can take a while.
        for _ in 0..(60 * 60) {
            let now: Vec<pit_core::queue::ShipJob> = self.queue.lock().unwrap().iter().filter(|j| ids.contains(&j.id)).cloned().collect();
            if now.iter().any(|j| j.state.is_open()) {
                if steps.stopped() {
                    let mut out = Vec::new();
                    for j in now.iter().filter(|j| j.state.is_open()) {
                        if self.dequeue(&j.id).is_err() {
                            out.push(name(&j.repo));
                        }
                    }
                    return if out.is_empty() {
                        fail("stopped", format!("taken out of the merge queue before it went into {stage}"))
                    } else {
                        fail("stopped", format!("the merge queue finishes taking {branch} into {stage} in {}: see Branches", out.join(", ")))
                    };
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
            if now.len() < ids.len() {
                return fail("fail", format!("{branch} is no longer in the merge queue"));
            }
            let bad: Vec<String> = now
                .iter()
                .filter(|j| j.state != JobState::Done)
                .map(|j| {
                    let why = match j.state {
                        JobState::Conflict => format!("conflicts with {stage} in {}", j.conflicts.join(", ")),
                        JobState::Failed => j.error.clone().unwrap_or_else(|| "shipping failed".into()),
                        _ => "taken out of the merge queue".into(),
                    };
                    format!("{}: {why}", name(&j.repo))
                })
                .collect();
            if !bad.is_empty() {
                let went: Vec<String> = now.iter().filter(|j| j.state == JobState::Done).map(|j| name(&j.repo)).collect();
                let got = if went.is_empty() { String::new() } else { format!(" ({} went in)", went.join(", ")) };
                return fail("fail", format!("{}{got}", bad.join("; ")));
            }
            let main = now.iter().find(|j| j.id == job.id);
            let sha = main.and_then(|j| j.merge_sha.clone());
            let repos = if now.len() > 1 { format!(" · {}", now.iter().map(|j| name(&j.repo)).collect::<Vec<_>>().join(", ")) } else { String::new() };
            steps.end(&st, "ok", format!("{}{repos}", sha.as_deref().map(|s| s.chars().take(9).collect::<String>()).unwrap_or_default()));
            return serde_json::json!({ "to": stage, "ok": true, "merge_sha": sha });
        }
        fail("fail", format!("{branch} is still shipping to {stage}: see Branches"))
    }

    /// Before concluding merges into `target` by hand, the queue leaves it alone: the jobs of
    /// those branches waiting in line come out of it, and one landing there now is waited for.
    async fn hold_line(&self, steps: &Steps<'_>, root: &Path, target: &str, branches: &[String]) -> Result<()> {
        use pit_core::queue::JobState;
        for _ in 0..240 {
            if steps.stopped() {
                bail!("it was stopped");
            }
            let shipping = {
                let mut q = self.queue.lock().unwrap();
                let mut changed = false;
                for j in q.iter_mut().filter(|j| j.repo == root && j.target == target && j.state == JobState::Queued && branches.contains(&j.branch)) {
                    j.state = JobState::Removed;
                    j.finished_at = Some(now_secs());
                    changed = true;
                }
                if changed {
                    let _ = pit_core::queue::save(&self.cfg.home, &q);
                }
                q.iter().any(|j| j.repo == root && j.target == target && j.state == JobState::Shipping)
            };
            if !shipping {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        bail!("the merge queue is still landing a branch in {target}; try again in a moment")
    }

    /// Whether a card on `branch` is being worked or checked right now: its lane is not merged
    /// mid-work. A lane can carry several cards; any of them at work holds it.
    pub(crate) fn lane_at_work(&self, root: &Path, branch: &str) -> bool {
        let Ok(r) = self.repo(root) else { return false };
        let Ok((all, _)) = cards::list(&r) else { return false };
        let ids: Vec<u32> = all.iter().filter(|c| c.lane.as_deref() == Some(branch)).map(|c| c.id).collect();
        self.live().values().any(|l| l.meta.repo == root && matches!(l.meta.kind, SessionKind::Run | SessionKind::Judge) && l.meta.cards().any(|c| ids.contains(&c)))
    }

    /// `branch` got into `target` outside the queue: its card is Landed, and a job of it that
    /// stopped on a conflict or failed reads as done.
    fn landed_by_hand(&self, root: &Path, branch: &str, target: &str) {
        use pit_core::queue::JobState;
        for card in pit_core::queue::move_card(root, &home_dir(), &self.cfg.home, branch, target).unwrap_or_default() {
            self.drop_landed_lane(root, card, branch, target);
        }
        let mut q = self.queue.lock().unwrap();
        let mut changed = false;
        for j in q.iter_mut().filter(|j| j.repo == root && j.branch == branch && j.target == target && matches!(j.state, JobState::Conflict | JobState::Failed)) {
            j.state = JobState::Done;
            j.finished_at = Some(now_secs());
            changed = true;
        }
        if changed {
            let _ = pit_core::queue::save(&self.cfg.home, &q);
        }
    }
}

/// The closing session said the branch is not ready (or what had to pass did not).
fn not_ready(summary: &str) -> bool {
    summary.trim().lines().last().is_some_and(|l| l.trim().trim_matches('`') == pit_core::report::NOT_READY)
}

/// Why a delivery stays open after concluding answered `v` (`into` going `to`), if it does.
fn why_open(v: &Value, into: &str, to: &[String]) -> Option<String> {
    let list = |k: &str| -> Vec<String> { serde_json::from_value(v[k].clone()).unwrap_or_default() };
    let left = list("left");
    if v["stopped"].as_bool() == Some(true) {
        let got: Vec<String> = v["went"].as_array().into_iter().flatten().filter(|w| w["ok"].as_bool() == Some(true)).filter_map(|w| w["to"].as_str().map(str::to_owned)).collect();
        let got = if got.is_empty() { String::new() } else { format!(" {into} is in {} already.", got.join(", ")) };
        return Some(format!("It was stopped, so the delivery stays open.{got} Conclude again to go on."));
    }
    if !left.is_empty() {
        return Some(format!("{} did not get into {into}, so the delivery stays open. Resolve it and conclude again.", left.join(", ")));
    }
    if let Some(h) = v["held"].as_str() {
        let none = if to.is_empty() { String::new() } else { format!(" Nothing went into {}.", to.join(", ")) };
        return Some(format!("{h}, so the delivery stays open.{none} Deal with it and conclude again."));
    }
    let went: Vec<&Value> = v["went"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    if let Some(w) = went.iter().find(|w| w["ok"].as_bool() != Some(true)) {
        let s = w["to"].as_str().unwrap_or("?");
        let e = w["error"].as_str().unwrap_or("it did not get there");
        let shipped: Vec<&str> = went.iter().filter(|w| w["ok"].as_bool() == Some(true)).filter_map(|w| w["to"].as_str()).collect();
        let got = if shipped.is_empty() { String::new() } else { format!(" It is in {} already.", shipped.join(", ")) };
        return Some(format!("{into} did not go into {s}: {e}.{got} The delivery stays open; conclude again once that is dealt with."));
    }
    None
}

/// Whether all of `branch` (a local branch, or a remote one as `origin/dev`) is in local `target`.
/// A related repository's part of a ship: its name, where the stage is there, what conflicts, what is uncommitted.
type RelatedShip = (String, String, Vec<String>, usize);

fn merged_in(r: &Repo, branch: &str, target: &str) -> bool {
    r.git
        .raw(&["merge-base", "--is-ancestor", branch, &format!("refs/heads/{target}")])
        .is_ok_and(|(code, _, _)| code == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivery_stays_open_and_says_why() {
        let v = serde_json::json!({ "stopped": true, "went": [{ "to": "dev", "ok": true }] });
        let why = why_open(&v, "deliv", &["dev".into(), "main".into()]).unwrap();
        assert!(why.starts_with("It was stopped") && why.contains("deliv is in dev already"), "{why}");
        let v = serde_json::json!({ "left": ["feat/x"], "went": [] });
        assert!(why_open(&v, "deliv", &[]).unwrap().starts_with("feat/x did not get into deliv"));
        let v = serde_json::json!({ "held": "what had to pass in deliv did not", "went": [] });
        assert!(why_open(&v, "deliv", &["dev".into()]).unwrap().contains("Nothing went into dev"));
        let v = serde_json::json!({ "went": [{ "to": "dev", "ok": true }, { "to": "main", "ok": false, "error": "it conflicts" }] });
        let why = why_open(&v, "deliv", &["dev".into(), "main".into()]).unwrap();
        assert!(why.starts_with("deliv did not go into main: it conflicts.") && why.contains("It is in dev already"), "{why}");
        let v = serde_json::json!({ "ok": true, "went": [{ "to": "dev", "ok": true }] });
        assert_eq!(why_open(&v, "deliv", &["dev".into()]), None);
    }
}
