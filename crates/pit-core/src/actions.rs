//! What `pit` does to a repository: init, new, ship, clean, undo.
//! Each risky action is split into a `plan_*` (read-only) and an `execute_*`, so the
//! caller can show the plan and ask before anything is pushed or deleted.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::flow::FLOW_PATH;
use crate::lanes::{self, Landed, Status, Target, Yard, dirty_count, landed};
use crate::time::now_secs;
use crate::trash::{self, Entry};
use crate::{Repo, Worktree};

// ---------------------------------------------------------------- init

#[derive(Debug, Serialize)]
pub struct InitReport {
    /// Path written, or `None` if a flow file already existed.
    pub flow_written: Option<PathBuf>,
    pub rerere_was_on: bool,
}

pub fn init(repo: &Repo, force: bool) -> Result<InitReport> {
    let path = repo.cwd_root.join(FLOW_PATH);
    let flow_written = if path.exists() && !force {
        None
    } else {
        fs::create_dir_all(path.parent().expect("flow path has a parent"))?;
        fs::write(&path, crate::flow::template_for(&repo.git, &repo.flow.flow.remote)).with_context(|| format!("could not write {}", path.display()))?;
        Some(path)
    };
    let rerere_was_on = repo.git.config_get("rerere.enabled")?.as_deref() == Some("true");
    repo.git.config_set("rerere.enabled", "true")?;
    Ok(InitReport { flow_written, rerere_was_on })
}

// ---------------------------------------------------------------- new

#[derive(Debug, Clone, Copy)]
pub struct NewOptions {
    pub fetch: bool,
    pub setup: bool,
}

/// Where a lane's git config says its worktree's setup command has not run to its end yet.
fn setup_key(branch: &str) -> String {
    format!("branch.{branch}.pitSetup")
}

/// Leaves the setup command of a lane just made for later (`run_setup`), noted on the lane: a
/// run stopped meanwhile leaves it due, and the lane's next run does it.
pub fn defer_setup(repo: &Repo, branch: &str) -> Result<()> {
    if repo.flow.worktree.setup.is_some() {
        repo.git.config_set(&setup_key(branch), "due")?;
    }
    Ok(())
}

/// The setup command still due in `branch`'s worktree, if any.
pub fn setup_due(repo: &Repo, branch: &str) -> Option<String> {
    let due = repo.git.config_get(&setup_key(branch)).ok().flatten()?;
    (due == "due").then(|| repo.flow.worktree.setup.clone()).flatten()
}

/// Runs the setup command left for later: whether it passed, and the end of what it printed.
/// Killed (stopped, or out of time) it is an error and stays due; failed, it is not tried again.
pub fn run_setup(repo: &Repo, branch: &str, worktree: &Path) -> Result<(bool, String)> {
    let Some(cmd) = setup_due(repo, branch) else { return Ok((true, String::new())) };
    let ran = shell(&cmd, worktree)?;
    repo.git.config_set(&setup_key(branch), "done")?;
    Ok((ran.ok, ran.tail))
}

#[derive(Debug, Serialize)]
pub struct NewReport {
    pub branch: String,
    pub path: PathBuf,
    pub base: String,
    pub base_sha: String,
    pub copied: Vec<String>,
    pub missing: Vec<String>,
    pub cloned: Vec<String>,
    /// `Some(false)` if the setup command failed.
    pub setup_ok: Option<bool>,
}

/// Refuses what git would not take as a branch name, a name starting with '-' (an option to
/// every git command it reaches) among them. Names can come from a card, which agents edit.
pub fn check_branch(repo: &Repo, branch: &str) -> Result<()> {
    if branch.starts_with('-') || repo.git.raw(&["check-ref-format", "--branch", branch])?.0 != 0 {
        bail!("{branch:?} is not a valid branch name");
    }
    Ok(())
}

pub fn new_lane(repo: &Repo, branch: &str, opts: NewOptions) -> Result<NewReport> {
    new_lane_from(repo, branch, opts, None)
}

/// A new lane that starts from `from` when that is a lane (Run all into a feature branch: its
/// newest local work). A trunk or nothing means the flow's base, freshly fetched.
pub fn new_lane_from(repo: &Repo, branch: &str, opts: NewOptions, from: Option<&str>) -> Result<NewReport> {
    let flow = &repo.flow.flow;
    let from = from.filter(|f| !flow.is_trunk(f));
    check_branch(repo, branch)?;
    if flow.is_trunk(branch) {
        bail!("{branch} is a trunk branch of this flow, not a lane");
    }
    if repo.git.rev_parse(&format!("refs/heads/{branch}"))?.is_some() {
        bail!("branch {branch} already exists");
    }
    if opts.fetch {
        repo.fetch_shared()?;
    }
    // A branch that already exists on the remote is checked out tracking it, never restarted from base.
    let existing = repo.remote_sha(branch)?;
    if existing.is_none() && !flow.name_allowed(branch) {
        bail!("{branch} does not match the naming rule {:?} in {FLOW_PATH}", flow.naming);
    }
    let path = free_worktree_path(repo, branch)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let path_s = path.to_string_lossy();
    let (base_name, base_sha) = match existing {
        Some(sha) => {
            let remote_branch = format!("{}/{branch}", flow.remote);
            repo.git
                .without_hooks()
                .run(&["worktree", "add", "--quiet", "--track", "-b", branch, &path_s, &remote_branch])?;
            (remote_branch, sha)
        }
        None if from.is_some() => {
            let from = from.unwrap_or_default();
            let sha = match repo.git.rev_parse(&format!("refs/heads/{from}"))? {
                Some(s) => s,
                None => repo.git.rev_parse(&repo.remote_ref(from))?.with_context(|| format!("branch {from} not found"))?,
            };
            repo.git.without_hooks().run(&["worktree", "add", "--quiet", "--no-track", "-b", branch, &path_s, &sha])?;
            repo.git.config_set(&format!("branch.{branch}.pitBase"), &sha)?;
            repo.git.config_set(&format!("branch.{branch}.pitFrom"), from)?;
            (from.to_owned(), sha)
        }
        None => {
            let Some(base) = Target::resolve(repo, &flow.base)? else {
                bail!("base branch {} not found", flow.base);
            };
            repo.git
                .without_hooks()
                .run(&["worktree", "add", "--quiet", "--no-track", "-b", branch, &path_s, &base.sha])?;
            repo.git.config_set(&format!("branch.{branch}.pitBase"), &base.sha)?;
            (format!("{}/{}", flow.remote, flow.base), base.sha)
        }
    };

    // The branch and its worktree exist from here on. If filling the worktree fails (a copy, the
    // setup stopped), both go again: the next try starts clean instead of finding "branch already exists".
    let filled = fill_worktree(repo, &path, opts.setup);
    let (copied, missing, cloned, setup_ok) = match filled {
        Ok(f) => f,
        Err(e) => {
            let _ = repo.git.run(&["worktree", "remove", "--force", &path_s]);
            let _ = repo.git.run(&["branch", "-D", branch]);
            return Err(e);
        }
    };

    Ok(NewReport {
        branch: branch.to_owned(),
        path,
        base: base_name,
        base_sha,
        copied,
        missing,
        cloned,
        setup_ok,
    })
}

/// The worktree of an existing local branch, creating one under the flow's root when it has none.
/// Lands a lane in a branch that is not a trunk, on this machine: a merge commit in that
/// branch's worktree, nothing pushed (the branch ships later like any lane). A conflict is
/// undone and reported. The worktree must be clean, so nobody's edits are mixed in.
pub fn land_local(repo: &Repo, branch: &str, into: &str) -> Result<Result<String, Vec<String>>> {
    check_branch(repo, branch)?;
    check_branch(repo, into)?;
    let wt = ensure_worktree(repo, into)?;
    let g = crate::git::Git::new(&wt).without_hooks();
    if !g.run(&["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty() {
        bail!("{into} has changes that are not committed in {}; commit or stash them, then retry", wt.display());
    }
    let msg = format!("Merge {branch} into {into}");
    // Another git in this worktree (an editor, a terminal) holds index.lock for a moment: the
    // merge is tried again shortly instead of failing the card.
    let mut tries = 0;
    loop {
        tries += 1;
        let (code, _, err) = g.raw(&["merge", "--no-ff", "--no-edit", "-m", &msg, branch])?;
        if code == 0 {
            return Ok(Ok(g.run(&["rev-parse", "HEAD"])?.trim().to_owned()));
        }
        let files: Vec<String> = g.run(&["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().map(str::to_owned).collect();
        if !files.is_empty() {
            let _ = g.raw(&["merge", "--abort"]);
            return Ok(Err(files));
        }
        if err.contains("index.lock") && tries < 20 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            continue;
        }
        let _ = g.raw(&["merge", "--abort"]);
        bail!("git could not merge {branch} into {into}: {}", err.trim());
    }
}

/// The merge a session left unfinished in worktree `dir` (it ran out of turns mid-merge): the
/// branch it is taking in, or its commit when no branch points there. None: no merge in progress.
pub fn merge_in_progress(dir: &Path) -> Option<String> {
    let g = crate::git::Git::new(dir);
    let (code, sha, _) = g.raw(&["rev-parse", "-q", "--verify", "MERGE_HEAD"]).ok()?;
    let sha = sha.trim();
    if code != 0 || sha.is_empty() {
        return None;
    }
    let name = g.run(&["name-rev", "--name-only", "--no-undefined", "--refs=refs/heads/*", sha]).ok().map(|n| n.trim().to_owned());
    Some(name.filter(|n| !n.is_empty() && !n.contains(['~', '^'])).unwrap_or_else(|| sha.to_owned()))
}

pub fn ensure_worktree(repo: &Repo, branch: &str) -> Result<PathBuf> {
    if let Some(w) = repo.worktrees()?.into_iter().find(|w| w.branch.as_deref() == Some(branch) && !w.prunable) {
        return Ok(w.path);
    }
    if repo.git.rev_parse(&format!("refs/heads/{branch}"))?.is_none() {
        bail!("no local branch {branch}");
    }
    let path = free_worktree_path(repo, branch)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    repo.git.without_hooks().run(&["worktree", "add", "--quiet", &path.to_string_lossy(), branch])?;
    Ok(path)
}

/// Where a new worktree for `branch` goes: the flow's path, or, when that is taken (`fix/a` and
/// `fix-a` fill in the same folder), the same with a short hash of the branch's real name.
/// `branch`, or `branch-2`, `branch-3`… when a branch of that name is already here or on the
/// remote: a card reopened after its work landed keeps its old lane, and starts a new one.
pub fn free_branch(repo: &Repo, branch: &str) -> Result<String> {
    let taken = |b: &str| -> Result<bool> {
        Ok(repo.git.rev_parse(&format!("refs/heads/{b}"))?.is_some() || repo.remote_sha(b)?.is_some())
    };
    if !taken(branch)? {
        return Ok(branch.to_owned());
    }
    for n in 2..100 {
        let b = format!("{branch}-{n}");
        if !taken(&b)? {
            return Ok(b);
        }
    }
    bail!("branch {branch} and its numbered variants already exist")
}

fn free_worktree_path(repo: &Repo, branch: &str) -> Result<PathBuf> {
    let path = repo.flow.worktree.path_for(&repo.home, &repo.name, branch);
    if !path.exists() {
        return Ok(path);
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!("-{}", crate::fsutil::short_hash(branch)));
    let other = path.with_file_name(name);
    if other.exists() {
        bail!("{} and {} already exist; neither is a worktree of {branch}", path.display(), other.display());
    }
    Ok(other)
}

/// The `node_modules` folders of the main checkout a new worktree at `path` goes without: beside
/// each versioned package.json the worktree has too, where git ignores them.
fn own_node_modules(repo: &Repo, path: &Path) -> Vec<String> {
    let manifests = repo.git.lines(&["ls-files", "package.json", "**/package.json"]).unwrap_or_default();
    let found: Vec<String> = manifests
        .iter()
        .map(|m| m.strip_suffix("package.json").unwrap_or_default())
        .filter(|dir| path.join(dir).is_dir())
        .map(|dir| format!("{dir}node_modules"))
        // A link (some setups share one folder) stays theirs: only a real folder is cloned.
        .filter(|rel| fs::symlink_metadata(repo.root.join(rel)).is_ok_and(|m| m.is_dir()) && fs::symlink_metadata(path.join(rel)).is_err())
        .collect();
    if found.is_empty() {
        return found;
    }
    let mut args = vec!["check-ignore", "--"];
    args.extend(found.iter().map(String::as_str));
    // It answers 1 when none is ignored.
    let ignored = repo.git.raw(&args).map(|(_, out, _)| out).unwrap_or_default();
    found.iter().filter(|f| ignored.lines().any(|l| l == f.as_str())).cloned().collect()
}

/// Copies a file or directory. `clone` asks for copy-on-write (APFS clonefile, or reflink).
fn copy_tree(src: &Path, dst: &Path, clone: bool) -> Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    // One call clones a whole folder on APFS, over ten times faster than cp's file by file on a
    // large node_modules; what it cannot (another disk, another filesystem) goes through cp.
    if clone && !dst.exists() && crate::sys::clone_dir(src, dst) {
        return Ok(());
    }
    let mut cmd = Command::new("cp");
    if cfg!(target_os = "macos") {
        cmd.arg(if clone { "-cRp" } else { "-Rp" });
    } else {
        cmd.arg("-Rp");
        if clone {
            cmd.arg("--reflink=auto");
        }
    }
    let status = cmd.arg(src).arg(dst).status().context("could not run cp")?;
    if !status.success() {
        bail!("cp {} → {} failed", src.display(), dst.display());
    }
    Ok(())
}

/// Expands a relative path whose segments may be `*` (one directory level). Only existing paths.
fn expand(root: &Path, pattern: &str) -> Result<Vec<PathBuf>> {
    let mut found = vec![PathBuf::new()];
    for seg in pattern.split('/').filter(|s| !s.is_empty()) {
        let mut next = Vec::new();
        for base in &found {
            if seg.contains('*') {
                let Ok(rd) = fs::read_dir(root.join(base)) else { continue };
                let mut names: Vec<String> = rd
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| crate::flow::glob_match(seg, n))
                    .collect();
                names.sort();
                next.extend(names.into_iter().map(|n| base.join(n)));
            } else if root.join(base).join(seg).exists() {
                next.push(base.join(seg));
            }
        }
        found = next;
    }
    Ok(found.into_iter().filter(|p| !p.as_os_str().is_empty()).collect())
}

/// What a new worktree gets beyond the checkout: the files flow.toml copies, the dependency
/// folders it clones, and its setup command. Returns (copied, missing, cloned, setup_ok).
#[allow(clippy::type_complexity)]
fn fill_worktree(repo: &Repo, path: &Path, setup: bool) -> Result<(Vec<String>, Vec<String>, Vec<String>, Option<bool>)> {
    let mut copied = Vec::new();
    let mut missing = Vec::new();
    for rel in &repo.flow.worktree.copy {
        let src = repo.root.join(rel);
        if !src.exists() {
            missing.push(rel.clone());
            continue;
        }
        let dst = path.join(rel);
        if dst.exists() {
            continue;
        }
        copy_tree(&src, &dst, false)?;
        copied.push(rel.clone());
    }

    let mut cloned = Vec::new();
    for pattern in &repo.flow.worktree.clone_deps {
        for rel in expand(&repo.root, pattern)? {
            let dst = path.join(&rel);
            if dst.exists() {
                continue;
            }
            copy_tree(&repo.root.join(&rel), &dst, true)?;
            cloned.push(rel.to_string_lossy().into_owned());
        }
    }
    if repo.flow.worktree.clone_deps.is_empty() && repo.flow.worktree.node_modules {
        for rel in own_node_modules(repo, path) {
            // Nobody asked for these: one that does not clone is left for the agent to install.
            let dst = path.join(&rel);
            if copy_tree(&repo.root.join(&rel), &dst, true).is_ok() {
                cloned.push(rel);
            } else {
                let _ = fs::remove_dir_all(&dst);
            }
        }
    }

    let setup_ok = match (&repo.flow.worktree.setup, setup) {
        (Some(cmd), true) => Some(shell(cmd, path)?.ok),
        _ => None,
    };
    Ok((copied, missing, cloned, setup_ok))
}

/// How long a watched flow.toml command (a setup, a ship's check) may take before it is killed.
const SHELL_LIMIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// How a flow.toml command went: whether it passed and, when watched, the end of what it printed.
struct Shell {
    ok: bool,
    tail: String,
}

/// Runs a user command from flow.toml in `dir`. From a terminal (the CLI) its output goes
/// straight to the screen. Under `procs::watched` (the daemon, the app) nobody would see it or be
/// able to stop it, so it runs in a group of its own, under a limit, ends when the watcher says
/// so, and what it printed comes back for the error.
fn shell(cmd: &str, dir: &Path) -> Result<Shell> {
    let Some(cancelled) = crate::procs::watch() else {
        let ok = crate::sys::shell_command(cmd)
            .current_dir(dir)
            .status()
            .with_context(|| format!("could not run {cmd:?}"))?
            .success();
        return Ok(Shell { ok, tail: String::new() });
    };
    let ran = crate::procs::run_shell(dir, cmd, SHELL_LIMIT, &*cancelled).with_context(|| format!("could not run {cmd:?}"))?;
    let lines: Vec<&str> = ran.output.lines().collect();
    let tail = lines[lines.len().saturating_sub(20)..].join("\n");
    match (ran.status, ran.why) {
        (Some(st), _) => Ok(Shell { ok: st.success(), tail }),
        (None, why) => bail!("{cmd:?} {}", why.unwrap_or_else(|| "did not finish".into())),
    }
}

// ---------------------------------------------------------------- ship

#[derive(Debug, Serialize)]
pub struct ShipPlan {
    pub branch: String,
    pub sha: String,
    pub target: String,
    pub target_sha: String,
    /// Already there: nothing to do.
    pub already: Option<Landed>,
    /// Tree of the merge, when it is clean.
    pub tree: Option<String>,
    pub conflicts: Vec<String>,
    /// Command and worktree for the pre-production check.
    pub check: Option<(String, PathBuf)>,
    /// Uncommitted changes in the lane's worktree, which will not ship.
    pub dirty: usize,
    /// Commits on `<remote>/<branch>` that the local branch lacks; they will not ship.
    pub remote_behind: usize,
    /// Local commits not on `<remote>/<branch>`; they ship inside the merge.
    pub remote_ahead: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind", content = "detail")]
pub enum LocalUpdate {
    /// The local target branch was fast-forwarded.
    Updated,
    /// Checked out in a worktree with changes; left behind.
    LeftBehind(PathBuf),
    /// The local branch has commits the remote lacks; left alone.
    Diverged,
    NoLocalBranch,
}

#[derive(Debug, Serialize)]
pub struct ShipReport {
    pub merge_sha: String,
    pub target: String,
    pub local: LocalUpdate,
}

/// `to`: `None` moves the lane one stage forward (each stage in order, then production).
pub fn plan_ship(repo: &Repo, branch: &str, to: Option<&str>, fetch: bool) -> Result<ShipPlan> {
    let flow = &repo.flow.flow;
    if flow.is_trunk(branch) {
        bail!("{branch} is a trunk branch; only lanes ship");
    }
    let Some(sha) = repo.git.rev_parse(&format!("refs/heads/{branch}"))? else {
        bail!("no local branch {branch}");
    };
    if fetch {
        repo.fetch()?;
    }
    let remote_target = |name: &str| -> Result<Target> {
        let Some(t) = Target::resolve(repo, name)? else { bail!("{name} not found") };
        if t.refname != repo.remote_ref(name) {
            bail!("{}/{name} not found; shipping pushes to the remote", flow.remote);
        }
        Ok(t)
    };
    let prod = remote_target(&flow.production)?;
    let stages: Vec<Target> = flow.stages().map(remote_target).collect::<Result<_>>()?;

    let target = match to {
        Some(name) if name == prod.name => prod.clone(),
        Some(name) => match stages.iter().find(|s| s.name == name) {
            Some(s) => s.clone(),
            None => bail!("{name} is not a stage of this flow ({})", flow.stages().chain([flow.production.as_str()]).collect::<Vec<_>>().join(", ")),
        },
        None => {
            let mut next = None;
            for s in &stages {
                if landed(&repo.git, branch, &sha, s, None)?.is_none() {
                    next = Some(s.clone());
                    break;
                }
            }
            next.unwrap_or_else(|| prod.clone())
        }
    };
    if flow.forbids(branch, &target.name) {
        bail!("{FLOW_PATH} forbids merging {branch} into {}", target.name);
    }

    let worktree = repo.worktrees()?.into_iter().find(|w| w.branch.as_deref() == Some(branch));
    let dirty = match &worktree {
        Some(w) if !w.prunable => dirty_count(&repo.git.at(&w.path))?,
        _ => 0,
    };

    let (remote_ahead, remote_behind) = match repo.remote_sha(branch)? {
        Some(rs) => (
            repo.git.run(&["rev-list", "--count", &format!("{rs}..{sha}")])?.parse()?,
            repo.git.run(&["rev-list", "--count", &format!("{sha}..{rs}")])?.parse()?,
        ),
        None => (0, 0),
    };

    let already = landed(&repo.git, branch, &sha, &target, None)?;
    let mut plan = ShipPlan {
        remote_behind,
        remote_ahead,
        branch: branch.to_owned(),
        sha: sha.clone(),
        target: target.name.clone(),
        target_sha: target.sha.clone(),
        already,
        tree: None,
        conflicts: Vec::new(),
        check: None,
        dirty,
    };
    if already.is_some() {
        return Ok(plan);
    }

    if target.name == prod.name
        && !stages.is_empty()
    {
        let line = lanes::own_line(&repo.git, &stages, &prod.sha)?;
        let carried = lanes::contamination(&repo.git, &sha, &prod.sha, &line)?;
        if !carried.is_empty() {
            bail!(
                "{branch} carries {} commit(s) that exist only in {} ({}). Shipping it would take other work to {}. \
                 Rebuild the lane from {}/{} with only its own commits.",
                carried.len(),
                stages.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "),
                carried.join(", "),
                prod.name,
                flow.remote,
                flow.base
            );
        }
        if let Some(cmd) = &repo.flow.ship.check {
            let Some(w) = worktree.as_ref().filter(|w| !w.prunable) else {
                bail!("[ship] check needs {branch} checked out in a worktree");
            };
            plan.check = Some((cmd.clone(), w.path.clone()));
        }
    }

    let (code, out, err) =
        repo.git.raw(&["merge-tree", "--write-tree", "--name-only", &target.sha, &sha])?;
    let mut lines = out.lines();
    match code {
        0 => plan.tree = lines.next().map(str::to_owned),
        1 => {
            lines.next();
            plan.conflicts = lines.take_while(|l| !l.is_empty()).map(str::to_owned).collect();
        }
        _ => bail!("git merge-tree failed: {}", err.trim()),
    }
    Ok(plan)
}

pub fn execute_ship(repo: &Repo, plan: &ShipPlan) -> Result<ShipReport> {
    if plan.already.is_some() {
        bail!("{} is already in {}", plan.branch, plan.target);
    }
    let Some(tree) = &plan.tree else {
        bail!("{} conflicts with {}: {}", plan.branch, plan.target, plan.conflicts.join(", "));
    };
    if let Some((cmd, dir)) = &plan.check {
        let check = shell(cmd, dir)?;
        if !check.ok {
            let said = if check.tail.is_empty() { String::new() } else { format!(":\n{}", check.tail) };
            bail!("check {cmd:?} failed in {}; nothing shipped{said}", dir.display());
        }
    }
    let msg = format!("Merge {} into {}", plan.branch, plan.target);
    let merge = repo
        .git
        .run(&["commit-tree", tree, "-p", &plan.target_sha, "-p", &plan.sha, "-m", &msg])?;
    let remote = &repo.flow.flow.remote;
    // The merge's first parent is the remote tip we planned against, so this is a
    // fast-forward; if someone pushed meanwhile the remote rejects it and nothing changes.
    if let Err(e) = repo.git.run(&["push", "--quiet", remote, &format!("{merge}:refs/heads/{}", plan.target)]) {
        let why = format!("{e:#}");
        // Only "the remote moved" is worth planning again; auth, network or a hook is not.
        if ["[rejected]", "non-fast-forward", "fetch first"].iter().any(|m| why.contains(m)) {
            return Err(anyhow::Error::new(PushRejected { remote: remote.clone(), target: plan.target.clone() }));
        }
        return Err(e).with_context(|| format!("could not push to {remote}/{}", plan.target));
    }
    let _ = repo.git.run(&["update-ref", &repo.remote_ref(&plan.target), &merge]);

    let local = fast_forward_local(repo, &plan.target, &merge)?;
    Ok(ShipReport { merge_sha: merge, target: plan.target.clone(), local })
}

/// The remote refused a push because its branch moved since the plan: someone got there first.
#[derive(Debug)]
pub struct PushRejected {
    pub remote: String,
    pub target: String,
}

impl std::fmt::Display for PushRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "push to {}/{} was rejected (it moved meanwhile); run pit ship again", self.remote, self.target)
    }
}

impl std::error::Error for PushRejected {}

/// Brings the local copy of `branch` up to `sha` when that is a clean fast-forward.
fn fast_forward_local(repo: &Repo, branch: &str, sha: &str) -> Result<LocalUpdate> {
    let Some(local) = repo.git.rev_parse(&format!("refs/heads/{branch}"))? else {
        return Ok(LocalUpdate::NoLocalBranch);
    };
    if !repo.git.is_ancestor(&local, sha)? {
        return Ok(LocalUpdate::Diverged);
    }
    let checked_out: Option<Worktree> =
        repo.worktrees()?.into_iter().find(|w| w.branch.as_deref() == Some(branch) && !w.prunable);
    match checked_out {
        Some(w) => {
            let g = repo.git.at(&w.path);
            if dirty_count(&g)? > 0 {
                return Ok(LocalUpdate::LeftBehind(w.path));
            }
            g.without_hooks().run(&["merge", "--ff-only", "--quiet", sha])?;
        }
        None => {
            repo.git.run(&["update-ref", &format!("refs/heads/{branch}"), sha, &local])?;
        }
    }
    Ok(LocalUpdate::Updated)
}

// ---------------------------------------------------------------- clean

#[derive(Debug, Clone, Serialize)]
pub struct CleanItem {
    pub branch: String,
    pub sha: String,
    /// There is a local branch to delete (false: the lane lives only on the remote).
    pub local: bool,
    pub how: Option<Landed>,
    pub worktree: Option<PathBuf>,
    /// Remote branch tip, if one exists.
    pub remote_sha: Option<String>,
    pub delete_remote: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub branch: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct CleanPlan {
    pub items: Vec<CleanItem>,
    pub skipped: Vec<Skipped>,
}

/// Lanes that are in production with a clean worktree. Never the main or current worktree.
pub fn plan_clean(repo: &Repo, yard: &Yard) -> Result<CleanPlan> {
    let prod = Target::resolve(repo, &repo.flow.flow.production)?
        .context("production branch not found")?;
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for lane in yard.lanes.iter().filter(|l| l.status == Status::CanDelete) {
        let skip = |reason: &str| Skipped { branch: lane.branch.clone(), reason: reason.into() };
        if let Some(w) = &lane.worktree {
            if w.is_main {
                skipped.push(skip("checked out in the main worktree"));
                continue;
            }
            if w.is_current {
                skipped.push(skip("you are in its worktree"));
                continue;
            }
        }
        let remote_sha = repo.remote_sha(&lane.branch)?;
        let delete_remote = match &remote_sha {
            None => false,
            Some(rs) if *rs == lane.sha => true,
            Some(rs) => {
                if landed(&repo.git, &lane.branch, rs, &prod, None)?.is_none() {
                    skipped.push(skip("the remote branch has commits that are not in production"));
                    continue;
                }
                true
            }
        };
        items.push(CleanItem {
            branch: lane.branch.clone(),
            sha: lane.sha.clone(),
            local: lane.local,
            how: lane.in_production,
            worktree: lane.worktree.as_ref().map(|w| w.path.clone()),
            remote_sha,
            delete_remote,
        });
    }
    Ok(CleanPlan { items, skipped })
}

#[derive(Debug, Serialize)]
pub struct CleanOutcome {
    pub branch: String,
    pub error: Option<String>,
}

pub fn execute_clean(repo: &Repo, plan: &CleanPlan) -> Result<Vec<CleanOutcome>> {
    trash::prune(repo)?;
    let remote = repo.flow.flow.remote.clone();
    let now = now_secs();
    Ok(plan
        .items
        .iter()
        .map(|item| {
            let r = (|| -> Result<()> {
                trash::record(
                    repo,
                    Entry {
                        repo: repo.root.clone(),
                        branch: item.branch.clone(),
                        sha: item.sha.clone(),
                        remote: item.delete_remote.then(|| remote.clone()),
                        remote_sha: item.remote_sha.clone(),
                        worktree: item.worktree.clone(),
                        had_local: item.local,
                        deleted_at: now,
                        keep_refs: Vec::new(),
                    },
                )?;
                if let Some(w) = &item.worktree {
                    repo.git.run(&["worktree", "remove", &w.to_string_lossy()])?;
                }
                if item.local {
                    repo.git.run(&["branch", "-D", "--quiet", &item.branch])?;
                }
                if let (true, Some(rs)) = (item.delete_remote, &item.remote_sha) {
                    let r = format!("refs/heads/{}", item.branch);
                    repo.git.run(&[
                        "push",
                        "--quiet",
                        &format!("--force-with-lease={r}:{rs}"),
                        &remote,
                        &format!(":{r}"),
                    ])?;
                }
                Ok(())
            })();
            CleanOutcome { branch: item.branch.clone(), error: r.err().map(|e| format!("{e:#}")) }
        })
        .collect())
}

/// Lane `branch` goes once all of it is in local `into` (a card landed there): its worktree and
/// local branch, recorded so Lanes can bring it back. Its remote branch stays. Nothing goes when
/// the branch is a stage, is checked out in the main worktree, or its worktree has changes.
/// Answers whether it went.
pub fn drop_merged_lane(repo: &Repo, branch: &str, into: &str) -> Result<bool> {
    let flow = &repo.flow.flow;
    if branch == into || flow.is_trunk(branch) {
        return Ok(false);
    }
    let Some(sha) = repo.git.rev_parse(&format!("refs/heads/{branch}"))? else { return Ok(false) };
    if repo.git.rev_parse(&format!("refs/heads/{into}"))?.is_none() || !repo.git.is_ancestor(&sha, &format!("refs/heads/{into}"))? {
        return Ok(false);
    }
    let wt = repo.worktrees()?.into_iter().find(|w| w.branch.as_deref() == Some(branch));
    if let Some(w) = &wt
        && (w.is_main || (!w.prunable && dirty_count(&repo.git.at(&w.path))? > 0))
    {
        return Ok(false);
    }
    let item = CleanItem {
        branch: branch.to_owned(),
        sha,
        local: true,
        how: Some(Landed::Ancestor),
        worktree: wt.filter(|w| !w.prunable).map(|w| w.path),
        remote_sha: None,
        delete_remote: false,
    };
    let out = execute_clean(repo, &CleanPlan { items: vec![item], skipped: Vec::new() })?;
    match out.into_iter().next().and_then(|o| o.error) {
        Some(e) => bail!(e),
        None => Ok(true),
    }
}

/// How bringing production into a stage went in one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum StageSync {
    /// The stage has all of production already.
    Already,
    /// Production was merged into the stage and pushed.
    Merged { sha: String },
    /// The merge conflicts in these files: nothing was pushed.
    Conflict { files: Vec<String> },
    /// The remote lacks the stage or production.
    NoStage,
}

/// Merges the remote's production into stage `integ` (main into dev) by plumbing, never
/// touching a checkout, and pushes it: after a delivery reaches production, both match again.
pub fn sync_stage(repo: &Repo, integ: &str) -> Result<StageSync> {
    let flow = &repo.flow.flow;
    repo.fetch()?;
    let (Some(prod_sha), Some(integ_sha)) = (repo.remote_sha(&flow.production)?, repo.remote_sha(integ)?) else {
        return Ok(StageSync::NoStage);
    };
    if repo.git.is_ancestor(&prod_sha, &integ_sha)? {
        return Ok(StageSync::Already);
    }
    let (code, out, err) = repo.git.raw(&["merge-tree", "--write-tree", "--name-only", &integ_sha, &prod_sha])?;
    let mut lines = out.lines();
    let tree = match code {
        0 => lines.next().map(str::to_owned).context("git merge-tree wrote no tree")?,
        1 => {
            lines.next();
            return Ok(StageSync::Conflict { files: lines.take_while(|l| !l.is_empty()).map(str::to_owned).collect() });
        }
        _ => bail!("git merge-tree failed: {}", err.trim()),
    };
    let msg = format!("Merge {} into {integ}", flow.production);
    let merge = repo.git.run(&["commit-tree", &tree, "-p", &integ_sha, "-p", &prod_sha, "-m", &msg])?;
    let remote = &flow.remote;
    // First parent is the remote tip read above: a fast-forward, refused if it moved meanwhile.
    repo.git
        .run(&["push", "--quiet", remote, &format!("{merge}:refs/heads/{integ}")])
        .with_context(|| format!("could not push to {remote}/{integ}"))?;
    let _ = repo.git.run(&["update-ref", &repo.remote_ref(integ), &merge]);
    let _ = fast_forward_local(repo, integ, &merge);
    Ok(StageSync::Merged { sha: merge })
}

#[derive(Debug, Serialize)]
pub struct UndoReport {
    pub branch: String,
    pub sha: String,
    pub local_restored: bool,
    pub remote_restored: bool,
    /// Where the worktree used to be; it is not recreated.
    pub worktree: Option<PathBuf>,
}

/// Brings back a branch `pit clean` deleted (local, and remote if it was deleted too).
pub fn undo_clean(repo: &Repo, branch: &str) -> Result<UndoReport> {
    let Some(e) = trash::latest(repo, branch)? else {
        bail!("nothing to undo for {branch} in the last {} days", trash::KEEP_DAYS);
    };
    let local_exists = repo.git.rev_parse(&format!("refs/heads/{branch}"))?.is_some();
    if e.had_local && local_exists {
        bail!("branch {branch} exists again; nothing to undo");
    }
    if e.had_local {
        repo.git.run(&["branch", branch, &e.sha])?;
    }
    let mut remote_restored = false;
    if let (Some(remote), Some(rs)) = (&e.remote, &e.remote_sha)
        && repo.remote_sha(branch)?.is_none()
    {
        repo.git.run(&["push", "--quiet", remote, &format!("{rs}:refs/heads/{branch}")])?;
        remote_restored = true;
    }
    if !e.had_local && !remote_restored {
        bail!("{branch} is on the remote again; nothing to undo");
    }
    Ok(UndoReport {
        branch: branch.to_owned(),
        sha: e.sha,
        local_restored: e.had_local,
        remote_restored,
        worktree: e.worktree,
    })
}
