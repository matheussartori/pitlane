//! Free terminals: the commands over `term`, and "Continue in Claude Code".

use anyhow::{Context, bail};
use pit_core::accounts::{self, Routing};
use pit_core::default_homes;
use pit_core::runs::{self, RunMeta};
use tauri::Manager;

use crate::{CmdResult, blocking, term};

/// Opening a PTY forks a shell and may write its startup files: off the main thread.
#[tauri::command]
pub(crate) async fn term_open(app: tauri::AppHandle, cwd: String, label: String, cols: u16, rows: u16) -> CmdResult<term::TermInfo> {
    blocking(move || app.state::<term::Terms>().open(term::app_sink(&app), &cwd, &label, cols, rows)).await
}

/// "Continue in the terminal": the agent's official CLI resumes a finished session in a terminal,
/// in the folder the agent worked in and on the account it ran on (Claude Code keeps sessions per
/// folder and per configuration directory). Pitlane only points it at them; the login stays Claude Code's.
#[tauri::command]
pub(crate) async fn term_resume(app: tauri::AppHandle, run: String, cols: u16, rows: u16) -> CmdResult<term::TermInfo> {
    blocking(move || {
        let home = default_homes().1;
        let text = std::fs::read_to_string(runs::run_dir(&home, &run)?.join("meta.json")).with_context(|| format!("no run {run}"))?;
        let meta: RunMeta = serde_json::from_str(&text)?;
        if meta.state.is_live() {
            bail!("the agent is still working; stop it first, so two of them never write the same session");
        }
        let sid = meta.session_id.trim();
        if sid.is_empty() || !sid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            bail!("this session has no conversation to resume");
        }
        use pit_core::engine::Agent;
        let agent = meta.engine();
        let mut args = match agent {
            Agent::Claude => vec!["claude".to_owned(), "--resume".to_owned(), sid.to_owned()],
            // Each keeps the model of the conversation.
            Agent::Codex => vec![agent.bin(), "resume".to_owned(), sid.to_owned()],
            Agent::Antigravity => vec![agent.bin(), "--conversation".to_owned(), sid.to_owned()],
        };
        let claude = agent == Agent::Claude;
        if let Some(m) = meta.model.as_deref().filter(|m| claude && !m.is_empty()) {
            args.extend(["--model".into(), m.to_owned()]);
        }
        if let Some(e) = meta.effort.as_deref().filter(|e| claude && !e.is_empty()) {
            args.extend(["--effort".into(), e.to_owned()]);
        }
        let mut env = Vec::new();
        if let Some(dir) = accounts::profile_dir(&meta.account, &home).filter(|_| claude) {
            env.push(("CLAUDE_CONFIG_DIR".to_owned(), dir.to_string_lossy().into_owned()));
        }
        if let Some(helper) = Routing::load(&home).ok().and_then(|r| r.account(&meta.account).and_then(|a| a.api_key_helper.clone())) {
            args.extend(["--settings".into(), serde_json::json!({ "apiKeyHelper": helper }).to_string()]);
        }
        let cwd = [&meta.worktree, &meta.repo].into_iter().find(|p| !p.as_os_str().is_empty() && p.is_dir()).context("the folder the agent worked in is gone")?;
        let label = format!("#{} {}", meta.card, meta.card_title);
        let terms = app.state::<term::Terms>();
        terms.launch(term::app_sink(&app), &cwd.to_string_lossy(), &label, cols, rows, Some(term::Program { args, env, session: Some(sid.to_owned()) }))
    })
    .await
}

#[tauri::command]
pub(crate) fn term_write(terms: tauri::State<'_, term::Terms>, id: u32, data: String) -> CmdResult<()> {
    terms.write(id, &data).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn term_resize(terms: tauri::State<'_, term::Terms>, id: u32, cols: u16, rows: u16) -> CmdResult<()> {
    terms.resize(id, cols, rows).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn term_close(terms: tauri::State<'_, term::Terms>, id: u32) -> CmdResult<()> {
    terms.close(id).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) fn term_list(terms: tauri::State<'_, term::Terms>) -> Vec<term::TermInfo> {
    terms.list()
}

#[tauri::command]
pub(crate) fn term_buffer(terms: tauri::State<'_, term::Terms>, id: u32) -> CmdResult<term::Kept> {
    terms.buffer(id).map_err(|e| format!("{e:#}"))
}

/// An image file a terminal's output names.
#[derive(serde::Serialize)]
pub(crate) struct Picture {
    path: String,
    /// When it was written (ms): the same path written again is a new picture.
    at: u64,
}

/// The images `text` names that were written since `since` (ms), in order.
#[tauri::command]
pub(crate) async fn pictures(text: String, cwd: String, since: u64) -> CmdResult<Vec<Picture>> {
    use std::time::{Duration, UNIX_EPOCH};
    blocking(move || {
        let found = pit_core::pictures::cited(&text, std::path::Path::new(&cwd), &default_homes().0);
        let ms = |at: std::time::SystemTime| at.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        Ok(found
            .into_iter()
            .filter_map(|p| Some(Picture { at: ms(pit_core::pictures::fresh(&p, UNIX_EPOCH + Duration::from_millis(since))?), path: p.to_string_lossy().into_owned() }))
            .collect())
    })
    .await
}

/// One of them, as a data URL.
#[tauri::command]
pub(crate) async fn picture(path: String) -> CmdResult<String> {
    blocking(move || {
        let ty = pit_core::cards::image_type(&path).ok_or_else(|| anyhow::anyhow!("{path} is not an image"))?;
        pit_core::pictures::fresh(std::path::Path::new(&path), std::time::UNIX_EPOCH).ok_or_else(|| anyhow::anyhow!("{path} cannot be shown"))?;
        Ok(crate::cards::data_url(ty, &std::fs::read(&path)?))
    })
    .await
}
