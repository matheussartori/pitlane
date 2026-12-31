//! Memory: a card's session that leaves to free it comes back in the same run and the same
//! conversation, and the card never moves meanwhile. In its own process, so the environment it
//! sets reaches no other test.
#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use pit_core::Repo;
use pit_core::cards::{self, CardPatch, CardState, NewCard};
use pit_core::runs::RunState;
use pitd::supervisor::{Config, Supervisor};
use tempfile::TempDir;

/// Works in steps of a fifth of a second: a tool call and its result, over and over. Each start
/// notes its arguments and its first message. The third step of the first start is a long one.
/// Picked up again (`--resume`), it hands off, unless `.stay` is there.
const FAKE: &str = r#"#!/bin/bash
[[ " $* " == *" -p "* ]] || exit 0
echo "$*" | tr '\n' ' ' >> "$PWD/.args"; echo >> "$PWD/.args"
trap 'echo "{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"num_turns\":1,\"duration_ms\":5,\"total_cost_usd\":0.01,\"usage\":{}}"; echo left >> "$PWD/.log"; exit 130' INT
IFS= read -r line; echo "$line" >> "$PWD/.said"
echo '{"type":"system","subtype":"init","session_id":"sess-9","model":"fake-model"}'
if [[ " $* " == *" --resume "* ]] && [ ! -f "$PWD/.stay" ]; then
  echo '{"type":"result","subtype":"success","is_error":false,"num_turns":3,"duration_ms":100,"total_cost_usd":0.05,"usage":{},"structured_output":{"status":"done","summary":"Did it."}}'
  while IFS= read -r line; do :; done
  exit 0
fi
i=0
while [ $i -lt 200 ]; do
  i=$((i+1))
  echo "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"t$i\",\"name\":\"Bash\",\"input\":{\"command\":\"step $i\"}}]}}"
  echo "begin $i" >> "$PWD/.log"
  if [ $i -eq 3 ]; then for _ in 1 2 3 4 5 6 7 8 9 10; do sleep 0.1; done; else sleep 0.2; fi
  echo "end $i" >> "$PWD/.log"
  echo "{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t$i\",\"content\":\"ok\"}]}}"
  sleep 0.05
done
"#;

struct Fx {
    _tmp: TempDir,
    home: PathBuf,
    repo: PathBuf,
    s: Arc<Supervisor>,
}

fn fx() -> Fx {
    let tmp = TempDir::new().unwrap();
    let (home, repo, fake) = (tmp.path().join("pitlane"), tmp.path().join("repo"), tmp.path().join("fake-claude"));
    let git = |args: &[&str]| assert!(Command::new("git").current_dir(tmp.path()).args(args).status().unwrap().success(), "{args:?}");
    let at = repo.to_str().unwrap();
    git(&["init", "-q", "-b", "main", at]);
    fs::create_dir_all(repo.join(".pitlane")).unwrap();
    fs::write(repo.join(".pitlane/flow.toml"), format!("[worktree]\nroot = \"{}/wt/{{repo}}/{{branch}}\"\n\n[verify]\njudge = false\n", tmp.path().display())).unwrap();
    git(&["-C", at, "add", "-A"]);
    git(&["-C", at, "-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "commit", "-qm", "init"]);
    git(&["-C", at, "branch", "feat/x"]);
    fs::write(&fake, FAKE).unwrap();
    Command::new("chmod").arg("+x").arg(&fake).status().unwrap();
    let s = Supervisor::new(Config { home: home.clone(), claude_bin: fake.to_string_lossy().into_owned(), pit_bin: None });
    Fx { _tmp: tmp, home, repo, s }
}

impl Fx {
    fn repo(&self) -> Repo {
        Repo::open(&self.repo, self.home.parent().unwrap(), &self.home).unwrap()
    }

    fn start(&self) -> (u32, String) {
        let c = cards::add(&self.repo(), NewCard { title: "Slow".into(), body: "Do it.".into(), ..Default::default() }).unwrap();
        cards::update(&self.repo(), c.id, CardPatch { lane: Some(Some("feat/x".into())), ..Default::default() }).unwrap();
        (c.id, self.s.start(self.repo.clone(), c.id, None, Default::default()).unwrap().id)
    }

    /// Its agent is in the middle of the long step.
    async fn working(&self, run: &str) {
        for _ in 0..500 {
            if self.file(run, ".log").contains("begin 3") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no long step: {:#?}\n{:#?}", self.s.get(run), self.s.read_timeline(run, 0));
    }

    fn file(&self, run: &str, name: &str) -> String {
        fs::read_to_string(self.s.get(run).unwrap().worktree.join(name)).unwrap_or_default()
    }
}

/// Longer than the ten seconds a session has to leave: started in the background by a script
/// (`cargo test &`), these processes inherit SIGINT ignored, and the fake only leaves when killed.
async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..2000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_leaves_between_two_steps_and_the_same_run_goes_on() {
    let fx = fx();
    let (card, run) = fx.start();
    // Asked in the middle of its long step: it ends the step first.
    fx.working(&run).await;
    fx.s.park(&run, true);
    until("it came back", || fx.file(&run, ".args").lines().count() == 2).await;
    assert_eq!(cards::get(&fx.repo(), card).unwrap().state, CardState::Running, "the card never moved");
    let log = fx.file(&run, ".log");
    assert!(log.contains("end 3\n"), "no step was cut: {log}");
    until("it ended", || fx.s.get(&run).unwrap().ended_at.is_some()).await;

    let m = fx.s.get(&run).unwrap();
    assert_eq!((m.state, m.error.as_deref()), (RunState::Done, None));
    assert_eq!(fx.s.list(None).unwrap().len(), 1, "one run from beginning to end");
    assert!(fx.file(&run, ".args").lines().nth(1).unwrap().contains("--resume sess-9"));
    assert!(fx.file(&run, ".said").lines().nth(1).unwrap().contains("Go on exactly from where you stopped"));
    assert_eq!(cards::get(&fx.repo(), card).unwrap().state, CardState::Review);
}

#[tokio::test(flavor = "multi_thread")]
async fn memory_that_comes_back_in_time_ends_nothing() {
    let fx = fx();
    let (_, run) = fx.start();
    fx.working(&run).await;
    fx.s.park(&run, true);
    fx.s.park(&run, false);
    until("it went on", || fx.file(&run, ".log").contains("end 6")).await;
    assert_eq!(fx.file(&run, ".args").lines().count(), 1);
    fx.s.stop(&run).unwrap();
    until("it stopped", || fx.s.get(&run).unwrap().ended_at.is_some()).await;
    assert_eq!(fx.s.get(&run).unwrap().state, RunState::Stopped);
}
