//! Runs, through the daemon: agent sessions, their timelines and live events, Performance, the
//! merge queue and reports.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use pit_core::cards::CardOut;
use pit_core::default_homes;
use pit_core::protocol::{Changed, ReviewAction, StartArgs};
use pit_core::runs::{self, RunEvent, RunMeta};
use serde::Serialize;
use tauri::{Emitter, Manager};

use crate::daemon::{daemon, running};
use crate::{CmdResult, blocking, open};

/// The sessions recorded on disk that `keep` keeps, newest first: what there is with no daemon up.
fn runs_on_disk(keep: impl Fn(&RunMeta) -> bool) -> Vec<RunMeta> {
    let mut all = runs::records(&default_homes().1, keep);
    all.sort_by_key(|m| std::cmp::Reverse(m.started_at));
    all
}

#[tauri::command]
pub(crate) async fn runs_list(path: String) -> CmdResult<Vec<RunMeta>> {
    blocking(move || {
        let root = open(&path)?.root;
        // No daemon yet means no runs yet: read the records on disk instead of starting one.
        match running() {
            Some(mut c) => c.list(Some(&root)),
            None => Ok(runs_on_disk(|m| m.repo == root && m.kind == runs::SessionKind::Run)),
        }
    })
    .await
}

/// Every agent session of the repository, newest first: runs, Run all's analyses and judges.
#[tauri::command]
pub(crate) async fn sessions_list(path: String) -> CmdResult<Vec<RunMeta>> {
    blocking(move || {
        let root = open(&path)?.root;
        match running() {
            Some(mut c) => c.sessions(Some(&root)),
            None => Ok(runs_on_disk(|m| m.repo == root)),
        }
    })
    .await
}

// The frontend sends these as named arguments; a struct would change what it sends.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn run_start(path: String, card: u32, allow_api_key: Option<bool>, into: Option<String>, direct: Option<bool>, instructions: Option<String>, autopilot: Option<bool>, fresh: Option<bool>) -> CmdResult<RunMeta> {
    blocking(move || {
        let root = open(&path)?.root;
        let args = StartArgs {
            repo: root,
            card,
            allow_api_key: allow_api_key.unwrap_or(false),
            no_brief: false,
            into,
            direct: direct.unwrap_or(false),
            instructions,
            autopilot: autopilot.unwrap_or(false),
            fresh: fresh.unwrap_or(false),
        };
        daemon()?.start(args)
    })
    .await
}

#[tauri::command]
pub(crate) async fn run_resume(run: String, message: Option<String>) -> CmdResult<RunMeta> {
    blocking(move || daemon()?.resume(&run, message)).await
}

#[tauri::command]
pub(crate) async fn run_say(run: String, text: String) -> CmdResult<()> {
    blocking(move || daemon()?.say(&run, text)).await
}

/// A question for a card's run, answered on the side by a copy of its conversation; the run
/// never reads it. Returns the aside's id.
#[tauri::command]
pub(crate) async fn run_aside(run: String, text: String) -> CmdResult<String> {
    blocking(move || daemon()?.aside(&run, text)).await
}

/// `/model` and `/effort` for a live session.
#[tauri::command]
pub(crate) async fn run_tune(run: String, model: Option<String>, effort: Option<String>) -> CmdResult<()> {
    blocking(move || daemon()?.tune(&run, model, effort)).await
}

/// Answers what a run is waiting on: once, run, always or deny (with a reason the agent reads).
#[tauri::command]
pub(crate) async fn run_decide(run: String, approval: Option<String>, decision: String, message: Option<String>) -> CmdResult<()> {
    blocking(move || daemon()?.decide(&run, approval, runs::Decision::parse(&decision)?, message).map(drop)).await
}

#[tauri::command]
pub(crate) async fn run_stop(run: String) -> CmdResult<()> {
    blocking(move || daemon()?.stop(&run)).await
}

/// Performance: the Mac, the agents' share of it, the mode and what the governor did.
#[tauri::command]
pub(crate) async fn perf() -> CmdResult<serde_json::Value> {
    blocking(|| daemon()?.perf()).await
}

/// Changes Performance's settings (mode, auto, away_minutes, light_agents, light_background).
#[tauri::command]
pub(crate) async fn perf_set(config: serde_json::Value) -> CmdResult<serde_json::Value> {
    blocking(move || daemon()?.perf_set(config)).await
}

/// Presence: whether runs ask you their calls (Here) or go with their recommendation (Away).
#[tauri::command]
pub(crate) async fn presence() -> CmdResult<serde_json::Value> {
    blocking(|| daemon()?.presence()).await
}

/// Changes Presence's settings (mode, auto, wait_minutes, per_run).
#[tauri::command]
pub(crate) async fn presence_set(config: serde_json::Value) -> CmdResult<serde_json::Value> {
    blocking(move || daemon()?.presence_set(config)).await
}

/// Pauses or resumes one session by hand.
#[tauri::command]
pub(crate) async fn perf_hold(run: String, hold: bool) -> CmdResult<Changed> {
    blocking(move || daemon()?.perf_hold(&run, hold)).await
}

/// Stop all: every agent session the daemon runs, and the analyses waiting for a slot.
#[tauri::command]
pub(crate) async fn runs_stop_all() -> CmdResult<usize> {
    blocking(move || {
        // No daemon, nothing running.
        let Some(mut c) = running() else { return Ok(0) };
        c.stop_all()
    })
    .await
}

/// Stops Run all's analyses (and the ones waiting for a slot); runs keep going.
#[tauri::command]
pub(crate) async fn runs_stop_analyses() -> CmdResult<usize> {
    blocking(move || {
        let Some(mut c) = running() else { return Ok(0) };
        c.stop_analyses()
    })
    .await
}

/// A Run all into `into` begins: it joins that branch's open delivery, or starts one.
#[tauri::command]
pub(crate) async fn delivery_begin(path: String, into: String, direct: bool, instructions: String, cards: Vec<u32>) -> CmdResult<pit_core::report::Report> {
    blocking(move || pit_core::delivery::begin(&open(&path)?, &default_homes().1, &into, direct, &instructions, &cards)).await
}

/// A Run all of delivery `id` is over: what it took joins the report.
#[tauri::command]
pub(crate) async fn delivery_end_round(path: String, id: String, cards: Vec<u32>) -> CmdResult<pit_core::report::Report> {
    blocking(move || pit_core::delivery::end_round(&open(&path)?, &default_homes().1, &id, &cards)).await
}

/// What concluding delivery `id` into `targets` takes: the cards' lanes that join its branch,
/// then the targets that branch goes into, in order.
#[tauri::command]
pub(crate) async fn delivery_pending(path: String, id: String, targets: Vec<String>) -> CmdResult<pit_core::delivery::Conclusion> {
    blocking(move || pit_core::delivery::conclusion(&open(&path)?, &default_homes().1, &id, &targets)).await
}

/// Concludes delivery `id` (waits). With `merge`, the cards' lanes still pending join its branch
/// on this machine (Claude resolves what conflicts there, with the stages among `targets` too),
/// then Claude does `before` until it passes, then the branch goes into each of `targets`, in
/// order: a stage (dev, main) through the merge queue, a lane by a merge here. `instructions` run
/// last. Anything that did not get in, or did not pass, keeps the delivery open and says why.
#[tauri::command]
pub(crate) async fn delivery_close(path: String, id: String, targets: Vec<String>, merge: bool, before: String, instructions: String) -> CmdResult<pit_core::report::Report> {
    blocking(move || {
        let repo = open(&path)?;
        let home = default_homes().1;
        let r = pit_core::report::get(&home, &id)?;
        let own = r.into.clone().ok_or_else(|| anyhow::anyhow!("this delivery has no branch"))?;
        let plan = if merge { pit_core::delivery::conclusion(&repo, &home, &id, &targets)? } else { Default::default() };
        let lanes: Vec<String> = plan.lanes.into_iter().map(|p| p.branch).collect();
        let to = plan.to;
        let gate = before.trim().to_owned();
        let done = if !lanes.is_empty() || !to.is_empty() || !gate.is_empty() || !instructions.trim().is_empty() {
            let cards = pit_core::delivery::cards_of(&home, &id)?;
            let v = daemon()?.finish(&repo.root, cards, instructions, Some(own.clone()), lanes, gate.clone(), to.clone())?;
            let list = |k: &str| -> Vec<String> { serde_json::from_value(v[k].clone()).unwrap_or_default() };
            let why = v["summary"].as_str().map(|s| format!("\n\n{s}")).unwrap_or_default();
            let went: Vec<&serde_json::Value> = v["went"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
            let f = pit_core::report::Finish {
                run: v["run"].as_str().map(str::to_owned),
                ok: v["ok"].as_bool().unwrap_or(false),
                summary: v["summary"].as_str().map(str::to_owned),
                cost_usd: v["cost_usd"].as_f64(),
                merged: list("merged"),
                left: list("left"),
                shipped: went.iter().filter(|w| w["ok"].as_bool() == Some(true)).filter_map(|w| w["to"].as_str().map(str::to_owned)).collect(),
                before: Some(gate).filter(|g| !g.is_empty()),
            };
            if !f.left.is_empty() {
                anyhow::bail!("{} did not get into {own}, so the delivery stays open. Resolve it and conclude again.{why}", f.left.join(", "));
            }
            if let Some(h) = v["held"].as_str() {
                let none = if to.is_empty() { String::new() } else { format!(" Nothing went into {}.", to.join(", ")) };
                anyhow::bail!("{h}, so the delivery stays open.{none} Deal with it and conclude again.{why}");
            }
            if let Some(w) = went.iter().find(|w| w["ok"].as_bool() != Some(true)) {
                let s = w["to"].as_str().unwrap_or("?");
                let e = w["error"].as_str().unwrap_or("it did not get there");
                let got = if f.shipped.is_empty() { String::new() } else { format!(" It is in {} already.", f.shipped.join(", ")) };
                anyhow::bail!("{own} did not go into {s}: {e}.{got} The delivery stays open; conclude again once that is dealt with.{why}");
            }
            Some(f)
        } else {
            None
        };
        pit_core::delivery::close(&repo, &home, &id, done)
    })
    .await
}

#[tauri::command]
pub(crate) async fn delivery_reopen(path: String, id: String) -> CmdResult<pit_core::report::Report> {
    blocking(move || pit_core::delivery::reopen(&open(&path)?, &default_homes().1, &id)).await
}

#[tauri::command]
pub(crate) async fn reports_list(path: String) -> CmdResult<Vec<pit_core::report::Report>> {
    blocking(move || Ok(pit_core::delivery::list(&open(&path)?, &default_homes().1))).await
}

/// Claude's short reading of a report, written on it; returns the report.
#[tauri::command]
pub(crate) async fn report_digest(path: String, id: String) -> CmdResult<pit_core::report::Report> {
    blocking(move || {
        let root = open(&path)?.root;
        daemon()?.report_digest(&root, &id)
    })
    .await
}

/// Claude's outline of a report (cards by application, screenshots titled); returns the report.
#[tauri::command]
pub(crate) async fn report_outline(path: String, id: String) -> CmdResult<pit_core::report::Report> {
    blocking(move || {
        let root = open(&path)?.root;
        daemon()?.report_outline(&root, &id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn report_delete(id: String) -> CmdResult<()> {
    blocking(move || pit_core::report::delete(&default_homes().1, &id)).await
}

/// A report's suggestion becomes a card in the backlog.
#[tauri::command]
pub(crate) async fn report_suggest_card(path: String, id: String, index: usize) -> CmdResult<CardOut> {
    blocking(move || Ok(pit_core::report::suggest_card(&open(&path)?, &default_homes().1, &id, index)?.into())).await
}

#[tauri::command]
pub(crate) async fn report_restore(id: String) -> CmdResult<()> {
    blocking(move || pit_core::report::restore(&default_homes().1, &id)).await
}

/// The Board's assistant: Claude turns what you typed or said into cards, in the background.
#[tauri::command]
pub(crate) async fn board_assist(path: String, text: String) -> CmdResult<()> {
    blocking(move || {
        let root = open(&path)?.root;
        daemon()?.assist(&root, text)
    })
    .await
}

/// What the checks found for a run (proofs and the judge), if they ran.
#[tauri::command]
pub(crate) async fn run_verification(run: String) -> CmdResult<Option<pit_core::verify::Verification>> {
    blocking(move || {
        let path = runs::run_dir(&default_homes().1, &run)?.join("verify.json");
        Ok(std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()))
    })
    .await
}

/// Your decision on a card in review: approve (ship into integration), changes (the run continues
/// with your comments) or discard (back to ready, lane kept).
#[tauri::command]
pub(crate) async fn card_review(path: String, card: u32, action: String, message: Option<String>) -> CmdResult<serde_json::Value> {
    blocking(move || {
        let root = open(&path)?.root;
        daemon()?.review(&root, card, ReviewAction::parse(&action)?, message)
    })
    .await
}

/// The merge queue of this repository: open jobs, then recent ones.
#[tauri::command]
pub(crate) async fn queue_list(path: String) -> CmdResult<Vec<pit_core::queue::ShipJob>> {
    blocking(move || {
        let root = open(&path)?.root;
        // No daemon: nothing is shipping; the saved queue still says what waits.
        match running() {
            Some(mut c) => c.queue(Some(&root)),
            None => Ok(pit_core::queue::load(&default_homes().1)?.into_iter().filter(|j| j.repo == root).collect()),
        }
    })
    .await
}

/// The merge queue paused when Pitlane closed, with how many jobs wait in it.
#[tauri::command]
pub(crate) async fn queue_paused() -> CmdResult<usize> {
    blocking(move || {
        let home = default_homes().1;
        if !pit_core::queue::paused(&home) {
            return Ok(0);
        }
        Ok(pit_core::queue::load(&home)?.iter().filter(|j| j.state.is_open()).count())
    })
    .await
}

#[tauri::command]
pub(crate) async fn queue_resume() -> CmdResult<()> {
    blocking(move || daemon()?.queue_resume()).await
}

#[tauri::command]
pub(crate) async fn queue_add(path: String, branch: String, to: Option<String>) -> CmdResult<pit_core::queue::ShipJob> {
    blocking(move || {
        let root = open(&path)?.root;
        daemon()?.enqueue(&root, branch, to)
    })
    .await
}

#[tauri::command]
pub(crate) async fn queue_remove(id: String) -> CmdResult<()> {
    blocking(move || daemon()?.dequeue(&id)).await
}

#[tauri::command]
pub(crate) async fn run_continue(run: String, allow_api_key: bool) -> CmdResult<RunMeta> {
    blocking(move || daemon()?.continue_run(&run, allow_api_key)).await
}

/// A run's events so far, read from its timeline on disk (no daemon needed for history).
#[tauri::command]
pub(crate) async fn run_timeline(run: String) -> CmdResult<Vec<(usize, RunEvent)>> {
    blocking(move || {
        let path = runs::run_dir(&default_homes().1, &run)?.join("timeline.jsonl");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        Ok(text
            .lines()
            .enumerate()
            .filter_map(|(i, l)| serde_json::from_str(l).ok().map(|e| (i, e)))
            .collect())
    })
    .await
}

#[derive(Default)]
pub(crate) struct Following(Mutex<HashSet<String>>);

#[derive(Clone, Serialize)]
struct RunEventOut {
    run: String,
    i: usize,
    event: RunEvent,
}

#[derive(Clone, Serialize)]
struct RunEndOut {
    run: String,
    meta: Option<RunMeta>,
}

/// Streams a live run to the window as `run-event`s from `from`, then a `run-end`.
/// One follower per run, however many times the screen asks.
#[tauri::command]
pub(crate) fn run_follow(app: tauri::AppHandle, state: tauri::State<'_, Following>, run: String, from: usize) -> CmdResult<()> {
    if !state.0.lock().unwrap_or_else(PoisonError::into_inner).insert(run.clone()) {
        return Ok(());
    }
    std::thread::spawn(move || {
        let result = daemon().and_then(|mut c| {
            c.follow(&run, from, |i, event| app.emit("run-event", RunEventOut { run: run.clone(), i, event }).is_ok())
        });
        let meta = result.ok().flatten();
        let _ = app.emit("run-end", RunEndOut { run: run.clone(), meta });
        if let Some(f) = app.try_state::<Following>() {
            f.0.lock().unwrap_or_else(PoisonError::into_inner).remove(&run);
        }
    });
    Ok(())
}
