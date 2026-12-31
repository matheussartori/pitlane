//! What the daemon and its clients say to each other: JSON, one message per line. A request is an
//! object whose `op` names what it asks for; the other keys are that op's. A reply is an object,
//! or `{"error": "..."}` when the daemon could not do it.
//!
//! Every client (the app, `pit`, its MCP server) and the daemon go through the types here, so a
//! mistyped key is caught by the compiler instead of reaching the daemon as a null. The wire
//! stays what it was before these types: keys the daemon does not know are ignored, and an
//! optional one may be left out or sent as null.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::queue::ShipJob;
use crate::runs::{Approval, Decision, RunEvent, RunMeta};

/// One request to the daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Start(StartArgs),
    /// Run all's analysis: questions and notes on each card not analysed yet.
    Analyze { repo: PathBuf, cards: Vec<u32> },
    /// A card blocked on its questions, all answered: read it again and free it when nothing
    /// else is open. `changed` says whether a reading started.
    Recheck { repo: PathBuf, card: u32 },
    /// What you chose for a blocked card: try again (the way that fits why it stopped), leave it
    /// for the review, or send it back to the Backlog. Replies with the run it started, if any.
    Unblock { repo: PathBuf, card: u32, action: crate::cards::Unblock },
    /// A card moved by hand (the Board's drag, the card's Move to): the Backlog, Run all's queue,
    /// or held in the Backlog with why. A running card stops first. Replies with the card.
    Move {
        repo: PathBuf,
        card: u32,
        to: crate::cards::MoveTo,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Claude's short reading of a report, written on it.
    ReportDigest { repo: PathBuf, id: String },
    /// Asks for Claude's summary of a card, and its title when `title`. Answered at once: the
    /// summary is written on the card when it is ready, one card at a time.
    Describe {
        repo: PathBuf,
        card: u32,
        #[serde(default)]
        title: bool,
    },
    /// Talks a card's question over with Claude; without a message, the last one is answered again.
    Talk { repo: PathBuf, card: u32, question: u32, message: Option<String> },
    StopTalk { repo: PathBuf, card: u32 },
    /// Run all's closing step: what the person asked for when everything is done. `merge`: the
    /// branches merged into `into` first (a conflict is resolved by the closing session).
    Finish {
        repo: PathBuf,
        cards: Vec<u32>,
        instructions: String,
        into: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        merge: Vec<String>,
        /// What must pass in `into` before it goes anywhere (the session keeps at it until it does).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        before: String,
        /// Where `into` then goes, in order: a stage through the merge queue, a lane on this machine.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        to: Vec<String>,
    },
    /// Concludes delivery `delivery` into `targets`, as a conclusion the app shows among the
    /// agents: with `merge`, the cards' lanes still pending join its branch first; `before` must
    /// pass, then `instructions` run last. The daemon closes the delivery itself (or says why it
    /// stays open), so it ends the same whether the app still waits or not. Answers the report.
    Conclude {
        repo: PathBuf,
        delivery: String,
        #[serde(default)]
        targets: Vec<String>,
        #[serde(default)]
        merge: bool,
        #[serde(default)]
        before: String,
        #[serde(default)]
        instructions: String,
        /// The delivery stays open once it got where it goes: sent to dev to try it, more work
        /// may follow before it is concluded into main.
        #[serde(default)]
        keep_open: bool,
        /// Once it is in production, delete its branches and worktrees in every repository; None:
        /// as flow `[delivery] clean` says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clean: Option<bool>,
        /// Once it is in production, merge production into integration; None: flow `[delivery] sync`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sync: Option<bool>,
    },
    /// The Board's assistant: turns what the person says into cards.
    Assist { repo: PathBuf, text: String },
    /// The run's session goes on in a new run. `message`: what the person wrote to it, sent as
    /// the first message instead of "carry on" (writing to a stopped session resumes it).
    Resume { run: String, message: Option<String> },
    /// Run all in `repo`: begin, end, stop, or yes to the API key.
    Batch { repo: PathBuf, act: crate::batch::Act },
    /// The Run alls at work, and what they did after number `from`.
    Batches {
        #[serde(default)]
        from: u64,
    },
    /// The runs, of one repository or all.
    List { repo: Option<PathBuf> },
    /// Every agent session, of one repository or all.
    Sessions { repo: Option<PathBuf> },
    Get { run: String },
    Say { run: String, text: String },
    /// A question for a card's run that it never reads: a copy of its conversation answers it
    /// on the side, in the run's log, while the run goes on. Answers with the aside's id.
    Aside { run: String, text: String },
    /// What the Board's assistant was asked to pass on to a card's agent: the card's live run
    /// reads it after its current step; with no run working the card, it becomes a note on the
    /// card. From a session, only the repository's Board assistant may send it.
    Relay { repo: PathBuf, card: u32, text: String },
    /// How far a run's agent says it is.
    Progress { run: String, percent: f64, #[serde(default)] minutes: Option<f64>, #[serde(default)] doing: Option<String> },
    /// What one card's run tells the agent of another card of the same repository at work at the
    /// same time, on a branch of its own (a shared file it changes, an API it renames): that
    /// card's live run reads it after its current step, labeled as from a peer; with none working
    /// it, it becomes a note on the card. A heads-up between peers, never the person's word.
    Tell { run: String, card: u32, text: String },
    /// `/model` and `/effort` for a live session.
    Tune { run: String, model: Option<String>, effort: Option<String> },
    Stop { run: String },
    StopAll,
    Perf,
    /// Changes Performance's settings: a patch of the keys to change.
    PerfSet { config: Value },
    /// Pauses or resumes one session by hand.
    PerfHold { run: String, hold: bool },
    /// Presence: whether runs ask you their calls (Here) or go with their recommendation (Away).
    Presence,
    /// Changes Presence's settings: a patch of the keys to change.
    PresenceSet { config: Value },
    /// The Telegram bot: on or off, which bot, who it obeys, what went wrong.
    Telegram,
    /// Changes the bot's settings: `enabled`, `token` (empty forgets it), `unpair`.
    TelegramSet { config: Value },
    /// A code to send the bot from the phone that pairs it (ten minutes); turns the bot on.
    TelegramPair,
    StopAnalyses,
    Shutdown,
    /// The desktop app holds the connection while it is open; when it closes, everything the
    /// daemon started stops and the daemon ends.
    Hold,
    Quota,
    /// How much of each plan is used: the last reading at once, a new one behind it when that is
    /// old, or when `refresh` asks for it.
    Usage {
        #[serde(default)]
        refresh: bool,
    },
    Review { repo: PathBuf, card: u32, action: ReviewAction, message: Option<String> },
    Enqueue { repo: PathBuf, branch: String, to: Option<String> },
    Queue { repo: Option<PathBuf> },
    QueueResume,
    Dequeue { id: String },
    Continue {
        run: String,
        #[serde(default)]
        allow_api_key: bool,
    },
    /// A tool a run wants to use; the answer waits for a person when no rule allows it.
    Ask {
        run: String,
        tool: String,
        #[serde(default)]
        input: Value,
        tool_use_id: Option<String>,
    },
    /// Waits until the setup of the run's worktree has ended, and says how it went.
    SetupWait { run: String },
    /// A call a run asks you while it works (its `ask` tool); the answer is what the agent reads.
    Consult {
        run: String,
        question: crate::cards::NewQuestion,
        #[serde(default)]
        costly: bool,
    },
    /// A person's answer to what a run waits on; without `approval`, the oldest one.
    Decide { run: String, approval: Option<String>, decision: Decision, message: Option<String> },
    Approvals,
    /// Streams a run's events from `from` as `{i, event}` lines, then `{end: <run>}`.
    Follow {
        run: String,
        #[serde(default)]
        from: usize,
    },
}

/// What `start` takes besides the op: the card, and how to run it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StartArgs {
    pub repo: PathBuf,
    pub card: u32,
    #[serde(default)]
    pub allow_api_key: bool,
    #[serde(default)]
    pub no_brief: bool,
    pub into: Option<String>,
    #[serde(default)]
    pub direct: bool,
    pub instructions: Option<String>,
    /// Run all's cards run on autopilot: fix rounds, more turns and landing need nobody.
    #[serde(default)]
    pub autopilot: bool,
    /// A card stopped mid-work resumes its session unless the person starts over.
    #[serde(default)]
    pub fresh: bool,
    /// Run all: the other cards that could start now. The daemon puts the ones that fit in this
    /// card's session (`group::pick`) and answers which, in the run's `with`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beside: Vec<u32>,
    /// More cards are ready than agents may work: cards share a session even when unrelated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub crowded: bool,
}

/// What a person decides about a card in review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewAction {
    Approve,
    Changes,
    Discard,
}

impl ReviewAction {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "approve" => Self::Approve,
            "changes" => Self::Changes,
            "discard" => Self::Discard,
            a => bail!("unknown review action {a:?}; approve, changes or discard"),
        })
    }
}

/// The op a message names, whether or not it reads as a request ("" when it names none).
pub fn named_op(v: &Value) -> &str {
    v.get("op").and_then(Value::as_str).unwrap_or_default()
}

impl Request {
    /// The request in a message, or why it is not one: an op nobody knows, or a key of the op
    /// that is missing or of the wrong kind.
    pub fn from_value(v: Value) -> Result<Self> {
        // The enum is the one list of ops: serde says when the name is none of its variants.
        let op = named_op(&v).to_string();
        serde_json::from_value(v).map_err(|e| {
            if op.is_empty() || e.to_string().starts_with(&format!("unknown variant `{op}`")) {
                anyhow::anyhow!("unknown op {op:?}")
            } else {
                e.into()
            }
        })
    }

    /// The op, as it is written on the wire.
    pub fn op(&self) -> &'static str {
        match self {
            Self::Ping => "ping",
            Self::Start(_) => "start",
            Self::Analyze { .. } => "analyze",
            Self::Recheck { .. } => "recheck",
            Self::Unblock { .. } => "unblock",
            Self::Move { .. } => "move",
            Self::ReportDigest { .. } => "report_digest",
            Self::Describe { .. } => "describe",
            Self::Talk { .. } => "talk",
            Self::StopTalk { .. } => "stop_talk",
            Self::Finish { .. } => "finish",
            Self::Conclude { .. } => "conclude",
            Self::Assist { .. } => "assist",
            Self::Resume { .. } => "resume",
            Self::List { .. } => "list",
            Self::Sessions { .. } => "sessions",
            Self::Get { .. } => "get",
            Self::Say { .. } => "say",
            Self::Aside { .. } => "aside",
            Self::Relay { .. } => "relay",
            Self::Tell { .. } => "tell",
            Self::Progress { .. } => "progress",
            Self::Batch { .. } => "batch",
            Self::Batches { .. } => "batches",
            Self::Tune { .. } => "tune",
            Self::Stop { .. } => "stop",
            Self::StopAll => "stop_all",
            Self::Perf => "perf",
            Self::PerfSet { .. } => "perf_set",
            Self::PerfHold { .. } => "perf_hold",
            Self::StopAnalyses => "stop_analyses",
            Self::Shutdown => "shutdown",
            Self::Hold => "hold",
            Self::Quota => "quota",
            Self::Usage { .. } => "usage",
            Self::Review { .. } => "review",
            Self::Enqueue { .. } => "enqueue",
            Self::Queue { .. } => "queue",
            Self::QueueResume => "queue_resume",
            Self::Dequeue { .. } => "dequeue",
            Self::Continue { .. } => "continue",
            Self::Ask { .. } => "ask",
            Self::Consult { .. } => "consult",
            Self::SetupWait { .. } => "setup_wait",
            Self::Presence => "presence",
            Self::PresenceSet { .. } => "presence_set",
            Self::Telegram => "telegram",
            Self::TelegramSet { .. } => "telegram_set",
            Self::TelegramPair => "telegram_pair",
            Self::Decide { .. } => "decide",
            Self::Approvals => "approvals",
            Self::Follow { .. } => "follow",
        }
    }

    /// Open to a session's own processes (anything an agent runs reaches the socket as you):
    /// reading, and asking you. Deciding, starting, stopping and changing stay yours. Every new
    /// request has to be placed here.
    pub fn agent_safe(&self) -> bool {
        match self {
            Self::Ping
            | Self::Ask { .. }
            | Self::Get { .. }
            | Self::List { .. }
            | Self::Sessions { .. }
            | Self::Quota
            | Self::Usage { .. }
            | Self::Follow { .. }
            | Self::Approvals
            | Self::Perf
            // A card an agent adds gets its summary too: one short call, queued one at a time.
            | Self::Describe { .. }
            | Self::Consult { .. }
            | Self::SetupWait { .. }
            // A card's run tells a peer card's agent what its work changes for it.
            | Self::Tell { .. }
            | Self::Progress { .. }
            | Self::Batches { .. }
            | Self::Presence => true,
            Self::Start(_)
            | Self::Analyze { .. }
            | Self::Recheck { .. }
            | Self::Unblock { .. }
            | Self::Move { .. }
            | Self::ReportDigest { .. }
            | Self::Talk { .. }
            | Self::StopTalk { .. }
            | Self::Finish { .. }
            | Self::Conclude { .. }
            | Self::Batch { .. }
            | Self::Assist { .. }
            | Self::Resume { .. }
            | Self::Say { .. }
            | Self::Aside { .. }
            | Self::Relay { .. }
            | Self::Tune { .. }
            | Self::Stop { .. }
            | Self::StopAll
            | Self::PerfSet { .. }
            | Self::PerfHold { .. }
            // The bot reaches your phone and acts for you; its status holds the pairing code.
            | Self::Telegram
            | Self::TelegramSet { .. }
            | Self::TelegramPair
            | Self::StopAnalyses
            | Self::Shutdown
            | Self::Hold
            | Self::Review { .. }
            | Self::Enqueue { .. }
            | Self::Queue { .. }
            | Self::QueueResume
            | Self::Dequeue { .. }
            | Self::Continue { .. }
            | Self::PresenceSet { .. }
            | Self::Decide { .. } => false,
        }
    }
}

// ---------------------------------------------------------------- replies
//
// The ops whose answer the daemon builds itself have one of these. The others (`analyze`,
// `describe`, `talk`, `finish`, `review`, `report_digest`, `perf`, `perf_set`, `presence`, `presence_set`, `consult`) answer with what
// the step that did the work returned, and stay JSON.

/// `ok`: done. The answer of `say`, `tune`, `stop`, `assist`, `shutdown`, `hold`, `queue_resume`
/// and `dequeue`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Done {
    pub ok: bool,
}

/// `ping`: the daemon is up, which version, which process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pong {
    pub ok: bool,
    pub version: String,
    pub pid: u32,
    /// The daemon's `fingerprint()`: empty from a daemon older than it.
    #[serde(default)]
    pub protocol: String,
}

/// This build's protocol: a hash of this file, so any change to a request or reply changes it.
/// The app compares it with the daemon's to tell a daemon from another build.
pub fn fingerprint() -> String {
    crate::fsutil::short_hash(include_str!("protocol.rs"))
}

/// `start`, `resume`, `continue` and `get`: the run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunReply {
    pub run: RunMeta,
}

/// `list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunsReply {
    pub runs: Vec<RunMeta>,
}

/// `sessions`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionsReply {
    pub sessions: Vec<RunMeta>,
}

/// `stop_all`, `stop_analyses` and `stop_talk`: how many sessions were stopped.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stopped {
    pub stopped: usize,
}

/// `relay`: the run that got the message, or none when it became a note on the card.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Relayed {
    pub run: Option<String>,
}

/// `perf_hold`: whether the session was paused or resumed (false when it already was).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Changed {
    pub changed: bool,
}

/// `usage`: each login's meters as last read, and whether a new reading is on its way.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageReply {
    pub sources: Vec<crate::usage::Source>,
    pub reading: bool,
}

/// `quota`: the last usage events seen, per account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaReply {
    pub quota: HashMap<String, Vec<RunEvent>>,
}

/// `enqueue`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobReply {
    pub job: ShipJob,
}

/// `queue`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobsReply {
    pub jobs: Vec<ShipJob>,
}

/// `ask`: the answer for Claude Code's permission prompt, as it reads it (`behavior` and the rest).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnswerReply {
    pub answer: Value,
}

/// `decide`: the approval that was answered.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decided {
    pub approval: String,
}

/// `approvals`: everything waiting on a person.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalsReply {
    pub approvals: Vec<Waiting>,
}

/// One approval a run waits on, with the run and its card.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Waiting {
    pub run: String,
    pub card: u32,
    pub card_title: String,
    pub approval: Approval,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_an_agent_may_ask() {
        let read = |v: Value| Request::from_value(v).unwrap();
        for op in ["ping", "approvals", "quota", "perf", "presence"] {
            assert!(read(json!({ "op": op })).agent_safe(), "{op}");
        }
        for op in ["shutdown", "hold", "stop_all", "stop_analyses", "queue_resume"] {
            let v = json!({ "op": op });
            assert!(!read(v.clone()).agent_safe(), "{v}");
        }
    }

    /// Each request as it goes on the wire, against what the clients wrote by hand before.
    #[test]
    fn requests_are_what_the_clients_sent() {
        let repo = PathBuf::from("/r");
        let cases: Vec<(Request, Value)> = vec![
            (Request::Ping, json!({ "op": "ping" })),
            (
                Request::Start(StartArgs {
                    repo: repo.clone(),
                    card: 3,
                    allow_api_key: false,
                    no_brief: false,
                    into: Some("dev".into()),
                    direct: true,
                    instructions: None,
                    autopilot: true,
                    fresh: false,
                    beside: Vec::new(),
                    crowded: false,
                }),
                json!({ "op": "start", "repo": "/r", "card": 3, "allow_api_key": false, "no_brief": false, "into": "dev", "direct": true, "instructions": null, "autopilot": true, "fresh": false }),
            ),
            (Request::List { repo: Some(repo.clone()) }, json!({ "op": "list", "repo": "/r" })),
            (Request::Tune { run: "r1".into(), model: Some("opus".into()), effort: None }, json!({ "op": "tune", "run": "r1", "model": "opus", "effort": null })),
            (Request::PerfSet { config: json!({ "mode": "light" }) }, json!({ "op": "perf_set", "config": { "mode": "light" } })),
            (Request::StopAnalyses, json!({ "op": "stop_analyses" })),
            (
                Request::Review { repo: repo.clone(), card: 2, action: ReviewAction::Changes, message: Some("again".into()) },
                json!({ "op": "review", "repo": "/r", "card": 2, "action": "changes", "message": "again" }),
            ),
            (
                Request::Decide { run: "r1".into(), approval: None, decision: Decision::Always, message: None },
                json!({ "op": "decide", "run": "r1", "approval": null, "decision": "always", "message": null }),
            ),
            (
                Request::Relay { repo: repo.clone(), card: 71, text: "run the test".into() },
                json!({ "op": "relay", "repo": "/r", "card": 71, "text": "run the test" }),
            ),
            (
                Request::Ask { run: "r1".into(), tool: "Bash".into(), input: json!({ "command": "ls" }), tool_use_id: Some("t1".into()) },
                json!({ "op": "ask", "run": "r1", "tool": "Bash", "input": { "command": "ls" }, "tool_use_id": "t1" }),
            ),
            (Request::Continue { run: "r1".into(), allow_api_key: true }, json!({ "op": "continue", "run": "r1", "allow_api_key": true })),
            (Request::Follow { run: "r1".into(), from: 7 }, json!({ "op": "follow", "run": "r1", "from": 7 })),
            (Request::Hold, json!({ "op": "hold" })),
        ];
        for (req, wire) in cases {
            let sent = serde_json::to_value(&req).unwrap();
            assert_eq!(sent, wire, "{}", req.op());
            assert_eq!(sent["op"], req.op());
            let back = Request::from_value(wire).unwrap();
            assert_eq!(serde_json::to_value(&back).unwrap(), sent, "{}", req.op());
        }
    }

    /// What an older client sent still reads: optional keys left out, extra keys, nulls.
    #[test]
    fn older_clients_still_read() {
        let r = Request::from_value(json!({ "op": "start", "repo": "/r", "card": 4, "allow_api_key": true, "no_brief": true, "fresh": false })).unwrap();
        let Request::Start(a) = r else { panic!("{r:?}") };
        assert_eq!((a.card, a.allow_api_key, a.no_brief, a.direct, a.autopilot), (4, true, true, false, false));
        assert!(a.into.is_none() && a.instructions.is_none());
        assert!(matches!(Request::from_value(json!({ "op": "list" })).unwrap(), Request::List { repo: None }));
        assert!(matches!(Request::from_value(json!({ "op": "ping", "from": "someone" })).unwrap(), Request::Ping));
        let r = Request::from_value(json!({ "op": "ask", "run": "r1", "tool": "Bash", "tool_use_id": null })).unwrap();
        assert!(matches!(r, Request::Ask { input: Value::Null, tool_use_id: None, .. }), "{r:?}");
        assert!(matches!(Request::from_value(json!({ "op": "follow", "run": "r1" })).unwrap(), Request::Follow { from: 0, .. }));
    }

    #[test]
    fn what_is_not_a_request() {
        assert_eq!(Request::from_value(json!({ "op": "nope" })).unwrap_err().to_string(), "unknown op \"nope\"");
        assert_eq!(Request::from_value(json!({ "run": "r1" })).unwrap_err().to_string(), "unknown op \"\"");
        assert!(Request::from_value(json!({ "op": "get" })).is_err(), "run is required");
        assert!(Request::from_value(json!({ "op": "review", "repo": "/r", "card": 1, "action": "ship" })).is_err());
        assert!(Request::from_value(json!({ "op": "decide", "run": "r1", "decision": "maybe" })).is_err());
        // A request reads back under the name `op()` gives it: no second list of ops to fall behind.
        for r in [Request::Ping, Request::Aside { run: "r1".into(), text: "why?".into() }, Request::Say { run: "r1".into(), text: "go".into() }] {
            let v = serde_json::to_value(&r).unwrap();
            assert_eq!(named_op(&v), r.op());
            assert_eq!(Request::from_value(v).unwrap().op(), r.op());
        }
    }
}
