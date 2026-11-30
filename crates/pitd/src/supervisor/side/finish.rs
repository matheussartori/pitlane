//! Run all's last step: what the person asked for once the whole batch is done.

use super::*;
use crate::supervisor::open_repo;
use pit_core::report::Closing;

impl Supervisor {
    /// Run all's closing step: one Claude Code session in the repository (or the target branch's
    /// worktree) that does what the person asked for when everything is done. It edits files and
    /// asks through Pitlane for anything no rule allows. Waits for it; returns its summary.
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
    /// anywhere when a branch was left out, the session failed or said `into` is not ready (`held`
    /// says why); the first target that fails stops the rest. `went` says how each one went. What
    /// the person asked for the end (`instructions`) runs last, once `into` is everywhere.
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
        let r = self.repo(&repo)?;
        if !to.is_empty() {
            match into.as_deref() {
                Some(t) if !r.flow.flow.is_trunk(t) => {
                    if to.iter().any(|x| x == t) {
                        bail!("{t} cannot go into itself");
                    }
                }
                _ => bail!("there is no lane to take into {}", to.join(", ")),
            }
        }
        let mut merged: Vec<String> = Vec::new();
        let mut left: Vec<String> = Vec::new();
        let mut conflicted: Vec<String> = Vec::new();
        if !merge.is_empty() {
            let Some(t) = into.clone() else { bail!("there is no branch to merge into") };
            if r.flow.flow.is_trunk(&t) {
                bail!("{t} is a stage: it gets the work when you ship the lane from Lanes");
            }
            self.hold_line(&r.root, &t, &merge).await?;
            for b in &merge {
                if self.lane_at_work(&r.root, b) {
                    left.push(b.clone());
                    continue;
                }
                let (root, ph, b2, t2) = (r.root.clone(), self.cfg.home.clone(), b.clone(), t.clone());
                let out = tokio::task::spawn_blocking(move || -> Result<Result<(), Vec<String>>> {
                    let r = open_repo(&root, &ph)?;
                    if merged_in(&r, &b2, &t2) {
                        return Ok(Ok(()));
                    }
                    Ok(actions::land_local(&r, &b2, &t2)?.map(drop))
                })
                .await??;
                match out {
                    Ok(()) => {
                        self.landed_by_hand(&r.root, b, &t);
                        merged.push(b.clone());
                    }
                    Err(_) => conflicted.push(b.clone()),
                }
            }
        }
        // Stages take the branch by the queue: what of it conflicts there is resolved here first.
        let mut upstream: Vec<String> = Vec::new();
        if let (Some(t), true) = (into.as_deref(), left.is_empty()) {
            for s in to.iter().filter(|s| r.flow.flow.is_trunk(s)) {
                let (root, ph, t2, s2) = (r.root.clone(), self.cfg.home.clone(), t.to_owned(), s.to_owned());
                let plan = tokio::task::spawn_blocking(move || actions::plan_ship(&open_repo(&root, &ph)?, &t2, Some(&s2), true)).await??;
                if plan.dirty > 0 {
                    bail!("{t} has {} uncommitted change(s) in its worktree: commit or stash them, then conclude again", plan.dirty);
                }
                let up = format!("{}/{s}", r.flow.flow.remote);
                if plan.already.is_none() && !plan.conflicts.is_empty() && !upstream.contains(&up) {
                    conflicted.push(up.clone());
                    upstream.push(up);
                }
            }
        }
        // A gate (or a branch going further) gets a session of its own; otherwise one session
        // resolves the conflicts and does what was asked for the end, as before.
        let gated = !before.trim().is_empty() || !to.is_empty();
        let mut sessions: Vec<Value> = Vec::new();
        let mut ended = false;
        if !before.trim().is_empty() || !conflicted.is_empty() || (!gated && !instructions.trim().is_empty()) {
            let (text, step) = if gated { (&before, Closing::Gate { next: &to }) } else { (&instructions, Closing::Done { went: &[] }) };
            ended = !gated;
            sessions.push(self.closing_session(&r, &ids, text, into.as_deref(), &conflicted, step).await?);
        }
        // What the session merged is checked in git, not taken from its words.
        if let Some(t) = into.as_deref() {
            for b in std::mem::take(&mut conflicted) {
                if !merged_in(&r, &b, t) {
                    left.push(b);
                } else if !upstream.contains(&b) {
                    self.landed_by_hand(&r.root, &b, t);
                    merged.push(b);
                }
            }
        }
        let first = sessions.first();
        let t = into.clone().unwrap_or_default();
        let held = if !left.is_empty() {
            Some(format!("{} did not get into {t}", left.join(", ")))
        } else if first.is_some_and(|v| !v["ok"].as_bool().unwrap_or(false)) {
            Some("the closing session did not finish".to_owned())
        } else if gated && first.and_then(|v| v["summary"].as_str()).and_then(|x| x.trim().lines().last()).is_some_and(|l| l.trim().trim_matches('`') == pit_core::report::NOT_READY) {
            Some(if before.trim().is_empty() { format!("the closing session found {t} not ready") } else { format!("what had to pass in {t} did not") })
        } else {
            None
        };
        let mut went: Vec<Value> = Vec::new();
        if held.is_none() && !t.is_empty() {
            for s in &to {
                let mut v = if r.flow.flow.is_trunk(s) { self.ship_and_wait(&r.root, &t, s).await } else { self.merge_into_lane(&r, &ids, &t, s).await };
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
        if everywhere && !ended && !instructions.trim().is_empty() {
            sessions.push(self.closing_session(&r, &ids, &instructions, into.as_deref(), &[], Closing::Done { went: &to }).await?);
        }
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
        }))
    }

    /// `branch` merged into lane `lane` on this machine, in its worktree; a session resolves it
    /// there when it conflicts. Says how it went as `{to, ok, error}`, with that `session`.
    async fn merge_into_lane(self: &Arc<Self>, r: &Repo, ids: &[u32], branch: &str, lane: &str) -> Value {
        let fail = |e: String| serde_json::json!({ "to": lane, "ok": false, "error": e });
        if merged_in(r, branch, lane) {
            return serde_json::json!({ "to": lane, "ok": true });
        }
        if self.lane_at_work(&r.root, lane) {
            return fail(format!("a card is being worked in {lane}"));
        }
        if let Err(e) = self.hold_line(&r.root, lane, &[branch.to_owned()]).await {
            return fail(format!("{e:#}"));
        }
        let (root, ph, b2, l2) = (r.root.clone(), self.cfg.home.clone(), branch.to_owned(), lane.to_owned());
        let out = tokio::task::spawn_blocking(move || -> Result<Result<String, Vec<String>>> { actions::land_local(&open_repo(&root, &ph)?, &b2, &l2) }).await;
        match out {
            Ok(Ok(Ok(_))) => {
                self.landed_by_hand(&r.root, branch, lane);
                serde_json::json!({ "to": lane, "ok": true })
            }
            Ok(Ok(Err(_))) => {
                let session = match self.closing_session(r, ids, "", Some(lane), &[branch.to_owned()], Closing::Done { went: &[] }).await {
                    Ok(v) => v,
                    Err(e) => return fail(format!("{e:#}")),
                };
                if merged_in(r, branch, lane) {
                    self.landed_by_hand(&r.root, branch, lane);
                    serde_json::json!({ "to": lane, "ok": true, "session": session })
                } else {
                    serde_json::json!({ "to": lane, "ok": false, "error": format!("{branch} conflicts with {lane} and was not resolved"), "session": session })
                }
            }
            Ok(Err(e)) => fail(format!("{e:#}")),
            Err(e) => fail(e.to_string()),
        }
    }

    /// The closing session itself: waits for it; its `run`, `ok`, `summary` and `cost_usd`.
    async fn closing_session(self: &Arc<Self>, r: &Repo, ids: &[u32], instructions: &str, into: Option<&str>, conflicted: &[String], step: Closing<'_>) -> Result<Value> {
        let cwd = match into {
            Some(t) if !r.flow.flow.is_trunk(t) => {
                actions::ensure_worktree(r, t).unwrap_or_else(|_| r.root.clone())
            }
            _ => r.root.clone(),
        };
        let choice = self.side_choice(&r.root)?;
        let gate = matches!(step, Closing::Gate { .. }) && !instructions.trim().is_empty();
        let mut tools: Vec<String> = RUN_BASE_TOOLS.iter().map(|s| s.to_string()).collect();
        tools.extend(r.flow.run.allow.iter().cloned());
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
        let side = Side {
            kind: SessionKind::Finish,
            repo: r.root.clone(),
            cwd,
            card: 0,
            card_title: if gate { "Before concluding" } else { "When it is all done" }.into(),
            parent: None,
            account: choice
                .as_ref()
                .map(|c| c.account.clone())
                .unwrap_or_else(|| accounts::DEFAULT_ACCOUNT.into()),
            config_dir: choice.as_ref().and_then(|c| c.config_dir.clone()),
            model: None,
            args,
            prompt: pit_core::report::finish_prompt(r, ids, instructions, into, conflicted, step),
            limit: if gate { GATE_LIMIT } else { FINISH_LIMIT },
            board: false,
            images: Vec::new(),
            resume: false,
            fork: None,
        };
        let id_hint = now_secs();
        let out = self.side_session(side).await;
        // The session's id: the newest finish session of this repository.
        let run = self
            .sessions(Some(&r.root))?
            .into_iter()
            .find(|m| m.kind == SessionKind::Finish && m.started_at >= id_hint)
            .map(|m| m.id);
        Ok(match out {
            Ok(line) => {
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                serde_json::json!({
                    "run": run,
                    "ok": !v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                    "summary": v.get("result").and_then(Value::as_str),
                    "cost_usd": v.get("total_cost_usd").and_then(Value::as_f64),
                })
            }
            Err(e) => serde_json::json!({ "run": run, "ok": false, "summary": format!("{e:#}") }),
        })
    }

    /// `branch` goes to `stage` through the merge queue (fetch, merge, push), waited for.
    async fn ship_and_wait(&self, root: &Path, branch: &str, stage: &str) -> Value {
        use pit_core::queue::JobState;
        let fail = |e: String| serde_json::json!({ "to": stage, "ok": false, "error": e });
        if pit_core::queue::paused(&self.cfg.home) {
            return fail("the merge queue is paused: resume it in Lanes, then conclude again".into());
        }
        let job = match self.enqueue(root, branch, Some(stage)) {
            Ok(j) => j,
            Err(e) => return fail(format!("{e:#}")),
        };
        // Shipping runs the flow's ship check, which can take a while.
        for _ in 0..(60 * 60) {
            let now = self.queue.lock().unwrap().iter().find(|j| j.id == job.id).cloned();
            match now {
                Some(j) if j.state.is_open() => {}
                Some(j) => {
                    return match j.state {
                        JobState::Done => serde_json::json!({ "to": stage, "ok": true, "merge_sha": j.merge_sha }),
                        JobState::Conflict => fail(format!("{branch} conflicts with {stage} in {}", j.conflicts.join(", "))),
                        JobState::Failed => fail(j.error.unwrap_or_else(|| "shipping failed".into())),
                        _ => fail(format!("{branch} was taken out of the merge queue")),
                    };
                }
                None => return fail(format!("{branch} is no longer in the merge queue")),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        fail(format!("{branch} is still shipping to {stage}: see Lanes"))
    }

    /// Before concluding merges into `target` by hand, the queue leaves it alone: the jobs of
    /// those branches waiting in line come out of it, and one landing there now is waited for.
    async fn hold_line(&self, root: &Path, target: &str, branches: &[String]) -> Result<()> {
        use pit_core::queue::JobState;
        for _ in 0..240 {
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

    /// Whether a card on `branch` is being worked right now: its lane is not merged mid-work.
    fn lane_at_work(&self, root: &Path, branch: &str) -> bool {
        let Ok(r) = self.repo(root) else { return false };
        let Ok((all, _)) = cards::list(&r) else { return false };
        let ids: Vec<u32> = all.iter().filter(|c| c.lane.as_deref() == Some(branch)).map(|c| c.id).collect();
        self.live().values().any(|l| l.meta.repo == root && l.meta.kind == SessionKind::Run && ids.contains(&l.meta.card))
    }

    /// `branch` got into `target` outside the queue: its card is Landed, and a job of it that
    /// stopped on a conflict or failed reads as done.
    fn landed_by_hand(&self, root: &Path, branch: &str, target: &str) {
        use pit_core::queue::JobState;
        let _ = pit_core::queue::move_card(root, &home_dir(), &self.cfg.home, branch, target);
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

/// Whether all of `branch` (a local branch, or a remote one as `origin/dev`) is in local `target`.
fn merged_in(r: &Repo, branch: &str, target: &str) -> bool {
    r.git
        .raw(&["merge-base", "--is-ancestor", branch, &format!("refs/heads/{target}")])
        .is_ok_and(|(code, _, _)| code == 0)
}
