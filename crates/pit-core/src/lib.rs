//! Pitlane core: branch flow, lanes and the actions on them. The `pit` CLI and, later,
//! the `pitd` daemon are thin layers over this crate.

pub mod pace;
pub mod pictures;
pub mod accounts;
pub mod actions;
pub mod analyze;
pub mod batch;
pub mod brief;
pub mod cards;
pub mod delivery;
pub mod describe;
pub mod engine;
pub mod flow;
pub mod fsutil;
pub mod index;
pub mod language;
pub mod git;
pub mod graph;
pub mod group;
pub mod lanes;
pub mod plan;
pub mod prefs;
pub mod procs;
pub mod protocol;
pub mod queue;
pub mod related;
pub mod report;
pub mod runs;
pub mod sys;
pub mod time;
pub mod trash;
pub mod usage;
pub mod verify;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::flow::FlowFile;
use crate::git::Git;

/// How long one fetch answers for the lanes made right after it.
const FETCH_SHARED: std::time::Duration = std::time::Duration::from_secs(5);

/// One repository as Pitlane sees it.
#[derive(Debug, Clone)]
pub struct Repo {
    /// Git run from the main worktree.
    pub git: Git,
    /// Main worktree root.
    pub root: PathBuf,
    /// Worktree the command was run from.
    pub cwd_root: PathBuf,
    /// Short name, the main worktree's folder name.
    pub name: String,
    pub flow: FlowFile,
    /// This repository's board (cards and decisions), outside the repository:
    /// `~/.pitlane/boards/<remote or path>`.
    pub board: PathBuf,
    /// `~/.pitlane` (or `$PITLANE_HOME`): trash, worktrees by default.
    pub pitlane_home: PathBuf,
    /// The user's home, for `~` in paths.
    pub home: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub is_main: bool,
    pub prunable: bool,
}

/// The folder whose `.pitlane/flow.toml` counts: the checkout you are in when it has one of its
/// own (a lane trying out a change to the flow), the repository's main folder otherwise.
fn flow_root_of<'a>(cwd_root: &'a Path, root: &'a Path) -> &'a Path {
    if cwd_root.join(flow::FLOW_PATH).exists() { cwd_root } else { root }
}

impl Repo {
    /// The folder whose `.pitlane/flow.toml` this repository's flow was read from.
    pub fn flow_root(&self) -> &Path {
        flow_root_of(&self.cwd_root, &self.root)
    }

    /// Opens with the user's home and `$PITLANE_HOME` (default `~/.pitlane`).
    pub fn open_default(dir: &Path) -> Result<Self> {
        let (home, pitlane_home) = default_homes();
        Self::open(dir, &home, &pitlane_home)
    }

    pub fn open(dir: &Path, home: &Path, pitlane_home: &Path) -> Result<Self> {
        let here = Git::new(dir);
        let cwd_root = PathBuf::from(
            here.run(&["rev-parse", "--show-toplevel"])
                .with_context(|| format!("{} is not inside a git repository", dir.display()))?,
        );
        let worktrees = list_worktrees(&here)?;
        let root = worktrees
            .iter()
            .find(|w| w.is_main)
            .map(|w| w.path.clone())
            .unwrap_or_else(|| cwd_root.clone());
        let mut flow = FlowFile::load(flow_root_of(&cwd_root, &root))?;
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "repo".into());
        let git = Git::new(&root);
        flow.flow.keep_existing(&git)?;
        // No such remote: the board goes by the path. Any other failure is an error, never a
        // quiet switch to another board.
        let remote = &flow.flow.remote;
        let remote_url = if git.lines(&["remote"])?.iter().any(|r| r == remote) {
            Some(git.run(&["remote", "get-url", remote]).context("could not read the remote that keys the board")?)
        } else {
            None
        };
        let board = cards::board_for(pitlane_home, remote_url.as_deref(), &root);
        if let Err(e) = cards::adopt_flat_board(pitlane_home, remote_url.as_deref(), &root) {
            eprintln!("pitlane: board: {e:#}");
        }
        let repo = Self {
            git,
            root,
            cwd_root,
            name,
            flow,
            board,
            pitlane_home: pitlane_home.to_path_buf(),
            home: home.to_path_buf(),
        };
        // Best effort: a failed move leaves the old files in place and is tried again next open.
        let _ = cards::adopt_legacy(&repo);
        Ok(repo)
    }

    pub fn remote_ref(&self, branch: &str) -> String {
        format!("refs/remotes/{}/{}", self.flow.flow.remote, branch)
    }

    /// `origin/<branch>` as a full sha, if the remote branch exists.
    pub fn remote_sha(&self, branch: &str) -> Result<Option<String>> {
        self.git.rev_parse(&self.remote_ref(branch))
    }

    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        list_worktrees(&self.git)
    }

    pub fn fetch(&self) -> Result<()> {
        self.git
            .run(&["fetch", "--prune", "--quiet", &self.flow.flow.remote])
            .map(drop)
    }

    /// `fetch`, shared by lanes made at the same moment: Run all starts several cards together,
    /// and each would ask the remote the same thing in turn. One asks; the others wait for it
    /// and take its answer while it is still `FETCH_SHARED` fresh.
    pub fn fetch_shared(&self) -> Result<()> {
        type Last = std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>;
        static LAST: std::sync::Mutex<std::collections::BTreeMap<PathBuf, Last>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
        let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).entry(self.root.clone()).or_default().clone();
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < FETCH_SHARED) {
            return Ok(());
        }
        self.fetch()?;
        *last = Some(std::time::Instant::now());
        Ok(())
    }
}

/// Whether `name` is one plain file or folder name: letters, digits, `-`, `_` and `.`, not
/// starting with a dot. A name that passes never leaves the folder it is joined to, so ids and
/// file names that come from a client (the app, the socket, an agent) are checked with it.
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// `(home, pitlane_home)`: `$HOME` and `$PITLANE_HOME` or `~/.pitlane`.
pub fn default_homes() -> (PathBuf, PathBuf) {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let pitlane_home = std::env::var_os("PITLANE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".pitlane"));
    (home, pitlane_home)
}

pub fn list_worktrees(git: &Git) -> Result<Vec<Worktree>> {
    let text = git.run(&["worktree", "list", "--porcelain"])?;
    let mut out = Vec::new();
    for (i, block) in text.split("\n\n").filter(|b| !b.trim().is_empty()).enumerate() {
        let mut wt = Worktree {
            path: PathBuf::new(),
            head: String::new(),
            branch: None,
            is_main: i == 0,
            prunable: false,
        };
        let mut bare = false;
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                wt.path = PathBuf::from(p);
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                wt.head = h.to_owned();
            } else if let Some(b) = line.strip_prefix("branch ") {
                wt.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
            } else if line.starts_with("prunable") {
                wt.prunable = true;
            } else if line == "bare" {
                bare = true;
            }
        }
        if !bare {
            out.push(wt);
        }
    }
    Ok(out)
}
