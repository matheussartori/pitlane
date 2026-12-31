//! Related repositories: a project whose cards also change code in sibling repositories
//! (`[project] repos` in flow.toml). A run gets the same branch in each, made the same way as
//! in the main repository, and lands there the same way.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::actions::{self, NewOptions};
use crate::Repo;

/// One related repository's side of a run: its branch and the worktree the agent works in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelatedLane {
    /// The repository's folder name (`amity-games`).
    pub name: String,
    /// Its main worktree.
    pub root: PathBuf,
    pub branch: String,
    pub worktree: PathBuf,
    /// The branch's commit when this run took it: what the run did starts there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
}

/// The related repositories that exist, as main-worktree roots, in the order flow.toml lists them.
pub fn roots(r: &Repo) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for rel in &r.flow.project.repos {
        let Some(p) = main_root(&r.root.join(rel)) else { continue };
        if p == r.root || out.contains(&p) {
            continue;
        }
        out.push(p);
    }
    out
}

/// The main worktree of the git repository at `p`: `p` itself, or for a linked worktree (its
/// `.git` is a file, `gitdir: <main>/.git/worktrees/<name>`) the repository it belongs to, so a
/// worktree sitting next to its repository is never taken for a repository of its own.
pub fn main_root(p: &Path) -> Option<PathBuf> {
    let p = p.canonicalize().ok()?;
    let git = p.join(".git");
    if git.is_dir() {
        return Some(p);
    }
    let text = std::fs::read_to_string(&git).ok()?;
    let dir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let dir = if dir.is_absolute() { dir } else { p.join(dir) };
    // <main>/.git/worktrees/<name> → <main>
    let main = dir.parent()?.parent()?;
    if main.file_name()? != ".git" {
        return None;
    }
    main.parent()?.canonicalize().ok()
}

/// Opens a related repository with the same homes as `r`.
pub fn open(r: &Repo, root: &Path) -> Result<Repo> {
    Repo::open(root, &r.home, &r.pitlane_home)
}

/// Makes sure `branch` exists in `rr` with a worktree: the remote's if it has one, else from
/// `from` (when that branch exists there) or the flow's base, freshly fetched.
pub fn ensure_branch(rr: &Repo, branch: &str, from: Option<&str>) -> Result<PathBuf> {
    ensure_branch_with(rr, branch, from, true)
}

/// `ensure_branch`; without `setup`, a new worktree's setup command is left due.
fn ensure_branch_with(rr: &Repo, branch: &str, from: Option<&str>, setup: bool) -> Result<PathBuf> {
    if rr.git.rev_parse(&format!("refs/heads/{branch}"))?.is_some() {
        return actions::ensure_worktree(rr, branch);
    }
    let from = from.filter(|f| rr.git.rev_parse(&format!("refs/heads/{f}")).ok().flatten().is_some());
    let path = actions::new_lane_from(rr, branch, NewOptions { fetch: true, setup }, from)?.path;
    if !setup {
        actions::defer_setup(rr, branch)?;
    }
    Ok(path)
}

/// Where `stage` is in related repository `rr`, to ship `branch` into it: its remote branch,
/// else its local one. A repository that has `branch` but no `stage` yet gets the stage from its
/// fresh base (pushed, so the merge queue finds it), unless `branch` has nothing of its own
/// beyond that base: then there is nothing to ship from it, and `None` says so.
pub fn stage_for(rr: &Repo, branch: &str, stage: &str) -> Result<Option<String>> {
    if rr.remote_sha(stage)?.is_some() {
        return Ok(Some(rr.remote_ref(stage)));
    }
    if rr.git.rev_parse(&format!("refs/heads/{stage}"))?.is_some() {
        return Ok(Some(stage.to_owned()));
    }
    let base = rr.remote_ref(&rr.flow.flow.base);
    if rr.git.rev_parse(&base)?.is_none() {
        rr.fetch()?;
    }
    let from = if rr.git.rev_parse(&base)?.is_some() { base } else { rr.flow.flow.base.clone() };
    let ahead = rr.git.run(&["rev-list", "--count", &format!("{from}..{branch}")])?;
    if ahead.trim() == "0" {
        return Ok(None);
    }
    rr.git
        .run(&["push", "--quiet", &rr.flow.flow.remote, &format!("{from}:refs/heads/{stage}")])
        .with_context(|| format!("creating {stage} in {}", rr.name))?;
    rr.fetch()?;
    Ok(Some(rr.remote_ref(stage)))
}

/// The run's branch in every related repository. `into` is Run all's Into branch: it is made in
/// each repository too (from a fresh base) when missing, so the lane can start from and land in
/// it. `direct` works in `into` itself. A new worktree's setup is left due, for the run to do
/// beside its agent. A repository that fails is reported and skipped.
pub fn prepare(r: &Repo, branch: &str, into: Option<&str>, direct: bool, note: &dyn Fn(String)) -> Vec<RelatedLane> {
    let mut out: Vec<RelatedLane> = Vec::new();
    for root in roots(r) {
        let made = (|| -> Result<RelatedLane> {
            let rr = open(r, &root)?;
            if let Some(t) = into.filter(|t| !rr.flow.flow.is_trunk(t))
                && rr.git.rev_parse(&format!("refs/heads/{t}"))?.is_none()
            {
                note(format!("Creating {t} in {} from {}/{}", rr.name, rr.flow.flow.remote, rr.flow.flow.base));
                ensure_branch(&rr, t, None)?;
            }
            let worktree = ensure_branch_with(&rr, branch, if direct { None } else { into }, false)?;
            let base_sha = rr.git.rev_parse(&format!("refs/heads/{branch}"))?;
            Ok(RelatedLane { name: rr.name.clone(), root: rr.root.clone(), branch: branch.to_owned(), worktree, base_sha })
        })();
        match made {
            Ok(l) if out.iter().any(|o| o.root == l.root) => {}
            Ok(l) => {
                note(format!("Also working in {} ({})", l.worktree.display(), l.name));
                out.push(l);
            }
            Err(e) => note(format!("Could not prepare {}: {e:#}", root.display())),
        }
    }
    out
}

/// After a run: the related lanes it never touched go (no commit of their own beyond where they
/// started, a clean worktree, never pushed), so a repository the work did not need keeps no
/// branch of it. The next run makes them again if it needs them; Lanes › Undo brings one back.
/// `into` is the card's Into branch. Answers the repositories each went from.
pub fn prune_untouched(r: &Repo, lanes: &[RelatedLane], into: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for l in lanes {
        let gone = (|| -> Result<bool> {
            let rr = open(r, &l.root)?;
            let flow = &rr.flow.flow;
            if flow.is_trunk(&l.branch) || into == Some(l.branch.as_str()) {
                return Ok(false);
            }
            let Some(sha) = rr.git.rev_parse(&format!("refs/heads/{}", l.branch))? else { return Ok(false) };
            let from = match into.filter(|t| !flow.is_trunk(t)).map(|t| format!("refs/heads/{t}")) {
                Some(t) if rr.git.rev_parse(&t)?.is_some() => t,
                _ => rr.remote_ref(&flow.base),
            };
            if rr.git.rev_parse(&from)?.is_none() || !rr.git.is_ancestor(&sha, &from)? || rr.remote_sha(&l.branch)?.is_some() {
                return Ok(false);
            }
            let wt = rr.worktrees()?.into_iter().find(|w| w.branch.as_deref() == Some(l.branch.as_str()));
            if let Some(w) = &wt
                && (w.is_main || (!w.prunable && crate::lanes::dirty_count(&rr.git.at(&w.path))? > 0))
            {
                return Ok(false);
            }
            let item = actions::CleanItem {
                branch: l.branch.clone(),
                sha,
                local: true,
                how: Some(crate::lanes::Landed::Ancestor),
                worktree: wt.filter(|w| !w.prunable).map(|w| w.path),
                remote_sha: None,
                delete_remote: false,
            };
            let done = actions::execute_clean(&rr, &actions::CleanPlan { items: vec![item], skipped: Vec::new() })?;
            Ok(done.iter().all(|o| o.error.is_none()))
        })()
        .unwrap_or(false);
        if gone {
            out.push(l.name.clone());
        }
    }
    out
}

/// What the briefing says about the related repositories.
pub fn briefing(lanes: &[RelatedLane]) -> String {
    if lanes.is_empty() {
        return String::new();
    }
    let mut b = String::from(
        "\n## Related repositories\n\nThis project's code also lives in these repositories. Each has a worktree on this card's \
         branch, made for this run: edit, test and commit there exactly as here (`git -C <path> …`). Never make worktrees \
         or branches of your own, in any repository.\n\n",
    );
    for l in lanes {
        b.push_str(&format!("- {}: `{}` (branch {})\n", l.name, l.worktree.display(), l.branch));
    }
    b
}

/// Sibling git repositories a text mentions (`../amity-games`, or a sibling folder's name), that
/// are not configured yet. Paths come back relative to `r`'s root, as flow.toml keeps them.
pub fn mentioned(r: &Repo, text: &str) -> Vec<String> {
    let Some(parent) = r.root.parent() else { return Vec::new() };
    let known = roots(r);
    let Ok(entries) = std::fs::read_dir(parent) else { return Vec::new() };
    let mut out = Vec::new();
    for e in entries.flatten() {
        // Only repositories of their own: a worktree of a repository is that repository.
        let Some(p) = main_root(&e.path()) else { continue };
        if p == r.root || known.contains(&p) || e.path().canonicalize().ok().as_ref() != Some(&p) {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let named = text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '.')).any(|w| w == name);
        if named {
            out.push(format!("../{name}"));
        }
    }
    out.sort();
    out
}

/// Takes a related repository off flow.toml.
pub fn remove(r: &Repo, rel: &str) -> Result<()> {
    let at = r.flow_root();
    crate::flow::remove_project_repo(at, rel)
}

/// Records related repositories in flow.toml.
pub fn add(r: &Repo, rels: &[String]) -> Result<()> {
    // Where this repository's flow.toml is read from: the worktree's own, else the main one's.
    let at = r.flow_root();
    for rel in rels {
        crate::flow::add_project_repo(at, rel).with_context(|| format!("could not add {rel}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn a_worktree_next_to_its_repository_is_that_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("games");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x"]);
        let wt = tmp.path().join("games-day");
        git(&main, &["worktree", "add", "-q", "-b", "day", wt.to_str().unwrap()]);
        let canon = main.canonicalize().unwrap();
        assert_eq!(main_root(&main), Some(canon.clone()));
        assert_eq!(main_root(&wt), Some(canon));
        assert_eq!(main_root(&tmp.path().join("nope")), None);
    }
}
