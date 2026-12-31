//! Checking a run's work before a person reviews it: deterministic proofs (the repository's own
//! commands) and a judge, a separate Claude Code session that sees only the spec and the diff and
//! fixes nothing.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Repo;
use crate::cards::Card;
use crate::lanes::Target;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    pub command: String,
    pub ok: bool,
    pub code: Option<i32>,
    pub duration_ms: u64,
    /// The end of what it printed, for when it fails.
    pub tail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Approve,
    Changes,
}

/// What a finding asks of the next round.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingKind {
    /// What is right is already settled (the spec, the decisions, the code): the agent fixes it.
    #[default]
    Fix,
    /// What is right depends on a choice nothing settles yet: a question for the person, asked
    /// or taken for them by Presence, like a run's own question.
    Decide,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    /// blocker, major, minor or nit.
    pub severity: String,
    pub text: String,
    #[serde(default)]
    pub kind: FindingKind,
    /// A `decide` finding's question, its options and the one the judge recommends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    /// Costly to undo: never taken for the person; the card waits on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub costly: bool,
}

impl Finding {
    /// A choice to put to the person: a `decide` finding with a question and two options at least.
    pub fn asks(&self) -> bool {
        self.kind == FindingKind::Decide && self.question.as_deref().is_some_and(|q| !q.trim().is_empty()) && self.options.iter().filter(|o| !o.trim().is_empty()).count() >= 2
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judgement {
    pub verdict: Verdict,
    pub summary: String,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

impl Judgement {
    /// Whether the judge's findings are worth another round: changes asked for something major
    /// or a blocker, or a call it put to you (its answer has to be built). Minor findings and nits
    /// go on the card as notes instead. A verdict of changes with nothing listed counts: it said
    /// the work is not done.
    pub fn needs_round(&self) -> bool {
        self.verdict == Verdict::Changes && (self.findings.is_empty() || self.findings.iter().any(|f| matches!(f.severity.as_str(), "blocker" | "major") || f.asks()))
    }

    /// The findings that do not call for a round (minor ones and nits), for a note on the card.
    pub fn left_for_later(&self) -> Vec<&Finding> {
        self.findings.iter().filter(|f| matches!(f.severity.as_str(), "minor" | "nit") && !f.asks()).collect()
    }
}

/// How one of the judge's questions was settled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgeDecision {
    pub question: String,
    /// None: left open for the person (costly, or they were away).
    pub answer: Option<String>,
    /// Taken for the person, with the judge's recommendation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JudgeRun {
    pub model: Option<String>,
    pub judgement: Option<Judgement>,
    pub error: Option<String>,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    /// The judge's questions and how each was settled, in the order of its findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<JudgeDecision>,
}

impl JudgeRun {
    /// A question of the judge's still waits on the person.
    pub fn left_open(&self) -> Option<&JudgeDecision> {
        self.decisions.iter().find(|d| d.answer.is_none())
    }
}

/// What `verify.json` in a run's folder holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Verification {
    pub run: String,
    pub proofs: Vec<Proof>,
    /// No `[verify] commands` in flow.toml.
    pub no_commands: bool,
    pub judge: Option<JudgeRun>,
    /// Rounds of changes allowed on the card ([verify] max_rounds).
    #[serde(default)]
    pub max_rounds: u32,
    pub started_at: u64,
    pub ended_at: Option<u64>,
}

impl Verification {
    pub fn proofs_ok(&self) -> bool {
        self.proofs.iter().all(|p| p.ok)
    }
}

/// How long one proof may take before it is killed.
pub const PROOF_LIMIT: std::time::Duration = std::time::Duration::from_secs(20 * 60);

/// Runs one proof in the worktree, through the shell, like a person would. It runs in a process
/// group of its own, killed whole when it ends, when it takes longer than `PROOF_LIMIT`, or when
/// `cancelled` says so (a person stopped the run): a watcher or server it starts never lingers.
pub fn run_proof(worktree: &Path, command: &str, cancelled: &dyn Fn() -> bool) -> Proof {
    let t = Instant::now();
    let done = |ok: bool, code: Option<i32>, text: &str| Proof { command: command.to_owned(), ok, code, duration_ms: t.elapsed().as_millis() as u64, tail: tail(text, 40, 4000) };
    match crate::procs::run_shell(worktree, command, PROOF_LIMIT, cancelled) {
        Err(e) => done(false, None, &format!("could not run it: {e}")),
        Ok(ran) => match (ran.status, ran.why) {
            (Some(st), _) => done(st.success(), st.code(), &ran.output),
            (None, Some(w)) => done(false, None, &format!("{}\n[pitlane] {w}", ran.output)),
            (None, None) => done(false, None, &ran.output),
        },
    }
}

fn tail(text: &str, lines: usize, bytes: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    let mut t = all[all.len().saturating_sub(lines)..].join("\n");
    if t.len() > bytes {
        let cut = t.len() - bytes;
        let at = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(t.len());
        t = format!("…{}", &t[at..]);
    }
    t
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileStat {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

/// The commit a lane's own work is counted from, the same for every screen that shows it (the
/// run, Review, a report): where it parts from the branch it started from (Run all's Into, which
/// holds other cards' work, merged in or not), else from production. Once the lane has landed
/// there nothing parts any more, and the answer is the commit the lane was created on, so what
/// the card changed still reads after it shipped.
pub fn lane_base(repo: &Repo, branch: &str, head: &str) -> Result<String> {
    let from = repo
        .git
        .config_get(&format!("branch.{branch}.pitFrom"))?
        .and_then(|f| repo.git.rev_parse(&format!("refs/heads/{f}")).ok().flatten());
    let parted = match from {
        Some(from) => repo.git.run(&["merge-base", &from, head])?,
        None => {
            let prod = Target::resolve(repo, &repo.flow.flow.production)?.context("production branch not found")?;
            repo.git.run(&["merge-base", &prod.sha, head])?
        }
    };
    if parted != head {
        return Ok(parted);
    }
    let created = repo
        .git
        .config_get(&format!("branch.{branch}.pitBase"))?
        .filter(|b| !b.is_empty())
        .and_then(|b| repo.git.rev_parse(&b).ok().flatten())
        .filter(|b| repo.git.is_ancestor(b, head).unwrap_or(false));
    Ok(created.unwrap_or(parted))
}

/// Lines added and removed per file in `range` (`base..head`); a binary file counts as 0 and 0.
pub fn numstat(repo: &Repo, range: &str) -> Result<Vec<FileStat>> {
    Ok(repo
        .git
        .lines(&["diff", "--numstat", range])?
        .into_iter()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            let (a, r, p) = (f.next()?, f.next()?, f.next()?);
            Some(FileStat { path: p.to_owned(), added: a.parse().unwrap_or(0), removed: r.parse().unwrap_or(0) })
        })
        .collect())
}

/// What a lane changes against where it started: per-file counts and the patch.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LaneDiff {
    pub base: String,
    pub head: String,
    pub files: Vec<FileStat>,
    pub patch: String,
    /// The patch was cut at the size limit; the counts are complete.
    pub truncated: bool,
}

/// The lane against production, or against `from` (a commit of the lane) for one round's work.
pub fn lane_diff(repo: &Repo, branch: &str, limit_bytes: usize, from: Option<&str>) -> Result<LaneDiff> {
    let head = repo.git.rev_parse(&format!("refs/heads/{branch}"))?.with_context(|| format!("no local branch {branch}"))?;
    let base = match from {
        Some(f) => repo.git.rev_parse(f)?.with_context(|| format!("no commit {f}"))?,
        None => lane_base(repo, branch, &head)?,
    };
    let range = format!("{base}..{head}");
    let files = numstat(repo, &range)?;
    // The a/ and b/ prefixes spelled out: the patch is parsed, and `diff.noprefix` or
    // `diff.mnemonicPrefix` in someone's git config would change them.
    let (patch, truncated) =
        repo.git.run_head(&["diff", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/", &range], limit_bytes)?;
    Ok(LaneDiff { base, head, files, patch, truncated })
}

/// The lane's diff here and in every related repository, as one patch: the related ones' paths
/// start with the repository's name (`amity-games/src/x.ts`). A related repo without the branch
/// or without changes adds nothing.
pub fn project_diff(repo: &Repo, branch: &str, related: &[crate::related::RelatedLane], limit_bytes: usize) -> Result<LaneDiff> {
    diff_of(repo, branch, related, limit_bytes, None)
}

/// What one round of fixes changed, since `base` (its lane when the round started), here and in
/// the related repositories. None when that cannot be told apart from the rest: the lane was
/// rewritten, the round merged another branch in, or it changed nothing; the whole diff is read then.
pub fn fix_diff(repo: &Repo, branch: &str, related: &[crate::related::RelatedLane], limit_bytes: usize, base: &str) -> Result<Option<LaneDiff>> {
    let apart = |rr: &Repo, branch: &str, base: &str| -> Result<bool> {
        Ok(rr.git.is_ancestor(base, branch)? && rr.git.lines(&["rev-list", "--merges", "-1", &format!("{base}..refs/heads/{branch}")])?.is_empty())
    };
    if !apart(repo, branch, base)? {
        return Ok(None);
    }
    for l in related {
        let Ok(rr) = crate::related::open(repo, &l.root) else { return Ok(None) };
        if rr.git.rev_parse(&format!("refs/heads/{}", l.branch))?.is_none() {
            continue;
        }
        match &l.base_sha {
            Some(b) if apart(&rr, &l.branch, b)? => {}
            _ => return Ok(None),
        }
    }
    let d = diff_of(repo, branch, related, limit_bytes, Some(base))?;
    Ok((!d.files.is_empty()).then_some(d))
}

/// `since`: from that commit of the lane, and from each related lane's `base_sha`; else all of it.
fn diff_of(repo: &Repo, branch: &str, related: &[crate::related::RelatedLane], limit_bytes: usize, since: Option<&str>) -> Result<LaneDiff> {
    let mut d = lane_diff(repo, branch, limit_bytes, since)?;
    for l in related {
        let Ok(rr) = crate::related::open(repo, &l.root) else { continue };
        let Ok(o) = lane_diff(&rr, &l.branch, limit_bytes, since.and(l.base_sha.as_deref())) else { continue };
        if o.files.is_empty() {
            continue;
        }
        let name = &l.name;
        d.files.extend(o.files.into_iter().map(|f| FileStat { path: format!("{name}/{}", f.path), ..f }));
        let patch: String = o
            .patch
            .lines()
            .map(|line| {
                if let Some(rest) = line.strip_prefix("diff --git a/") {
                    format!("diff --git a/{name}/{}", rest.replacen(" b/", &format!(" b/{name}/"), 1))
                } else if let Some(rest) = line.strip_prefix("--- a/") {
                    format!("--- a/{name}/{rest}")
                } else if let Some(rest) = line.strip_prefix("+++ b/") {
                    format!("+++ b/{name}/{rest}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !d.patch.is_empty() && !d.patch.ends_with('\n') {
            d.patch.push('\n');
        }
        d.patch.push_str(&patch);
        d.patch.push('\n');
        d.truncated |= o.truncated;
    }
    if d.patch.len() > limit_bytes {
        let at = (0..=limit_bytes).rev().find(|i| d.patch.is_char_boundary(*i)).unwrap_or(0);
        d.patch.truncate(at);
        d.truncated = true;
    }
    Ok(d)
}

/// Reverts one hunk of the lane (as `lane_diff` showed it, from `base` to `head`) in the lane's
/// worktree and commits that, so the drop is in the lane's history. Refuses when the lane moved
/// since `head`, or the file has uncommitted edits. Returns the new head.
pub fn drop_hunk(repo: &Repo, branch: &str, base: &str, head: &str, file: &str, hunk_header: &str) -> Result<String> {
    // Commits only, never options: a value starting with '-' would be read as a flag by git.
    for (what, rev) in [("base", base), ("head", head)] {
        if rev.is_empty() || !rev.chars().all(|c| c.is_ascii_hexdigit()) {
            anyhow::bail!("{what} {rev:?} is not a commit");
        }
    }
    let wt = crate::actions::ensure_worktree(repo, branch)?;
    let g = crate::git::Git::new(&wt);
    let now = g.run(&["rev-parse", "HEAD"])?;
    if now != head {
        anyhow::bail!("{branch} moved since this diff was read; read it again first");
    }
    if !g.run(&["status", "--porcelain", "--", file])?.is_empty() {
        anyhow::bail!("{file} has uncommitted edits in the branch's worktree; commit or discard them first");
    }
    let diff = g.run(&["diff", "--no-color", "--no-ext-diff", &format!("{base}..{head}"), "--", file])?;
    let at = diff.find("\n@@").map(|i| i + 1).context("no change in that file")?;
    let (header, body) = diff.split_at(at);
    // Hunks start at lines beginning with "@@"; pick the one whose header line matches.
    let mut hunks: Vec<String> = Vec::new();
    for line in body.lines() {
        if line.starts_with("@@") {
            hunks.push(String::new());
        }
        if let Some(h) = hunks.last_mut() {
            h.push_str(line);
            h.push('\n');
        }
    }
    let hunk = hunks
        .into_iter()
        .find(|h| h.lines().next().is_some_and(|l| l.trim_end() == hunk_header.trim_end()))
        .with_context(|| format!("that change is no longer in {file}"))?;
    let patch = format!("{header}{hunk}");
    g.run_stdin(&["apply", "-R", "--index", "--whitespace=nowarn", "-"], &patch).context("git could not take that change out cleanly")?;
    // Only this file goes into the commit, whatever else was staged in the worktree.
    g.without_hooks().run(&["commit", "-q", "-m", &format!("review: drop a change in {file}"), "--", file])?;
    g.run(&["rev-parse", "HEAD"])
}

pub fn verdict_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "verdict": { "type": "string", "enum": ["approve", "changes"],
                "description": "approve: the diff does what the spec asks and nothing it should not. changes: it needs work." },
            "summary": { "type": "string", "description": "Two sentences at most, for the person who reviews." },
            "findings": { "type": "array", "items": { "type": "object", "properties": {
                "file": { "type": "string" },
                "line": { "type": "integer" },
                "severity": { "type": "string", "enum": ["blocker", "major", "minor", "nit"] },
                "text": { "type": "string", "description": "What is wrong and why, in one or two sentences." },
                "kind": { "type": "string", "enum": ["fix", "decide"],
                    "description": "fix: the spec, the decisions or the code already say what is right. decide: what is right depends on a choice none of them settles." },
                "question": { "type": "string", "description": "decide only: the choice, as one question the person can answer without reading the diff." },
                "options": { "type": "array", "items": { "type": "string" }, "description": "decide only: two to four answers, each a complete course of action." },
                "recommended": { "type": "integer", "description": "decide only: the index in options of the answer you recommend." },
                "costly": { "type": "boolean", "description": "decide only: true when going the wrong way would be costly to undo (data, money, a public release); then it is never taken without the person." } },
                "required": ["severity", "text", "kind"] } }
        },
        "required": ["verdict", "summary", "findings"]
    })
}

/// Fixed rules for the judge: same bytes every time.
pub const JUDGE_RULES: &str = "You are the reviewer in Pitlane. Another agent made the change below. You did not write it and \
you do not fix it: you read the spec, the decisions and the diff, open files to check context when you need to, and give a \
verdict. Judge only against the spec and the decisions: does the change do what was asked, completely, without breaking or \
adding anything it should not? Ignore style the project does not ask for. Every finding names the file and line when it can. \
Your findings go back to the agent as its next round, without a person in between, so sort each one: `fix` when the spec, \
the decisions or the code already settle what is right (a bug, a broken build, a step of the spec left undone), even when \
it is big; `decide` only when the right change depends on a choice nothing settles yet (accept a gap or build more, which \
of two behaviours), with the question, its options and the one you recommend. Read the decisions first: a point they \
settle is a fix, never a question. Approve when only nits are left. \
Judge by reading: the agent already ran the tests and the build, and Pitlane runs the repository's checks itself. Never \
run a test suite, a build, a type check, a linter or a server. One narrow test, by file or by name, is fine only to settle a \
specific doubt that reading cannot.";

/// The judge's prompt: the spec, the decisions and the diff. Nothing the working agent said.
/// `cards`: the ones the change is for, one or several worked together.
/// `earlier`: what the judge said last round, when `diff` is only the fix for it.
pub fn judge_prompt(cards: &[Card], project_decisions: &str, diff: &LaneDiff, checks: &[String], earlier: Option<&Judgement>) -> String {
    let mut p = String::new();
    if cards.len() > 1 {
        p.push_str(&format!("This change works {} cards together; judge it against each of them, and say which card a finding is about.\n\n", cards.len()));
    }
    for card in cards {
        p.push_str(&card_for_judge(card));
    }
    if !project_decisions.trim().is_empty() {
        p.push_str(&format!("\n## Project decisions\n\n{}\n", project_decisions.trim()));
    }
    if !checks.is_empty() {
        p.push_str("\n## The repository's checks\n\nPitlane runs them beside you and reports a failure itself:\n\n");
        for c in checks {
            p.push_str(&format!("- `{c}`\n"));
        }
    }
    if let Some(j) = earlier {
        p.push_str("\n## This is a round of fixes\n\nThe rest of the work was read in an earlier round. The diff below is only what changed since, to fix what was found then:\n\n");
        p.push_str(&format!("The reviewer said: {}\n", j.summary.trim()));
        for f in &j.findings {
            let at = match (&f.file, f.line) {
                (Some(file), Some(l)) => format!(" ({file}:{l})"),
                (Some(file), None) => format!(" ({file})"),
                _ => String::new(),
            };
            p.push_str(&format!("- [{}]{at} {}\n", f.severity, f.text.trim()));
        }
        p.push_str("\nJudge two things only: whether each blocker and major finding, and each check that failed, is settled (open the file when the diff does not show it), and whether the fix itself breaks anything. Minor findings and nits left as they were are fine. Raise nothing new about code the fix did not touch.\n");
    }
    p.push_str(&format!("\n## The diff ({}..{})\n\n", &diff.base[..diff.base.len().min(8)], &diff.head[..diff.head.len().min(8)]));
    for f in &diff.files {
        p.push_str(&format!("- {} (+{} -{})\n", f.path, f.added, f.removed));
    }
    p.push_str(&format!("\n```diff\n{}\n```\n", diff.patch));
    if diff.truncated {
        p.push_str("\nThe patch was cut for size; read the files it lists to see the rest.\n");
    }
    p.push_str("\nGive your verdict.\n");
    p
}

fn card_for_judge(card: &Card) -> String {
    let mut p = format!("# Card #{}: {}\n\n{}\n", card.id, card.title, if card.body.trim().is_empty() { "(No spec beyond the title.)" } else { card.body.trim() });
    let answered: Vec<_> = card.questions.iter().filter(|q| q.answer.is_some()).collect();
    if !answered.is_empty() {
        p.push_str("\n## Decisions on this card\n\n");
        for q in answered {
            p.push_str(&format!("- {}: {}\n", q.text, q.answer.as_deref().unwrap_or_default()));
        }
    }
    p
}

/// Reads the judge's `--output-format json` answer.
pub fn read_judge(stdout: &str) -> Result<(Judgement, Option<f64>, Option<u64>)> {
    let a = crate::runs::answer::structured(stdout, "judge")?;
    Ok((a.output, a.cost_usd, a.duration_ms))
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use super::*;

    #[test]
    fn reads_a_verdict() {
        let out = r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.04,"duration_ms":900,
            "structured_output":{"verdict":"changes","summary":"Misses the SVG case.","findings":[{"file":"a.ts","line":3,"severity":"major","text":"SVG is not refused."}]}}"#;
        let (j, cost, _) = read_judge(&out.replace('\n', " ")).unwrap();
        assert_eq!(j.verdict, Verdict::Changes);
        assert_eq!(j.findings[0].line, Some(3));
        // An older verdict, before findings had a kind: each is a fix.
        assert_eq!(j.findings[0].kind, FindingKind::Fix);
        assert!(!j.findings[0].asks());
        assert!(j.needs_round());
        assert_eq!(cost, Some(0.04));
        assert!(read_judge(r#"{"type":"result","is_error":true,"result":"boom"}"#).is_err());
    }

    #[test]
    fn sorts_what_the_judge_asks() {
        let j: Judgement = serde_json::from_value(json!({"verdict":"changes","summary":"s","findings":[
            {"severity":"minor","text":"gaps","kind":"decide","question":"Accept the gaps?","options":["Accept","Build more"],"recommended":0},
            {"severity":"major","text":"no options","kind":"decide","question":"Which?","options":["Only one"]}]})).unwrap();
        assert!(j.findings[0].asks());
        assert!(!j.findings[1].asks(), "one option is not a choice");
        let nits: Judgement = serde_json::from_value(json!({"verdict":"changes","summary":"s","findings":[{"severity":"nit","text":"a comment","kind":"fix"}]})).unwrap();
        assert!(!nits.needs_round(), "nits alone are not worth a round");
        let minor: Judgement = serde_json::from_value(json!({"verdict":"changes","summary":"s","findings":[{"severity":"minor","text":"a name","kind":"fix"},{"severity":"nit","text":"a comment","kind":"fix"}]})).unwrap();
        assert!(!minor.needs_round(), "minor findings are notes, not a round");
        assert_eq!(minor.left_for_later().len(), 2);
        let major: Judgement = serde_json::from_value(json!({"verdict":"changes","summary":"s","findings":[{"severity":"minor","text":"a name","kind":"fix"},{"severity":"major","text":"broken","kind":"fix"}]})).unwrap();
        assert!(major.needs_round());
        let approved: Judgement = serde_json::from_value(json!({"verdict":"approve","summary":"s","findings":[{"severity":"major","text":"x","kind":"fix"}]})).unwrap();
        assert!(!approved.needs_round());
    }

    #[test]
    fn drops_one_hunk_and_commits_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        std::fs::create_dir_all(&root).unwrap();
        let git = |dir: &Path, a: &[&str]| {
            let ok = Command::new("git").arg("-C").arg(dir).args(a).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").status().unwrap();
            assert!(ok.success(), "git {a:?}");
        };
        git(&root, &["init", "-q", "-b", "main"]);
        let lines: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
        std::fs::write(root.join("a.txt"), lines.join("\n") + "\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "base"]);
        let base = String::from_utf8(Command::new("git").arg("-C").arg(&root).args(["rev-parse", "HEAD"]).output().unwrap().stdout).unwrap().trim().to_owned();
        git(&root, &["switch", "-q", "-c", "feat/x"]);
        let mut changed = lines.clone();
        changed[1] = "line 2 changed".into();
        changed[27] = "line 28 changed".into();
        std::fs::write(root.join("a.txt"), changed.join("\n") + "\n").unwrap();
        git(&root, &["commit", "-qam", "two changes"]);
        git(&root, &["switch", "-q", "main"]);

        let home = tmp.path().join("home");
        let repo = Repo::open(&root, &home, &home.join(".pitlane")).unwrap();
        let d = lane_diff(&repo, "feat/x", 100_000, Some(&base)).unwrap();
        let headers: Vec<&str> = d.patch.lines().filter(|l| l.starts_with("@@")).collect();
        assert_eq!(headers.len(), 2);
        assert!(drop_hunk(&repo, "feat/x", &base, "0000", "a.txt", headers[0]).is_err(), "a stale head is refused");
        let new_head = drop_hunk(&repo, "feat/x", &base, &d.head, "a.txt", headers[1]).unwrap();
        let after = lane_diff(&repo, "feat/x", 100_000, Some(&base)).unwrap();
        assert_eq!(after.head, new_head);
        assert!(after.patch.contains("line 2 changed") && !after.patch.contains("line 28 changed"), "{}", after.patch);
        let msg = String::from_utf8(Command::new("git").arg("-C").arg(&root).args(["log", "-1", "--format=%s", "feat/x"]).output().unwrap().stdout).unwrap();
        assert_eq!(msg.trim(), "review: drop a change in a.txt");
    }

    #[test]
    fn proofs_keep_the_tail() {
        let dir = std::env::temp_dir();
        let ok = run_proof(&dir, "echo fine", &|| false);
        assert!(ok.ok && ok.tail.contains("fine"));
        let bad = run_proof(&dir, "echo broken >&2; exit 3", &|| false);
        assert!(!bad.ok && bad.code == Some(3) && bad.tail.contains("broken"));
        assert_eq!(tail(&"x\n".repeat(100), 3, 1000), "x\nx\nx");
    }
}
