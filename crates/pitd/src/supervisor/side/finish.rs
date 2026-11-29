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
    pub async fn finish(
        self: &Arc<Self>,
        repo: PathBuf,
        ids: Vec<u32>,
        instructions: String,
        into: Option<String>,
        merge: Vec<String>,
    ) -> Result<Value> {
        let r = self.repo(&repo)?;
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
        if instructions.trim().is_empty() && conflicted.is_empty() {
            return Ok(serde_json::json!({ "run": null, "ok": true, "summary": null, "merged": merged, "left": left }));
        }
        let cwd = match into.as_deref() {
            Some(t) if !r.flow.flow.is_trunk(t) => {
                actions::ensure_worktree(&r, t).unwrap_or_else(|_| r.root.clone())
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
            prompt: pit_core::report::finish_prompt(&r, &ids, &instructions, into.as_deref(), &conflicted),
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
        // What the session merged is checked in git, not taken from its words.
        if let Some(t) = into.as_deref() {
            for b in conflicted {
                let r = self.repo(&repo)?;
                if merged_in(&r, &b, t) {
                    self.landed_by_hand(&r.root, &b, t);
                    merged.push(b);
                } else {
                    left.push(b);
                }
            }
        }
        Ok(match out {
            Ok(line) => {
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                serde_json::json!({
                    "run": run,
                    "ok": !v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                    "summary": v.get("result").and_then(Value::as_str),
                    "cost_usd": v.get("total_cost_usd").and_then(Value::as_f64),
                    "merged": merged,
                    "left": left,
                })
            }
            Err(e) => serde_json::json!({ "run": run, "ok": false, "summary": format!("{e:#}"), "merged": merged, "left": left }),
        })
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

/// Whether all of `branch` is in `target` (local branches).
fn merged_in(r: &Repo, branch: &str, target: &str) -> bool {
    r.git
        .raw(&["merge-base", "--is-ancestor", &format!("refs/heads/{branch}"), &format!("refs/heads/{target}")])
        .is_ok_and(|(code, _, _)| code == 0)
}
