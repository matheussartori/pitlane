//! Run all in the daemon, with a stand-in agent: it works the Queued column to the end by itself,
//! holds what must wait, and never stalls in silence. In its own process, so the environment it
//! needs reaches no other test.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use pit_core::Repo;
use pit_core::batch::{Act, Batches, What};
use pit_core::cards::{self, CardPatch, CardState, NewCard};
use pitd::supervisor::{Config, Supervisor};
use tempfile::TempDir;

/// Commits a file named after its lane and hands off. Reading a card (plan mode) answers with no
/// questions. While `hold` exists beside the repository, it waits.
const FAKE: &str = r#"#!/bin/bash
[[ " $* " == *" -p "* ]] || exit 0
trap 'echo "{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true,\"num_turns\":1,\"duration_ms\":5,\"total_cost_usd\":0.01,\"usage\":{}}"; exit 130' INT
IFS= read -r line
if [[ " $* " == *" --permission-prompts none "* ]]; then
  echo '{"type":"result","subtype":"success","num_turns":1,"usage":{},"is_error":false,"total_cost_usd":0.01,"duration_ms":40,"structured_output":{"questions":[],"notes":["Read."],"after":[],"areas":[],"size":"large"}}'
  exit 0
fi
echo '{"type":"system","subtype":"init","session_id":"s","model":"fake"}'
while [ -f "HOLD" ]; do sleep 0.1; done
f="$(git branch --show-current | tr / -).txt"; echo done > "$f"
git add "$f" && git -c user.name=T -c user.email=t@example.com commit -qm "work"
echo '{"type":"result","subtype":"success","is_error":false,"num_turns":3,"duration_ms":100,"total_cost_usd":0.05,"usage":{},"structured_output":{"status":"done","summary":"Did it."}}'
while IFS= read -r line; do :; done
"#;

struct Fx {
    tmp: TempDir,
    home: PathBuf,
    repo: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn fx() -> (Fx, Arc<Supervisor>) {
    let tmp = TempDir::new().unwrap();
    let top = tmp.path().canonicalize().unwrap();
    let (home, repo) = (top.join("pitlane"), top.join("repo"));
    git(&top, &["init", "-q", "-b", "main", repo.to_str().unwrap()]);
    for (k, v) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
        git(&repo, &["config", k, v]);
    }
    fs::create_dir_all(repo.join(".pitlane")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(repo.join(".pitlane/flow.toml"), format!("[worktree]\nroot = \"{}/wt/{{repo}}/{{branch}}\"\n\n[verify]\njudge = false\n", top.display())).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "init"]);
    let origin = top.join("origin.git");
    git(&top, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(&repo, &["branch", "round"]);
    let fake = top.join("fake-claude");
    fs::write(&fake, FAKE.replace("HOLD", top.join("hold").to_str().unwrap())).unwrap();
    Command::new("chmod").arg("+x").arg(&fake).status().unwrap();
    let s = Supervisor::new(Config { home: home.clone(), claude_bin: fake.to_string_lossy().into_owned(), pit_bin: None });
    s.batch_settle(1_000);
    s.start_queue();
    s.start_batches();
    (Fx { tmp, home, repo }, s)
}

impl Fx {
    fn r(&self) -> Repo {
        Repo::open(&self.repo, self.home.parent().unwrap(), &self.home).unwrap()
    }
    fn card(&self, title: &str, after: Vec<u32>) -> u32 {
        let c = cards::add(&self.r(), NewCard { title: title.into(), body: format!("Spec of {title}."), ..Default::default() }).unwrap();
        cards::mark_analyzed(&self.r(), c.id, after, vec![title.into()], None, false, Some(cards::Size::Large)).unwrap();
        c.id
    }
    fn state(&self, id: u32) -> CardState {
        cards::get(&self.r(), id).unwrap().state
    }
    /// What the card says of itself, for a test that fails.
    fn says(&self, id: u32) -> String {
        let c = cards::get(&self.r(), id).unwrap();
        format!("{:?} {:?} {:?}", c.state, c.blocked, c.notes.iter().map(|n| &n.text).collect::<Vec<_>>())
    }
    fn hold(&self, on: bool) {
        let f = self.tmp.path().join("hold");
        if on { fs::write(f, "").unwrap() } else { fs::remove_file(f).unwrap() }
    }
}

fn start(cards: &[u32]) -> Act {
    Act::Start { cards: cards.to_vec(), into: Some("round".into()), direct: false, instructions: String::new() }
}

async fn until(s: &Arc<Supervisor>, what: &str, f: impl Fn(&Batches) -> bool) -> Batches {
    for _ in 0..600 {
        let b = s.batches_view(0);
        if f(&b) {
            return b;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let runs: Vec<_> = s.list(None).unwrap().iter().map(|m| (m.card, m.state, m.error.clone())).collect();
    panic!("never: {what}; {:?} {runs:?}", s.batches_view(0));
}

fn done(b: &Batches) -> bool {
    b.batches.is_empty() && b.told.iter().any(|t| matches!(t.what, What::Done { .. }))
}

#[tokio::test(flavor = "multi_thread")]
async fn it_works_the_queue_to_the_end_and_a_card_waits_for_what_it_builds_on() {
    let (fx, s) = fx();
    let a = fx.card("Engine", vec![]);
    let b = fx.card("Wheels", vec![a]);
    fx.hold(true);
    s.batch_act(fx.repo.clone(), start(&[a, b])).unwrap();
    until(&s, "the first starts", |v| v.told.iter().any(|t| matches!(&t.what, What::Started { cards, left: 1 } if cards == &[a]))).await;
    assert_eq!(fx.state(b), CardState::Queued, "it builds on the other, which did not land");
    assert!(s.batch_act(fx.repo.clone(), start(&[b])).is_err(), "one Run all per repository");
    // A card that comes to Queued meanwhile, never read: it is read, and joins.
    let c = cards::add(&fx.r(), NewCard { title: "Paint".into(), body: "Spec.".into(), ..Default::default() }).unwrap().id;
    cards::update(&fx.r(), c, CardPatch { state: Some(CardState::Queued), ..Default::default() }).unwrap();
    until(&s, "the new one joins", |v| v.batches.first().is_some_and(|x| x.cards.contains(&c))).await;
    fx.hold(false);
    let end = until(&s, "the end", done).await;
    for id in [a, b, c] {
        assert_eq!(fx.state(id), CardState::Done, "#{id}: {}", fx.says(id));
    }
    let What::Done { cards, all, error, .. } = &end.told.last().unwrap().what else { panic!("{:#?}", end.told) };
    assert_eq!((*cards, *all, error.as_deref()), (3, 3, None));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_will_not_move_goes_to_blocked_and_what_asks_you_keeps_it_open() {
    let (fx, s) = fx();
    let stuck = fx.card("Base", vec![]);
    cards::update(&fx.r(), stuck, CardPatch { state: Some(CardState::Blocked), ..Default::default() }).unwrap();
    let behind = fx.card("Roof", vec![stuck]);
    let asks = fx.card("Door", vec![]);
    let q = cards::ask(&fx.r(), asks, vec![cards::NewQuestion { text: "Which side?".into(), options: vec!["Left".into(), "Right".into()], ..Default::default() }]).unwrap();
    s.batch_act(fx.repo.clone(), start(&[behind, asks])).unwrap();
    until(&s, "the one behind is blocked", |v| v.told.iter().any(|t| matches!(&t.what, What::Blocked { cards } if cards == &[behind]))).await;
    assert!(cards::get(&fx.r(), behind).unwrap().notes.iter().any(|n| n.text.contains("After #1 Base lands")));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.batches_view(0).batches.len(), 1, "it waits for your answer");
    cards::answer(&fx.r(), asks, q.questions[0].id, "Left").unwrap();
    until(&s, "the end", done).await;
    assert_eq!(fx.state(asks), CardState::Done, "{}", fx.says(asks));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_you_stop_waits_and_a_batch_you_stop_starts_nothing_more() {
    let (fx, s) = fx();
    let (a, b) = (fx.card("One", vec![]), fx.card("Two", vec![]));
    fx.hold(true);
    s.batch_act(fx.repo.clone(), start(&[a])).unwrap();
    until(&s, "it starts", |v| v.told.iter().any(|t| matches!(t.what, What::Started { .. }))).await;
    let run = s.list(None).unwrap()[0].id.clone();
    s.stop(&run).unwrap();
    // Stopped by you, the card waits in Queued for the next Start, and the batch ends.
    until(&s, "the end", done).await;
    assert_eq!((fx.state(a), s.list(None).unwrap().len()), (CardState::Queued, 1), "{}", fx.says(a));
    s.batch_act(fx.repo.clone(), start(&[b])).unwrap();
    until(&s, "the second starts", |v| v.told.iter().filter(|t| matches!(t.what, What::Started { .. })).count() == 2).await;
    s.batch_act(fx.repo.clone(), Act::Stop).unwrap();
    assert!(s.batches_view(0).batches.is_empty());
    // Its run goes on and lands; the batch is over.
    fx.hold(false);
    for _ in 0..400 {
        if fx.state(b) == CardState::Done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(fx.state(b), CardState::Done);
}
