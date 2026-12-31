//! Who works a card: which AI, which of its models, and how hard it thinks. Each one is started
//! through its own official CLI; `pit agent` turns what Codex and Antigravity say into the
//! stream-json the daemon reads from Claude Code, so a run is the same thing whoever does it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[default]
    Claude,
    Codex,
    Antigravity,
}

impl Agent {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Antigravity];

    /// As a run's record names it (`RunMeta::agent`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude-code",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    /// The agent of a run's record; Pitlane's own sessions are Claude Code's.
    pub fn of(id: &str) -> Self {
        Self::ALL.into_iter().find(|a| a.id() == id).unwrap_or_default()
    }

    /// One word, as a card's notes sign it.
    pub fn short(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            _ => self.id(),
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "claude" | "claude-code" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "antigravity" | "agy" => Some(Self::Antigravity),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
        }
    }

    /// Its CLI: the one on your PATH, unless `PITLANE_CODEX_BIN` or `PITLANE_AGY_BIN` names another.
    /// Claude Code's is the daemon's own setting.
    pub fn bin(self) -> String {
        let (var, bin) = match self {
            Self::Claude => ("PITLANE_CLAUDE_BIN", "claude"),
            Self::Codex => ("PITLANE_CODEX_BIN", "codex"),
            Self::Antigravity => ("PITLANE_AGY_BIN", "agy"),
        };
        std::env::var(var).ok().filter(|b| !b.is_empty()).unwrap_or_else(|| bin.to_owned())
    }
}

/// What a card or a repository picks. What it leaves out is the CLI's own default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engine {
    #[serde(default)]
    pub agent: Agent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl Engine {
    /// Names go to a command line: nothing but what a model or an effort is made of.
    pub fn check(&self) -> anyhow::Result<()> {
        for (what, v) in [("model", &self.model), ("effort", &self.effort)] {
            if let Some(v) = v
                && (v.is_empty() || v.starts_with('-') || v.chars().any(|c| !(c.is_ascii_alphanumeric() || "-._[]:/".contains(c))))
            {
                anyhow::bail!("{v:?} is not a name for a {what}");
            }
        }
        Ok(())
    }
}

/// A model somebody can pick, with the efforts it takes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub efforts: Vec<String>,
}

/// Every effort one of the agents knows, from the least to the most.
pub const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

/// Claude Code has no list to ask for: its aliases, which follow the newest of each.
pub fn claude_models() -> Vec<Model> {
    [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("fable", "Fable")]
        .map(|(id, name)| Model { id: id.into(), name: name.into(), efforts: ["low", "medium", "high", "xhigh", "max"].map(str::to_owned).into() })
        .into()
}

/// Antigravity's models as `agy models` prints them (`slug<TAB>Name (Effort)`), one per model:
/// the effort is the end of its slug.
pub fn antigravity_models(text: &str) -> Vec<Model> {
    let mut out: Vec<Model> = Vec::new();
    for (slug, name) in text.lines().filter_map(|l| l.split_once('\t')) {
        let (id, effort) = match slug.trim().rsplit_once('-') {
            Some((id, e)) if EFFORTS.contains(&e) => (id, Some(e)),
            _ => (slug.trim(), None),
        };
        let name = if effort.is_some() { name.rsplit_once(" (").map_or(name, |(n, _)| n) } else { name };
        let i = out.iter().position(|m| m.id == id).unwrap_or_else(|| {
            out.push(Model { id: id.into(), name: name.trim().into(), efforts: Vec::new() });
            out.len() - 1
        });
        out[i].efforts.extend(effort.map(str::to_owned));
    }
    for m in &mut out {
        m.efforts.sort_by_key(|e| EFFORTS.iter().position(|x| x == e));
    }
    out
}

/// Codex's models, from its `model/list`.
pub fn codex_models(v: &Value) -> Vec<Model> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["hidden"] != true)
        .filter_map(|m| {
            Some(Model {
                id: m["model"].as_str().or(m["id"].as_str())?.to_owned(),
                name: m["displayName"].as_str().or(m["id"].as_str())?.to_owned(),
                efforts: m["supportedReasoningEfforts"].as_array().into_iter().flatten().filter_map(|e| e["reasoningEffort"].as_str()).map(str::to_owned).collect(),
            })
        })
        .collect()
}

/// What `pit agent` is told about the session it drives.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub agent: Agent,
    /// Its CLI.
    pub bin: String,
    /// The run, for the questions that go to the person.
    pub run: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The agent's own id of the conversation to go on with.
    pub resume: Option<String>,
    /// Added to its instructions.
    pub system: String,
    /// The JSON Schema its last message follows.
    pub schema: Option<Value>,
    /// What it may do without asking, in Claude Code's syntax (`Bash(git commit:*)`).
    pub rules: Vec<String>,
    /// Folders beside the current one that it works in or writes to.
    pub roots: Vec<PathBuf>,
    /// Keep its commands inside those folders, where the agent has a sandbox.
    pub sandbox: bool,
    /// The agent's own reviewer judges each command first, where it has one (`permission_mode`
    /// auto).
    pub auto: bool,
    /// What no rule allows goes to the person; without it, it is refused and the agent finds
    /// another way, so the run never waits.
    pub ask: bool,
    /// Nothing asks and nothing is refused (Run all).
    pub free: bool,
    /// MCP servers, as Claude Code's `mcpServers` lists them.
    pub mcp: Map<String, Value>,
}

/// `schema` as OpenAI's strict structured output takes it: every property required, the optional
/// ones nullable, nothing extra. `without_nulls` undoes it in the answer.
pub fn strict_schema(schema: &Value) -> Value {
    let mut v = schema.clone();
    make_strict(&mut v);
    v
}

fn make_strict(v: &mut Value) {
    if let Some(items) = v.get_mut("items") {
        make_strict(items);
    }
    let required: Vec<String> = v["required"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    let Some(props) = v.get_mut("properties").and_then(Value::as_object_mut) else { return };
    for (name, p) in props.iter_mut() {
        make_strict(p);
        if !required.contains(name) {
            *p = json!({ "anyOf": [p.take(), { "type": "null" }] });
        }
    }
    let all: Vec<String> = props.keys().cloned().collect();
    v["required"] = json!(all);
    v["additionalProperties"] = json!(false);
}

pub fn without_nulls(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k, without_nulls(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(without_nulls).collect()),
        v => v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_lists_each_model_once_with_its_efforts_in_order() {
        let m = antigravity_models("Fetching available models...\ngemini-4-neon-high\tGemini Neon (High)\ngemini-4-neon-low\tGemini Neon (Low)\ngemini-pro-orchestrator\tOrchestrator (Carbon)\n");
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].id.as_str(), m[0].name.as_str(), m[0].efforts.join(" ")), ("gemini-4-neon", "Gemini Neon", "low high".into()));
        assert_eq!((m[1].id.as_str(), m[1].name.as_str(), m[1].efforts.len()), ("gemini-pro-orchestrator", "Orchestrator (Carbon)", 0));
    }

    #[test]
    fn the_strict_handoff_requires_everything_and_comes_back_without_the_empty_parts() {
        let s = strict_schema(&crate::runs::handoff_schema());
        fn every_object_is_strict(v: &Value) {
            if let Some(p) = v.get("properties").and_then(Value::as_object) {
                assert_eq!(v["additionalProperties"], false);
                assert_eq!(v["required"].as_array().unwrap().len(), p.len());
                p.values().for_each(every_object_is_strict);
            }
            for x in v.get("anyOf").and_then(Value::as_array).into_iter().flatten().chain(v.get("items")) {
                every_object_is_strict(x);
            }
        }
        every_object_is_strict(&s);
        assert_eq!(s["properties"]["status"]["type"], "string", "what was required stays as it was");
        assert_eq!(s["properties"]["left"]["anyOf"][1]["type"], "null");
        let back = without_nulls(json!({ "status": "done", "left": null, "cards": [{ "card": 1, "left": null }] }));
        assert_eq!(back, json!({ "status": "done", "cards": [{ "card": 1 }] }));
    }

    #[test]
    fn a_name_cannot_carry_a_flag_or_a_command() {
        let e = |m: &str| Engine { model: Some(m.into()), ..Default::default() }.check().is_ok();
        assert!(e("gpt-6.3-astra") && e("claude-opus-5-5[1m]"));
        assert!(!e("--yolo") && !e("a b") && !e("$(x)") && !e(""));
        assert_eq!(Agent::of("pitlane"), Agent::Claude);
        assert_eq!(Agent::of(Agent::Codex.id()), Agent::Codex);
    }
}
