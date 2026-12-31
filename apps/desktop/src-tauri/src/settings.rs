//! Settings: the app's own preferences and list of repositories (desktop.json), and a repository's
//! flow.toml.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use pit_core::default_homes;
use serde::{Deserialize, Serialize};

use crate::{CmdResult, blocking, open};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoEntry {
    pub path: PathBuf,
    pub name: String,
    /// When it was last opened (seconds since the epoch): the switcher lists the latest first.
    #[serde(default)]
    pub opened: u64,
    /// Kept at the top of the switcher.
    #[serde(default)]
    pub pinned: bool,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    pub repos: Vec<RepoEntry>,
    pub last: Option<PathBuf>,
    #[serde(default)]
    pub prefs: Prefs,
}

pub use pit_core::prefs::Prefs;

fn settings_path() -> PathBuf {
    default_homes().1.join(pit_core::prefs::FILE)
}

fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Changes desktop.json: one change at a time (read, change, write under one lock, so two
/// commands never drop each other's change), written whole or not at all. A file that no longer
/// reads is kept beside it as `desktop.json.bad`, never silently overwritten with the defaults.
fn edit_settings<R>(change: impl FnOnce(&mut Settings) -> R) -> Result<(Settings, R)> {
    static EDITING: Mutex<()> = Mutex::new(());
    let _one = EDITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = settings_path();
    let mut s = match std::fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).unwrap_or_else(|e| {
            eprintln!("pitlane: {} does not read ({e}); kept as desktop.json.bad", path.display());
            let _ = std::fs::copy(&path, path.with_extension("json.bad"));
            Settings::default()
        }),
        Err(_) => Settings::default(),
    };
    let out = change(&mut s);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.tmp{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&s)?)?;
    std::fs::rename(&tmp, &path).with_context(|| format!("could not write {}", path.display()))?;
    Ok((s, out))
}

#[tauri::command]
pub(crate) async fn settings() -> CmdResult<Settings> {
    blocking(|| Ok(load_settings())).await
}

#[tauri::command]
pub(crate) async fn prefs_set(prefs: Prefs) -> CmdResult<()> {
    blocking(move || {
        edit_settings(|s| s.prefs = prefs).map(drop)
    })
    .await
}

/// Takes a repository off Pitlane's list. Nothing on disk changes.
#[tauri::command]
pub(crate) async fn remove_repo(path: String) -> CmdResult<Settings> {
    blocking(move || {
        let (s, ()) = edit_settings(|s| {
            s.repos.retain(|r| r.path != Path::new(&path));
            if s.last.as_deref() == Some(Path::new(&path)) {
                s.last = s.repos.first().map(|r| r.path.clone());
            }
        })?;
        Ok(s)
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct FlowOut {
    /// Whether .pitlane/flow.toml exists (else these are the defaults).
    exists: bool,
    path: PathBuf,
    flow: pit_core::flow::FlowFile,
    /// The branches it has, here or on the remote: what a stage can be.
    branches: Vec<String>,
}

#[tauri::command]
pub(crate) async fn flow_get(root: String) -> CmdResult<FlowOut> {
    blocking(move || {
        let r = Path::new(&root);
        let flow = pit_core::flow::FlowFile::load(r)?;
        let git = pit_core::git::Git::new(r);
        let remote = format!("refs/remotes/{}/", flow.flow.remote);
        let mut branches: Vec<String> = git
            .lines(&["for-each-ref", "--format=%(refname)", "refs/heads", &remote])
            .unwrap_or_default()
            .iter()
            .filter_map(|l| l.strip_prefix("refs/heads/").or_else(|| l.strip_prefix(remote.as_str())))
            .filter(|b| *b != "HEAD")
            .map(str::to_owned)
            .collect();
        branches.sort();
        branches.dedup();
        Ok(FlowOut { exists: r.join(pit_core::flow::FLOW_PATH).exists(), path: r.join(pit_core::flow::FLOW_PATH), flow, branches })
    })
    .await
}

/// One value of the repository's flow.toml, from Settings. Comments and layout stay.
#[tauri::command]
pub(crate) async fn flow_set(root: String, table: String, key: String, value: serde_json::Value) -> CmdResult<()> {
    blocking(move || {
        pit_core::flow::set_json(Path::new(&root), &table, &key, &value)
    })
    .await
}

/// Where Pitlane keeps its own files (~/.pitlane, or $PITLANE_HOME).
#[tauri::command]
pub(crate) fn pitlane_home() -> String {
    default_homes().1.to_string_lossy().into_owned()
}

/// Adds a repository (any folder inside it) and makes it the current one.
#[tauri::command]
pub(crate) async fn add_repo(path: String) -> CmdResult<RepoEntry> {
    blocking(move || {
        let repo = open(&path)?;
        let path = repo.root.clone();
        let (_, entry) = edit_settings(|s| {
            let at = match s.repos.iter().position(|r| r.path == path) {
                Some(i) => i,
                None => {
                    s.repos.push(RepoEntry { path: path.clone(), name: repo.name.clone(), opened: 0, pinned: false });
                    s.repos.len() - 1
                }
            };
            s.repos[at].opened = now_secs();
            s.last = Some(path.clone());
            s.repos[at].clone()
        })?;
        Ok(entry)
    })
    .await
}

#[tauri::command]
pub(crate) async fn select_repo(path: String) -> CmdResult<()> {
    blocking(move || {
        let path = PathBuf::from(path);
        edit_settings(|s| {
            if let Some(r) = s.repos.iter_mut().find(|r| r.path == path) {
                r.opened = now_secs();
            }
            s.last = Some(path);
        })
        .map(drop)
    })
    .await
}

/// Pins a repository to the top of the switcher, or unpins it.
#[tauri::command]
pub(crate) async fn pin_repo(path: String, pinned: bool) -> CmdResult<Settings> {
    blocking(move || {
        let (s, ()) = edit_settings(|s| {
            if let Some(r) = s.repos.iter_mut().find(|r| r.path == Path::new(&path)) {
                r.pinned = pinned;
            }
        })?;
        Ok(s)
    })
    .await
}
