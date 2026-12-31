//! Codex, through `codex app-server`: the interface OpenAI gives to programs that embed it.

use std::collections::{HashMap, VecDeque};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use pit_core::engine::{Spec, strict_schema, without_nulls};
use serde_json::{Map, Value, json};

use super::*;

type Said = (String, Vec<(String, String)>);

struct Session {
    spec: Spec,
    link: Link,
    thread: String,
    /// The turn under way.
    turn: Option<String>,
    /// Asked for and not started yet.
    starting: bool,
    since: Instant,
    /// Messages waiting for a turn of their own.
    waiting: VecDeque<Said>,
    /// Requests of ours, by id: what they were for.
    asked: HashMap<u64, Asked>,
    spent: Spent,
    /// The last whole message, which is the handoff when the turn ends.
    last: String,
    resets_at: u64,
}

enum Asked {
    Hello,
    Thread,
    Turn,
    /// A message given to the turn under way: when that has just ended, it gets one of its own.
    Steer(Said),
}

pub fn drive(spec: Spec) -> Result<()> {
    let mut cmd = Command::new(&spec.bin);
    cmd.arg("app-server").env_remove("CLAUDECODE");
    let mut link = Link::start(cmd)?;
    let hello = link.call("initialize", json!({ "clientInfo": { "name": "pitlane", "title": "Pitlane", "version": env!("CARGO_PKG_VERSION") } }));
    link.send(&json!({ "method": "initialized" }));
    let mut s = Session {
        spec,
        link,
        thread: String::new(),
        turn: None,
        starting: true,
        since: Instant::now(),
        waiting: VecDeque::new(),
        asked: HashMap::from([(hello, Asked::Hello)]),
        spent: Spent::default(),
        last: String::new(),
        resets_at: 0,
    };
    let mut closing = false;
    loop {
        if closing && !s.busy() {
            s.link.end();
            return Ok(());
        }
        match s.link.rx.recv() {
            Ok(Input::Daemon(v)) => s.daemon(&v),
            Ok(Input::Close) => closing = true,
            Ok(Input::Agent(v)) => s.agent(&v)?,
            Ok(Input::Gone) | Err(_) => anyhow::bail!("Codex ended in the middle of the work"),
        }
    }
}

impl Session {
    fn busy(&self) -> bool {
        self.starting || self.turn.is_some() || !self.waiting.is_empty()
    }

    fn daemon(&mut self, v: &Value) {
        if let Some((model, effort)) = tuned(v) {
            // Both count from the next turn: Codex keeps the one under way as it started.
            say_tuned(v, model.as_deref());
            self.spec.model = model.or(self.spec.model.take());
            self.spec.effort = effort.or(self.spec.effort.take());
        } else if let Some(said) = message(v) {
            match &self.turn {
                Some(turn) => {
                    let p = json!({ "threadId": self.thread, "expectedTurnId": turn, "input": input(&said) });
                    let id = self.link.call("turn/steer", p);
                    self.asked.insert(id, Asked::Steer(said));
                }
                None => {
                    self.waiting.push_back(said);
                    self.next();
                }
            }
        }
    }

    /// Starts a turn with what waits, when there is none.
    fn next(&mut self) {
        if self.starting || self.turn.is_some() || self.thread.is_empty() {
            return;
        }
        let Some(said) = self.waiting.pop_front() else { return };
        let mut p = json!({ "threadId": self.thread, "input": input(&said) });
        if let Some(m) = &self.spec.model {
            p["model"] = json!(m);
        }
        if let Some(e) = &self.spec.effort {
            p["effort"] = json!(e);
        }
        if let Some(s) = &self.spec.schema {
            p["outputSchema"] = strict_schema(s);
        }
        (self.starting, self.since, self.spent) = (true, Instant::now(), Spent::default());
        self.last.clear();
        let id = self.link.call("turn/start", p);
        self.asked.insert(id, Asked::Turn);
    }

    /// Where Codex works and what it may do there, as the repository's settings say.
    fn thread(&self) -> (&'static str, Value) {
        let mut config = Map::new();
        for (name, server) in &self.spec.mcp {
            let mut s = server.clone();
            if let Some(o) = s.as_object_mut() {
                // Codex tells the two kinds apart by their fields.
                o.remove("type");
                // A question may wait for the person as long as it takes.
                o.insert("tool_timeout_sec".into(), json!(86_400));
                if let Some(h) = o.remove("headers") {
                    o.insert("http_headers".into(), h);
                }
            }
            config.insert(format!("mcp_servers.{name}"), s);
        }
        let boxed = self.spec.sandbox && !self.spec.free;
        if boxed {
            config.insert(
                "sandbox_workspace_write".into(),
                json!({ "writable_roots": self.spec.roots, "network_access": true, "exclude_tmpdir_env_var": false, "exclude_slash_tmp": false }),
            );
        }
        let mut p = json!({
            "cwd": std::env::current_dir().unwrap_or_default(),
            // What leaves the sandbox comes to us, never to Codex's own reviewer: the rules are
            // the repository's (`Answer`).
            "approvalPolicy": if self.spec.free { "never" } else { "on-request" },
            "approvalsReviewer": "user",
            "sandbox": if boxed { "workspace-write" } else { "danger-full-access" },
            "developerInstructions": self.spec.system,
            "config": config,
        });
        if let Some(m) = &self.spec.model {
            p["model"] = json!(m);
        }
        match &self.spec.resume {
            Some(id) => {
                p["threadId"] = json!(id);
                p["excludeTurns"] = json!(true);
                ("thread/resume", p)
            }
            None => ("thread/start", p),
        }
    }

    fn agent(&mut self, v: &Value) -> Result<()> {
        match (v["method"].as_str(), v.get("id")) {
            (Some(m), Some(id)) => self.request(m, id.clone(), &v["params"]),
            (Some(m), None) => self.event(m, &v["params"]),
            (None, Some(id)) => {
                let asked = id.as_u64().and_then(|i| self.asked.remove(&i));
                return self.answer(asked, v);
            }
            (None, None) => {}
        }
        Ok(())
    }

    fn answer(&mut self, asked: Option<Asked>, v: &Value) -> Result<()> {
        let error = v["error"]["message"].as_str();
        match asked {
            None => {}
            Some(Asked::Hello) => {
                let (method, p) = self.thread();
                let id = self.link.call(method, p);
                self.asked.insert(id, Asked::Thread);
            }
            Some(Asked::Thread) => {
                if let Some(e) = error {
                    anyhow::bail!("Codex did not open the session: {e}");
                }
                let r = &v["result"];
                self.thread = r["thread"]["id"].as_str().unwrap_or_default().to_owned();
                say_started(r["model"].as_str().or(self.spec.model.as_deref()).unwrap_or("codex"), &self.thread);
                self.starting = false;
                self.next();
            }
            Some(Asked::Turn) => match error {
                Some(e) => {
                    self.starting = false;
                    say_result(self.since.elapsed(), &self.spent, Err(e.to_owned()));
                    self.next();
                }
                None => self.began(&v["result"]["turn"]["id"]),
            },
            Some(Asked::Steer(said)) if error.is_some() => {
                self.waiting.push_back(said);
                self.next();
            }
            Some(Asked::Steer(_)) => {}
        }
        Ok(())
    }

    /// Said twice, by the answer and by the event, in either order.
    fn began(&mut self, id: &Value) {
        if self.starting && let Some(id) = id.as_str() {
            self.turn = Some(id.to_owned());
            self.starting = false;
        }
    }

    fn event(&mut self, method: &str, p: &Value) {
        // A subagent's thread reports here too; the call that started it is what shows.
        if p["threadId"].as_str().is_some_and(|t| t != self.thread) {
            return;
        }
        let item = &p["item"];
        match method {
            "turn/started" => self.began(&p["turn"]["id"]),
            "item/started" => tool_started(item),
            "item/completed" => {
                if item["type"] == "agentMessage" {
                    let text = item["text"].as_str().unwrap_or_default();
                    self.last = text.to_owned();
                    // The handoff shows as such, not as a message.
                    if self.spec.schema.is_none() || object_in(text).is_none_or(|o| o["status"].is_null()) {
                        say_text(text);
                    }
                } else {
                    tool_done(item);
                }
            }
            "thread/tokenUsage/updated" => {
                let u = &p["tokenUsage"]["last"];
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                let cached = n("cachedInputTokens");
                self.spent.input += n("inputTokens").saturating_sub(cached);
                self.spent.cached += cached;
                self.spent.written += n("cacheWriteInputTokens");
                self.spent.output += n("outputTokens");
                self.spent.turns += 1;
            }
            "account/rateLimits/updated" => self.limits(&p["rateLimits"]),
            "turn/completed" => self.ended(&p["turn"]),
            _ => {}
        }
    }

    fn limits(&mut self, l: &Value) {
        let mut windows = Map::new();
        for w in [&l["primary"], &l["secondary"]] {
            let name = match w["windowDurationMins"].as_u64() {
                Some(300) => "five_hour",
                Some(10080) => "seven_day",
                _ => continue,
            };
            let used = w["usedPercent"].as_f64().unwrap_or(0.0);
            if used >= 100.0 {
                self.resets_at = self.resets_at.max(w["resetsAt"].as_u64().unwrap_or(0));
            }
            windows.insert(name.into(), json!({ "utilization": used / 100.0, "resetsAt": w["resetsAt"] }));
        }
        if !windows.is_empty() {
            print(&json!({ "type": "rate_limit_event", "rate_limit_info": { "status": "allowed", "unifiedWindows": windows } }));
        }
    }

    fn ended(&mut self, turn: &Value) {
        (self.turn, self.starting) = (None, false);
        let end = if turn["status"] == "completed" {
            Ok(self.spec.schema.as_ref().and_then(|_| object_in(&self.last)).map(without_nulls))
        } else {
            let e = &turn["error"];
            let why = e["message"].as_str().unwrap_or("Codex stopped before the end of the work");
            if matches!(e["codexErrorInfo"].as_str(), Some("usageLimitExceeded" | "apiKeySpendLimitExceeded" | "projectSpendLimitExceeded" | "organizationSpendLimitExceeded")) {
                say_limited(self.resets_at);
            }
            Err(why.to_owned())
        };
        say_result(self.since.elapsed(), &self.spent, end);
        self.next();
    }

    /// Codex asks before something leaves the sandbox, or before a tool that writes.
    fn request(&mut self, method: &str, id: Value, p: &Value) {
        let item = p["itemId"].as_str().unwrap_or_default();
        let (answer, tool, input) = match method {
            "item/commandExecution/requestApproval" => {
                let command = typed(p["command"].as_str().unwrap_or_default());
                // Marked as leaving the sandbox, so no "always" answers it for the person.
                let input = json!({ "command": command, "description": p["reason"], "dangerouslyDisableSandbox": true });
                (Answer::to_command(&self.spec, &command), "Bash", input)
            }
            "item/fileChange/requestApproval" => {
                let root = p["grantRoot"].as_str().map(str::to_owned);
                // Without a folder it is a change the sandbox stopped: outside the ones it has.
                (Answer::when(&self.spec, false), "Edit", json!({ "file_path": root, "description": p["reason"] }))
            }
            // Codex checks each call of a server's tool with whoever embeds it: the servers of
            // this session are the ones the repository gave it.
            "mcpServer/elicitation/request" => {
                let ours = p["serverName"].as_str().is_some_and(|s| self.spec.mcp.contains_key(s));
                let action = if ours && p["mode"] != "url" { "accept" } else { "decline" };
                return self.link.send(&json!({ "id": id, "result": { "action": action, "content": {} } }));
            }
            _ => return self.link.send(&json!({ "id": id, "error": { "code": -32601, "message": "Pitlane does not answer this; go on without it" } })),
        };
        let reply = |yes: bool| json!({ "id": id, "result": { "decision": if yes { "accept" } else { "decline" } } });
        match answer {
            Answer::Yes => self.link.send(&reply(true)),
            Answer::No => self.link.send(&reply(false)),
            Answer::Ask => {
                let (stdin, id) = (Arc::clone(&self.link.stdin), id.clone());
                ask_person(self.spec.run.clone(), tool, input, item, move |yes| {
                    write_to(&stdin, &json!({ "id": id, "result": { "decision": if yes { "accept" } else { "decline" } } }));
                });
            }
        }
    }
}

fn input(said: &Said) -> Value {
    let mut out: Vec<Value> = said.1.iter().map(|(ty, data)| json!({ "type": "image", "url": format!("data:{ty};base64,{data}") })).collect();
    out.push(json!({ "type": "text", "text": said.0, "text_elements": [] }));
    json!(out)
}

fn tool_started(item: &Value) {
    let id = item["id"].as_str().unwrap_or_default();
    match item["type"].as_str().unwrap_or_default() {
        "commandExecution" => say_tool(id, "Bash", &json!({ "command": typed(item["command"].as_str().unwrap_or_default()) })),
        "fileChange" => {
            for (n, c) in item["changes"].as_array().into_iter().flatten().enumerate() {
                let (old, new) = sides(c["diff"].as_str().unwrap_or_default(), c["kind"]["type"].as_str());
                say_tool(&format!("{id}#{n}"), "Edit", &json!({ "file_path": c["path"], "old_string": old, "new_string": new }));
            }
        }
        "mcpToolCall" => {
            let name = format!("mcp__{}__{}", item["server"].as_str().unwrap_or_default(), item["tool"].as_str().unwrap_or_default());
            say_tool(id, &name, &item["arguments"]);
        }
        "webSearch" => say_tool(id, "WebSearch", &json!({ "query": item["query"] })),
        "imageView" => say_tool(id, "Read", &json!({ "file_path": item["path"] })),
        "imageGeneration" => say_tool(id, "ImageGeneration", &json!({ "description": item["revisedPrompt"] })),
        "collabAgentToolCall" => say_tool(id, "Agent", &json!({ "description": item["prompt"] })),
        _ => {}
    }
}

fn tool_done(item: &Value) {
    let id = item["id"].as_str().unwrap_or_default();
    let ok = !matches!(item["status"].as_str(), Some("failed" | "declined"));
    match item["type"].as_str().unwrap_or_default() {
        "commandExecution" => say_tool_done(id, ok && item["exitCode"].as_i64().unwrap_or(0) == 0, item["aggregatedOutput"].as_str().unwrap_or_default()),
        "fileChange" => {
            for n in 0..item["changes"].as_array().map_or(0, Vec::len) {
                say_tool_done(&format!("{id}#{n}"), ok, "");
            }
        }
        "mcpToolCall" => {
            let said = item["result"]["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
            let said = if said.is_empty() { item["error"]["message"].as_str().unwrap_or_default() } else { &said };
            say_tool_done_with(id, ok && item["error"].is_null(), said, block_images(item["result"]["content"].as_array().into_iter().flatten()));
        }
        "imageView" => say_tool_done_with(id, ok, "", item["path"].as_str().and_then(file_image).into_iter().collect()),
        "imageGeneration" => say_tool_done_with(id, ok && item["failure"].is_null(), item["savedPath"].as_str().unwrap_or_default(), item["savedPath"].as_str().and_then(file_image).into_iter().collect()),
        "webSearch" | "collabAgentToolCall" => say_tool_done(id, ok, ""),
        _ => {}
    }
}

/// The two sides of a change: what a unified diff takes out and puts in, with the lines around
/// them. A new or deleted file comes as its text.
fn sides(diff: &str, kind: Option<&str>) -> (String, String) {
    if !diff.lines().any(|l| l.starts_with("@@")) {
        return if kind == Some("delete") { (diff.to_owned(), String::new()) } else { (String::new(), diff.to_owned()) };
    }
    let (mut old, mut new) = (Vec::new(), Vec::new());
    for l in diff.lines().filter(|l| !l.starts_with("@@") && !l.starts_with("--- ") && !l.starts_with("+++ ")) {
        match l.split_at_checked(1) {
            Some(("-", t)) => old.push(t),
            Some(("+", t)) => new.push(t),
            Some((" ", t)) => {
                old.push(t);
                new.push(t);
            }
            _ => {}
        }
    }
    (old.join("\n"), new.join("\n"))
}

/// The command as it would be typed: Codex reports it inside its shell (`/bin/zsh -lc '…'`).
/// Anything that does not read as exactly that stays whole, which no rule vouches for.
fn typed(command: &str) -> String {
    let inner = || {
        let (shell, rest) = command.split_once(" -lc ").or_else(|| command.split_once(" -c "))?;
        if !["sh", "bash", "zsh"].contains(&shell.rsplit('/').next()?) || shell.contains(char::is_whitespace) {
            return None;
        }
        one_word(rest)
    };
    inner().unwrap_or_else(|| command.to_owned())
}

/// `s` as the shell reads it, when it is a single quoted word.
fn one_word(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut c = s.chars();
    while let Some(ch) = c.next() {
        match ch {
            '\'' => loop {
                match c.next()? {
                    '\'' => break,
                    x => out.push(x),
                }
            },
            '"' => loop {
                match c.next()? {
                    '"' => break,
                    '\\' => match c.next()? {
                        x @ ('"' | '\\' | '$' | '`') => out.push(x),
                        '\n' => {}
                        x => out.extend(['\\', x]),
                    },
                    x => out.push(x),
                }
            },
            '\\' => out.push(c.next()?),
            x if x.is_whitespace() || "$`;&|<>()".contains(x) => return None,
            x => out.push(x),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_read_as_the_shell_reads_it() {
        assert_eq!(typed(r#"/bin/zsh -lc "echo hi && printf 'one\\n' > a.txt""#), r"echo hi && printf 'one\n' > a.txt");
        assert_eq!(typed(r"/bin/zsh -lc 'touch /x/y.txt'"), "touch /x/y.txt");
        assert_eq!(typed(r"/bin/zsh -lc 'echo '\''a'\'''"), "echo 'a'");
        assert_eq!(typed("/bin/zsh -lc pwd"), "pwd");
        // More than one word after the shell, or another program: whole, so no rule matches it.
        assert_eq!(typed("/bin/zsh -lc 'git add x' extra"), "/bin/zsh -lc 'git add x' extra");
        assert_eq!(typed("env -c 'git add x'"), "env -c 'git add x'");
        assert_eq!(typed("/bin/zsh -lc 'open"), "/bin/zsh -lc 'open");
    }

    #[test]
    fn a_diff_gives_its_two_sides() {
        assert_eq!(sides("@@ -1,2 +1,2 @@\n a\n-one\n+two\n", Some("update")), ("a\none".into(), "a\ntwo".into()));
        assert_eq!(sides("text\n", Some("add")), (String::new(), "text\n".into()));
        assert_eq!(sides("text\n", Some("delete")), ("text\n".into(), String::new()));
    }
}
