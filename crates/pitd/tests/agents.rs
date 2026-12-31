//! Who works a card: the AI, the model and the effort picked on it, the repository's own when it
//! picks nobody, and what happens when the one it asks for cannot. `pit agent` is a stand-in here
//! that notes the spec it got; the real one is tested in `crates/pit`.
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use pit_core::Repo;
use pit_core::cards::{self, CardPatch, CardState, NewCard};
use pit_core::engine::{Agent, Engine};
use pit_core::runs::{RunMeta, RunState};
use pitd::supervisor::{Config, StartOpts, Supervisor};
use serde_json::Value;
use tempfile::TempDir;

/// Speaks for `pit agent`: `Limit me` in the card hits the limit, `Take long` waits to be stopped
/// unless it is a session picked up again.
const FAKE_PIT: &str = r#"#!/bin/bash
[ "$1" = agent ] || exit 0
echo "$3" >> "$PWD/.spec"
IFS= read -r line; echo "$line" >> "$PWD/.said"
echo '{"type":"system","subtype":"init","session_id":"thr-1","model":"big-model"}'
if [[ "$line" == *"Limit me"* ]]; then
  echo '{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":4102444800}}'
  echo '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"usage limit","num_turns":1,"duration_ms":5,"usage":{}}'
  exit 1
fi
if [[ "$line" == *"Draw it"* ]]; then
  mkdir -p shots; touch -t 202001010000 shots/old.png; echo old > shots/old.png; touch -t 202001010000 shots/old.png
  printf 'after' > shots/after.png; printf 'seen' > shots/seen.png
  echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"'"$PWD"'/shots/seen.png"}}]}}'
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Saved ![it](shots/after.png), beside shots/old.png, shots/seen.png and shots/none.png."}]}}'
  echo '{"type":"assistant","message":{"content":[{"type":"text","text":"As said: `shots/after.png`."}]}}'
fi
if [[ "$line" == *"Take long"* && "$3" != *'"resume":"thr-1"'* ]]; then
  trap 'echo "{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"num_turns\":1,\"duration_ms\":5,\"usage\":{}}"; exit 130' INT TERM
  sleep 30 & wait $!
fi
echo '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"duration_ms":5,"usage":{},"structured_output":{"status":"done","summary":"Did it."}}'
while IFS= read -r line; do :; done
"#;

const FAKE_CLAUDE: &str = r#"#!/bin/bash
if [ "$1 $2" = "auth status" ]; then echo '{"loggedIn":true}'; exit 0; fi
[[ " $* " == *" -p "* ]] || exit 0
echo "$*" | tr '\n' ' ' >> "$PWD/.claude-args"
IFS= read -r line; echo "$line" >> "$PWD/.said"
echo '{"type":"system","subtype":"init","session_id":"sess-1","model":"fake-model"}'
echo '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"duration_ms":5,"usage":{},"structured_output":{"status":"done","summary":"Did it."}}'
while IFS= read -r line; do :; done
"#;

struct Fx {
    _tmp: TempDir,
    home: PathBuf,
    repo: PathBuf,
    s: Arc<Supervisor>,
}

fn fx(run: &str) -> Fx {
    let tmp = TempDir::new().unwrap();
    let (home, repo) = (tmp.path().join("pitlane"), tmp.path().join("repo"));
    let git = |args: &[&str]| assert!(Command::new("git").current_dir(tmp.path()).args(args).status().unwrap().success(), "{args:?}");
    let at = repo.to_str().unwrap();
    git(&["init", "-q", "-b", "main", at]);
    fs::create_dir_all(repo.join(".pitlane")).unwrap();
    fs::write(repo.join(".pitlane/flow.toml"), format!("[worktree]\nroot = \"{}/wt/{{repo}}/{{branch}}\"\n[verify]\njudge = false\n[run]\nbrief = false\n{run}", tmp.path().display())).unwrap();
    git(&["-C", at, "add", "-A"]);
    git(&["-C", at, "-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "commit", "-qm", "init"]);
    let script = |name: &str, text: &str| {
        let p = tmp.path().join(name);
        fs::write(&p, text).unwrap();
        Command::new("chmod").arg("+x").arg(&p).status().unwrap();
        p
    };
    let (pit, claude) = (script("fake-pit", FAKE_PIT), script("fake-claude", FAKE_CLAUDE));
    let s = Supervisor::new(Config { home: home.clone(), claude_bin: claude.to_string_lossy().into_owned(), pit_bin: Some(pit) });
    Fx { _tmp: tmp, home, repo, s }
}

impl Fx {
    fn repo(&self) -> Repo {
        Repo::open(&self.repo, self.home.parent().unwrap(), &self.home).unwrap()
    }

    fn card(&self, body: &str, engine: Option<Engine>) -> u32 {
        let c = cards::add(&self.repo(), NewCard { title: "Work".into(), body: body.into(), ..Default::default() }).unwrap();
        // A lane that is there already: nothing to fetch.
        let lane = format!("feat/{}", c.id);
        assert!(Command::new("git").current_dir(&self.repo).args(["branch", &lane]).status().unwrap().success());
        cards::update(&self.repo(), c.id, CardPatch { engine: Some(engine), lane: Some(Some(lane)), ..Default::default() }).unwrap();
        c.id
    }

    fn start(&self, card: u32) -> RunMeta {
        self.s.start(self.repo.clone(), card, None, StartOpts::default()).unwrap()
    }

    /// The agent of this run has its first message.
    fn repo_said(&self, id: &str) -> bool {
        self.s.get(id).unwrap().worktree.join(".said").exists()
    }

    async fn end(&self, id: &str) -> RunMeta {
        for _ in 0..600 {
            let m = self.s.get(id).unwrap();
            if !m.state.is_live() {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("run {id} never ended");
    }

    /// The specs `pit agent` got in this run's lane, in order.
    fn specs(&self, m: &RunMeta) -> Vec<Value> {
        fs::read_to_string(m.worktree.join(".spec")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

fn codex() -> Option<Engine> {
    Some(Engine { agent: Agent::Codex, model: Some("gpt-6.3-astra".into()), effort: Some("low".into()) })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_card_picks_who_works_it() {
    let fx = fx("model = \"opus\"\nallow = [\"Bash(make:*)\"]\n");
    let card = fx.card("Do it.", codex());
    let m = fx.end(&fx.start(card).id).await;
    assert_eq!((m.state, m.error.as_deref()), (RunState::Done, None));
    assert_eq!((m.agent.as_str(), m.account.as_str(), m.effort.as_deref(), m.session_id.as_str()), ("codex", "codex", Some("low"), "thr-1"));
    assert!(m.reason.as_deref().unwrap().contains("gpt-6.3-astra on Codex: picked on the card"), "{:?}", m.reason);
    assert_eq!(cards::get(&fx.repo(), card).unwrap().state, CardState::Review);

    let spec = &fx.specs(&m)[0];
    assert_eq!((spec["agent"].as_str(), spec["model"].as_str(), spec["effort"].as_str()), (Some("codex"), Some("gpt-6.3-astra"), Some("low")));
    assert_eq!((&spec["resume"], &spec["free"], &spec["ask"]), (&Value::Null, &Value::Bool(false), &Value::Bool(false)));
    assert!(spec["rules"].as_array().unwrap().iter().any(|r| r == "Bash(make:*)"), "the repository's rules are its rules too");
    assert!(spec["mcp"]["pitlane_run"].is_object() && spec["schema"].is_object());
    // It commits, and cannot write what git would run as you later.
    let git = fs::canonicalize(fx.repo.join(".git")).unwrap();
    let roots: Vec<PathBuf> = spec["roots"].as_array().unwrap().iter().map(|r| PathBuf::from(r.as_str().unwrap())).map(|p| fs::canonicalize(&p).unwrap_or(p)).collect();
    assert!(roots.contains(&git.join("objects")) && roots.contains(&git.join("refs")), "{roots:?}");
    assert!(!roots.iter().any(|r| git.join("hooks").starts_with(r) || git.join("config").starts_with(r)), "{roots:?}");
    // The one beside it, with no pick, is the repository's.
    let other = fx.end(&fx.start(fx.card("Do it.", None)).id).await;
    assert_eq!((other.agent.as_str(), other.state), ("claude-code", RunState::Done));
    assert!(fs::read_to_string(other.worktree.join(".claude-args")).unwrap().contains("--model opus"));
}

/// The bar starts from what cards take here, hears the agent, stops with it and goes on from
/// there when the card is picked up again.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_says_how_far_it_is() {
    let fx = fx("");
    let card = fx.card("Take long.", codex());
    let id = fx.start(card).id;
    let far = |id: &str| fx.s.get(id).unwrap().progress.unwrap();
    assert_eq!((far(&id).left, far(&id).told, far(&id).held.is_some()), (15 * 60, false, true), "nothing to go by yet: a medium card");
    for _ in 0..400 {
        if far(&id).held.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    fx.s.progress(&id, 50.0, Some(4.0), Some("Tests".into())).unwrap();
    let p = far(&id);
    assert_eq!((p.percent, p.left, p.doing.as_deref(), p.told, p.held), (45.0, 240, Some("Tests"), true, None));
    // It can be stopped once it has a turn to end.
    while !fx.repo_said(&id) {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    fx.s.stop(&id).unwrap();
    let end = fx.end(&id).await;
    assert_eq!(end.state, RunState::Stopped);
    assert!(end.progress.unwrap().held.is_some());
    assert!(fx.s.progress(&id, 60.0, None, None).is_err(), "only while it lives");
    let next = fx.start(card);
    assert!(next.progress.as_ref().unwrap().percent >= 45.0, "{:?}", next.progress);
    fx.end(&next.id).await;
}

/// An agent can only say where its picture is: Pitlane shows the new ones it names, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_picture_it_names_shows_in_the_log() {
    let fx = fx("");
    let m = fx.end(&fx.start(fx.card("Draw it.", codex())).id).await;
    let shots: Vec<String> = fx.s.subscribe(&m.id, 0).unwrap().replay.iter().filter_map(|(_, e)| match e {
        pit_core::runs::RunEvent::Shot { file, .. } => Some(file.clone()),
        _ => None,
    }).collect();
    assert_eq!(shots, ["0001.png"], "not the old one, nor the one it opened, nor the same twice");
    assert_eq!(fs::read(fx.home.join("runs").join(&m.id).join("shots/0001.png")).unwrap(), b"after");
}

#[tokio::test(flavor = "multi_thread")]
async fn at_its_limit_the_card_goes_on_with_the_repositorys_own_and_says_so() {
    let fx = fx("model = \"opus\"\neffort = \"high\"\n");
    let card = fx.card("Limit me.", codex());
    let first = fx.end(&fx.start(card).id).await;
    assert_eq!(first.state, RunState::Failed);
    // It opens once the first one is closed.
    let mut next = None;
    for _ in 0..200 {
        next = fx.s.list(None).unwrap().into_iter().find(|m| m.handoff_from.as_deref() == Some(first.id.as_str()));
        if next.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let next = fx.end(&next.expect("it went on").id).await;
    assert_eq!((next.agent.as_str(), next.state), ("claude-code", RunState::Done));
    let why = next.reason.unwrap();
    assert!(why.contains("opus on default") && why.contains("The card asks for gpt-6.3-astra on Codex, but Codex hit its usage limit"), "{why}");
    let args = fs::read_to_string(next.worktree.join(".claude-args")).unwrap();
    assert!(args.contains("--model opus") && args.contains("--effort high"), "{args}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_is_not_on_this_computer_is_passed_over() {
    let fx = fx("");
    fs::create_dir_all(&fx.home).unwrap();
    fs::write(fx.home.join("usage.json"), r#"[{"provider":"codex","account":"default","standing":"missing"}]"#).unwrap();
    let m = fx.end(&fx.start(fx.card("Do it.", codex())).id).await;
    assert_eq!(m.agent, "claude-code");
    assert!(m.reason.as_deref().unwrap().contains("not installed or not signed in"), "{:?}", m.reason);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_repositorys_own_agent_works_what_picks_nobody_and_goes_on_where_it_stopped() {
    let fx = fx("agent = \"antigravity\"\nmodel = \"gemini-4-hydrogen\"\neffort = \"low\"\n");
    let card = fx.card("Take long.", None);
    let first = fx.start(card);
    for _ in 0..400 {
        if fx.s.get(&first.id).unwrap().session_id == "thr-1" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    fx.s.stop(&first.id).unwrap();
    let first = fx.end(&first.id).await;
    assert_eq!((first.agent.as_str(), first.state), ("antigravity", RunState::Stopped));

    let again = fx.end(&fx.start(card).id).await;
    assert_eq!((again.state, again.resumed_from.as_deref()), (RunState::Done, Some(first.id.as_str())));
    let specs = fx.specs(&again);
    assert_eq!((specs[0]["model"].as_str(), specs[0]["effort"].as_str(), &specs[0]["resume"]), (Some("gemini-4-hydrogen"), Some("low"), &Value::Null));
    assert_eq!(specs[1]["resume"], "thr-1", "the same conversation");

    // Given to another AI, the card starts from what is on its lane: that one never had the talk.
    cards::update(&fx.repo(), card, CardPatch { engine: Some(codex()), paused: Some(Some(first.id.clone())), state: Some(CardState::Ready), ..Default::default() }).unwrap();
    let new = fx.start(card);
    assert_eq!((new.agent.as_str(), new.resumed_from.as_deref()), ("codex", None));
    fx.s.stop(&new.id).unwrap();
    fx.end(&new.id).await;
}
