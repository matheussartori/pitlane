//! Antigravity, through `agy acp`: the Agent Client Protocol its own CLI serves on stdio.

use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use pit_core::engine::{Spec, without_nulls};
use serde_json::{Value, json};

use super::*;

struct Session {
    spec: Spec,
    link: Link,
    id: String,
    asked: HashMap<u64, Asked>,
    /// The session is open and its model is set.
    ready: bool,
    /// A prompt is under way.
    working: bool,
    since: Instant,
    waiting: VecDeque<(String, Vec<(String, String)>)>,
    /// The message being written, in pieces.
    text: String,
    message: String,
    /// The last whole message.
    last: String,
    /// Tools already shown, and those that ended.
    shown: HashSet<String>,
    done: HashSet<String>,
    spent: Spent,
    /// The handoff was asked for again, once.
    asked_again: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Asked {
    Hello,
    Session,
    /// The last of the settings: it works once this is in.
    Set,
    Prompt,
}

pub fn drive(mut spec: Spec) -> Result<()> {
    if let Some(s) = &spec.schema {
        // ACP has no structured answer: it is asked for in words, and read from the last message.
        spec.system.push_str(&format!(
            "\n\nWhen all your work is done, your last message is only one JSON object, with no words around it and no code fence, that follows this JSON Schema:\n{s}"
        ));
    }
    let mut cmd = Command::new(&spec.bin);
    cmd.arg("acp").env_remove("CLAUDECODE");
    let mut link = Link::start(cmd)?;
    let hello = link.call("initialize", json!({ "protocolVersion": 1, "clientCapabilities": {}, "clientInfo": { "name": "pitlane", "version": env!("CARGO_PKG_VERSION") } }));
    let mut s = Session {
        spec,
        link,
        id: String::new(),
        asked: HashMap::from([(hello, Asked::Hello)]),
        ready: false,
        working: false,
        since: Instant::now(),
        waiting: VecDeque::new(),
        text: String::new(),
        message: String::new(),
        last: String::new(),
        shown: HashSet::new(),
        done: HashSet::new(),
        spent: Spent::default(),
        asked_again: false,
    };
    let mut closing = false;
    loop {
        if closing && s.ready && !s.working && s.waiting.is_empty() {
            s.link.end();
            return Ok(());
        }
        match s.link.rx.recv() {
            Ok(Input::Daemon(v)) => s.daemon(&v),
            Ok(Input::Close) => closing = true,
            Ok(Input::Agent(v)) => s.agent(&v)?,
            Ok(Input::Gone) | Err(_) => anyhow::bail!("Antigravity ended in the middle of the work"),
        }
    }
}

/// `model` with `effort` at its end, in place of the one it has: a session picked up again is
/// given the name it said it runs on, which carries its effort already.
fn model_id(model: &str, effort: Option<&str>) -> Option<String> {
    let Some(e) = effort else { return Some(model.to_owned()) };
    let bare = model.rsplit_once('-').filter(|(_, end)| pit_core::engine::EFFORTS.contains(end)).map_or(model, |(m, _)| m);
    Some(format!("{bare}-{e}"))
}

impl Session {
    fn daemon(&mut self, v: &Value) {
        if let Some((model, effort)) = tuned(v) {
            say_tuned(v, model.as_deref());
            self.spec.model = model.or(self.spec.model.take());
            self.spec.effort = effort.or(self.spec.effort.take());
            if let Some(m) = self.model() {
                self.link.call("session/set_model", json!({ "sessionId": self.id, "modelId": m }));
            }
        } else if let Some(said) = message(v) {
            self.waiting.push_back(said);
            self.next();
        }
    }

    /// The model as Antigravity names it: the effort is the end of the name.
    fn model(&self) -> Option<String> {
        model_id(self.spec.model.as_deref()?, self.spec.effort.as_deref())
    }

    /// Sends what waits, together, once the prompt under way ends: ACP takes one at a time.
    fn next(&mut self) {
        if self.working || !self.ready || self.waiting.is_empty() {
            return;
        }
        let mut prompt = Vec::new();
        for (text, images) in self.waiting.drain(..) {
            prompt.extend(images.into_iter().map(|(ty, data)| json!({ "type": "image", "mimeType": ty, "data": data })));
            prompt.push(json!({ "type": "text", "text": text }));
        }
        self.working = true;
        self.last.clear();
        let id = self.link.call("session/prompt", json!({ "sessionId": self.id, "prompt": prompt }));
        self.asked.insert(id, Asked::Prompt);
    }

    fn agent(&mut self, v: &Value) -> Result<()> {
        match (v["method"].as_str(), v.get("id")) {
            (Some("session/request_permission"), Some(id)) => self.permission(id.clone(), &v["params"]),
            (Some(_), Some(id)) => self.link.send(&json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Pitlane does not do this" } })),
            (Some("session/update"), None) => self.update(&v["params"]["update"]),
            (Some(_), None) | (None, None) => {}
            (None, Some(id)) => {
                if let Some(a) = id.as_u64().and_then(|i| self.asked.remove(&i)) {
                    return self.answer(a, v);
                }
            }
        }
        Ok(())
    }

    fn answer(&mut self, asked: Asked, v: &Value) -> Result<()> {
        let error = v.get("error").map(|e| e["message"].as_str().unwrap_or("it did not say why").to_owned());
        match asked {
            Asked::Hello => {
                let servers: Vec<Value> = self.spec.mcp.iter().map(|(name, s)| server(name, s)).collect();
                let mut p = json!({ "cwd": std::env::current_dir().unwrap_or_default(), "mcpServers": servers,
                    "additionalDirectories": self.spec.roots,
                    "_meta": { "antigravity": { "systemPrompt": { "append": self.spec.system } } } });
                let method = match &self.spec.resume {
                    Some(id) => {
                        p["sessionId"] = json!(id);
                        self.id.clone_from(id);
                        "session/resume"
                    }
                    None => "session/new",
                };
                let id = self.link.call(method, p);
                self.asked.insert(id, Asked::Session);
            }
            Asked::Session => {
                if let Some(e) = error {
                    anyhow::bail!("Antigravity did not open the session: {e}");
                }
                let r = &v["result"];
                if let Some(id) = r["sessionId"].as_str() {
                    self.id = id.to_owned();
                }
                let model = self.model();
                say_started(model.as_deref().or(r["models"]["currentModelId"].as_str()).unwrap_or("antigravity"), &self.id);
                if let Some(m) = model {
                    self.link.call("session/set_model", json!({ "sessionId": self.id, "modelId": m }));
                }
                // What it still asks comes here, where the repository's rules answer. In `auto`
                // its own reviewer lets the safe commands through first, as Claude Code's does.
                let id = self.link.call("session/set_mode", json!({ "sessionId": self.id, "modeId": if self.spec.auto { "auto" } else { "default" } }));
                self.asked.insert(id, Asked::Set);
            }
            Asked::Set => {
                self.ready = true;
                (self.since, self.spent) = (Instant::now(), Spent::default());
                self.next();
            }
            Asked::Prompt => self.ended(error, &v["result"]),
        }
        Ok(())
    }

    fn ended(&mut self, error: Option<String>, r: &Value) {
        self.flush();
        self.working = false;
        let u = &r["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        self.spent.input += n("inputTokens");
        self.spent.output += n("outputTokens");
        self.spent.cached += n("cachedReadTokens");
        self.spent.written += n("cachedWriteTokens");
        self.spent.turns += 1;
        let handoff = self.spec.schema.as_ref().and_then(|_| object_in(&self.last)).filter(|h| h["status"].is_string()).map(without_nulls);
        let end = match (error, r["stopReason"].as_str()) {
            (Some(e), _) => {
                let low = e.to_lowercase();
                if ["quota", "resource_exhausted", "rate limit", "usage limit", "limit reached"].iter().any(|w| low.contains(w)) {
                    say_limited(0);
                }
                Err(e)
            }
            (None, Some("end_turn") | None) => {
                // A message that came meanwhile goes first: one result for all of it.
                if !self.waiting.is_empty() {
                    return self.next();
                }
                if self.spec.schema.is_some() && handoff.is_none() && !self.asked_again {
                    self.asked_again = true;
                    self.waiting.push_back(("Your work is recorded. Answer now with only the JSON object of the handoff, following the schema in your instructions: no other word, no code fence, no tool.".into(), Vec::new()));
                    return self.next();
                }
                Ok(handoff)
            }
            (None, Some(why)) => Err(format!("Antigravity stopped before the end of the work ({why})")),
        };
        say_result(self.since.elapsed(), &self.spent, end);
        (self.since, self.spent, self.asked_again) = (Instant::now(), Spent::default(), false);
        self.next();
    }

    /// The message written so far is whole: something else came, or the turn ended.
    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        if text.trim().is_empty() {
            return;
        }
        if self.spec.schema.is_none() || object_in(&text).is_none_or(|o| o["status"].is_null()) {
            say_text(&text);
        }
        self.last = text;
    }

    fn update(&mut self, u: &Value) {
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                let id = u["messageId"].as_str().unwrap_or_default();
                if id != self.message {
                    self.flush();
                    self.message = id.to_owned();
                }
                self.text.push_str(u["content"]["text"].as_str().unwrap_or_default());
            }
            "tool_call" | "tool_call_update" => {
                self.flush();
                self.tool(u);
            }
            _ => {}
        }
    }

    fn tool(&mut self, u: &Value) {
        let Some(id) = u["toolCallId"].as_str() else { return };
        let over = matches!(u["status"].as_str(), Some("completed" | "failed"));
        // An edit's two sides come a moment after the call: shown once they are here.
        if !self.shown.contains(id) && (over || u["kind"] != "edit" || !diffs(u).is_empty()) {
            self.shown.insert(id.to_owned());
            let (name, input) = shown_as(u);
            say_tool(id, &name, &input);
        }
        if over && self.done.insert(id.to_owned()) {
            let said = u["content"].as_array().into_iter().flatten().filter_map(|c| c["content"]["text"].as_str()).collect::<Vec<_>>().join("\n");
            let failed = u["status"] == "failed" || u["rawOutput"]["exit_code"].as_i64().is_some_and(|c| c != 0);
            say_tool_done_with(id, !failed, &said, block_images(u["content"].as_array().into_iter().flatten().map(|c| &c["content"])));
        }
    }

    fn permission(&mut self, id: Value, p: &Value) {
        let call = &p["toolCall"];
        self.flush();
        self.tool(call);
        let option = |kind: &str| p["options"].as_array().into_iter().flatten().find(|o| o["kind"] == kind).map(|o| o["optionId"].clone());
        let (yes, no) = (option("allow_once"), option("reject_once"));
        let reply = move |ok: bool| match if ok { yes } else { no } {
            Some(o) => json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "selected", "optionId": o } } }),
            None => json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "cancelled" } } }),
        };
        let (tool, input) = shown_as(call);
        let answer = match call["kind"].as_str() {
            // The tools of the servers the repository gave it.
            _ if tool.starts_with("mcp__") => Answer::when(&self.spec, self.spec.mcp.keys().any(|s| tool.starts_with(&format!("mcp__{s}__")))),
            Some("execute") => Answer::to_command(&self.spec, input["command"].as_str().unwrap_or_default()),
            Some("edit" | "delete" | "move") => {
                let paths: Vec<&str> = call["locations"].as_array().into_iter().flatten().filter_map(|l| l["path"].as_str()).collect();
                if paths.is_empty() { Answer::when(&self.spec, false) } else { Answer::to_edit(&self.spec, paths.into_iter()) }
            }
            Some("read" | "search" | "think" | "fetch") => Answer::Yes,
            _ => Answer::when(&self.spec, false),
        };
        match answer {
            Answer::Yes => self.link.send(&reply(true)),
            Answer::No => self.link.send(&reply(false)),
            Answer::Ask => {
                let stdin = Arc::clone(&self.link.stdin);
                let call = call["toolCallId"].as_str().unwrap_or_default();
                ask_person(self.spec.run.clone(), &tool, input, call, move |ok| write_to(&stdin, &reply(ok)));
            }
        }
    }
}

/// An MCP server as ACP takes it, from how Claude Code lists it.
fn server(name: &str, s: &Value) -> Value {
    let pairs = |v: &Value| -> Vec<Value> { v.as_object().into_iter().flatten().map(|(k, v)| json!({ "name": k, "value": v })).collect() };
    match s["url"].as_str() {
        Some(url) => json!({ "type": s["type"].as_str().unwrap_or("http"), "name": name, "url": url, "headers": pairs(&s["headers"]) }),
        None => json!({ "name": name, "command": s["command"], "args": s["args"].as_array().cloned().unwrap_or_default(), "env": pairs(&s["env"]) }),
    }
}

fn diffs(u: &Value) -> Vec<&Value> {
    u["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "diff").collect()
}

/// A tool call with the name and input Claude Code would give it, which is what the run shows.
fn shown_as(u: &Value) -> (String, Value) {
    let raw = &u["rawInput"];
    let path = || u["locations"][0]["path"].clone();
    if let (Some(server), Some(tool)) = (raw["ServerName"].as_str(), raw["ToolName"].as_str()) {
        return (format!("mcp__{server}__{tool}"), raw["Arguments"].clone());
    }
    match u["kind"].as_str().unwrap_or_default() {
        "execute" => ("Bash".into(), json!({ "command": raw["CommandLine"].as_str().or(raw["command"].as_str()).or(u["title"].as_str()) })),
        "edit" => {
            let d = diffs(u);
            let side = |k: &str| d.iter().filter_map(|c| c[k].as_str()).collect::<Vec<_>>().join("\n…\n");
            ("Edit".into(), json!({ "file_path": path(), "old_string": side("oldText"), "new_string": side("newText") }))
        }
        "read" => ("Read".into(), json!({ "file_path": path() })),
        "search" => ("Grep".into(), json!({ "pattern": u["title"] })),
        "fetch" => ("WebFetch".into(), json!({ "url": u["title"] })),
        _ => (u["name"].as_str().or(u["title"].as_str()).unwrap_or("Tool").to_owned(), raw.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_s_tool_is_told_apart_from_a_command() {
        let call = json!({ "kind": "execute", "title": "MCP Tool ask", "rawInput": { "ServerName": "pitlane_run", "ToolName": "ask", "Arguments": { "text": "?" } } });
        assert_eq!(shown_as(&call), ("mcp__pitlane_run__ask".into(), json!({ "text": "?" })));
        let run = json!({ "kind": "execute", "title": "echo hi", "rawInput": { "CommandLine": "echo hi" } });
        assert_eq!(shown_as(&run), ("Bash".into(), json!({ "command": "echo hi" })));
        let edit = json!({ "kind": "edit", "locations": [{ "path": "/a" }], "content": [{ "type": "diff", "oldText": "x", "newText": "y" }] });
        assert_eq!(shown_as(&edit).1, json!({ "file_path": "/a", "old_string": "x", "new_string": "y" }));
    }
}
