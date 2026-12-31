//! How Claude Code is launched: its arguments, settings and MCP servers.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use pit_core::accounts::Choice;
use pit_core::engine::{Agent, Spec};
use pit_core::runs::{self, RunEvent};
use serde_json::Value;
use tokio::process::Command;

use crate::OwnGroup as _;

use super::card::Prepared;
use super::side::Side;
use super::{Supervisor, home_dir};

/// How long Claude Code waits for an MCP tool to answer, in milliseconds: a day, so an approval
/// waits for its person.
const MCP_TOOL_TIMEOUT_MS: &str = "86400000";

/// Turns a one-shot call (a card's description, a report's digest) may take.
const ONE_SHOT_MAX_TURNS: &str = "2";
/// How long a one-shot call may take.
const ONE_SHOT_LIMIT: Duration = Duration::from_secs(120);

impl Supervisor {
    /// A one-shot Claude Code call with no tools (a card's description, a report's digest and
    /// digest) on `model`, JSON out, in `cwd` on the account's directory. `what` names it in errors.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn one_shot(
        &self,
        cwd: &Path,
        choice: Option<&Choice>,
        model: &str,
        system: &str,
        schema: &str,
        prompt: String,
        what: &str,
    ) -> Result<Output> {
        self.still_open()?;
        let mut cmd = Command::new(&self.cfg.claude_bin);
        cmd.args(["-p", "--output-format", "json", "--model", model])
            .args(["--setting-sources", "project,local", "--tools", "", "--max-turns", ONE_SHOT_MAX_TURNS])
            .args(["--append-system-prompt", system])
            .args(["--json-schema", schema])
            .arg(prompt)
            .current_dir(cwd)
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_CHILD_SESSION")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .own_group()
            .kill_on_drop(true);
        if let Some(dir) = choice.and_then(|c| c.config_dir.as_ref()) {
            cmd.env("CLAUDE_CONFIG_DIR", dir);
        }
        let child = cmd.spawn().with_context(|| format!("could not start {}", self.cfg.claude_bin))?;
        let pid = child.id();
        if let Some(p) = pid {
            self.one_shots.lock().unwrap().insert(p);
        }
        // Past the limit the future is dropped, and the child with it (kill_on_drop).
        let out = tokio::time::timeout(ONE_SHOT_LIMIT, child.wait_with_output()).await;
        if let Some(p) = pid {
            self.one_shots.lock().unwrap().remove(&p);
            // kill_on_drop reaches the process only: what it started in its group goes too.
            if out.is_err() {
                super::control::end_group(p);
            }
        }
        out.with_context(|| format!("{what} took over two minutes"))?
            .with_context(|| format!("{what} failed to run"))
    }

    /// A card's run: Claude Code in its worktree, resumed or new, with the repository's tools,
    /// the route's account and model, and Pitlane's approvals. Notes the effort and the route on
    /// the run.
    pub(super) fn run_command(
        &self,
        id: &str,
        repo: &Path,
        resuming: bool,
        prep: &Prepared,
        choice: &Choice,
    ) -> Result<Command> {
        self.emit(id, RunEvent::Note { text: format!("Route: {}", self.get(id)?.reason.unwrap_or_default()) });
        if choice.agent != Agent::Claude {
            return self.agent_command(id, repo, resuming, prep, choice);
        }
        let session = self.get(id)?.session_id;
        let mut cmd = stream_json(&self.cfg.claude_bin);
        // Claude in Chrome (your own Chrome) only for a card that must look at the screen, or
        // where the repository asks for it always: Claude Code in -p finds Chrome only with it.
        if prep.chrome {
            cmd.arg("--chrome");
        }
        if resuming {
            cmd.args(["--resume", &session]);
        } else {
            cmd.args(["--session-id", &session]);
        }
        // Run all asks nothing: its runs never stop for a permission (the person chose so).
        let autopilot = self.get(id).is_ok_and(|m| m.autopilot);
        let mode = if autopilot {
            "bypassPermissions".to_owned()
        } else {
            mode_for(repo)
        };
        cmd.args([
            "--setting-sources",
            "project,local",
            "--permission-mode",
            &mode,
        ])
        .arg("--allowedTools")
        .arg(
            prep.tools
                .iter()
                .cloned()
                .chain(prep.browser.then(|| BROWSER_TOOLS.to_owned()))
                .collect::<Vec<_>>()
                .join(","),
        )
        // A run never waits on Claude Code's own question: it asks through Pitlane's `ask` tool,
        // which waits only while you are here (Presence), or it decides and notes the choice.
        .args(["--disallowedTools", "AskUserQuestion"])
        .args(prep.related.iter().flat_map(|l| {
            [
                "--add-dir".to_owned(),
                l.worktree.to_string_lossy().into_owned(),
            ]
        }))
        .args(["--max-turns", &prep.max_turns.to_string()])
        .arg("--append-system-prompt")
        .arg(format!(
            "{}{}{}",
            runs::RULES,
            if prep.browser { runs::BROWSER_RULES } else { "" },
            pit_core::language::rule(&pit_core::language::agent_language(&self.cfg.home))
        ))
        .arg("--json-schema")
        .arg(runs::handoff_schema().to_string());
        // The model: the card's, the route's, the repository's, or else the one you use in Claude Code.
        let picked = choice.model.clone();
        let (your_model, your_effort) =
            your_claude(choice.config_dir.as_deref(), picked.as_deref());
        if let Some(m) = picked.as_ref().or(your_model.as_ref()) {
            cmd.args(["--model", m]);
        }
        if let Some(e) = choice.effort.clone().or(your_effort) {
            cmd.args(["--effort", &e]);
            self.update(id, move |m| m.effort = Some(e));
        }
        // Paid per token, the cache lasts 5 minutes unless asked: a fix round after the judge, or
        // a run paused by Performance, would read the whole conversation again at full price.
        if choice.kind.is_api_key() {
            cmd.env("CLAUDE_CODE_PROMPT_CACHE_TTL", "1h");
        }
        // The account: its own Claude Code directory, where you signed in. Pitlane only points at it.
        if let Some(dir) = &choice.config_dir {
            fs::create_dir_all(dir)?;
            cmd.env("CLAUDE_CONFIG_DIR", dir);
        }
        // One --settings for all of it: the sandbox, for an API key account the helper Claude
        // Code runs to get the key (the key never passes here), and no messages from other
        // sessions (`INBOUND`).
        let mut settings = serde_json::Map::new();
        if prep.sandbox && !autopilot {
            settings.extend(sandbox_settings(&self.cfg.home, &prep.worktree, prep.related.iter().map(|l| l.worktree.as_path()), &prep.write, prep.ask_unsandboxed));
        }
        if let Some(helper) = &choice.api_key_helper {
            settings.insert("apiKeyHelper".into(), helper.clone().into());
        }
        settings.insert(INBOUND.0.into(), INBOUND.1.into());
        cmd.arg("--settings").arg(Value::Object(settings).to_string());
        if let Some(pit) = &self.cfg.pit_bin {
            // Anything no rule allows is asked to a person, through Pitlane, and waits for them.
            let mut mcp = approval_servers(pit, id, &self.cfg.home);
            if prep.browser {
                mcp["mcpServers"]["browser"] = browser_server();
            }
            add_project_servers(&mut mcp, &prep.worktree, repo, &prep.mcp, choice.config_dir.as_deref());
            ask_through_pitlane(&mut cmd, &mcp);
        }
        cmd.current_dir(&prep.worktree)
            // Tells the board tools (`pit mcp`) they serve an agent working a card.
            .env("PITLANE_RUN", id)
            // What a run learns goes on its card and in the project's decisions, not into Claude
            // Code's own memory, which would leak into other sessions, yours included.
            .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_CHILD_SESSION")
            // Performance may pause a session for a while: a request that went quiet then is
            // retried by Claude Code, not dropped.
            .env("CLAUDE_STREAM_IDLE_TIMEOUT_MS", crate::perf::STREAM_IDLE_MS)
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .own_group()
            .kill_on_drop(false);
        Ok(cmd)
    }

    /// A card's run by Codex or Antigravity: `pit agent` drives their CLI and speaks to this
    /// daemon as Claude Code does, so nothing else here knows the difference. The rules, the
    /// folders and the tools are the ones a Claude Code run would get.
    fn agent_command(&self, id: &str, repo: &Path, resuming: bool, prep: &Prepared, choice: &Choice) -> Result<Command> {
        let Some(pit) = &self.cfg.pit_bin else { anyhow::bail!("{} works through the pit command, which is not installed", choice.agent.name()) };
        let m = self.get(id)?;
        let auto = mode_for(repo) == "auto";
        // Claude in Chrome is Claude's: another agent looks at the screen with its own browser.
        let browser = prep.browser || prep.chrome;
        let mut mcp = approval_servers(pit, id, &self.cfg.home);
        if browser {
            mcp["mcpServers"]["browser"] = browser_server();
        }
        add_project_servers(&mut mcp, &prep.worktree, repo, &prep.mcp, None);
        let mut roots: Vec<PathBuf> = prep.related.iter().map(|l| l.worktree.clone()).collect();
        for wt in std::iter::once(&prep.worktree).chain(prep.related.iter().map(|l| &l.worktree)) {
            roots.extend(git_folders(wt));
        }
        let home = home_dir();
        roots.extend(TOOL_CACHES.iter().map(|c| home.join(c)).filter(|p| p.is_dir()));
        roots.extend(prep.write.iter().map(|p| p.strip_prefix("~/").map_or_else(|| PathBuf::from(p), |rest| home.join(rest))));
        let spec = Spec {
            agent: choice.agent,
            bin: choice.agent.bin(),
            run: id.to_owned(),
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            resume: resuming.then(|| m.session_id.clone()),
            system: format!(
                "{}{}{}",
                runs::RULES,
                if browser { runs::BROWSER_RULES } else { "" },
                pit_core::language::rule(&pit_core::language::agent_language(&self.cfg.home))
            ),
            schema: Some(runs::handoff_schema()),
            rules: prep.tools.iter().cloned().chain(browser.then(|| BROWSER_TOOLS.to_owned())).collect(),
            roots,
            sandbox: prep.sandbox,
            auto,
            ask: !auto || prep.ask_unsandboxed,
            free: m.autopilot,
            mcp: mcp["mcpServers"].as_object().cloned().unwrap_or_default(),
        };
        let mut cmd = Command::new(pit);
        cmd.args(["agent", "--spec", &serde_json::to_string(&spec)?])
            .current_dir(&prep.worktree)
            .env("PITLANE_RUN", id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .own_group()
            .kill_on_drop(false);
        Ok(cmd)
    }

    /// A side session: Claude Code with the session's arguments, the model and effort you use
    /// where it sets none, and Pitlane's approvals. Notes the effort on the session.
    pub(super) fn side_command(&self, id: &str, side: &Side) -> Result<Command> {
        let mut cmd = stream_json(&self.cfg.claude_bin);
        let session = self.get(id)?.session_id;
        match &side.fork {
            // A copy under its own id, so the next message can pick the copy back up.
            Some(from) => cmd.args(["--resume", from, "--fork-session", "--session-id", &session]),
            None => cmd.args([if side.resume { "--resume" } else { "--session-id" }, &session]),
        }
        .args(with_language(&refuse_peers(&side.args), &self.cfg.home));
        // Whatever the session does not set comes from your Claude Code: model and effort.
        let set = side
            .args
            .iter()
            .position(|a| a == "--model")
            .and_then(|i| side.args.get(i + 1))
            .cloned();
        let (your_model, your_effort) = your_claude(side.config_dir.as_deref(), set.as_deref());
        if !side.args.iter().any(|a| a == "--model")
            && let Some(m) = your_model
        {
            cmd.args(["--model", &m]);
        }
        let effort = match side.args.iter().position(|a| a == "--effort") {
            Some(i) => side.args.get(i + 1).cloned(),
            None => {
                if let Some(e) = &your_effort {
                    cmd.args(["--effort", e]);
                }
                your_effort
            }
        };
        if let Some(e) = effort {
            self.update(id, move |m| m.effort = Some(e));
        }
        // Like a run: what no rule allows (a read outside the repository, say) is asked to a
        // person in Pitlane, instead of being denied with nobody to ask.
        if let Some(pit) = &self.cfg.pit_bin {
            let mut mcp = approval_servers(pit, id, &self.cfg.home);
            if side.board {
                mcp["mcpServers"]["pitlane"] =
                    serde_json::json!({ "command": pit, "args": ["mcp"] });
            }
            let yours = self.repo(&side.repo).map(|r| r.flow.run.mcp.clone()).unwrap_or_default();
            add_project_servers(&mut mcp, &side.cwd, &side.repo, &yours, side.config_dir.as_deref());
            ask_through_pitlane(&mut cmd, &mcp);
        } else {
            cmd.args(["--permission-prompts", "none"]);
        }
        if let Some(dir) = &side.config_dir {
            cmd.env("CLAUDE_CONFIG_DIR", dir);
        }
        cmd.current_dir(&side.cwd)
            .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_CHILD_SESSION")
            // Performance may pause a session for a while: a request that went quiet then is
            // retried by Claude Code, not dropped.
            .env("CLAUDE_STREAM_IDLE_TIMEOUT_MS", crate::perf::STREAM_IDLE_MS)
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .own_group()
            .kill_on_drop(true);
        Ok(cmd)
    }
}

/// Claude Code taking and printing stream-json: how every session's command starts.
fn stream_json(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
    ]);
    cmd
}

/// Pitlane's approval server for session `id` (`pit mcp --approve <id>`), as `--mcp-config`
/// takes it; more servers can be added beside it.
///
/// The home goes in words: Codex starts its MCP servers without the environment it was given.
fn approval_servers(pit: &Path, id: &str, home: &Path) -> Value {
    serde_json::json!({ "mcpServers": { "pitlane_run": {
        "command": pit, "args": ["mcp", "--approve", id], "env": { "PITLANE_HOME": home },
    } } })
}

/// Adds to `mcp` the servers a session of this repository gets beside Pitlane's: the project's
/// own (`.mcp.json` where it works), and those of yours the repository names (`[run] mcp`), from
/// your Claude Code's configuration (only its `mcpServers`, global and for this repository; nothing
/// about the login). Pitlane's servers keep their names.
fn add_project_servers(mcp: &mut Value, cwd: &Path, repo: &Path, yours: &[String], config_dir: Option<&Path>) {
    let read = |p: PathBuf| fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let mut add = |name: &str, server: &Value| {
        if mcp["mcpServers"].get(name).is_none() {
            mcp["mcpServers"][name] = server.clone();
        }
    };
    if let Some(Value::Object(servers)) = read(cwd.join(".mcp.json")).and_then(|v| v.get("mcpServers").cloned()) {
        for (name, server) in &servers {
            add(name, server);
        }
    }
    if yours.is_empty() {
        return;
    }
    let file = config_dir
        .map(|d| d.join(".claude.json"))
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(|d| PathBuf::from(d).join(".claude.json")))
        .unwrap_or_else(|| home_dir().join(".claude.json"));
    let Some(conf) = read(file) else { return };
    let here = repo.to_string_lossy();
    for name in yours {
        let server = conf
            .pointer(&format!("/projects/{}/mcpServers/{name}", here.replace('~', "~0").replace('/', "~1")))
            .or_else(|| conf.get("mcpServers").and_then(|s| s.get(name.as_str())));
        if let Some(s) = server {
            add(name, s);
        }
    }
}

/// Gives the session the MCP servers in `mcp`, and only those (`--strict-mcp-config`: your
/// global servers stay out unless the repository names them), and sends its permission prompts
/// to Pitlane's approval server, which waits for a person.
fn ask_through_pitlane(cmd: &mut Command, mcp: &Value) {
    cmd.args(["--strict-mcp-config", "--mcp-config", &mcp.to_string()])
        .args([
            "--permission-prompts",
            "host",
            "--permission-prompt-tool",
            "mcp__pitlane_run__approve",
        ])
        .env("MCP_TOOL_TIMEOUT", MCP_TOOL_TIMEOUT_MS);
}

/// Claude Code's effort levels (`--effort`, `/effort`).
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The model and effort you chose in Claude Code (`/model`), from the account's settings.json:
/// Pitlane starts sessions with project settings only, so it passes these on itself. `model` is
/// the one the session will use when Pitlane already picked one; the effort is yours for that
/// model (`modelSettings.<id>.effortLevel`, matched by alias: `opus` finds `claude-opus-5-5`).
/// Only these values are read; nothing about the login.
fn your_claude(config_dir: Option<&Path>, model: Option<&str>) -> (Option<String>, Option<String>) {
    let dir = config_dir
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from))
        .unwrap_or_else(|| home_dir().join(".claude"));
    let Ok(v) = fs::read_to_string(dir.join("settings.json"))
        .map_err(anyhow::Error::from)
        .and_then(|t| Ok(serde_json::from_str::<Value>(&t)?))
    else {
        return (None, None);
    };
    let yours = v
        .get("model")
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty())
        .map(str::to_owned);
    let Some(m) = model.map(str::to_owned).or_else(|| yours.clone()) else {
        return (None, None);
    };
    let effort = v
        .get("modelSettings")
        .and_then(Value::as_object)
        .and_then(|all| {
            let level = |k: &String| all.get(k)?.get("effortLevel")?.as_str().map(str::to_owned);
            // The exact id, else the newest id that contains the alias.
            let exact = all.keys().find(|k| **k == m).cloned();
            let by_alias = || {
                let mut ks: Vec<&String> = all.keys().filter(|k| k.contains(m.as_str())).collect();
                ks.sort();
                ks.last().map(|k| (*k).clone())
            };
            exact.or_else(by_alias).and_then(|k| level(&k))
        });
    (yours, effort)
}

/// A session's arguments with the language you chose for agents added to its system prompt.
/// Claude Code's messages from other sessions on this machine (`SendMessage`) are refused by
/// every session Pitlane starts: a `-p` session cannot approve them, and Pitlane would not see
/// what they say. What reaches an agent goes through Pitlane, in its log (`say`, `relay`); the
/// sender is told the message was refused.
const INBOUND: (&str, &str) = ("crossSessionInbound", "refuse");

/// A side session's arguments with `INBOUND` in its `--settings`, merged into the one it has.
fn refuse_peers(args: &[String]) -> Vec<String> {
    let mut out = args.to_vec();
    if let Some(i) = out.iter().position(|a| a == "--settings")
        && let Some(Ok(Value::Object(mut m))) = out.get(i + 1).map(|s| serde_json::from_str::<Value>(s))
    {
        m.insert(INBOUND.0.into(), INBOUND.1.into());
        out[i + 1] = Value::Object(m).to_string();
        return out;
    }
    out.extend(["--settings".into(), serde_json::json!({ INBOUND.0: INBOUND.1 }).to_string()]);
    out
}

fn with_language(args: &[String], home: &Path) -> Vec<String> {
    let rule = pit_core::language::rule(&pit_core::language::agent_language(home));
    let mut out = args.to_vec();
    match out.iter().position(|a| a == "--append-system-prompt") {
        Some(i) if i + 1 < out.len() => out[i + 1].push_str(&rule),
        _ => out.extend([
            "--append-system-prompt".into(),
            rule.trim_start().to_owned(),
        ]),
    }
    out
}

/// The repository's permission mode for Claude Code (`[run] permission_mode`, `auto` by default).
pub(super) fn mode_for(repo: &Path) -> String {
    super::open_repo(repo, &pit_core::default_homes().1)
        .map(|r| r.flow.run.permission_mode)
        .unwrap_or_else(|_| "auto".into())
}

/// A session that reads and never writes (analysis, judge): the repository's mode, without the
/// editing tools, and without asking the person in the middle (its questions go in its answer).
pub(super) fn read_only_args(mode: &str) -> Vec<String> {
    [
        "--setting-sources",
        "project,local",
        "--permission-mode",
        mode,
        "--disallowedTools",
        "Edit,Write,NotebookEdit,AskUserQuestion",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// What Pitlane keeps in its home besides the worktrees (`wt`): never an agent's to write.
const OURS: &[&str] = &[
    "boards", "runs", "profiles", "index", "reports", "zsh", "code-server", "queue.json", "queue.paused", "routing.toml", "desktop.json", "performance.json", "presence.json",
    "pitd.sock", "pitd.lock", "pitd.log", "trash.jsonl", ".trash.lock",
];

/// What stays read-only in your home: where a write becomes code that runs as you later, outside
/// the sandbox (shell startup, git, launch agents, binaries on the PATH, Claude Code and the other
/// agents' CLIs' settings), or a login someone could take over.
const KEEP_OUT: &[&str] = &[
    ".zshrc", ".zshenv", ".zprofile", ".zlogin", ".zlogout", ".zsh", ".oh-my-zsh", ".bashrc", ".bash_profile", ".bash_login", ".profile", ".config/fish",
    ".ssh", ".gnupg", ".aws", ".kube", ".docker/config.json", ".netrc", ".npmrc", ".config/gh",
    ".gitconfig", ".config/git", "**/.git/hooks", "**/.git/config",
    ".claude", ".claude.json", ".local/bin", ".cargo/bin",
    "Library/LaunchAgents", "Library/Keychains", "Library/Preferences",
    ".codex/config.toml", ".codex/AGENTS.md", ".codex/rules", ".gemini/config", ".gemini/antigravity-cli/settings.json",
];

/// Claude Code's sandbox for a run. Its commands write anywhere in your home and the temporary
/// folders but `KEEP_OUT`, Pitlane's own files (only the worktrees under `~/.pitlane/wt`) and the
/// hooks and config of the run's git repository, plus the repository's `[run] write`. They reach
/// any host on the network and no local socket, so nothing the agent runs can answer its own
/// approvals through Pitlane's daemon; they may listen on localhost and ask macOS to check
/// certificates (Go and Rust tools such as `agy` and `codex` verify TLS through it). Auto mode's
/// classifier still judges each command. A command that needs more fails, unless the repository
/// turns on `ask_unsandboxed`: then it asks you, marked as unsandboxed, and Pitlane's "always"
/// rules never answer that question for you.
pub(super) fn sandbox_settings<'a>(pitlane: &Path, worktree: &'a Path, related: impl Iterator<Item = &'a Path>, extra: &[String], ask_unsandboxed: bool) -> serde_json::Map<String, Value> {
    let home = home_dir();
    let at_home = |p: &str| home.join(p).to_string_lossy().into_owned();
    let tmp = std::env::temp_dir().to_string_lossy().into_owned();
    let mut write: Vec<String> = vec![at_home(""), "/private/tmp".into(), tmp];
    write.extend(extra.iter().map(|p| match p.strip_prefix("~/") {
        Some(rest) => at_home(rest),
        None => p.clone(),
    }));
    let mut deny: Vec<String> = KEEP_OUT.iter().map(|c| at_home(c)).collect();
    // Pitlane's own files, by name and not only as found now: one that does not exist yet (the
    // queue before the first ship, the routing before the first account) is still not an agent's to write.
    let mut ours: Vec<PathBuf> = OURS.iter().map(|n| pitlane.join(n)).collect();
    ours.extend(fs::read_dir(pitlane).into_iter().flatten().flatten().map(|e| e.path()));
    ours.sort();
    ours.dedup();
    deny.extend(ours.iter().filter(|p| p.file_name().is_some_and(|n| n != "wt")).map(|p| p.to_string_lossy().into_owned()));
    for wt in std::iter::once(worktree).chain(related) {
        let git = pit_core::git::Git::new(wt);
        if let Ok(common) = git.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
            let common = PathBuf::from(common);
            deny.push(common.join("hooks").to_string_lossy().into_owned());
            deny.push(common.join("config").to_string_lossy().into_owned());
            write.push(common.to_string_lossy().into_owned());
        }
    }
    let v = serde_json::json!({
        "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": ask_unsandboxed,
            "enableWeakerNetworkIsolation": true,
            "network": { "allowedDomains": ["*"], "allowLocalBinding": true },
            "filesystem": { "allowWrite": write, "denyWrite": deny },
        },
    });
    match v {
        Value::Object(mut m) => {
            if ask_unsandboxed {
                m.insert("permissions".into(), serde_json::json!({ "ask": ["Bash(dangerouslyDisableSandbox:true)"] }));
            }
            m
        }
        _ => unreachable!(),
    }
}

/// Where build tools keep what they download, in your home: agents whose sandbox names what may be
/// written get these. No folder here holds a program on your PATH or a login.
const TOOL_CACHES: &[&str] = &[
    ".cache", "Library/Caches", ".npm", ".pnpm-store", "Library/pnpm/store", ".bun/install/cache", ".cargo/registry", ".cargo/git", ".gradle/caches", ".m2/repository", "go/pkg",
];

/// What a commit writes outside the worktree at `wt`: never the repository's hooks or its config,
/// which would run as you later.
fn git_folders(wt: &Path) -> Vec<PathBuf> {
    let git = pit_core::git::Git::new(wt);
    let at = |arg: &str| git.run(&["rev-parse", "--path-format=absolute", arg]).ok().map(PathBuf::from);
    let (Some(common), Some(own)) = (at("--git-common-dir"), at("--git-dir")) else { return Vec::new() };
    let mut out: Vec<PathBuf> = ["objects", "refs", "logs"].map(|d| common.join(d)).into();
    for d in &out {
        let _ = fs::create_dir_all(d);
    }
    if own != common {
        out.push(own);
    }
    out
}

const BROWSER_MCP: &str = "@playwright/mcp@0.0.84";
const BROWSER_TOOLS: &str = "mcp__browser";

/// Playwright's MCP server, pinned, headless and with a throwaway profile: the agent's browser
/// when the repository turns it on. Its tools are `mcp__browser__*`.
fn browser_server() -> Value {
    serde_json::json!({ "command": "npx", "args": ["-y", BROWSER_MCP, "--headless", "--isolated"] })
}

/// Claude Code's own directory when no account profile points elsewhere.
pub(super) fn claude_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".claude"))
}

/// Claude Code keeps each session as `projects/<folder>/<session>.jsonl` in its directory.
pub(super) fn session_saved(config: &Path, session: &str) -> bool {
    let file = format!("{session}.jsonl");
    fs::read_dir(config.join("projects"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|d| d.path().join(&file).is_file())
}

#[cfg(test)]
mod your_claude_tests {
    use super::*;

    #[test]
    fn sandbox_never_asks_unless_the_repository_says_so() {
        let wt = std::env::temp_dir();
        let s = Value::Object(sandbox_settings(&wt.join(".pitlane"), &wt, std::iter::empty(), &["~/.mytool".into()], false));
        assert_eq!(s["sandbox"]["allowUnsandboxedCommands"], false);
        assert!(s.get("permissions").is_none());
        let write = s["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap();
        for p in [".mytool", ""] {
            assert!(write.iter().any(|w| w == &Value::from(home_dir().join(p).to_string_lossy().into_owned())), "{p}");
        }
        let asks = Value::Object(sandbox_settings(&wt.join(".pitlane"), &wt, std::iter::empty(), &[], true));
        assert_eq!(asks["sandbox"]["allowUnsandboxedCommands"], true);
        assert_eq!(asks["permissions"]["ask"][0], "Bash(dangerouslyDisableSandbox:true)");
    }

    #[test]
    fn reads_your_model_and_its_effort() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("settings.json"),
            r#"{"model":"opus","modelSettings":{"claude-opus-5-5":{"effortLevel":"medium"},"claude-fable-5-2":{"effortLevel":"xhigh"}}}"#,
        )
        .unwrap();
        assert_eq!(
            your_claude(Some(d.path()), None),
            (Some("opus".into()), Some("medium".into()))
        );
        // A model Pitlane picked gets your effort for that model.
        assert_eq!(
            your_claude(Some(d.path()), Some("fable")).1,
            Some("xhigh".into())
        );
        assert_eq!(your_claude(Some(d.path()), Some("sonnet")).1, None);
        assert_eq!(
            your_claude(Some(&d.path().join("none")), None),
            (None, None)
        );
    }

    #[test]
    fn side_sessions_refuse_other_sessions_messages_in_their_one_settings() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let merged = refuse_peers(&args(&["--model", "opus", "--settings", r#"{"apiKeyHelper":"k"}"#]));
        assert_eq!(merged.iter().filter(|a| *a == "--settings").count(), 1, "{merged:?}");
        let set: Value = serde_json::from_str(&merged[3]).unwrap();
        assert_eq!(set["apiKeyHelper"], "k");
        assert_eq!(set["crossSessionInbound"], "refuse");
        let added = refuse_peers(&args(&["--model", "opus"]));
        assert_eq!(added[2], "--settings");
        assert_eq!(serde_json::from_str::<Value>(&added[3]).unwrap()["crossSessionInbound"], "refuse");
    }
}
