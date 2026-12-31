//! The report of a Run all: what each card came to (state, lane, where it landed, what the agent
//! said, the judge's verdict, files changed, cost) and what the closing step did. Saved as JSON in
//! `~/.pitlane/reports/`, never in the repository; the app shows it and exports it as a PDF.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::Repo;
use crate::cards;
use crate::time::now_secs;
use crate::runs::{self, RunMeta, SessionKind};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardReport {
    pub id: u32,
    pub title: String,
    pub state: String,
    pub lane: Option<String>,
    pub target: Option<String>,
    /// The last thing the working agent said it did (its handoff summary).
    pub summary: Option<String>,
    pub verdict: Option<String>,
    pub runs: usize,
    pub cost_usd: f64,
    pub duration_ms: u64,
    pub files: Vec<FileChange>,
    /// The last screenshots its runs took (a browser's, kept in the run's `shots/`), oldest
    /// first. Absent in reports written before they were kept; [`list`] fills them in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shots: Option<Vec<ShotRef>>,
}

/// A screenshot of a run: `runs/<run>/shots/<file>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShotRef {
    pub run: String,
    pub file: String,
}

/// Claude's short reading of a report (Sonnet, no tools): one line on what the batch came to, a
/// few points on what was built, and the suggestions worth looking at first, by title.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Digest {
    pub headline: String,
    #[serde(default)]
    pub points: Vec<String>,
    #[serde(default)]
    pub picks: Vec<String>,
    /// The cards or their states changed since it was written. It stays until the person asks
    /// for a new one: a batch that lands card by card would pay for one each time.
    #[serde(default)]
    pub stale: bool,
    /// One line per suggestion, in their order (older reports only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
}

/// The titles older reports have for their screenshots. No longer written.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Outline {
    #[serde(default)]
    pub shots: Vec<ShotNote>,
}

/// What a screenshot shows: `runs/<run>/shots/<file>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShotNote {
    pub run: String,
    pub file: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
}

/// Work a run noticed outside its card's spec. The person turns it into a card from the report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Suggestion {
    /// The card whose run raised it.
    pub card: u32,
    pub title: String,
    pub body: String,
    /// The card made from it, once made.
    #[serde(default)]
    pub made: Option<u32>,
    /// The person does not want it.
    #[serde(default)]
    pub dismissed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Finish {
    pub run: Option<String>,
    pub ok: bool,
    pub summary: Option<String>,
    pub cost_usd: Option<f64>,
    /// The branches concluding merged into the target, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merged: Vec<String>,
    /// The ones it was asked to merge that are still not in the target.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<String>,
    /// Where the delivery's branch went, in order (a stage by the merge queue, a lane merged here).
    /// Older reports hold a single stage.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "one_or_many")]
    pub shipped: Vec<String>,
    /// What had to pass before it went anywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub id: String,
    pub repo: PathBuf,
    pub repo_name: String,
    pub started_at: u64,
    pub ended_at: u64,
    pub into: Option<String>,
    pub direct: bool,
    pub instructions: String,
    pub cards: Vec<CardReport>,
    /// Every session of the batch: analyses, runs, judges and the closing step.
    pub sessions: usize,
    pub cost_usd: f64,
    pub finish: Option<Finish>,
    /// What the runs noticed beyond their cards, each ready to become a card.
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
    /// Written after the report, when it is first shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<Digest>,
    /// Written after the report, when it is first shown (see [`Outline`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Outline>,
    /// The delivery this report is the report of, attached when listed (kept in its own file:
    /// see [`crate::delivery`]); never saved with the report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<crate::delivery::Delivery>,
}

/// One writer at a time on a report's file: its digest is written by a call
/// that end around the same moment.
pub(crate) static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn dir(pitlane_home: &Path) -> PathBuf {
    pitlane_home.join("reports")
}

fn all_sessions(pitlane_home: &Path, repo: &Path, since: u64) -> Vec<RunMeta> {
    runs::records(pitlane_home, |m| m.repo == repo && m.started_at >= since)
}

fn files_of(repo: &Repo, lane: &str, base: Option<&str>) -> Vec<FileChange> {
    // The same base the run and Review count from, unless one is given (a card worked directly
    // in a branch: the commit its run started on).
    let Ok(Some(head)) = repo.git.rev_parse(&format!("refs/heads/{lane}")) else { return Vec::new() };
    let base = match base.filter(|b| !b.is_empty()) {
        Some(b) => b.to_owned(),
        None => match crate::verify::lane_base(repo, lane, &head) {
            Ok(b) => b,
            Err(_) => return Vec::new(),
        },
    };
    crate::verify::numstat(repo, &format!("{base}..{head}"))
        .unwrap_or_default()
        .into_iter()
        .map(|f| FileChange { path: f.path, added: f.added.into(), removed: f.removed.into() })
        .collect()
}

/// How many screenshots a card keeps in its report.
const SHOTS_PER_CARD: usize = 3;

/// The last screenshots of the latest of `runs` that took any.
fn shots_of(pitlane_home: &Path, runs: &[&RunMeta]) -> Vec<ShotRef> {
    for m in runs.iter().rev() {
        let dir = runs::runs_dir(pitlane_home).join(&m.id).join("shots");
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|f| cards::image_type(f).is_some())
            .collect();
        if files.is_empty() {
            continue;
        }
        files.sort();
        let skip = files.len().saturating_sub(SHOTS_PER_CARD);
        return files.into_iter().skip(skip).map(|file| ShotRef { run: m.id.clone(), file }).collect();
    }
    Vec::new()
}

fn card_runs(sessions: &[RunMeta], id: u32) -> Vec<&RunMeta> {
    let mut runs: Vec<&RunMeta> = sessions.iter().filter(|m| m.works(id) && m.kind == SessionKind::Run).collect();
    runs.sort_by_key(|m| m.started_at);
    runs
}

/// What a report says of its cards, built from the board and the runs.
pub(crate) struct Built {
    pub cards: Vec<CardReport>,
    pub suggestions: Vec<Suggestion>,
    /// The sessions on these cards: analyses, runs and judges.
    pub sessions: usize,
    pub cost_usd: f64,
}

/// A card a report takes: its sessions started in `from..until` count, and `keep` is what the
/// report said of it before, used as is (it did not change, or it is no longer on the board).
pub(crate) struct Take {
    pub id: u32,
    pub from: u64,
    pub until: u64,
    pub keep: Option<CardReport>,
    /// The files the card's report listed last: kept once its lane is gone (it landed and went).
    pub prior: Vec<FileChange>,
}

/// Builds the report's part on the cards taken. Only their own sessions count: another batch
/// working the repository meanwhile is not billed here.
pub(crate) fn build(repo: &Repo, pitlane_home: &Path, takes: &[Take]) -> Built {
    let since = takes.iter().map(|t| t.from).min().unwrap_or(0);
    let all = all_sessions(pitlane_home, &repo.root, since);
    let mut out = Vec::new();
    let mut suggestions: Vec<Suggestion> = Vec::new();
    let (mut sessions, mut cost_usd) = (0, 0.0);
    for t in takes {
        let id = t.id;
        let mine: Vec<&RunMeta> = all.iter().filter(|m| m.works(id) && m.started_at >= t.from && m.started_at < t.until).collect();
        // A session of several cards counts once, and each card carries an even part of its cost.
        let share = |m: &RunMeta| m.cards().count() as f64;
        sessions += mine.iter().filter(|m| m.card == id).count();
        cost_usd += mine.iter().filter_map(|m| m.cost_usd.map(|c| c / share(m))).sum::<f64>();
        let mut runs: Vec<&RunMeta> = mine.iter().copied().filter(|m| m.kind == SessionKind::Run).collect();
        runs.sort_by_key(|m| m.started_at);
        for m in &runs {
            let Some(list) = m.handoff.as_ref().and_then(|h| h.get("suggestions")).and_then(|v| v.as_array()) else { continue };
            for x in list {
                let (Some(title), Some(body)) = (x.get("title").and_then(|v| v.as_str()), x.get("body").and_then(|v| v.as_str())) else { continue };
                let title = title.trim().to_owned();
                if title.is_empty() || suggestions.iter().any(|s: &Suggestion| s.title.eq_ignore_ascii_case(&title)) {
                    continue;
                }
                suggestions.push(Suggestion { card: id, title, body: body.trim().to_owned(), made: None, dismissed: false });
            }
        }
        if let Some(k) = &t.keep {
            out.push(k.clone());
            continue;
        }
        let Ok(c) = cards::get(repo, id) else { continue };
        let summary = runs.iter().rev().find_map(|m| m.summary_of(id).map(str::to_owned));
        let verdict = runs.iter().rev().find_map(|m| m.verdict).map(|v| format!("{v:?}").to_lowercase());
        let base = runs.first().and_then(|m| m.base_sha.as_deref());
        let mut files = match &c.lane {
            // Worked directly: what its runs added on top of where the first one started.
            Some(l) if c.direct() => files_of(repo, l, base),
            Some(l) => files_of(repo, l, None),
            None => Vec::new(),
        };
        if files.is_empty() && c.lane.as_deref().is_some_and(|l| repo.git.rev_parse(&format!("refs/heads/{l}")).ok().flatten().is_none()) {
            files = t.prior.clone();
        }
        out.push(CardReport {
            id,
            title: c.title.clone(),
            state: c.state.as_str().to_owned(),
            lane: c.lane.clone(),
            target: c.target.clone(),
            summary,
            verdict,
            runs: runs.len(),
            cost_usd: runs.iter().filter_map(|m| m.cost_usd.map(|c| c / share(m))).sum(),
            duration_ms: runs.iter().filter_map(|m| m.duration_ms.map(|d| d / m.cards().count() as u64)).sum(),
            files,
            shots: Some(shots_of(pitlane_home, &runs)),
        });
    }
    Built { cards: out, suggestions, sessions, cost_usd }
}

/// A new report's id: the second it is made, or the next free one in the same second.
pub(crate) fn new_id(pitlane_home: &Path) -> String {
    let now = now_secs();
    let d = dir(pitlane_home);
    format!("{}", (now..).find(|n| !d.join(format!("{n}.json")).exists()).unwrap_or(now))
}

/// A report's file name, refusing anything that is not one of ours (ids are timestamps).
fn file_of(id: &str) -> Result<String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        anyhow::bail!("no report {id}");
    }
    Ok(format!("{id}.json"))
}

/// Turns suggestion `index` of report `id` into a card in the backlog of `repo`, and records it.
pub fn suggest_card(repo: &Repo, pitlane_home: &Path, id: &str, index: usize) -> Result<cards::Card> {
    let path = dir(pitlane_home).join(file_of(id)?);
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut r: Report = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    let s = r.suggestions.get(index).ok_or_else(|| anyhow::anyhow!("report {id} has no suggestion {index}"))?;
    if let Some(made) = s.made {
        anyhow::bail!("this suggestion is card #{made} already");
    }
    let body = format!("{}\n\n_Suggested by the run on #{} (Run all of {})._", s.body, s.card, r.into.as_deref().unwrap_or(&r.repo_name));
    let card = cards::add(repo, cards::NewCard { title: s.title.clone(), body, ..Default::default() })?;
    r.suggestions[index].made = Some(card.id);
    crate::fsutil::write_atomic(&path, serde_json::to_string_pretty(&r)?)?;
    Ok(card)
}

/// The person does not want suggestion `index` of report `id` (or wants it back).
pub fn dismiss(pitlane_home: &Path, id: &str, index: usize, on: bool) -> Result<()> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut r = get(pitlane_home, id)?;
    let s = r.suggestions.get_mut(index).ok_or_else(|| anyhow::anyhow!("report {id} has no suggestion {index}"))?;
    s.dismissed = on;
    save(pitlane_home, &r)
}

/// Deletes a report: its file waits in `reports/deleted/` so the app can undo.
pub fn delete(pitlane_home: &Path, id: &str) -> Result<()> {
    let name = file_of(id)?;
    let d = dir(pitlane_home);
    std::fs::create_dir_all(d.join("deleted"))?;
    std::fs::rename(d.join(&name), d.join("deleted").join(&name))?;
    Ok(())
}

/// Brings back a report deleted with [`delete`].
pub fn restore(pitlane_home: &Path, id: &str) -> Result<()> {
    let name = file_of(id)?;
    let d = dir(pitlane_home);
    std::fs::rename(d.join("deleted").join(&name), d.join(&name))?;
    Ok(())
}

/// A repository's reports, newest first.
pub fn list(pitlane_home: &Path, repo: &Path) -> Vec<Report> {
    let mut all: Vec<Report> = std::fs::read_dir(dir(pitlane_home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Report>(&t).ok())
        .filter(|r| r.repo == repo)
        .collect();
    all.sort_by_key(|r| std::cmp::Reverse(r.ended_at));
    // Reports written before screenshots were kept: found once, saved with the report.
    if let Some(since) = all.iter().filter(|r| r.cards.iter().any(|c| c.shots.is_none())).map(|r| r.started_at).min() {
        let sessions = all_sessions(pitlane_home, repo, since);
        for r in all.iter_mut().filter(|r| r.cards.iter().any(|c| c.shots.is_none())) {
            for c in r.cards.iter_mut().filter(|c| c.shots.is_none()) {
                let runs: Vec<&RunMeta> = card_runs(&sessions, c.id).into_iter().filter(|m| m.started_at <= r.ended_at && m.started_at >= r.started_at).collect();
                c.shots = Some(shots_of(pitlane_home, &runs));
            }
            let _ = save(pitlane_home, r);
        }
    }
    all
}

pub(crate) fn save(pitlane_home: &Path, r: &Report) -> Result<()> {
    let mut r = r.clone();
    r.delivery = None;
    crate::fsutil::write_atomic(&dir(pitlane_home).join(file_of(&r.id)?), serde_json::to_string_pretty(&r)?)
}

/// Reads report `id`.
pub fn get(pitlane_home: &Path, id: &str) -> Result<Report> {
    Ok(serde_json::from_str(&std::fs::read_to_string(dir(pitlane_home).join(file_of(id)?))?)?)
}

/// Writes Claude's digest on report `id`.
pub fn set_digest(pitlane_home: &Path, id: &str, d: Digest) -> Result<Report> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut r = get(pitlane_home, id)?;
    r.digest = Some(d);
    save(pitlane_home, &r)?;
    Ok(r)
}

/// The rules of the digest: short, plain, for someone who did not watch the run.
pub const DIGEST_RULES: &str = "You are Pitlane's report writer. You get the report of a batch of coding cards an \
agent worked through. You do not read files or run anything. Write for the person who asked for the work and did not \
watch it: plain words, no jargon they did not use, no file paths, no costs, no markdown. headline: one sentence (at \
most 120 characters) saying what the batch came to. points: at most four short lines (at most 100 characters each), \
one per thing that was built, fixed or left undone, most important first; name what the person can now see or do. \
picks: the numbers of at most five suggestions worth doing first, best first: what breaks or misleads people before \
what only tidies the code; an empty list when none is given. Never invent work the report does not show.";

pub fn digest_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "headline": { "type": "string" },
            "points": { "type": "array", "items": { "type": "string" } },
            "picks": { "type": "array", "items": { "type": "integer" } }
        },
        "required": ["headline", "points", "picks"]
    })
}

/// What the digest reads: the ask, each card's outcome and the agent's words, the suggestions
/// still open. The words share a budget, so a batch of a hundred cards costs about what one of
/// twenty does.
pub fn digest_prompt(r: &Report) -> String {
    let clip = |s: &str, n: usize| s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(n).collect::<String>();
    let mut p = String::new();
    if !r.instructions.trim().is_empty() {
        p.push_str(&format!("## What the person asked when it was all done\n\n{}\n\n", clip(&r.instructions, 1000)));
    }
    p.push_str("## Cards\n\n");
    let words = (24_000 / r.cards.len().max(1)).clamp(200, 1200);
    for c in &r.cards {
        p.push_str(&format!("- #{} {} [{}]", c.id, c.title, c.state));
        if let Some(s) = &c.summary {
            p.push_str(&format!(": {}", clip(s, words)));
        }
        p.push('\n');
    }
    if let Some(f) = &r.finish {
        p.push_str(&format!("\n## Closing step ({})\n\n{}\n", if f.ok { "done" } else { "failed" }, clip(f.summary.as_deref().unwrap_or(""), 1000)));
    }
    let open = r.suggestions.iter().filter(|s| s.made.is_none() && !s.dismissed).count();
    let words = (12_000 / open.max(1)).clamp(60, 240);
    p.push_str(&format!("\n## Suggestions ({open})\n\n"));
    for (i, s) in r.suggestions.iter().enumerate().filter(|(_, s)| s.made.is_none() && !s.dismissed) {
        p.push_str(&format!("{}. {}: {}\n", i + 1, s.title, clip(&s.body, words)));
    }
    p
}

#[derive(Deserialize)]
struct RawDigest {
    headline: String,
    #[serde(default)]
    points: Vec<String>,
    #[serde(default)]
    picks: Vec<usize>,
}

/// Reads `claude -p --output-format json` for the digest of `r`.
pub fn read_digest(stdout: &str, r: &Report) -> Result<Digest> {
    let raw: RawDigest = crate::runs::answer::structured(stdout, "digest")?.output;
    let tidy = |s: &str, n: usize| s.trim().trim_start_matches(['-', '•', '*', ' ']).chars().take(n).collect::<String>();
    let headline = tidy(&raw.headline, 240);
    if headline.is_empty() {
        anyhow::bail!("the digest is empty");
    }
    let mut picks: Vec<String> = Vec::new();
    for s in raw.picks.iter().filter_map(|n| r.suggestions.get(n.checked_sub(1)?)) {
        if !picks.contains(&s.title) && picks.len() < 5 {
            picks.push(s.title.clone());
        }
    }
    let points = raw.points.iter().map(|s| tidy(s, 200)).filter(|s| !s.is_empty()).take(4).collect();
    Ok(Digest { headline, points, picks, stale: false, suggestions: Vec::new() })
}

/// A list that older files hold as a single value.
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        One(String),
        Many(Vec<String>),
    }
    Ok(match Option::<Either>::deserialize(d)? {
        None => Vec::new(),
        Some(Either::One(s)) => vec![s],
        Some(Either::Many(v)) => v,
    })
}

/// What a closing session is for, beyond merging what conflicts.
#[derive(Debug, Clone, Copy)]
pub enum Closing<'a> {
    /// What the person asked for once it is all done; `went`: where `into` went already.
    Done { went: &'a [String] },
    /// A step that must pass before `into` goes into `next` (in order), which it can hold back.
    Gate { next: &'a [String] },
}

/// The prompt of the closing step: what the person asked for, and what the batch did.
/// The closing session's prompt. `merge`: branches that conflict with `into` and must be merged
/// into it first, in this order, before what the person asked (which may be empty). `step`: whether
/// that is a gate before `into` goes further, or what is done at the end.
pub fn finish_prompt(repo: &Repo, ids: &[u32], instructions: &str, into: Option<&str>, merge: &[String], step: Closing) -> String {
    let mut p = String::from("Every card of this batch has been worked.");
    if let (Some(t), false) = (into, merge.is_empty()) {
        p.push_str(&format!(
            " Before anything else, their work must all be in {t}.\n\n## First: merge what is still pending\n\nYou are in the worktree of {t}, which is checked out here. Merge each of these branches into it, one at a time and in this order, with `git merge --no-ff --no-edit <branch>`:\n\n"
        ));
        for b in merge {
            p.push_str(&format!("- {b}\n"));
        }
        p.push_str(&format!(
            "\nEach one conflicts with {t}. Resolve every conflict keeping what both sides meant (the cards below say what each was for), then `git add` the files and `git commit --no-edit` to finish that merge before starting the next. Keep each merge quick: look only at the conflicted files and what they touch, and check no more than that (no full build or test suite between merges). Once the last one is committed, check the whole result once, the way this project checks it (build, tests), and fix what fails in a commit of its own. Never push, rebase, reset, switch branches or abort a merge you can resolve. If one truly cannot be resolved, run `git merge --abort` for it, say why, and go on with the next.\n"
        ));
    }
    if let (Closing::Done { went }, Some(t)) = (step, into)
        && !went.is_empty()
    {
        p.push_str(&format!(" {t} is in {} now.", went.join(", ")));
    }
    if !instructions.trim().is_empty() {
        if let Closing::Gate { next } = step {
            let to = into.map(|t| if next.is_empty() { format!("{t} is concluded") } else { format!("{t} goes into {}", next.join(", ")) }).unwrap_or_else(|| "anything goes further".into());
            p.push_str(&format!(
                "{} this must pass before {to}.\n\n## The step that must pass\n\n{}\n\nKeep at it until it passes: when something fails, find the cause, fix it in the code (never by skipping, weakening or deleting a test or check), commit the fix, and run again what failed, then the whole step once more at the end. Stop only when it all passes, or when it truly cannot pass here; then say why.",
                if merge.is_empty() { " Now" } else { "\n\n## Then:" },
                instructions.trim()
            ));
        } else {
            p.push_str(if merge.is_empty() { " Now do what the person asked for when it is all done.\n\n## What they asked\n\n" } else { "\n## Then: what the person asked for when it is all done\n\n" });
            p.push_str(instructions.trim());
        }
    }
    let ctx = cards::project_context(repo);
    if !ctx.is_empty() {
        p.push_str("\n\n## Project context\n\nWritten by the person for every session of this project (how its repositories land, what may be pushed or deployed):\n\n");
        p.push_str(&ctx);
    }
    p.push_str("\n\n## The batch\n\n");
    if let Some(t) = into {
        p.push_str(&format!("The work was aimed at the branch {t}.\n\n"));
    }
    for &id in ids {
        if let Ok(c) = cards::get(repo, id) {
            p.push_str(&format!("- #{} {} [{}]{}\n", c.id, c.title, c.state.as_str(), c.lane.as_deref().map(|l| format!(", lane {l}")).unwrap_or_default()));
        }
    }
    p.push_str("\nDo only what is asked here. If something cannot be done, say why. End with a short summary of what you did.\n");
    if let (Some(t), Closing::Gate { next }) = (into, step) {
        let s = next.join(", ");
        if !next.is_empty() {
            p.push_str(&format!(
                "\nOnce you end, Pitlane takes {t} into {s}, in that order (a stage through its merge queue, merged and pushed; a lane merged on this machine). Do not merge into them or push yourself."
            ));
        }
        p.push_str(&format!(
            "\nIf anything shows {t} is not ready (a merge you could not resolve, the step above or a build, test or check that still fails), make the last line of your answer exactly `{NOT_READY}`.\n"
        ));
    }
    p
}


/// The closing session's last line when what it saw says the branch must not ship.
pub const NOT_READY: &str = "DO NOT SHIP";

#[cfg(test)]
mod tests {
    use super::*;

    fn report(suggestions: Vec<Suggestion>, cards: usize) -> Report {
        let card = |id: u32| CardReport { id, title: format!("c{id}"), state: "done".into(), lane: None, target: None, summary: Some("word ".repeat(2000)), verdict: None, runs: 1, cost_usd: 0.0, duration_ms: 0, files: vec![], shots: None };
        Report {
            id: "1".into(), repo: "/x".into(), repo_name: "x".into(), started_at: 0, ended_at: 0, into: None, direct: false,
            instructions: String::new(), cards: (1..=cards as u32).map(card).collect(),
            sessions: 0, cost_usd: 0.0, finish: None, suggestions, digest: None, outline: None, delivery: None,
        }
    }

    fn idea(title: &str) -> Suggestion {
        Suggestion { card: 1, title: title.into(), body: "why ".repeat(400), made: None, dismissed: false }
    }

    #[test]
    fn reads_a_digest() {
        let r = report(vec![idea("a"), idea("b")], 1);
        let out = r#"{"type":"result","is_error":false,"structured_output":{"headline":" Login novo no ar. ","points":["- Tela de login refeita",""],"picks":[2,0,9,2,1]}}"#;
        let d = read_digest(out, &r).unwrap();
        assert_eq!(d.headline, "Login novo no ar.");
        assert_eq!(d.points, vec!["Tela de login refeita"]);
        assert_eq!(d.picks, vec!["b", "a"]);
        assert!(read_digest(r#"{"is_error":true,"result":"x"}"#, &r).is_err());
    }

    #[test]
    fn a_big_batch_does_not_cost_more_to_summarise() {
        let many = digest_prompt(&report((0..200).map(|i| idea(&format!("s{i}"))).collect(), 100));
        assert!(many.len() < 45_000, "{}", many.len());
        // What was settled already is not read again, and the numbers stay the report's own.
        let mut r = report(vec![idea("gone"), idea("made"), idea("open")], 1);
        r.suggestions[0].dismissed = true;
        r.suggestions[1].made = Some(7);
        let p = digest_prompt(&r);
        assert!(p.contains("\n3. open") && !p.contains("gone") && !p.contains("made"));
    }

    #[test]
    fn a_dismissed_suggestion_is_saved_and_comes_back() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir(home.path())).unwrap();
        save(home.path(), &report(vec![idea("a")], 1)).unwrap();
        dismiss(home.path(), "1", 0, true).unwrap();
        assert!(get(home.path(), "1").unwrap().suggestions[0].dismissed);
        dismiss(home.path(), "1", 0, false).unwrap();
        assert!(!get(home.path(), "1").unwrap().suggestions[0].dismissed);
        assert!(dismiss(home.path(), "1", 3, true).is_err());
    }
}
