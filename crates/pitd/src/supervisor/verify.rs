//! Checking finished work: the repository's proofs and the judge, side by side.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use pit_core::Repo;
use pit_core::accounts::{self, Routing};
use pit_core::cards::{self, CardState};
use pit_core::time::now_secs;
use pit_core::runs::{RunEvent, RunMeta, RunState, SessionKind};

use super::card::set_card_state;
use super::launch::{mode_for, read_only_args};
use super::side::Side;
use super::Supervisor;

/// The most of a lane's diff the judge is given, in bytes.
const DIFF_BUDGET: usize = 200_000;
/// What the judge may use: read and search the code, and look at the diff and the history.
const JUDGE_TOOLS: &str = "Read,Grep,Glob,Bash(git diff:*),Bash(git log:*),Bash(git show:*)";
/// Turns the judge may take.
const JUDGE_MAX_TURNS: &str = "30";
/// How long the judge may take.
const JUDGE_LIMIT: Duration = Duration::from_secs(20 * 60);
/// Why a judge has no verdict when a check failed while it read.
const CHECK_FAILED: &str = "it stopped because a check failed";

impl Supervisor {
    /// Proofs and the judge, side by side, on the run's lane. The run stays live (state `verifying`) meanwhile,
    /// so everyone following it sees each step. Failures here are recorded, never fatal.
    pub(super) async fn verify(self: &Arc<Self>, id: &str, card: u32) {
        let meta = match self.get(id) {
            Ok(m) => m,
            Err(_) => return,
        };
        let home = self.cfg.home.clone();
        let Ok(r) = super::open_repo(&meta.repo, &home) else {
            return;
        };
        let cfg = r.flow.verify.clone();
        if cfg.commands.is_empty() && !cfg.judge {
            return;
        }
        self.update(id, |m| m.state = RunState::Verifying);
        let _ = set_card_state(&meta, CardState::Verifying, &home);
        let mut v = pit_core::verify::Verification {
            run: id.to_owned(),
            started_at: now_secs(),
            no_commands: cfg.commands.is_empty(),
            max_rounds: super::autopilot::rounds(&r, card),
            ..Default::default()
        };

        // Side by side: the wait is the longer of the two, not their sum. A check that fails ends
        // the judge, whose word would only add to a round of fixes that is due anyway.
        let (failed, failing) = tokio::sync::watch::channel(false);
        let checks = async {
            let proofs = self.checks(id, &meta.worktree, &cfg.commands, &failed).await;
            // Its agent and its checks are done: only the judge reads, which takes no agent's place.
            if cfg.judge && !*failed.borrow() {
                self.update(id, |m| m.judging = true);
                self.room.notify_waiters();
                self.wake_batches();
            }
            proofs
        };
        let judging = async {
            if !cfg.judge || self.stop_requested(id) {
                return None;
            }
            let model = cfg.judge_model.clone();
            self.emit(
                id,
                RunEvent::Note {
                    text: format!(
                        "The judge reads the diff ({}), in a session of its own.",
                        model.as_deref().unwrap_or("default model")
                    ),
                },
            );
            Some(self.judge(&meta, &r, &cfg.commands, model, failing).await)
        };
        let (proofs, judge) = tokio::join!(checks, judging);
        v.proofs = proofs;
        if !v.proofs.is_empty() {
            let ok = v.proofs_ok();
            self.update(id, move |m| m.proofs_ok = Some(ok));
        }

        if let Some(judge) = judge {
            if let Some(j) = &judge.judgement {
                let (verdict, summary, n) = (j.verdict, j.summary.clone(), j.findings.len());
                self.update(id, move |m| m.verdict = Some(verdict));
                self.emit(
                    id,
                    RunEvent::Judged {
                        verdict,
                        summary,
                        findings: n,
                    },
                );
            } else if let Some(e) = &judge.error {
                self.emit(
                    id,
                    RunEvent::Note {
                        text: if e == CHECK_FAILED { "A check failed, so the judge stopped: it reads the work once the checks pass.".into() } else { format!("The judge could not finish: {e}") },
                    },
                );
            }
            let mut judge = judge;
            if let Some(j) = judge.judgement.clone().filter(|j| j.verdict == pit_core::verify::Verdict::Changes) {
                judge.decisions = self.judge_calls(id, &j).await;
            }
            v.judge = Some(judge);
            self.update(id, |m| m.judging = false);
        }
        v.ended_at = Some(now_secs());
        let _ = fs::write(
            self.dir(id).join("verify.json"),
            serde_json::to_string_pretty(&v).unwrap_or_default(),
        );
    }

    /// The repository's checks, one after the other, once the worktree's setup has ended. The
    /// first that fails is told to `failed` at once; the rest still run, so a fix round hears of
    /// every one.
    async fn checks(self: &Arc<Self>, id: &str, worktree: &Path, commands: &[String], failed: &tokio::sync::watch::Sender<bool>) -> Vec<pit_core::verify::Proof> {
        let mut out = Vec::new();
        if commands.is_empty() {
            return out;
        }
        self.setup_wait(id).await;
        for cmd in commands {
            if self.stop_requested(id) {
                break;
            }
            let (wt, c, me, rid) = (worktree.to_owned(), cmd.clone(), Arc::clone(self), id.to_owned());
            let proof = tokio::task::spawn_blocking(move || {
                let stopped = || me.stop_requested(&rid);
                let note = |text: String| me.emit(&rid, RunEvent::Note { text });
                let _turn = me.heavy.turn(&|| me.perf.slack(), &stopped, || note(format!("Waiting its turn to check: {c}")))?;
                note(format!("Checking: {c}"));
                Some(pit_core::verify::run_proof(&wt, &c, &stopped))
            })
            .await
            .unwrap_or_else(|e| Some(pit_core::verify::Proof { command: cmd.clone(), ok: false, code: None, duration_ms: 0, tail: e.to_string() }));
            // Stopped while it waited its turn.
            let Some(proof) = proof else { break };
            self.emit(id, RunEvent::Proof { command: proof.command.clone(), ok: proof.ok, duration_ms: proof.duration_ms });
            if !proof.ok {
                failed.send_replace(true);
            }
            out.push(proof);
        }
        out
    }

    /// The judge's questions, put to you as the run's own are (Presence): asked while you are
    /// here, taken with its recommendation while you are away or when no answer comes in time,
    /// and left open when costly to undo. The run is still live (verifying) meanwhile.
    async fn judge_calls(&self, id: &str, j: &pit_core::verify::Judgement) -> Vec<pit_core::verify::JudgeDecision> {
        use super::consult::Settled;
        let mut out = Vec::new();
        for f in j.findings.iter().filter(|f| f.asks()) {
            if self.stop_requested(id) {
                break;
            }
            let question = f.question.as_deref().unwrap_or_default().trim().to_owned();
            let at = match (&f.file, f.line) {
                (Some(file), Some(l)) => format!(" ({file}:{l})"),
                (Some(file), None) => format!(" ({file})"),
                _ => String::new(),
            };
            let q = cards::NewQuestion {
                text: question.clone(),
                options: f.options.clone(),
                recommended: f.recommended,
                context: Some(format!("The judge, on the diff{at}: {}", f.text.trim())),
                ..Default::default()
            };
            let (answer, auto) = match self.settle_call(id, q.clone(), f.costly).await.1 {
                Settled::Answered(a) => (Some(a), false),
                Settled::Taken(a) => (Some(a), true),
                Settled::Open => {
                    // Asked away, it never reached the card (a run's agent would put it in its
                    // handoff): it waits there for you.
                    if let Ok(m) = self.get(id)
                        && let Ok(r) = self.repo(&m.repo)
                        && !cards::get(&r, m.card).is_ok_and(|c| c.questions.iter().any(|x| x.is_open() && x.run.as_deref() == Some(id) && x.text.trim() == question))
                    {
                        let _ = cards::ask_live(&r, m.card, q, id);
                    }
                    (None, false)
                }
                Settled::Not => break,
            };
            out.push(pit_core::verify::JudgeDecision { question, answer, auto });
        }
        out
    }

    /// The judge: a fresh Claude Code session, read-only, on the same account as the run. It gets
    /// the spec, the decisions and the diff; nothing the working agent said.
    async fn judge(
        self: &Arc<Self>,
        meta: &RunMeta,
        r: &Repo,
        checks: &[String],
        model: Option<String>,
        mut failing: tokio::sync::watch::Receiver<bool>,
    ) -> pit_core::verify::JudgeRun {
        let mut out = pit_core::verify::JudgeRun {
            model: model.clone(),
            ..Default::default()
        };
        let prompt = (|| -> Result<String> {
            let mut group = Vec::new();
            // One that got stuck is not in what lands.
            for id in meta.cards().filter(|c| meta.status_of(*c) != Some("blocked")) {
                group.push(cards::get(r, id)?);
            }
            let c = group.first().context("no card to judge")?;
            // A round of fixes: only the fix, against what was found, when it stands apart.
            let earlier = meta
                .resumed_from
                .as_deref()
                .filter(|_| meta.fix)
                .and_then(|p| super::autopilot::read_verification(&self.dir(p)))
                .and_then(|v| v.judge)
                .and_then(|j| j.judgement);
            let fix = match (&earlier, meta.base_sha.as_deref()) {
                (Some(_), Some(base)) => pit_core::verify::fix_diff(r, &meta.branch, &meta.related, DIFF_BUDGET, base)?,
                _ => None,
            };
            let earlier = earlier.filter(|_| fix.is_some());
            let diff = match fix {
                Some(d) => d,
                None => pit_core::verify::project_diff(r, &meta.branch, &meta.related, DIFF_BUDGET)?,
            };
            let (d, kept, total) = cards::decisions_for(r, c, cards::DECISIONS_BUDGET);
            let decisions = if kept < total { format!("The {kept} of the project's {total} decisions nearest this card (the decisions tool finds the others).\n\n{d}") } else { d };
            Ok(pit_core::verify::judge_prompt(
                &group, &decisions, &diff, checks, earlier.as_ref(),
            ))
        })();
        let prompt = match prompt {
            Ok(p) => p,
            Err(e) => {
                out.error = Some(format!("{e:#}"));
                return out;
            }
        };
        let routing = Routing::load(&self.cfg.home).ok();
        // The judge is Claude Code, on the run's account; on the repository's when another agent
        // did the work.
        let judge = match meta.engine() {
            pit_core::engine::Agent::Claude => meta.account.clone(),
            _ => self.side_choice(&meta.repo).ok().flatten().map_or_else(|| accounts::DEFAULT_ACCOUNT.into(), |c| c.account),
        };
        let account = routing
            .as_ref()
            .and_then(|rt| rt.account(&judge).cloned());
        let mut args: Vec<String> = read_only_args(&mode_for(&meta.repo));
        args.extend([
            "--allowedTools".into(),
            JUDGE_TOOLS.into(),
            "--max-turns".into(),
            JUDGE_MAX_TURNS.into(),
        ]);
        for l in &meta.related {
            args.extend([
                "--add-dir".into(),
                l.worktree.to_string_lossy().into_owned(),
            ]);
        }
        args.extend([
            "--append-system-prompt".into(),
            pit_core::verify::JUDGE_RULES.into(),
            "--json-schema".into(),
            pit_core::verify::verdict_schema().to_string(),
        ]);
        if let Some(m) = &model {
            args.extend(["--model".into(), m.clone()]);
        }
        if let Some(helper) = account.and_then(|a| a.api_key_helper) {
            args.extend([
                "--settings".into(),
                serde_json::json!({ "apiKeyHelper": helper }).to_string(),
            ]);
        }
        let side = Side {
            kind: SessionKind::Judge,
            yours: false,
            repo: meta.repo.clone(),
            cwd: meta.worktree.clone(),
            card: meta.card,
            card_title: meta.card_title.clone(),
            parent: Some(meta.id.clone()),
            config_dir: accounts::profile_dir(&judge, &self.cfg.home),
            account: judge,
            model: model.clone(),
            args,
            prompt,
            limit: JUDGE_LIMIT,
            board: false,
            images: Vec::new(),
            resume: false,
            fork: None,
        };
        let session = match self.open_side(&side) {
            Ok(s) => s,
            Err(e) => {
                out.error = Some(format!("the judge {e:#}"));
                return out;
            }
        };
        let read = self.drive_side(session.clone(), side);
        tokio::pin!(read);
        let ended = tokio::select! {
            r = &mut read => r,
            // The value it hands back is let go of here: it may not be held while the judge ends.
            _ = async { drop(failing.wait_for(|f| *f).await) } => {
                let _ = self.stop(&session);
                let _ = read.await;
                out.error = Some(CHECK_FAILED.into());
                return out;
            }
        };
        match ended {
            Ok(stdout) => match pit_core::verify::read_judge(&stdout) {
                Ok((j, cost, dur)) => {
                    out.judgement = Some(j);
                    out.cost_usd = cost;
                    out.duration_ms = dur;
                }
                Err(e) => out.error = Some(format!("{e:#}")),
            },
            Err(e) => out.error = Some(format!("the judge {e:#}")),
        }
        out
    }
}

/// What a fix round is asked to fix: the failing proofs' tails and the judge's findings, each of
/// the judge's questions with how it was decided (on the card, when you answered it afterwards).
pub(super) fn fix_request(dir: &Path, card: Option<&cards::Card>) -> String {
    let Ok(v) = fs::read_to_string(dir.join("verify.json"))
        .map_err(anyhow::Error::from)
        .and_then(|t| Ok(serde_json::from_str::<pit_core::verify::Verification>(&t)?))
    else {
        return "The checks or the judge found problems; look at the diff again and fix what is wrong.".into();
    };
    let mut out = String::new();
    for p in v.proofs.iter().filter(|p| !p.ok) {
        out.push_str(&format!(
            "- `{}` fails:\n```\n{}\n```\n",
            p.command,
            p.tail.trim()
        ));
    }
    if let Some(j) = v.judge.as_ref().and_then(|j| j.judgement.as_ref()) {
        if !j.findings.is_empty() || j.verdict == pit_core::verify::Verdict::Changes {
            out.push_str(&format!("The reviewer says: {}\n", j.summary.trim()));
        }
        let decisions = v.judge.as_ref().map(|j| j.decisions.as_slice()).unwrap_or_default();
        for f in &j.findings {
            let at = match (&f.file, f.line) {
                (Some(file), Some(l)) => format!(" ({file}:{l})"),
                (Some(file), None) => format!(" ({file})"),
                _ => String::new(),
            };
            out.push_str(&format!("- [{}]{at} {}\n", f.severity, f.text.trim()));
            if !f.asks() {
                continue;
            }
            let question = f.question.as_deref().unwrap_or_default().trim();
            let d = decisions.iter().find(|d| d.question == question);
            let on_card = || card?.questions.iter().rev().find(|q| q.text.trim() == question).and_then(|q| q.answer.clone());
            match d.and_then(|d| d.answer.clone().map(|a| (a, d.auto))).or_else(|| on_card().map(|a| (a, false))) {
                Some((a, false)) => out.push_str(&format!("  Asked \"{question}\": the person chose \"{a}\". Do that.\n")),
                Some((a, true)) => out.push_str(&format!("  Asked \"{question}\": taken for the person with the recommendation, \"{a}\" (written on the card). Do that.\n")),
                None => out.push_str(&format!("  Asked \"{question}\": not decided yet; leave this point as it is.\n")),
            }
        }
    }
    if out.is_empty() {
        "The checks or the judge found problems; look at the diff again and fix what is wrong."
            .into()
    } else {
        out
    }
}
