//! End-to-end checks on throwaway repositories: a bare `origin` plus a clone.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use pit_core::Repo;
use pit_core::actions::{self, LocalUpdate, NewOptions};
use pit_core::lanes::{Landed, Lane, Status, Yard, YardOptions, yard};
use tempfile::TempDir;

struct Fx {
    tmp: TempDir,
    work: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

impl Fx {
    /// origin with `main` and `dev` (same commit), cloned into `work`, on main.
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let origin = tmp.path().join("origin.git");
        let work = tmp.path().join("work");
        git(tmp.path(), &["init", "--quiet", "--bare", "-b", "main", origin.to_str().unwrap()]);
        git(tmp.path(), &["init", "--quiet", "-b", "main", work.to_str().unwrap()]);
        for (k, v) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
        ] {
            git(&work, &["config", k, v]);
        }
        git(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
        let fx = Self { tmp, work };
        fx.write("a.txt", "a\n");
        fx.write("b.txt", "b\n");
        fx.commit("init");
        git(&fx.work, &["push", "--quiet", "-u", "origin", "main"]);
        git(&fx.work, &["branch", "dev"]);
        git(&fx.work, &["push", "--quiet", "origin", "dev"]);
        fx
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.work.join(file), text).unwrap();
    }

    fn commit(&self, msg: &str) -> String {
        git(&self.work, &["add", "-A"]);
        git(&self.work, &["commit", "--quiet", "-m", msg]);
        git(&self.work, &["rev-parse", "HEAD"])
    }

    fn sh(&self, args: &[&str]) -> String {
        git(&self.work, args)
    }

    /// A lane off origin/main with one commit per file.
    fn lane(&self, branch: &str, files: &[&str]) {
        self.sh(&["switch", "--quiet", "-c", branch, "origin/main"]);
        for f in files {
            self.write(f, &format!("{branch} {f}\n"));
            self.commit(&format!("{branch}: {f}"));
        }
        self.sh(&["switch", "--quiet", "main"]);
    }

    /// `git merge --no-ff` of `branch` into `into`, pushed.
    fn merge(&self, branch: &str, into: &str) {
        self.sh(&["switch", "--quiet", into]);
        self.sh(&["pull", "--quiet", "--ff-only", "origin", into]);
        self.sh(&["merge", "--quiet", "--no-ff", "-m", &format!("Merge {branch} into {into}"), branch]);
        self.sh(&["push", "--quiet", "origin", into]);
        self.sh(&["switch", "--quiet", "main"]);
    }

    fn repo(&self) -> Repo {
        let mut r = Repo::open(&self.work, self.tmp.path(), &self.tmp.path().join(".pitlane")).unwrap();
        r.flow.worktree.root = self.tmp.path().join("wt/{repo}/{branch}").to_string_lossy().into_owned();
        r
    }

    fn yard(&self) -> Yard {
        yard(&self.repo(), YardOptions { fetch: true, github: false }).unwrap()
    }
}

fn lane<'a>(y: &'a Yard, branch: &str) -> &'a Lane {
    y.lanes.iter().find(|l| l.branch == branch).unwrap_or_else(|| panic!("no lane {branch}"))
}

#[test]
fn detects_every_way_of_landing() {
    let fx = Fx::new();

    fx.lane("feat/merged", &["m.txt"]);
    fx.merge("feat/merged", "main");

    // Squash of two commits: no single patch-id matches, only the merge simulation can tell.
    fx.lane("feat/squashed", &["s1.txt", "s2.txt"]);
    fx.sh(&["switch", "--quiet", "main"]);
    fx.sh(&["pull", "--quiet", "--ff-only", "origin", "main"]);
    fx.sh(&["merge", "--quiet", "--squash", "feat/squashed"]);
    fx.commit("squash feat/squashed");
    fx.sh(&["push", "--quiet", "origin", "main"]);

    // Rebased onto main: same patches, new shas.
    fx.lane("feat/rebased", &["r.txt"]);
    fx.write("unrelated.txt", "u\n");
    fx.commit("main moves on"); // otherwise the cherry-pick can recreate the exact same sha
    fx.sh(&["cherry-pick", "--quiet", "feat/rebased"]);
    fx.sh(&["push", "--quiet", "origin", "main"]);

    fx.lane("feat/open", &["o.txt"]);
    fx.sh(&["branch", "feat/empty", "origin/main"]);

    let y = fx.yard();
    assert_eq!(lane(&y, "feat/merged").in_production, Some(Landed::Ancestor));
    assert_eq!(lane(&y, "feat/squashed").in_production, Some(Landed::MergeTree));
    assert_eq!(lane(&y, "feat/rebased").in_production, Some(Landed::PatchId));
    for b in ["feat/merged", "feat/squashed", "feat/rebased"] {
        assert_eq!(lane(&y, b).status, Status::CanDelete, "{b}");
    }
    assert_eq!(lane(&y, "feat/open").in_production, None);
    assert_eq!(lane(&y, "feat/open").status, Status::InProgress);
    assert_eq!(lane(&y, "feat/empty").status, Status::New);
    assert!(y.lanes.iter().all(|l| l.branch != "main" && l.branch != "dev"));
}

#[test]
fn integration_stage_and_contamination() {
    let fx = Fx::new();
    fx.lane("feat/other", &["other.txt"]);
    fx.merge("feat/other", "dev");

    fx.lane("feat/tested", &["t.txt"]);
    fx.merge("feat/tested", "dev");

    // Started from dev: brings feat/other along.
    fx.sh(&["switch", "--quiet", "-c", "feat/from-dev", "origin/dev"]);
    fx.write("fd.txt", "x\n");
    fx.commit("from dev");
    fx.sh(&["switch", "--quiet", "main"]);

    // Merged dev into itself.
    fx.lane("feat/pulled-dev", &["pd.txt"]);
    fx.sh(&["switch", "--quiet", "feat/pulled-dev"]);
    fx.sh(&["merge", "--quiet", "--no-ff", "-m", "merge dev", "origin/dev"]);
    fx.sh(&["switch", "--quiet", "main"]);

    let y = fx.yard();
    let tested = lane(&y, "feat/tested");
    assert_eq!(tested.in_integration, Some(Landed::Ancestor));
    assert_eq!(tested.in_production, None);
    assert_eq!(tested.status, Status::NeedsProduction);
    assert!(tested.integration_commits.is_empty());
    assert_eq!(lane(&y, "feat/from-dev").status, Status::Contaminated);
    assert_eq!(lane(&y, "feat/pulled-dev").status, Status::Contaminated);
    assert!(y.only_in_integration.is_empty());

    let err = actions::plan_ship(&fx.repo(), "feat/from-dev", Some("main"), true).unwrap_err();
    assert!(format!("{err:#}").contains("exist only in dev"), "{err:#}");
}

#[test]
fn only_in_dev_lists_direct_commits() {
    let fx = Fx::new();
    fx.sh(&["switch", "--quiet", "dev"]);
    fx.write("hotfix.txt", "h\n");
    let direct = fx.commit("direct on dev");
    fx.write("picked.txt", "p\n");
    let picked = fx.commit("also picked to main");
    fx.sh(&["push", "--quiet", "origin", "dev"]);
    fx.sh(&["switch", "--quiet", "main"]);
    fx.sh(&["cherry-pick", "--quiet", &picked]);
    fx.sh(&["push", "--quiet", "origin", "main"]);

    let y = fx.yard();
    let shas: Vec<&str> = y.only_in_integration.iter().map(|c| c.sha.as_str()).collect();
    assert_eq!(shas, vec![direct.as_str()]);
}

#[test]
fn ship_to_dev_then_main_then_clean_and_undo() {
    let fx = Fx::new();
    fx.lane("feat/x", &["x.txt"]);
    fx.sh(&["push", "--quiet", "origin", "feat/x"]);
    let repo = fx.repo();

    let p = actions::plan_ship(&repo, "feat/x", None, true).unwrap();
    assert_eq!(p.target, "dev");
    assert!(p.conflicts.is_empty() && p.tree.is_some());
    let r = actions::execute_ship(&repo, &p).unwrap();
    assert!(matches!(r.local, LocalUpdate::Updated));
    assert_eq!(fx.sh(&["rev-parse", "dev"]), r.merge_sha);
    assert_eq!(fx.sh(&["log", "-1", "--format=%s", "origin/dev"]), "Merge feat/x into dev");
    assert_eq!(lane(&fx.yard(), "feat/x").status, Status::NeedsProduction);

    let p = actions::plan_ship(&repo, "feat/x", None, true).unwrap();
    assert_eq!(p.target, "main");
    let r = actions::execute_ship(&repo, &p).unwrap();
    // main is checked out and clean: fast-forwarded in place.
    assert!(matches!(r.local, LocalUpdate::Updated));
    assert_eq!(fx.sh(&["rev-parse", "HEAD"]), r.merge_sha);
    assert_eq!(lane(&fx.yard(), "feat/x").status, Status::CanDelete);

    let again = actions::plan_ship(&repo, "feat/x", None, true).unwrap();
    assert!(again.already.is_some());

    let y = fx.yard();
    let plan = actions::plan_clean(&repo, &y).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert!(plan.items[0].delete_remote);
    let out = actions::execute_clean(&repo, &plan).unwrap();
    assert!(out.iter().all(|o| o.error.is_none()), "{:?}", out.iter().map(|o| &o.error).collect::<Vec<_>>());
    fx.sh(&["fetch", "--quiet", "--prune", "origin"]);
    assert!(fx.sh(&["branch", "--list", "feat/x"]).is_empty());
    assert!(fx.sh(&["branch", "-r", "--list", "origin/feat/x"]).is_empty());

    let u = actions::undo_clean(&repo, "feat/x").unwrap();
    assert!(u.remote_restored);
    fx.sh(&["fetch", "--quiet", "origin"]);
    assert_eq!(fx.sh(&["rev-parse", "feat/x"]), fx.sh(&["rev-parse", "origin/feat/x"]));
}

#[test]
fn ship_reports_conflicts_and_changes_nothing() {
    let fx = Fx::new();
    fx.lane("feat/a", &["a.txt"]);
    fx.sh(&["switch", "--quiet", "dev"]);
    fx.write("a.txt", "dev edit\n");
    fx.commit("dev edits a");
    fx.sh(&["push", "--quiet", "origin", "dev"]);
    fx.sh(&["switch", "--quiet", "main"]);
    let before = fx.sh(&["rev-parse", "origin/dev"]);

    let p = actions::plan_ship(&fx.repo(), "feat/a", Some("dev"), true).unwrap();
    assert_eq!(p.conflicts, vec!["a.txt".to_owned()]);
    assert!(p.tree.is_none());
    assert!(actions::execute_ship(&fx.repo(), &p).is_err());
    fx.sh(&["fetch", "--quiet", "origin"]);
    assert_eq!(fx.sh(&["rev-parse", "origin/dev"]), before);
}

#[test]
fn what_a_lane_changed_still_reads_after_it_shipped() {
    let fx = Fx::new();
    let repo = fx.repo();
    let r = actions::new_lane(&repo, "feat/kept", NewOptions { fetch: true, setup: false }).unwrap();
    fs::write(r.path.join("k.txt"), "k\n").unwrap();
    git(&r.path, &["add", "-A"]);
    git(&r.path, &["commit", "--quiet", "-m", "k"]);
    let before = pit_core::verify::lane_diff(&repo, "feat/kept", 1 << 20, None).unwrap();
    assert_eq!(before.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["k.txt"]);
    // main moves on, then the lane lands in it: nothing parts from production any more.
    fx.write("other.txt", "o\n");
    fx.commit("other work");
    fx.sh(&["merge", "--quiet", "--no-ff", "feat/kept", "-m", "land"]);
    fx.sh(&["push", "--quiet", "origin", "main"]);
    let after = pit_core::verify::lane_diff(&repo, "feat/kept", 1 << 20, None).unwrap();
    assert_eq!(after.files, before.files, "counted from the commit the lane was created on");
    assert_eq!(after.base, r.base_sha);
}

#[test]
fn new_lane_gets_a_worktree_from_origin_main() {
    let fx = Fx::new();
    fx.write(".env", "SECRET=1\n");
    fx.sh(&["config", "core.excludesFile", "/dev/null"]);
    fs::write(fx.work.join(".git/info/exclude"), ".env\nnode_modules\n").unwrap();
    fs::create_dir_all(fx.work.join("node_modules/pkg")).unwrap();
    fs::write(fx.work.join("node_modules/pkg/index.js"), "x").unwrap();
    // Local main moves ahead of origin/main: the lane must ignore it.
    fx.write("local-only.txt", "l\n");
    fx.commit("local only");

    let mut repo = fx.repo();
    repo.flow.flow.naming = vec!["feat/*".into()];
    repo.flow.worktree.copy = vec![".env".into(), "missing.env".into()];
    repo.flow.worktree.clone_deps = vec!["node_modules".into()];
    assert!(actions::new_lane(&repo, "bad-name", NewOptions { fetch: true, setup: false }).is_err());

    let r = actions::new_lane(&repo, "feat/new", NewOptions { fetch: true, setup: false }).unwrap();
    assert_eq!(r.base_sha, fx.sh(&["rev-parse", "origin/main"]));
    assert_eq!(r.path, fx.tmp.path().join("wt/work/feat-new"));
    assert_eq!(fs::read_to_string(r.path.join(".env")).unwrap(), "SECRET=1\n");
    assert!(r.path.join("node_modules/pkg/index.js").exists());
    assert!(!r.path.join("local-only.txt").exists());
    assert_eq!(r.missing, vec!["missing.env".to_owned()]);

    let y = yard(&repo, YardOptions { fetch: false, github: false }).unwrap();
    let l = lane(&y, "feat/new");
    assert_eq!(l.status, Status::New);
    assert_eq!(l.worktree.as_ref().unwrap().dirty, 0);

    // `feat-new` fills in the same folder as `feat/new`: it gets one of its own.
    repo.flow.flow.naming.clear();
    let other = actions::new_lane(&repo, "feat-new", NewOptions { fetch: false, setup: false }).unwrap();
    assert_ne!(other.path, r.path);
    assert!(other.path.file_name().unwrap().to_string_lossy().starts_with("feat-new-"));
    assert_eq!(fx.sh(&["-C", &other.path.to_string_lossy(), "branch", "--show-current"]).trim(), "feat-new");
}

#[test]
fn sync_with_the_remote() {
    use pit_core::lanes::Sync;
    let fx = Fx::new();
    let origin = fx.tmp.path().join("origin.git");

    fx.lane("feat/local", &["l.txt"]);

    fx.lane("feat/synced", &["s.txt"]);
    fx.sh(&["push", "--quiet", "-u", "origin", "feat/synced"]);

    fx.lane("feat/ahead", &["a.txt"]);
    fx.sh(&["push", "--quiet", "-u", "origin", "feat/ahead"]);
    fx.sh(&["switch", "--quiet", "feat/ahead"]);
    fx.write("a2.txt", "x\n");
    fx.commit("one more");
    fx.sh(&["switch", "--quiet", "main"]);

    // Someone else pushed to feat/behind: a second clone.
    fx.lane("feat/behind", &["b1.txt"]);
    fx.sh(&["push", "--quiet", "-u", "origin", "feat/behind"]);
    let other = fx.tmp.path().join("other");
    git(fx.tmp.path(), &["clone", "--quiet", origin.to_str().unwrap(), other.to_str().unwrap()]);
    for (k, v) in [("user.name", "Other"), ("user.email", "o@example.com"), ("commit.gpgsign", "false")] {
        git(&other, &["config", k, v]);
    }
    git(&other, &["switch", "--quiet", "feat/behind"]);
    fs::write(other.join("b2.txt"), "y\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "--quiet", "-m", "from the other clone"]);
    git(&other, &["push", "--quiet"]);

    // Pushed once, then deleted on the remote.
    fx.lane("feat/gone", &["g.txt"]);
    fx.sh(&["push", "--quiet", "-u", "origin", "feat/gone"]);
    git(&other, &["push", "--quiet", "origin", "--delete", "feat/gone"]);

    // Only on the remote.
    git(&other, &["switch", "--quiet", "-c", "feat/theirs", "origin/main"]);
    fs::write(other.join("t.txt"), "t\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "--quiet", "-m", "theirs"]);
    git(&other, &["push", "--quiet", "-u", "origin", "feat/theirs"]);

    // Tracks a branch with another name.
    fx.sh(&["switch", "--quiet", "-c", "feat/twin", "--track", "origin/feat/synced"]);
    fx.sh(&["switch", "--quiet", "main"]);

    let y = fx.yard();
    assert_eq!(lane(&y, "feat/local").sync, Sync::LocalOnly);
    assert_eq!(lane(&y, "feat/local").unpushed, 1);
    assert_eq!(lane(&y, "feat/synced").sync, Sync::Synced);
    assert!(lane(&y, "feat/synced").last_push.is_some());
    assert_eq!(lane(&y, "feat/ahead").sync, Sync::Ahead { ahead: 1 });
    assert_eq!(lane(&y, "feat/behind").sync, Sync::Behind { behind: 1 });
    assert_eq!(lane(&y, "feat/gone").sync, Sync::Gone);
    let theirs = lane(&y, "feat/theirs");
    assert_eq!(theirs.sync, Sync::RemoteOnly);
    assert!(!theirs.local && theirs.worktree.is_none());
    assert_eq!(theirs.status, Status::InProgress);
    assert_eq!(lane(&y, "feat/twin").tracks_other.as_deref(), Some("origin/feat/synced"));
    assert_eq!(lane(&y, "feat/twin").sync, Sync::LocalOnly);

    // Ship warns about remote commits the local branch lacks.
    let p = actions::plan_ship(&fx.repo(), "feat/behind", Some("dev"), false).unwrap();
    assert_eq!((p.remote_ahead, p.remote_behind), (0, 1));

    // `pit new` on a branch that exists only remotely checks it out, tracking it.
    let r = actions::new_lane(&fx.repo(), "feat/theirs", NewOptions { fetch: false, setup: false }).unwrap();
    assert_eq!(r.base, "origin/feat/theirs");
    assert_eq!(fx.sh(&["rev-parse", "feat/theirs"]), fx.sh(&["rev-parse", "origin/feat/theirs"]));
    assert_eq!(lane(&fx.yard(), "feat/theirs").sync, Sync::Synced);
}

#[test]
fn clean_and_undo_a_remote_only_lane() {
    let fx = Fx::new();
    fx.lane("feat/done", &["d.txt"]);
    fx.sh(&["push", "--quiet", "origin", "feat/done"]);
    fx.merge("feat/done", "main");
    fx.sh(&["branch", "-D", "feat/done"]);

    let repo = fx.repo();
    let y = fx.yard();
    let l = lane(&y, "feat/done");
    assert!(!l.local);
    assert_eq!(l.status, Status::CanDelete);

    let plan = actions::plan_clean(&repo, &y).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert!(!plan.items[0].local && plan.items[0].delete_remote);
    let out = actions::execute_clean(&repo, &plan).unwrap();
    assert!(out[0].error.is_none(), "{:?}", out[0].error);
    fx.sh(&["fetch", "--quiet", "--prune", "origin"]);
    assert!(fx.sh(&["branch", "-r", "--list", "origin/feat/done"]).is_empty());

    let u = actions::undo_clean(&repo, "feat/done").unwrap();
    assert!(u.remote_restored && !u.local_restored);
    assert!(fx.sh(&["branch", "--list", "feat/done"]).is_empty());
}

#[test]
fn prune_drops_expired_entries_and_keeps_lines_it_cannot_read() {
    use pit_core::trash::{self, Entry};
    let fx = Fx::new();
    let repo = fx.repo();
    let sha = fx.sh(&["rev-parse", "HEAD"]).trim().to_owned();
    let entry = |branch: &str, deleted_at: u64| Entry {
        repo: repo.root.clone(),
        branch: branch.into(),
        sha: sha.clone(),
        remote: None,
        remote_sha: None,
        worktree: None,
        had_local: true,
        deleted_at,
        keep_refs: Vec::new(),
    };
    let old = trash::record(&repo, entry("feat/old", 1)).unwrap();
    trash::record(&repo, entry("feat/new", pit_core::time::now_secs())).unwrap();
    let log = repo.pitlane_home.join("trash.jsonl");
    let mut text = fs::read_to_string(&log).unwrap();
    text.push_str("{\"written\":\"by a newer pit\"}\n");
    fs::write(&log, text).unwrap();

    trash::prune(&repo).unwrap();
    let text = fs::read_to_string(&log).unwrap();
    assert!(!text.contains("feat/old"));
    assert!(text.contains("feat/new"));
    assert!(text.contains("by a newer pit"));
    assert!(fx.sh(&["for-each-ref", &old.keep_refs[0]]).trim().is_empty());
}

#[test]
fn a_lane_into_a_delivery_gone_from_this_repository_lands_only_if_its_work_is_in_a_stage() {
    use pit_core::queue::{Outcome, ship};
    let fx = Fx::new();
    let (home, ph) = (fx.tmp.path().to_path_buf(), fx.tmp.path().join(".pitlane"));
    // feat/gone was concluded and cleaned up here; feat/in is already in main.
    fx.lane("feat/in", &["i.txt"]);
    fx.merge("feat/in", "main");
    let out = ship(&fx.work, &home, &ph, "feat/in", "feat/gone").unwrap();
    assert!(matches!(out, Outcome::Shipped { merge_sha: None }));

    fx.lane("feat/open", &["o.txt"]);
    let err = ship(&fx.work, &home, &ph, "feat/open", "feat/gone").err().expect("work of its own cannot land");
    assert!(format!("{err:#}").contains("feat/gone does not exist"), "{err:#}");
}

#[test]
fn concluding_a_delivery_merges_what_is_not_in_its_target_yet() {
    use pit_core::cards::{self, CardPatch, NewCard};
    use pit_core::delivery::{self, Pending};
    let fx = Fx::new();
    let ph = fx.tmp.path().join(".pitlane");
    let repo = fx.repo();
    fx.sh(&["branch", "feat/x", "main"]);
    fx.sh(&["branch", "feat/y", "main"]);
    // #1 landed in feat/x, #2 did not, #3 was worked directly in it.
    for (b, f) in [("pit/1", "one.txt"), ("pit/2", "two.txt")] {
        fx.sh(&["switch", "--quiet", "-c", b, "feat/x"]);
        fx.write(f, "x\n");
        fx.commit(b);
    }
    fx.sh(&["switch", "--quiet", "feat/x"]);
    fx.sh(&["merge", "--quiet", "--no-ff", "-m", "Merge pit/1 into feat/x", "pit/1"]);
    fx.write("three.txt", "x\n");
    fx.commit("#3");
    fx.sh(&["switch", "--quiet", "main"]);
    let mut ids = Vec::new();
    for lane in ["pit/1", "pit/2", "feat/x"] {
        let c = cards::add(&repo, NewCard { title: format!("card on {lane}"), ..Default::default() }).unwrap();
        cards::update(&repo, c.id, CardPatch { lane: Some(Some(lane.into())), target: Some(Some("feat/x".into())), ..Default::default() }).unwrap();
        ids.push(c.id);
    }
    let r = delivery::begin(&repo, &ph, "feat/x", false, "", &ids).unwrap();
    delivery::end_round(&repo, &ph, &r.id, &ids).unwrap();

    let into_own = delivery::pending(&repo, &ph, &r.id, "feat/x").unwrap();
    assert_eq!(into_own, vec![Pending { branch: "pit/2".into(), card: Some(ids[1]), title: Some("card on pit/2".into()) }]);

    // Into another lane: the delivery's branch first (it carries #1 and #3), then #2.
    let other: Vec<String> = delivery::pending(&repo, &ph, &r.id, "feat/y").unwrap().into_iter().map(|p| p.branch).collect();
    assert_eq!(other, vec!["feat/x", "pit/2"]);

    // Into a stage: the delivery's branch goes there by the queue, once #2 joined it.
    let stage: Vec<String> = delivery::pending(&repo, &ph, &r.id, "dev").unwrap().into_iter().map(|p| p.branch).collect();
    assert_eq!(stage, vec!["feat/x", "pit/2"]);

    // Into several: #2 joins feat/x, which then goes into each, in the order given.
    let both = delivery::conclusion(&repo, &ph, &r.id, &["dev".into(), "feat/y".into(), "feat/x".into()]).unwrap();
    assert_eq!(both.lanes.iter().map(|p| p.branch.as_str()).collect::<Vec<_>>(), vec!["pit/2"]);
    assert_eq!(both.to, vec!["dev", "feat/y"]);
    let none = delivery::conclusion(&repo, &ph, &r.id, &[]).unwrap();
    assert_eq!((none.lanes.len(), none.to.len()), (1, 0));
}

/// A second repository next to `work` (its own bare origin, `main` and `dev`), as a project's
/// related repository is.
fn sibling(fx: &Fx, name: &str) -> PathBuf {
    let origin = fx.tmp.path().join(format!("{name}.git"));
    let dir = fx.tmp.path().join(name);
    git(fx.tmp.path(), &["init", "--quiet", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(fx.tmp.path(), &["init", "--quiet", "-b", "main", dir.to_str().unwrap()]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", "/dev/null")] {
        git(&dir, &["config", k, v]);
    }
    git(&dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
    fs::write(dir.join("g.txt"), "g\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "--quiet", "-m", "init"]);
    git(&dir, &["push", "--quiet", "-u", "origin", "main"]);
    git(&dir, &["branch", "dev"]);
    git(&dir, &["push", "--quiet", "origin", "dev"]);
    dir
}

#[test]
fn sync_brings_production_into_integration() {
    use pit_core::actions::StageSync;
    let fx = Fx::new();
    fx.lane("feat/a", &["c.txt"]);
    fx.merge("feat/a", "main");
    let repo = fx.repo();
    assert!(matches!(actions::sync_stage(&repo, "dev").unwrap(), StageSync::Merged { .. }));
    fx.sh(&["fetch", "--quiet"]);
    git(&fx.work, &["merge-base", "--is-ancestor", "origin/main", "origin/dev"]);
    assert_eq!(actions::sync_stage(&repo, "dev").unwrap(), StageSync::Already);
}

#[test]
fn a_merge_left_halfway_names_its_branch() {
    let fx = Fx::new();
    let repo = fx.repo();
    fx.sh(&["branch", "feat/x", "main"]);
    for (lane, text) in [("pit/1", "one\n"), ("pit/2", "two\n")] {
        fx.sh(&["switch", "--quiet", "-c", lane, "feat/x"]);
        fx.write("same.txt", text);
        fx.commit(lane);
    }
    fx.sh(&["switch", "--quiet", "main"]);
    actions::land_local(&repo, "pit/1", "feat/x").unwrap().unwrap();
    // A conflict land_local meets is undone: nothing is left in progress.
    assert_eq!(actions::land_local(&repo, "pit/2", "feat/x").unwrap().unwrap_err(), vec!["same.txt".to_owned()]);
    let wt = actions::ensure_worktree(&repo, "feat/x").unwrap();
    assert_eq!(actions::merge_in_progress(&wt), None);
    // A session that stops mid-merge leaves it: it is seen, by the branch it takes in.
    let (code, ..) = pit_core::git::Git::new(&wt).raw(&["merge", "--no-edit", "pit/2"]).unwrap();
    assert_ne!(code, 0);
    assert_eq!(actions::merge_in_progress(&wt).as_deref(), Some("pit/2"));
}

#[test]
fn a_lane_lands_once_another_git_lets_go_of_the_index() {
    let fx = Fx::new();
    let repo = fx.repo();
    fx.sh(&["branch", "feat/x", "main"]);
    fx.sh(&["switch", "--quiet", "-c", "pit/1", "feat/x"]);
    fx.write("one.txt", "1\n");
    fx.commit("pit/1");
    fx.sh(&["switch", "--quiet", "main"]);
    let wt = actions::ensure_worktree(&repo, "feat/x").unwrap();
    let gd = pit_core::git::Git::new(&wt).run(&["rev-parse", "--absolute-git-dir"]).unwrap();
    let lock = std::path::Path::new(&gd).join("index.lock");
    fs::write(&lock, "").unwrap();
    let held = lock.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1200));
        fs::remove_file(held).unwrap();
    });
    actions::land_local(&repo, "pit/1", "feat/x").unwrap().unwrap();
    t.join().unwrap();
    assert!(wt.join("one.txt").exists());
}

#[test]
fn a_landed_lane_goes_with_its_worktree_and_comes_back() {
    let fx = Fx::new();
    let repo = fx.repo();
    fx.sh(&["branch", "feat/x", "main"]);
    fx.sh(&["switch", "--quiet", "-c", "pit/1", "feat/x"]);
    fx.write("one.txt", "1\n");
    fx.commit("pit/1");
    fx.sh(&["switch", "--quiet", "-c", "pit/2", "feat/x"]);
    fx.write("two.txt", "2\n");
    fx.commit("pit/2");
    fx.sh(&["switch", "--quiet", "main"]);
    let wt = actions::ensure_worktree(&repo, "pit/1").unwrap();
    // Not in feat/x yet: it stays.
    assert!(!actions::drop_merged_lane(&repo, "pit/1", "feat/x").unwrap());
    actions::land_local(&repo, "pit/1", "feat/x").unwrap().unwrap();
    // A worktree with changes stays too.
    fs::write(wt.join("scratch.txt"), "wip\n").unwrap();
    assert!(!actions::drop_merged_lane(&repo, "pit/1", "feat/x").unwrap());
    fs::remove_file(wt.join("scratch.txt")).unwrap();
    assert!(actions::drop_merged_lane(&repo, "pit/1", "feat/x").unwrap());
    assert!(repo.git.rev_parse("refs/heads/pit/1").unwrap().is_none());
    assert!(!wt.exists());
    // A stage never goes, nor a lane not in its target.
    assert!(!actions::drop_merged_lane(&repo, "pit/2", "feat/x").unwrap());
    assert!(!actions::drop_merged_lane(&repo, "dev", "feat/x").unwrap());
    actions::undo_clean(&repo, "pit/1").unwrap();
    assert!(repo.git.rev_parse("refs/heads/pit/1").unwrap().is_some());
}

#[test]
fn a_delivery_spans_the_related_repositories_and_cleans_up_in_each() {
    use pit_core::cards::{self, CardPatch, NewCard};
    use pit_core::delivery;
    let fx = Fx::new();
    let games = sibling(&fx, "games");
    let ph = fx.tmp.path().join(".pitlane");
    let mut repo = fx.repo();
    repo.flow.project.repos = vec!["../games".into()];
    // The delivery's branch and the card's lane in both; the card's work is in games only.
    fx.sh(&["branch", "feat/x", "main"]);
    fx.sh(&["branch", "pit/1", "feat/x"]);
    git(&games, &["branch", "feat/x", "main"]);
    git(&games, &["switch", "--quiet", "-c", "pit/1", "feat/x"]);
    fs::write(games.join("level.txt"), "1\n").unwrap();
    git(&games, &["add", "-A"]);
    git(&games, &["commit", "--quiet", "-m", "level"]);
    git(&games, &["switch", "--quiet", "main"]);
    let c = cards::add(&repo, NewCard { title: "levels".into(), ..Default::default() }).unwrap();
    cards::update(&repo, c.id, CardPatch { lane: Some(Some("pit/1".into())), target: Some(Some("feat/x".into())), ..Default::default() }).unwrap();
    let r = delivery::begin(&repo, &ph, "feat/x", false, "", &[c.id]).unwrap();
    delivery::end_round(&repo, &ph, &r.id, &[c.id]).unwrap();

    // Only games has work: dev is still a target, and the plan says where.
    let plan = delivery::conclusion(&repo, &ph, &r.id, &["dev".into()]).unwrap();
    assert_eq!(plan.to, vec!["dev"]);
    assert!(plan.lanes.is_empty());
    assert_eq!(plan.repos.len(), 2);
    assert!(plan.repos[0].to.is_empty());
    assert_eq!(plan.repos[1].name, "games");
    assert_eq!(plan.repos[1].lanes.iter().map(|p| p.branch.as_str()).collect::<Vec<_>>(), vec!["pit/1"]);
    assert_eq!(plan.repos[1].to, vec!["dev"]);
    let track = delivery::track(&repo, &ph, &r.id).unwrap();
    assert_eq!((track.repos[1].lanes, track.repos[0].lanes), (1, 0));

    // It lands in feat/x there and feat/x goes into main: then everything it made goes.
    git(&games, &["switch", "--quiet", "feat/x"]);
    git(&games, &["merge", "--quiet", "--no-ff", "-m", "Merge pit/1", "pit/1"]);
    git(&games, &["switch", "--quiet", "main"]);
    git(&games, &["merge", "--quiet", "--no-ff", "-m", "Merge feat/x", "feat/x"]);
    git(&games, &["push", "--quiet", "origin", "main", "feat/x"]);
    let done = delivery::clean(&repo, &ph, &r.id, &[]).unwrap();
    let gone = |name: &str| done.iter().find(|c| c.name == name).map(|c| c.deleted.clone()).unwrap_or_default();
    assert_eq!(gone("games"), vec!["feat/x", "pit/1"], "{done:?}");
    assert_eq!(gone("work"), vec!["feat/x", "pit/1"], "{done:?}");
    assert!(git(&games, &["ls-remote", "--heads", "origin", "feat/x"]).is_empty());
    assert!(git(&games, &["branch", "--list", "feat/x", "pit/1"]).is_empty());
}

#[test]
fn a_related_lane_the_run_never_touched_goes() {
    use pit_core::related::{self, RelatedLane};
    let fx = Fx::new();
    let games = sibling(&fx, "games");
    let art = sibling(&fx, "art");
    let mut repo = fx.repo();
    repo.flow.project.repos = vec!["../games".into(), "../art".into()];
    for dir in [&games, &art] {
        git(dir, &["branch", "feat/x", "main"]);
        git(dir, &["branch", "pit/1", "feat/x"]);
    }
    // games got work; art did not.
    git(&games, &["switch", "--quiet", "pit/1"]);
    fs::write(games.join("level.txt"), "1\n").unwrap();
    git(&games, &["add", "-A"]);
    git(&games, &["commit", "--quiet", "-m", "level"]);
    git(&games, &["switch", "--quiet", "main"]);
    let lanes: Vec<RelatedLane> = related::roots(&repo)
        .into_iter()
        .map(|root| {
            let rr = related::open(&repo, &root).unwrap();
            let mut rr2 = rr.clone();
            rr2.flow.worktree.root = fx.tmp.path().join("wt/{repo}/{branch}").to_string_lossy().into_owned();
            let worktree = actions::ensure_worktree(&rr2, "pit/1").unwrap();
            RelatedLane { name: rr.name.clone(), root: rr.root.clone(), branch: "pit/1".into(), worktree, base_sha: None }
        })
        .collect();
    assert_eq!(related::prune_untouched(&repo, &lanes, Some("feat/x")), vec!["art"]);
    assert!(git(&art, &["branch", "--list", "pit/1"]).is_empty());
    assert!(!git(&games, &["branch", "--list", "pit/1"]).is_empty());
    // The Into branch itself (a card worked directly in it) never goes.
    let direct = vec![RelatedLane { branch: "feat/x".into(), ..lanes[1].clone() }];
    assert!(related::prune_untouched(&repo, &direct, Some("feat/x")).is_empty());
}

#[test]
fn a_delivery_merged_and_cleaned_outside_pitlane_concludes_by_itself() {
    use pit_core::cards::{self, CardPatch, CardState, NewCard};
    use pit_core::delivery;
    let fx = Fx::new();
    let ph = fx.tmp.path().join(".pitlane");
    let repo = fx.repo();
    fx.sh(&["switch", "--quiet", "-c", "feat/x", "main"]);
    fx.write("x.txt", "x\n");
    fx.commit("x");
    fx.sh(&["switch", "--quiet", "main"]);
    let c = cards::add(&repo, NewCard { title: "x".into(), ..Default::default() }).unwrap();
    cards::update(&repo, c.id, CardPatch { target: Some(Some("feat/x".into())), state: Some(CardState::Done), ..Default::default() }).unwrap();
    let r = delivery::begin(&repo, &ph, "feat/x", false, "", &[c.id]).unwrap();
    // A first Run all cut short (the app closed) and a second one that finished.
    let again = delivery::begin(&repo, &ph, "feat/x", false, "", &[c.id]).unwrap();
    assert_eq!(again.id, r.id);
    delivery::end_round(&repo, &ph, &r.id, &[c.id]).unwrap();
    let open = |id: &str| delivery::list(&repo, &ph).into_iter().find(|x| x.id == id).unwrap().delivery.unwrap();
    assert!(open(&r.id).closed_at.is_none());

    // Merged into production by hand: still open while its branch is there to send or clean.
    fx.sh(&["merge", "--quiet", "--no-ff", "-m", "Merge feat/x into main", "feat/x"]);
    fx.sh(&["push", "--quiet", "origin", "main"]);
    let d = open(&r.id);
    assert_eq!((d.closed_at, d.shipped.as_deref()), (None, Some("main")));

    // Its branch deleted too: nothing is left to do, so it concludes.
    fx.sh(&["branch", "--quiet", "-D", "feat/x"]);
    assert!(open(&r.id).closed_at.is_some());
}

/// Several stages before production: a lane goes through each in order, is only ready for
/// production once it is in all of them, and production comes back into every one.
#[test]
fn a_lane_goes_through_every_stage_in_order() {
    use pit_core::actions::StageSync;
    let fx = Fx::new();
    fx.sh(&["push", "--quiet", "origin", "main:pre-prod"]);
    fs::create_dir_all(fx.work.join(".pitlane")).unwrap();
    fx.write(".pitlane/flow.toml", "[flow]\nintegration = [\"dev\", \"pre-prod\"]\n");
    fx.commit("flow");
    fx.sh(&["push", "--quiet", "origin", "main"]);
    fx.lane("feat/a", &["c.txt"]);

    let ship = |to: Option<&str>| {
        let p = actions::plan_ship(&fx.repo(), "feat/a", to, true).unwrap();
        actions::execute_ship(&fx.repo(), &p).unwrap().target
    };
    assert_eq!(ship(None), "dev");
    let y = fx.yard();
    assert_eq!(y.stages, ["dev", "pre-prod"]);
    let l = lane(&y, "feat/a");
    assert_eq!(l.in_stages.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["dev"]);
    assert_eq!((l.in_integration, l.status), (None, Status::InProgress), "one stage is still ahead");

    assert_eq!(ship(None), "pre-prod");
    assert_eq!(lane(&fx.yard(), "feat/a").status, Status::NeedsProduction);
    assert_eq!(ship(None), "main");
    assert_eq!(lane(&fx.yard(), "feat/a").status, Status::CanDelete);
    for stage in ["dev", "pre-prod"] {
        assert!(matches!(actions::sync_stage(&fx.repo(), stage).unwrap(), StageSync::Merged { .. }));
        fx.sh(&["fetch", "--quiet"]);
        git(&fx.work, &["merge-base", "--is-ancestor", "origin/main", &format!("origin/{stage}")]);
    }
}

/// A repository with only main: the flow's default names a dev it does not have, and nothing
/// asks for it.
#[test]
fn a_repository_with_only_main_ships_straight_to_it() {
    let fx = Fx::new();
    fx.sh(&["push", "--quiet", "origin", ":dev"]);
    fx.sh(&["branch", "-D", "dev"]);
    fx.lane("feat/a", &["c.txt"]);
    let y = fx.yard();
    assert_eq!((y.integration.as_deref(), y.stages.len()), (None, 0));
    let p = actions::plan_ship(&fx.repo(), "feat/a", None, true).unwrap();
    assert_eq!(p.target, "main");
    actions::init(&fx.repo(), true).unwrap();
    let text = fs::read_to_string(fx.work.join(".pitlane/flow.toml")).unwrap();
    assert!(text.contains("integration = []"), "init names only the stages there are: {text}");
}

/// A new lane gets the main checkout's node_modules by itself, where git ignores them.
#[test]
fn a_new_lane_comes_with_its_node_modules() {
    let fx = Fx::new();
    fx.write(".gitignore", "node_modules\n");
    fx.write("package.json", "{}\n");
    for dir in ["apps/web", "vendored"] {
        fs::create_dir_all(fx.work.join(dir)).unwrap();
        fx.write(&format!("{dir}/package.json"), "{}\n");
    }
    fx.commit("packages");
    fx.sh(&["push", "--quiet", "origin", "main"]);
    for dir in ["node_modules/a", "apps/web/node_modules/b"] {
        fs::create_dir_all(fx.work.join(dir)).unwrap();
        fx.write(&format!("{dir}/index.js"), "x\n");
    }
    let lane = |name: &str| actions::new_lane(&fx.repo(), name, NewOptions { fetch: true, setup: true }).unwrap();
    let new = lane("feat/deps");
    assert_eq!(new.cloned, ["apps/web/node_modules", "node_modules"]);
    assert!(new.path.join("node_modules/a/index.js").exists() && new.path.join("apps/web/node_modules/b/index.js").exists());
    fs::create_dir_all(fx.work.join(".pitlane")).unwrap();
    fx.write(".pitlane/flow.toml", "[worktree]\nnode_modules = false\n");
    assert!(lane("feat/bare").cloned.is_empty());
}

/// A round's own diff stands apart only while the lane just grew: a merge or a rewrite means the
/// judge reads it all.
#[test]
fn a_fix_round_is_read_by_itself_only_when_it_stands_apart() {
    use pit_core::verify::fix_diff;
    let fx = Fx::new();
    fx.lane("feat/a", &["one.txt"]);
    fx.sh(&["switch", "--quiet", "feat/a"]);
    let base = git(&fx.work, &["rev-parse", "HEAD"]);
    let read = || fix_diff(&fx.repo(), "feat/a", &[], 10_000, &base).unwrap().map(|d| d.files.into_iter().map(|f| f.path).collect::<Vec<_>>());
    assert_eq!(read(), None, "nothing changed");
    fx.write("fix.txt", "x\n");
    fx.commit("fix");
    assert_eq!(read(), Some(vec!["fix.txt".to_owned()]));
    fx.sh(&["switch", "--quiet", "-c", "feat/b", "main"]);
    fx.write("other.txt", "x\n");
    fx.commit("other");
    fx.sh(&["switch", "--quiet", "feat/a"]);
    fx.sh(&["merge", "--quiet", "--no-ff", "-m", "bring b", "feat/b"]);
    assert_eq!(read(), None, "it merged another branch in");
    fx.sh(&["reset", "--quiet", "--hard", "main"]);
    assert_eq!(read(), None, "rewritten");
}
