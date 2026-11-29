//! Run all's last step: what the person asked for once the whole batch is done.

use super::*;
use crate::supervisor::open_repo;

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
    /// `ship`: a stage (dev, main) that `into` then goes to through the merge queue, as shipping it
    /// from Lanes does. What of it conflicts with the stage is resolved by the session in `into`
    /// first (it merges the stage's remote branch there), and nothing ships when a branch was left
    /// out, the session failed, or it said the branch is not ready. The answer's `shipped` says how.
    pub async fn finish(
        self: &Arc<Self>,
        repo: PathBuf,
        ids: Vec<u32>,
        instructions: String,
        into: Option<String>,
        merge: Vec<String>,
        ship: Option<String>,
    ) -> Result<Value> {
        let r = self.repo(&repo)?;
        if let Some(s) = ship.as_deref() {
            if !r.flow.flow.is_trunk(s) {
                bail!("{s} is not a stage of this flow");
            }
            if into.as_deref().is_none_or(|t| r.flow.flow.is_trunk(t)) {
                bail!("there is no lane to ship to {s}");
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
        // A stage takes the branch by the queue: what of it conflicts there is resolved here first.
        let mut upstream: Option<String> = None;
        if let (Some(s), Some(t), true) = (ship.as_deref(), into.as_deref(), left.is_empty()) {
            let (root, ph, t2, s2) = (r.root.clone(), self.cfg.home.clone(), t.to_owned(), s.to_owned());
            let plan = tokio::task::spawn_blocking(move || actions::plan_ship(&open_repo(&root, &ph)?, &t2, Some(&s2), true)).await??;
            if plan.dirty > 0 {
                bail!("{t} has {} uncommitted change(s) in its worktree: commit or stash them, then conclude again", plan.dirty);
            }
            if plan.already.is_none() && !plan.conflicts.is_empty() {
                let up = format!("{}/{s}", r.flow.flow.remote);
                conflicted.push(up.clone());
                upstream = Some(up);
            }
        }
        let mut out = serde_json::json!({ "run": null, "ok": true, "summary": null });
        if !instructions.trim().is_empty() || !conflicted.is_empty() {
            out = self.closing_session(&r, &ids, &instructions, into.as_deref(), &conflicted, ship.as_deref()).await?;
        }
        // What the session merged is checked in git, not taken from its words.
        if let Some(t) = into.as_deref() {
            for b in std::mem::take(&mut conflicted) {
                if !merged_in(&r, &b, t) {
                    left.push(b);
                } else if upstream.as_ref() != Some(&b) {
                    self.landed_by_hand(&r.root, &b, t);
                    merged.push(b);
                }
            }
        }
        if let (Some(s), Some(t)) = (ship.as_deref(), into.as_deref()) {
            let held = out["summary"].as_str().and_then(|x| x.trim().lines().last()).is_some_and(|l| l.trim().trim_matches('`') == pit_core::report::NOT_READY);
            out["shipped"] = if !left.is_empty() {
                serde_json::json!({ "to": s, "ok": false, "error": format!("{} did not get into {t}", left.join(", ")) })
            } else if !out["ok"].as_bool().unwrap_or(false) {
                serde_json::json!({ "to": s, "ok": false, "error": "the closing session did not finish" })
            } else if held {
                serde_json::json!({ "to": s, "ok": false, "error": format!("the closing session found {t} not ready for {s}") })
            } else {
                self.ship_and_wait(&r.root, t, s).await
            };
        }
        out["merged"] = serde_json::json!(merged);
        out["left"] = serde_json::json!(left);
        Ok(out)
    }

    /// The closing session itself: waits for it; its `run`, `ok`, `summary` and `cost_usd`.
    async fn closing_session(self: &Arc<Self>, r: &Repo, ids: &[u32], instructions: &str, into: Option<&str>, conflicted: &[String], ship: Option<&str>) -> Result<Value> {
        let cwd = match into {
            Some(t) if !r.flow.flow.is_trunk(t) => {
                actions::ensure_worktree(r, t).unwrap_or_else(|_| r.root.clone())
            }
            _ => r.root.clone(),
        };
        let choice = self.side_choice(&r.root)?;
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
            FINISH_MAX_TURNS.into(),
        ];
        let side = Side {
            kind: SessionKind::Finish,
            repo: r.root.clone(),
            cwd,
            card: 0,
            card_title: "When it is all done".into(),
            parent: None,
            account: choice
                .as_ref()
                .map(|c| c.account.clone())
                .unwrap_or_else(|| accounts::DEFAULT_ACCOUNT.into()),
            config_dir: choice.as_ref().and_then(|c| c.config_dir.clone()),
            model: None,
            args,
            prompt: pit_core::report::finish_prompt(r, ids, instructions, into, conflicted, ship),
            limit: FINISH_LIMIT,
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
