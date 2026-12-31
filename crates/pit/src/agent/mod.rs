//! `pit agent`: Codex and Antigravity as the daemon sees Claude Code. It starts their official
//! CLI, speaks its own protocol to it (`codex app-server`, `agy acp`), and on its stdin and
//! stdout takes and prints Claude Code's stream-json. So stopping, pausing, freeing memory,
//! messages, approvals, the checks and the handoff are one and the same for every agent.
//!
//! The CLI stays in this process's group: the daemon's signals reach both, and neither outlives
//! the other.

use std::io::Write as _;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use pit_core::engine::{Agent, Spec};
use serde_json::{Value, json};

mod antigravity;
mod codex;

/// How long the CLI has to leave by itself once its work is done.
const LEAVE: Duration = Duration::from_secs(3);

pub fn serve(spec: &str) -> Result<()> {
    let spec: Spec = serde_json::from_str(spec).context("the session's spec does not read")?;
    match spec.agent {
        Agent::Claude => anyhow::bail!("Claude Code speaks for itself"),
        Agent::Codex => codex::drive(spec),
        Agent::Antigravity => antigravity::drive(spec),
    }
}

/// What reaches the loop of either agent.
enum Input {
    /// A line from the daemon.
    Daemon(Value),
    /// The daemon closed the session: end once the work under way is done.
    Close,
    /// A line from the CLI.
    Agent(Value),
    /// The CLI ended.
    Gone,
}

/// The CLI under way: its stdin, and everything that comes in, from it and from the daemon.
struct Link {
    child: Child,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    rx: Receiver<Input>,
    next_id: u64,
}

impl Link {
    fn start(mut cmd: Command) -> Result<Self> {
        let name = cmd.get_program().to_string_lossy().into_owned();
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().with_context(|| format!("could not start {name}"))?;
        let (tx, rx) = channel();
        let out = child.stdout.take().context("no stdout")?;
        read_lines(std::io::BufReader::new(out), tx.clone(), Input::Agent, || Input::Gone);
        read_lines(std::io::BufReader::new(std::io::stdin()), tx, Input::Daemon, || Input::Close);
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        Ok(Self { child, stdin, rx, next_id: 0 })
    }

    fn send(&self, v: &Value) {
        write_to(&self.stdin, v);
    }

    /// Sends a request and returns its id, which its answer carries.
    fn call(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params }));
        self.next_id
    }

    /// Closes the CLI and waits for it a moment.
    fn end(mut self) {
        self.stdin.lock().unwrap_or_else(PoisonError::into_inner).take();
        let until = Instant::now() + LEAVE;
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_)) | Err(_)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_to(stdin: &Mutex<Option<ChildStdin>>, v: &Value) {
    if let Some(p) = stdin.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        // A CLI that is gone says so by closing its stdout.
        let _ = writeln!(p, "{v}").and_then(|()| p.flush());
    }
}

/// Reads JSON lines into `tx` on a thread of its own. A line that is no JSON is not for us.
fn read_lines(mut from: impl std::io::BufRead + Send + 'static, tx: Sender<Input>, one: fn(Value) -> Input, end: fn() -> Input) {
    std::thread::spawn(move || {
        let mut line = Vec::new();
        while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if let Ok(v) = serde_json::from_slice(&line)
                && tx.send(one(v)).is_err()
            {
                return;
            }
            line.clear();
        }
        let _ = tx.send(end());
    });
}

// ------------------------------------------------ what the daemon reads

fn print(v: &Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{v}").and_then(|()| o.flush());
}

fn say_started(model: &str, session: &str) {
    print(&json!({ "type": "system", "subtype": "init", "model": model, "session_id": session }));
}

fn say_text(text: &str) {
    if !text.trim().is_empty() {
        print(&json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": text }] } }));
    }
}

fn say_tool(id: &str, name: &str, input: &Value) {
    print(&json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } }));
}

fn say_tool_done(id: &str, ok: bool, output: &str) {
    print(&json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": !ok, "content": output }] } }));
}

/// A result with images: (type, base64) each.
fn say_tool_done_with(id: &str, ok: bool, output: &str, images: Vec<(String, String)>) {
    let mut content = vec![json!({ "type": "text", "text": output })];
    content.extend(images.into_iter().map(|(ty, data)| json!({ "type": "image", "source": { "type": "base64", "media_type": ty, "data": data } })));
    print(&json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "is_error": !ok, "content": content }] } }));
}

/// The images among a tool's content blocks, as MCP writes them.
fn block_images<'a>(blocks: impl Iterator<Item = &'a Value>) -> Vec<(String, String)> {
    blocks.filter(|c| c["type"] == "image").filter_map(|c| Some((c["mimeType"].as_str()?.to_owned(), c["data"].as_str()?.to_owned()))).collect()
}

/// An image file the agent opened or made.
fn file_image(path: &str) -> Option<(String, String)> {
    use base64::Engine as _;
    let ty = pit_core::cards::image_type(path)?;
    pit_core::pictures::fresh(std::path::Path::new(path), std::time::UNIX_EPOCH)?;
    Some((ty.to_owned(), base64::engine::general_purpose::STANDARD.encode(std::fs::read(path).ok()?)))
}

fn say_tuned(request: &Value, model: Option<&str>) {
    print(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request["request_id"], "response": { "model": model } } }));
}

/// The plan refused to go on: the daemon moves the card to the next AI of its route.
fn say_limited(resets_at: u64) {
    print(&json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "rejected", "resetsAt": resets_at } }));
}

/// Tokens of the work since the last result, as the daemon counts them: `input` without what
/// came from the cache.
#[derive(Default)]
struct Spent {
    input: u64,
    output: u64,
    cached: u64,
    written: u64,
    turns: u32,
}

/// The end of a turn: with its handoff, or with why it failed.
fn say_result(took: Duration, spent: &Spent, end: Result<Option<Value>, String>) {
    let (handoff, error) = match end {
        Ok(h) => (h, None),
        Err(e) => (None, Some(e)),
    };
    if let Some(e) = &error {
        eprintln!("{e}");
    }
    print(&json!({
        "type": "result",
        "subtype": if error.is_some() { "error_during_execution" } else { "success" },
        "is_error": error.is_some(),
        "result": error,
        "duration_ms": took.as_millis() as u64,
        "num_turns": spent.turns,
        "usage": { "input_tokens": spent.input, "output_tokens": spent.output, "cache_read_input_tokens": spent.cached, "cache_creation_input_tokens": spent.written },
        "structured_output": handoff,
    }));
}

// ------------------------------------------------ what the daemon says

/// A message of the daemon's: its text, and its images as (media type, base64).
fn message(v: &Value) -> Option<(String, Vec<(String, String)>)> {
    if v["type"] != "user" {
        return None;
    }
    let content = &v["message"]["content"];
    if let Some(t) = content.as_str() {
        return Some((t.to_owned(), Vec::new()));
    }
    let blocks = content.as_array()?;
    let text = blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
    let images = blocks
        .iter()
        .filter(|b| b["type"] == "image")
        .filter_map(|b| Some((b["source"]["media_type"].as_str()?.to_owned(), b["source"]["data"].as_str()?.to_owned())))
        .collect();
    Some((text, images))
}

/// `/model` and `/effort` from the daemon: (model, effort).
fn tuned(v: &Value) -> Option<(Option<String>, Option<String>)> {
    if v["type"] != "control_request" {
        return None;
    }
    let own = |v: &Value| v.as_str().map(str::to_owned);
    Some((own(&v["request"]["model"]), own(&v["request"]["settings"]["effortLevel"])))
}

// ------------------------------------------------ permissions

/// What to answer when the agent asks to do something.
enum Answer {
    Yes,
    No,
    /// The person's to say, on a thread that waits for them.
    Ask,
}

impl Answer {
    /// For a command line, as it would be typed.
    fn to_command(spec: &Spec, command: &str) -> Self {
        Self::when(spec, pit_core::runs::rules_allow(&spec.rules, command))
    }

    /// For a change to files: free inside the folders it works in.
    fn to_edit<'a>(spec: &Spec, mut paths: impl Iterator<Item = &'a str>) -> Self {
        let here = std::env::current_dir().unwrap_or_default();
        let inside = |p: &str| {
            let p = std::path::Path::new(p);
            // `..` could leave a folder it seems to be in.
            !p.components().any(|c| c == std::path::Component::ParentDir)
                && (p.is_relative() || p.starts_with(&here) || spec.roots.iter().any(|r| p.starts_with(r)))
        };
        Self::when(spec, paths.all(inside))
    }

    fn when(spec: &Spec, allowed: bool) -> Self {
        match (allowed || spec.free, spec.ask) {
            (true, _) => Self::Yes,
            (false, true) => Self::Ask,
            (false, false) => Self::No,
        }
    }
}

/// Asks the person through the daemon and hands the answer to `then`. Nobody to ask is a no.
fn ask_person(run: String, tool: &str, input: Value, id: &str, then: impl FnOnce(bool) + Send + 'static) {
    let (tool, id) = (tool.to_owned(), id.to_owned());
    std::thread::spawn(move || {
        let (_, home) = pit_core::default_homes();
        // Never start a daemon from here: it would outlive the app.
        let answer = pit_core::runs::Client::connect(&home, None).and_then(|mut c| c.ask(&run, tool, input, Some(id)));
        then(answer.is_ok_and(|a| a["behavior"] == "allow"));
    });
}

/// The JSON object a last message is, or holds (in a fence, after a sentence).
fn object_in(text: &str) -> Option<Value> {
    let (from, to) = (text.find('{')?, text.rfind('}')?);
    serde_json::from_str::<Value>(text.get(from..=to)?).ok().filter(Value::is_object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_outside_its_folders_is_never_a_plain_yes() {
        let spec = Spec { roots: vec!["/lanes/other".into()], ask: true, ..Default::default() };
        let is = |p: &str| matches!(Answer::to_edit(&spec, [p].into_iter()), Answer::Yes);
        assert!(is("src/a.rs") && is("/lanes/other/b.rs"));
        assert!(!is("/etc/hosts") && !is("/lanes/other/../../etc/hosts") && !is("../x"));
        assert!(matches!(Answer::to_edit(&Spec::default(), ["/etc/hosts"].into_iter()), Answer::No), "without somebody to ask, no");
    }

    #[test]
    fn several_commands_need_a_rule_each() {
        let spec = Spec { rules: ["Bash(git add:*)", "Bash(git commit:*)"].map(String::from).into(), ..Default::default() };
        let is = |c: &str| matches!(Answer::to_command(&spec, c), Answer::Yes);
        assert!(is("git add -A && git commit -m 'x'"));
        assert!(!is("git add -A && rm -rf /") && !is("git add $(rm x)") && !is("git commit -m x > /etc/hosts"));
    }

    #[test]
    fn a_handoff_is_found_in_a_fence_or_alone() {
        assert_eq!(object_in("Done.\n```json\n{\"status\":\"done\"}\n```").unwrap()["status"], "done");
        assert!(object_in("no json").is_none() && object_in("} {").is_none());
    }
}
