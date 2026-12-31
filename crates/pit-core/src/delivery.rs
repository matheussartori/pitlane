//! A delivery: the work aimed at one branch, across as many Run alls as it takes, until the
//! person concludes it. Its report grows with it: every card worked into the branch joins it, a
//! card worked again shows what it came to now, and the closing step runs once, on Conclude.
//!
//! Kept in `~/.pitlane/deliveries/<report id>.json`, beside its report and never inside it, so a
//! daemon from before deliveries that writes the report's digest cannot drop it.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::Repo;
use crate::cards;
use crate::lanes::{self, Target};
use crate::related;
use crate::report::{self, Finish, Report, WRITE};
use crate::runs::{self, SessionKind};
use crate::time::now_secs;

/// One Run all inside a delivery.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Round {
    pub started_at: u64,
    #[serde(default)]
    pub ended_at: Option<u64>,
    /// The cards that Run all took.
    #[serde(default)]
    pub cards: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Delivery {
    /// The id of its report.
    pub report: String,
    pub repo: PathBuf,
    pub branch: String,
    pub created_at: u64,
    /// When the person concluded it; its report stops changing then.
    #[serde(default)]
    pub closed_at: Option<u64>,
    #[serde(default)]
    pub rounds: Vec<Round>,
    /// What its report was last built from: rebuilt only when this changes.
    #[serde(default)]
    pub fingerprint: String,
    /// The branch's tip when last seen, so a delivery still knows where it landed once the
    /// branch is deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip: Option<String>,
    /// The same, card by card: a card whose print did not change is not built again.
    #[serde(default)]
    pub prints: BTreeMap<u32, String>,
    /// The production branch it is already in, when it is (worked out when listed, not kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipped: Option<String>,
    /// Each time it went into a stage and stayed open (sent to dev to try it), newest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<Sent>,
}

/// The delivery went into a stage at `at` and stayed open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub to: String,
    pub at: u64,
}

fn dir(pitlane_home: &Path) -> PathBuf {
    pitlane_home.join("deliveries")
}

fn path_of(pitlane_home: &Path, id: &str) -> Result<PathBuf> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        bail!("no delivery {id}");
    }
    Ok(dir(pitlane_home).join(format!("{id}.json")))
}

fn load(pitlane_home: &Path, id: &str) -> Option<Delivery> {
    serde_json::from_str(&std::fs::read_to_string(path_of(pitlane_home, id).ok()?).ok()?).ok()
}

fn store(pitlane_home: &Path, d: &Delivery) -> Result<()> {
    let mut d = d.clone();
    d.shipped = None;
    crate::fsutil::write_atomic(&path_of(pitlane_home, &d.report)?, serde_json::to_string_pretty(&d)?)
}

fn all(pitlane_home: &Path) -> Vec<Delivery> {
    std::fs::read_dir(dir(pitlane_home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Delivery>(&t).ok())
        .collect()
}

/// When `d`'s Run alls took each card: the start of the first round that lists it.
fn claims(d: &Delivery) -> Vec<(u32, u64)> {
    let mut out: Vec<(u32, u64)> = Vec::new();
    for r in &d.rounds {
        for &id in &r.cards {
            if !out.iter().any(|(c, _)| *c == id) {
                out.push((id, r.started_at));
            }
        }
    }
    out
}

/// The cards of a delivery and the time each one's sessions count in it: those its Run alls
/// took, in order, then any other card aimed at its branch and worked since it began (a Run all
/// the app lost when it closed, a card worked again from the Board), in the order they were first
/// worked. A card that a later delivery took counts there from then on, so no session is billed
/// twice.
fn takes(d: &Delivery, others: &[Delivery], board: &[cards::Card], sessions: &[runs::RunMeta]) -> Vec<(u32, u64, u64)> {
    let end = d.closed_at.unwrap_or(u64::MAX);
    let mut list = claims(d);
    let mut extra: Vec<(u32, u64)> = board
        .iter()
        .filter(|c| c.target.as_deref() == Some(d.branch.as_str()) && !list.iter().any(|(id, _)| *id == c.id))
        .filter_map(|c| sessions.iter().filter(|m| m.works(c.id) && m.kind == SessionKind::Run && m.started_at >= d.created_at && m.started_at < end).map(|m| m.started_at).min().map(|t| (c.id, t)))
        .collect();
    extra.sort_by_key(|(id, t)| (*t, *id));
    list.extend(extra);
    let theirs: Vec<(u32, u64)> = others.iter().filter(|o| o.repo == d.repo && o.report != d.report).flat_map(claims).collect();
    list.into_iter()
        .map(|(id, from)| {
            let until = theirs.iter().filter(|(c, t)| *c == id && *t > from).map(|(_, t)| *t).min().unwrap_or(u64::MAX).min(end);
            (id, from, until)
        })
        .collect()
}

fn hash_of(x: impl Hash) -> String {
    let mut h = DefaultHasher::new();
    x.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// What a card's part of the report is made of: the card on the board and its sessions there.
fn print_of(take: (u32, u64, u64), board: &[cards::Card], sessions: &[runs::RunMeta]) -> String {
    let (id, from, until) = take;
    let card = board.iter().find(|c| c.id == id).map(|c| (c.state.as_str(), c.updated.clone(), c.lane.clone(), c.title.clone()));
    let mine: Vec<(String, String, Option<u64>)> = sessions
        .iter()
        .filter(|m| m.works(id) && m.started_at >= from && m.started_at < until)
        .map(|m| (m.id.clone(), format!("{:?}", m.state), m.ended_at))
        .collect();
    hash_of((take, card, mine))
}

/// Builds the report again when what it is made of changed (or `force`), and saves both. Cards
/// that did not change keep what the report said of them, and so does a card no longer on the
/// board. Claude's digest stays, marked as behind when the cards or their states changed: only
/// the person asks for a new one.
fn refresh(repo: &Repo, pitlane_home: &Path, r: &mut Report, d: &mut Delivery, others: &[Delivery], force: bool) -> Result<()> {
    if d.closed_at.is_some() && !force {
        return Ok(());
    }
    let board = cards::list(repo).map(|(c, _)| c).unwrap_or_default();
    let sessions = runs::records(pitlane_home, |m| m.repo == repo.root && m.started_at >= d.created_at);
    let list = takes(d, others, &board, &sessions);
    let prints: BTreeMap<u32, String> = list.iter().map(|t| (t.0, print_of(*t, &board, &sessions))).collect();
    let print = hash_of((list.iter().map(|t| t.0).collect::<Vec<_>>(), &prints, &r.finish.as_ref().map(|f| f.run.clone())));
    if print == d.fingerprint && !force {
        return Ok(());
    }
    let wanted: Vec<report::Take> = list
        .iter()
        .map(|&(id, from, until)| {
            let old = r.cards.iter().find(|c| c.id == id);
            let same = d.prints.get(&id) == prints.get(&id);
            let gone = !board.iter().any(|c| c.id == id);
            report::Take { id, from, until, keep: old.filter(|_| same || gone).cloned(), prior: old.map(|c| c.files.clone()).unwrap_or_default() }
        })
        .collect();
    let b = report::build(repo, pitlane_home, &wanted);
    let shape = |cs: &[report::CardReport]| cs.iter().map(|c| (c.id, c.state.clone())).collect::<Vec<_>>();
    let moved = shape(&b.cards) != shape(&r.cards);
    if let Some(d) = r.digest.as_mut().filter(|_| moved) {
        d.stale = true;
    }
    // Suggestions already turned into cards stay so; those of a card no longer on the board stay.
    let mut suggestions = b.suggestions;
    for s in &mut suggestions {
        if let Some(o) = r.suggestions.iter().find(|o| o.title.eq_ignore_ascii_case(&s.title)) {
            (s.made, s.dismissed) = (o.made, o.dismissed);
        }
    }
    for o in &r.suggestions {
        if !board.iter().any(|c| c.id == o.card) && !suggestions.iter().any(|s| s.title.eq_ignore_ascii_case(&o.title)) {
            suggestions.push(o.clone());
        }
    }
    // An older digest has a line per suggestion, by position: of no use once they moved.
    if let Some(d) = r.digest.as_mut().filter(|_| !suggestions.iter().map(|s| &s.title).eq(r.suggestions.iter().map(|s| &s.title))) {
        d.suggestions.clear();
    }
    let last_session = sessions.iter().filter(|m| m.cards().any(|c| prints.contains_key(&c))).map(|m| m.ended_at.unwrap_or(m.started_at)).max().unwrap_or(0);
    let last_round = d.rounds.iter().filter_map(|x| x.ended_at).max().unwrap_or(0);
    r.started_at = d.created_at;
    r.ended_at = d.closed_at.unwrap_or(r.ended_at.max(last_session).max(last_round));
    r.cards = b.cards;
    r.suggestions = suggestions;
    r.sessions = b.sessions + usize::from(r.finish.as_ref().is_some_and(|f| f.run.is_some()));
    r.cost_usd = b.cost_usd + r.finish.as_ref().and_then(|f| f.cost_usd).unwrap_or(0.0);
    d.prints = prints;
    d.fingerprint = print;
    report::save(pitlane_home, r)?;
    store(pitlane_home, d)
}

/// The branch's tip now: local, else on the remote. None once it was deleted.
fn tip_of(repo: &Repo, branch: &str) -> Option<String> {
    let local = repo.git.rev_parse(&format!("refs/heads/{branch}")).ok().flatten();
    local.or_else(|| repo.git.rev_parse(&repo.remote_ref(branch)).ok().flatten())
}

/// The production branch that `branch` is already in, if it is. A deleted branch is judged by
/// the last tip the delivery saw, else by a merge commit in production that names it (a branch
/// cleaned up before deliveries kept its tip).
fn in_production(repo: &Repo, branch: &str, seen: Option<&str>) -> Option<String> {
    let production = &repo.flow.flow.production;
    let target = Target::resolve(repo, production).ok()??;
    if let Some(sha) = tip_of(repo, branch).or_else(|| seen.map(str::to_owned)) {
        return lanes::landed(&repo.git, branch, &sha, &target, None).ok()?.map(|_| production.clone());
    }
    let subjects = repo.git.lines(&["log", "--merges", "--fixed-strings", &format!("--grep={branch}"), "--format=%s", &target.sha]).ok()?;
    subjects.iter().any(|l| names_merge_of(l, branch)).then(|| production.clone())
}

/// Whether a merge commit's subject says it merges `branch` itself (not one into it, nor a
/// branch whose name starts the same).
fn names_merge_of(subject: &str, branch: &str) -> bool {
    [format!("Merge {branch}"), format!("Merge branch '{branch}'"), format!("Merge remote-tracking branch 'origin/{branch}'")]
        .iter()
        .any(|p| subject.strip_prefix(p.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ':', '\'', ','])))
}

/// The production branch an open delivery is already in, once some of its work landed there.
fn shipped(repo: &Repo, r: &Report, d: &Delivery) -> Option<String> {
    if d.closed_at.is_some() || !r.cards.iter().any(|c| c.state == "done") {
        return None;
    }
    in_production(repo, &d.branch, d.tip.as_deref())
}

/// A delivery someone merged into production and cleaned up outside Pitlane: its branch is gone
/// from every repository of the project and none of its rounds or cards is still at work. There
/// is nothing left to send or conclude, so it concludes by itself instead of showing empty counts.
fn merged_outside(repo: &Repo, r: &Report, d: &Delivery) -> bool {
    // Only the last round can still be going: one left open under a later round was cut short.
    let idle = d.rounds.last().is_none_or(|x| x.ended_at.is_some())
        && !r.cards.iter().any(|c| matches!(c.state.as_str(), "queued" | "running" | "verifying"));
    idle && project(repo).iter().all(|rr| tip_of(rr, &d.branch).is_none())
}

fn with(mut r: Report, d: Delivery) -> Report {
    r.delivery = Some(d);
    r
}

/// Reports from before deliveries, aimed at a branch, become deliveries once: the newest one of
/// each branch stays open (the work there may go on) unless the branch is in production already;
/// the others are concluded as they were.
fn adopt(repo: &Repo, pitlane_home: &Path, reports: &[Report]) -> Vec<Delivery> {
    let mut known = all(pitlane_home);
    for r in reports {
        let Some(branch) = &r.into else { continue };
        if known.iter().any(|d| d.report == r.id) {
            continue;
        }
        let newest = !reports.iter().any(|o| o.into.as_ref() == Some(branch) && o.started_at > r.started_at);
        let open_already = known.iter().any(|d| d.repo == r.repo && &d.branch == branch && d.closed_at.is_none());
        let d = Delivery {
            report: r.id.clone(),
            repo: r.repo.clone(),
            branch: branch.clone(),
            created_at: r.started_at,
            closed_at: (!newest || open_already || in_production(repo, branch, None).is_some()).then_some(r.ended_at),
            rounds: vec![Round { started_at: r.started_at, ended_at: Some(r.ended_at), cards: r.cards.iter().map(|c| c.id).collect() }],
            fingerprint: String::new(),
            tip: None,
            prints: BTreeMap::new(),
            shipped: None,
            sent: Vec::new(),
        };
        if store(pitlane_home, &d).is_ok() {
            known.push(d);
        }
    }
    known
}

/// A repository's reports, newest first, each delivery's brought up to date and attached.
pub fn list(repo: &Repo, pitlane_home: &Path) -> Vec<Report> {
    let mut reports = report::list(pitlane_home, &repo.root);
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let known = adopt(repo, pitlane_home, &reports);
    for r in &mut reports {
        let Some(mut d) = known.iter().find(|d| d.report == r.id).cloned() else { continue };
        let _ = refresh(repo, pitlane_home, r, &mut d, &known, false);
        if d.closed_at.is_none() {
            let tip = tip_of(repo, &d.branch);
            if tip.is_some() && tip != d.tip {
                d.tip = tip;
                let _ = store(pitlane_home, &d);
            }
        }
        d.shipped = shipped(repo, r, &d);
        if d.shipped.is_some() && merged_outside(repo, r, &d) {
            let now = now_secs();
            d.closed_at = Some(now);
            r.ended_at = now;
            if report::save(pitlane_home, r).is_err() || store(pitlane_home, &d).is_err() {
                d.closed_at = None;
            }
        }
        r.delivery = Some(d);
    }
    reports.sort_by_key(|r| std::cmp::Reverse(r.ended_at));
    reports
}

fn get(pitlane_home: &Path, id: &str) -> Result<(Report, Delivery)> {
    let r = report::get(pitlane_home, id)?;
    let d = load(pitlane_home, id).ok_or_else(|| anyhow::anyhow!("report {id} is not a delivery"))?;
    Ok((r, d))
}

/// A Run all into `branch` begins: it joins the open delivery of that branch, or starts one.
/// How the cards are worked and the instructions are the delivery's from now on.
pub fn begin(repo: &Repo, pitlane_home: &Path, branch: &str, direct: bool, instructions: &str, ids: &[u32]) -> Result<Report> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_secs();
    let open = all(pitlane_home).into_iter().find(|d| d.repo == repo.root && d.branch == branch && d.closed_at.is_none() && report::get(pitlane_home, &d.report).is_ok());
    let (mut r, mut d) = match open {
        Some(d) => (report::get(pitlane_home, &d.report)?, d),
        None => {
            let id = report::new_id(pitlane_home);
            let started = now.saturating_sub(5);
            let r = Report {
                id: id.clone(),
                repo: repo.root.clone(),
                repo_name: repo.name.clone(),
                started_at: started,
                ended_at: now,
                into: Some(branch.to_owned()),
                direct,
                instructions: String::new(),
                cards: Vec::new(),
                sessions: 0,
                cost_usd: 0.0,
                finish: None,
                suggestions: Vec::new(),
                digest: None,
                outline: None,
                delivery: None,
            };
            let d = Delivery { report: id, repo: repo.root.clone(), branch: branch.to_owned(), created_at: started, closed_at: None, rounds: Vec::new(), fingerprint: String::new(), tip: tip_of(repo, branch), prints: BTreeMap::new(), shipped: None, sent: Vec::new() };
            (r, d)
        }
    };
    r.direct = direct;
    r.instructions = instructions.trim().to_owned();
    // The cards it takes are the delivery's from now on (a card another delivery had comes here).
    // A round still open was cut short (the app closed mid Run all): it is over now.
    for x in d.rounds.iter_mut().filter(|x| x.ended_at.is_none()) {
        x.ended_at = Some(now);
    }
    d.rounds.push(Round { started_at: now.saturating_sub(5), ended_at: None, cards: ids.to_vec() });
    report::save(pitlane_home, &r)?;
    store(pitlane_home, &d)?;
    Ok(with(r, d))
}

/// A Run all of the delivery is over: what it took is recorded and the report rebuilt.
pub fn end_round(repo: &Repo, pitlane_home: &Path, id: &str, ids: &[u32]) -> Result<Report> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut r, mut d) = get(pitlane_home, id)?;
    let now = now_secs();
    if d.rounds.last().is_none_or(|x| x.ended_at.is_some()) {
        d.rounds.push(Round { started_at: now, ended_at: None, cards: Vec::new() });
    }
    let round = d.rounds.last_mut().expect("a round");
    round.ended_at = Some(now);
    for &c in ids {
        if !round.cards.contains(&c) {
            round.cards.push(c);
        }
    }
    r.ended_at = r.ended_at.max(now);
    refresh(repo, pitlane_home, &mut r, &mut d, &all(pitlane_home), true)?;
    Ok(with(r, d))
}

/// The cards of delivery `id` as its report lists them: what the closing step works on.
pub fn cards_of(pitlane_home: &Path, id: &str) -> Result<Vec<u32>> {
    Ok(report::get(pitlane_home, id)?.cards.iter().map(|c| c.id).collect())
}

/// A branch that concluding a delivery merges into its target: the delivery's own branch (when
/// the target is another lane), or a card's lane whose work is not there yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// The cards' lanes of delivery `id` as (lane, card, title): what may still join its branch, in
/// every repository of the project (a card's lane has the same name in each). A card worked
/// directly in the branch has no lane of its own.
fn card_lanes(repo: &Repo, pitlane_home: &Path, id: &str, own: &str) -> Result<Vec<(String, u32, String)>> {
    let (board, _) = cards::list(repo)?;
    let mut out: Vec<(String, u32, String)> = Vec::new();
    for cid in cards_of(pitlane_home, id)? {
        let Some(c) = board.iter().find(|c| c.id == cid) else { continue };
        let Some(lane) = c.lane.as_deref() else { continue };
        if c.direct() || lane == own || repo.flow.flow.is_trunk(lane) || out.iter().any(|(l, ..)| l == lane) {
            continue;
        }
        out.push((lane.to_owned(), c.id, c.title.clone()));
    }
    Ok(out)
}

fn has_local(rr: &Repo, b: &str) -> bool {
    rr.git.rev_parse(&format!("refs/heads/{b}")).ok().flatten().is_some()
}

/// Whether `b` (a local branch) has commits that `of` lacks.
fn ahead_of(rr: &Repo, b: &str, of: &str) -> bool {
    commits_missing(rr, &format!("refs/heads/{b}"), of) > 0
}

/// How many commits of `rev` are not in `of`.
fn commits_missing(rr: &Repo, rev: &str, of: &str) -> usize {
    rr.git.run(&["rev-list", "--count", &format!("{of}..{rev}")]).ok().and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(0)
}

/// What joining `own` and then going into `target` takes in repository `rr`: `own` itself when
/// it is not all in the target, then each lane with commits in neither. A target `rr` does not
/// have is an error when `strict`, nothing otherwise (a related repository may lack a lane).
fn pending_in(rr: &Repo, own: &str, lanes: &[(String, u32, String)], target: &str, strict: bool) -> Result<Vec<Pending>> {
    let flow = &rr.flow.flow;
    let tref = if flow.is_trunk(target) {
        match Target::resolve(rr, target)? {
            Some(t) => t.refname,
            None if strict => bail!("{target} not found"),
            None => return Ok(Vec::new()),
        }
    } else {
        if !has_local(rr, target) {
            if strict {
                bail!("no local branch {target}");
            }
            return Ok(Vec::new());
        }
        format!("refs/heads/{target}")
    };
    let mut out: Vec<Pending> = Vec::new();
    let mine = has_local(rr, own);
    if own != target && mine && ahead_of(rr, own, &tref) {
        out.push(Pending { branch: own.to_owned(), card: None, title: None });
    }
    let own_ref = format!("refs/heads/{own}");
    for (lane, card, title) in lanes {
        if lane == target || flow.is_trunk(lane) || !has_local(rr, lane) || out.iter().any(|p| &p.branch == lane) {
            continue;
        }
        if ahead_of(rr, lane, &tref) && (!mine || ahead_of(rr, lane, &own_ref)) {
            out.push(Pending { branch: lane.clone(), card: Some(*card), title: Some(title.clone()) });
        }
    }
    Ok(out)
}

/// What concluding delivery `id` into `target` takes, in order: its branch first when it is not
/// all in the target yet (that merge carries every card that landed in it), then each card's lane
/// with commits in neither. Only this repository: `conclusion` covers the related ones.
///
/// The target is a lane, or a stage (dev, main): a stage gets the delivery's branch through the
/// merge queue, as shipping it from Lanes does, once the lanes listed were merged into it.
pub fn pending(repo: &Repo, pitlane_home: &Path, id: &str, target: &str) -> Result<Vec<Pending>> {
    let (_, d) = get(pitlane_home, id)?;
    if repo.flow.flow.is_trunk(target) && repo.flow.flow.forbids(&d.branch, target) {
        bail!("{} forbids merging {} into {target}", crate::flow::FLOW_PATH, d.branch);
    }
    let lanes = card_lanes(repo, pitlane_home, id, &d.branch)?;
    pending_in(repo, &d.branch, &lanes, target, true)
}

/// One repository's side of a conclusion: the project's own first, then each related one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoPlan {
    /// The folder's name (`amity-games`).
    pub name: String,
    pub root: PathBuf,
    /// The delivery's branch exists here.
    pub exists: bool,
    /// The cards' lanes here whose work is not in the delivery's branch yet.
    pub lanes: Vec<Pending>,
    /// The targets this repository's branch goes into (the others have all of it).
    pub to: Vec<String>,
}

/// What concluding a delivery into several branches does: the cards' lanes join its own branch
/// first, then that branch goes into each target, in order, in every repository of the project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conclusion {
    /// The delivery's own branch, where everything is put together.
    pub branch: String,
    /// The cards' lanes whose work is not in it yet, in this repository.
    pub lanes: Vec<Pending>,
    /// The targets it then goes into (a stage by the merge queue, a lane on this machine), in the
    /// order given; the ones every repository has all of already are left out.
    pub to: Vec<String>,
    /// Repository by repository, this one first; a related repository with nothing of the
    /// delivery is left out.
    #[serde(default)]
    pub repos: Vec<RepoPlan>,
}

/// The project's repositories: this one, then the related ones that open.
pub fn project(repo: &Repo) -> Vec<Repo> {
    let mut out = vec![repo.clone()];
    for root in related::roots(repo) {
        if let Ok(rr) = related::open(repo, &root) {
            out.push(rr);
        }
    }
    out
}

/// What concluding delivery `id` into `targets` (its own branch left out) takes. No target: only
/// the cards' lanes join its branch.
pub fn conclusion(repo: &Repo, pitlane_home: &Path, id: &str, targets: &[String]) -> Result<Conclusion> {
    let (_, d) = get(pitlane_home, id)?;
    let own = d.branch.clone();
    let mut wanted: Vec<String> = Vec::new();
    for t in targets.iter().map(|t| t.trim()).filter(|t| !t.is_empty() && *t != own) {
        if !wanted.iter().any(|w| w == t) {
            if repo.flow.flow.is_trunk(t) && repo.flow.flow.forbids(&own, t) {
                bail!("{} forbids merging {own} into {t}", crate::flow::FLOW_PATH);
            }
            wanted.push(t.to_owned());
        }
    }
    let lanes = card_lanes(repo, pitlane_home, id, &own)?;
    let mut out = Conclusion { branch: own.clone(), ..Default::default() };
    for (i, rr) in project(repo).iter().enumerate() {
        let here = i == 0;
        let mut plan = RepoPlan { name: rr.name.clone(), root: rr.root.clone(), exists: has_local(rr, &own), ..Default::default() };
        let mut carried: Vec<String> = Vec::new();
        for t in if wanted.is_empty() { vec![own.clone()] } else { wanted.clone() } {
            for p in pending_in(rr, &own, &lanes, &t, here)? {
                if p.branch == own {
                    carried.push(t.clone());
                } else if !plan.lanes.iter().any(|l| l.branch == p.branch) {
                    plan.lanes.push(p);
                }
            }
        }
        // A lane joining the branch makes it new to every target.
        plan.to = wanted.iter().filter(|t| !plan.lanes.is_empty() || carried.contains(t)).cloned().collect();
        if here {
            out.lanes = plan.lanes.clone();
        } else if !plan.exists && plan.lanes.is_empty() {
            continue;
        }
        out.repos.push(plan);
    }
    out.to = wanted.into_iter().filter(|t| out.repos.iter().any(|r| r.to.contains(t))).collect();
    Ok(out)
}

/// Where a delivery stands in one repository: what of it each stage lacks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoTrack {
    pub name: String,
    pub root: PathBuf,
    /// The delivery's branch exists here.
    pub exists: bool,
    /// Its commits not in production.
    pub ahead: usize,
    /// The cards' lanes here with work not in the branch yet.
    pub lanes: usize,
    /// Stage by stage (integration first): how many of its commits that stage lacks.
    pub missing: Vec<(String, usize)>,
}

/// Where a delivery stands in every repository of the project, for the Board's track.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: String,
    pub branch: String,
    /// The flow's stages, integration first.
    pub stages: Vec<String>,
    pub repos: Vec<RepoTrack>,
    pub sent: Vec<Sent>,
}

/// Where delivery `id` stands, from what this machine knows of the remote (no fetch).
pub fn track(repo: &Repo, pitlane_home: &Path, id: &str) -> Result<Track> {
    let (_, d) = get(pitlane_home, id)?;
    let flow = &repo.flow.flow;
    let stages: Vec<String> = flow.stages().map(str::to_owned).chain([flow.production.clone()]).collect();
    let lanes = card_lanes(repo, pitlane_home, id, &d.branch)?;
    let mut out = Track { id: id.to_owned(), branch: d.branch.clone(), stages: stages.clone(), repos: Vec::new(), sent: d.sent.clone() };
    for (i, rr) in project(repo).iter().enumerate() {
        let exists = has_local(rr, &d.branch);
        let waiting = if exists { pending_in(rr, &d.branch, &lanes, &d.branch, false)?.len() } else { lanes.iter().filter(|(l, ..)| has_local(rr, l)).count() };
        if i > 0 && !exists && waiting == 0 {
            continue;
        }
        let tip = format!("refs/heads/{}", d.branch);
        let missing = stages
            .iter()
            .map(|s| {
                let n = match Target::resolve(rr, s).ok().flatten() {
                    Some(t) if exists => commits_missing(rr, &tip, &t.refname),
                    _ => 0,
                };
                (s.clone(), n)
            })
            .collect::<Vec<_>>();
        let ahead = missing.last().map(|m| m.1).unwrap_or(0);
        out.repos.push(RepoTrack { name: rr.name.clone(), root: rr.root.clone(), exists, ahead, lanes: waiting, missing });
    }
    Ok(out)
}

/// Delivery `id` went into `to` (stages) and stays open: the track says when.
pub fn record_sent(pitlane_home: &Path, id: &str, to: &[String]) -> Result<()> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut d) = load(pitlane_home, id) else { bail!("no delivery {id}") };
    let at = now_secs();
    d.sent.extend(to.iter().map(|t| Sent { to: t.clone(), at }));
    store(pitlane_home, &d)
}

/// What cleaning a delivery did in one repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cleaned {
    pub name: String,
    /// Branches deleted (with their worktrees and remote branches).
    pub deleted: Vec<String>,
    /// Branches kept, and why.
    pub kept: Vec<(String, String)>,
}

/// The branches a delivery made: its own and its cards' lanes.
pub fn branches_of(repo: &Repo, pitlane_home: &Path, id: &str) -> Result<Vec<String>> {
    let (_, d) = get(pitlane_home, id)?;
    let mut out = vec![d.branch.clone()];
    out.extend(card_lanes(repo, pitlane_home, id, &d.branch)?.into_iter().map(|(l, ..)| l));
    Ok(out)
}

/// Deletes what delivery `id` leaves behind once it is in production, in every repository of the
/// project: its branch and its cards' lanes, local and remote, with their worktrees, as Lanes'
/// clean does (proved in production, worktree clean, never the main checkout; undone from
/// Lanes). `busy`: branches a session works in now, kept.
pub fn clean(repo: &Repo, pitlane_home: &Path, id: &str, busy: &[String]) -> Result<Vec<Cleaned>> {
    let mine = branches_of(repo, pitlane_home, id)?;
    let mut out = Vec::new();
    for rr in project(repo) {
        let mut c = Cleaned { name: rr.name.clone(), ..Default::default() };
        let present: Vec<&String> = mine.iter().filter(|b| has_local(&rr, b) || rr.remote_sha(b).ok().flatten().is_some()).collect();
        if present.is_empty() {
            continue;
        }
        let yard = lanes::yard(&rr, lanes::YardOptions { fetch: true, github: false })?;
        let plan = crate::actions::plan_clean(&rr, &yard)?;
        let mut items = Vec::new();
        for b in present {
            if busy.contains(b) {
                c.kept.push((b.clone(), "a session works in it".into()));
            } else if let Some(i) = plan.items.iter().find(|i| &i.branch == b) {
                items.push(i.clone());
            } else if let Some(s) = plan.skipped.iter().find(|s| &s.branch == b) {
                c.kept.push((b.clone(), s.reason.clone()));
            } else if let Some(l) = yard.lanes.iter().find(|l| &l.branch == b && l.status == lanes::Status::New && l.ahead == 0) {
                // Made for the delivery and never given a commit (a repository the work did not
                // touch): nothing to lose, it goes too.
                match &l.worktree {
                    Some(w) if w.is_main || w.is_current => c.kept.push((b.clone(), "checked out where you work".into())),
                    Some(w) if w.dirty > 0 => c.kept.push((b.clone(), "its worktree has uncommitted changes".into())),
                    _ if l.remote_sha.as_ref().is_some_and(|r| *r != l.sha) => c.kept.push((b.clone(), "the remote branch has commits that are not here".into())),
                    w => items.push(crate::actions::CleanItem {
                        branch: b.clone(),
                        sha: l.sha.clone(),
                        local: l.local,
                        how: Some(lanes::Landed::Ancestor),
                        worktree: w.as_ref().map(|w| w.path.clone()),
                        remote_sha: l.remote_sha.clone(),
                        delete_remote: l.remote_sha.is_some(),
                    }),
                }
            } else {
                let why = match yard.lanes.iter().find(|l| &l.branch == b).map(|l| l.status) {
                    Some(lanes::Status::ShippedDirty) => "its worktree has uncommitted changes".to_owned(),
                    Some(lanes::Status::Shipped) => "the flow's cleanup is \"never\"".to_owned(),
                    _ => format!("not all of it is in {}", rr.flow.flow.production),
                };
                c.kept.push((b.clone(), why));
            }
        }
        let done = crate::actions::execute_clean(&rr, &crate::actions::CleanPlan { items, skipped: Vec::new() })?;
        for o in done {
            match o.error {
                None => c.deleted.push(o.branch),
                Some(e) => c.kept.push((o.branch, e)),
            }
        }
        out.push(c);
    }
    Ok(out)
}

/// A card landed lane `lane` in `into`: the lane goes in every repository of the project where
/// all of it is in `into` there (flow `[delivery] drop_landed`). Answers where it went.
pub fn drop_landed(repo: &Repo, lane: &str, into: &str) -> Vec<String> {
    if !repo.flow.delivery.drop_landed {
        return Vec::new();
    }
    project(repo).iter().filter(|rr| crate::actions::drop_merged_lane(rr, lane, into).unwrap_or(false)).map(|rr| rr.name.clone()).collect()
}

/// The deliveries of repository `root`, whatever their state.
pub fn of_repo(pitlane_home: &Path, root: &Path) -> Vec<Delivery> {
    all(pitlane_home).into_iter().filter(|d| d.repo == root).collect()
}

/// The cards of delivery `id` that have a lane of their own, as (card, lane, title).
pub fn card_titles(repo: &Repo, pitlane_home: &Path, id: &str) -> Vec<(u32, String, String)> {
    let Ok((_, d)) = get(pitlane_home, id) else { return Vec::new() };
    card_lanes(repo, pitlane_home, id, &d.branch).unwrap_or_default().into_iter().map(|(l, c, t)| (c, l, t)).collect()
}

/// The report of delivery `id`, with the delivery attached.
pub fn report_of(pitlane_home: &Path, id: &str) -> Result<Report> {
    let (r, d) = get(pitlane_home, id)?;
    Ok(with(r, d))
}

/// The person concludes the delivery, with what the closing step did if it ran.
pub fn close(repo: &Repo, pitlane_home: &Path, id: &str, finish: Option<Finish>) -> Result<Report> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut r, mut d) = get(pitlane_home, id)?;
    if d.closed_at.is_some() {
        bail!("this delivery is concluded already");
    }
    if finish.is_some() {
        r.finish = finish;
    }
    refresh(repo, pitlane_home, &mut r, &mut d, &all(pitlane_home), true)?;
    let now = now_secs();
    d.closed_at = Some(now);
    r.ended_at = now;
    report::save(pitlane_home, &r)?;
    store(pitlane_home, &d)?;
    Ok(with(r, d))
}

/// A concluded delivery opens again; another open one on the same branch keeps it closed.
pub fn reopen(repo: &Repo, pitlane_home: &Path, id: &str) -> Result<Report> {
    let _w = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut r, mut d) = get(pitlane_home, id)?;
    if all(pitlane_home).iter().any(|o| o.report != d.report && o.repo == d.repo && o.branch == d.branch && o.closed_at.is_none() && report::get(pitlane_home, &o.report).is_ok()) {
        bail!("{} has another delivery open: conclude it first", d.branch);
    }
    d.closed_at = None;
    refresh(repo, pitlane_home, &mut r, &mut d, &all(pitlane_home), true)?;
    Ok(with(r, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: u32, target: Option<&str>) -> cards::Card {
        cards::Card { id, title: format!("c{id}"), target: target.map(str::to_owned), created: String::new(), updated: String::new(), ..Default::default() }
    }

    fn run(card: u32, at: u64) -> runs::RunMeta {
        runs::RunMeta { id: format!("{card}-{at}"), card, started_at: at, ..Default::default() }
    }

    fn delivery(report: &str, created: u64, rounds: Vec<(u64, Vec<u32>)>) -> Delivery {
        Delivery {
            report: report.into(),
            repo: PathBuf::from("/r"),
            branch: format!("feat/{report}"),
            created_at: created,
            closed_at: None,
            rounds: rounds.into_iter().map(|(at, cards)| Round { started_at: at, ended_at: Some(at + 50), cards }).collect(),
            fingerprint: String::new(),
            tip: None,
            prints: BTreeMap::new(),
            shipped: None,
            sent: Vec::new(),
        }
    }

    #[test]
    fn takes_the_rounds_then_cards_worked_into_the_branch() {
        let d = delivery("x", 100, vec![(100, vec![3, 1]), (150, vec![1, 7])]);
        let board = vec![card(1, Some("feat/x")), card(3, Some("feat/old")), card(9, Some("feat/x")), card(8, Some("feat/x")), card(5, Some("feat/y")), card(6, Some("feat/x"))];
        // 9 and 8 were worked into the branch outside any recorded round; 6 never ran; 4 ran before.
        let sessions = vec![run(9, 300), run(8, 250), run(5, 260), run(1, 120), run(4, 90)];
        let ids: Vec<(u32, u64)> = takes(&d, &[], &board, &sessions).into_iter().map(|(id, from, _)| (id, from)).collect();
        assert_eq!(ids, vec![(3, 100), (1, 100), (7, 150), (8, 250), (9, 300)]);
    }

    #[test]
    fn a_card_taken_by_a_later_delivery_counts_there_from_then_on() {
        let old = delivery("old", 100, vec![(100, vec![1, 2])]);
        let new = delivery("new", 500, vec![(500, vec![1])]);
        let both = [old.clone(), new.clone()];
        assert_eq!(takes(&old, &both, &[], &[]), vec![(1, 100, 500), (2, 100, u64::MAX)]);
        assert_eq!(takes(&new, &both, &[], &[]), vec![(1, 500, u64::MAX)]);
        let mut closed = old.clone();
        closed.closed_at = Some(300);
        assert_eq!(takes(&closed, &both, &[], &[]), vec![(1, 100, 300), (2, 100, 300)]);
    }

    #[test]
    fn a_merge_names_its_own_branch_only() {
        assert!(names_merge_of("Merge feat/22-11-2026: Breach Strike's new mark", "feat/22-11-2026"));
        assert!(names_merge_of("Merge feat/24-11-2026 no mini-mapa", "feat/24-11-2026"));
        assert!(names_merge_of("Merge branch 'feat/x'", "feat/x"));
        assert!(!names_merge_of("Merge feat/4-drum into feat/24-11-2026", "feat/24-11-2026"));
        assert!(!names_merge_of("Merge feat/22-11-2026 into dev", "feat/2"));
        assert!(!names_merge_of("Merge feat/22-11-2026x", "feat/22-11-2026"));
    }

    #[test]
    fn a_card_print_follows_its_state_and_runs() {
        let board = vec![card(1, Some("feat/x"))];
        let t = (1, 0, u64::MAX);
        let a = print_of(t, &board, &[run(1, 10)]);
        assert_eq!(a, print_of(t, &board, &[run(1, 10), run(2, 20)]));
        assert_ne!(a, print_of(t, &board, &[run(1, 10), run(1, 20)]));
        assert_ne!(a, print_of((1, 15, u64::MAX), &board, &[run(1, 10)]));
        let mut moved = board.clone();
        moved[0].state = cards::CardState::Done;
        assert_ne!(a, print_of(t, &moved, &[run(1, 10)]));
    }
}
