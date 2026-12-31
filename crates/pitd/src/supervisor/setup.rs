//! A new worktree's setup command (`[worktree] setup`, installing dependencies say), run beside
//! the agent: it reads the code meanwhile, and waits for it only when it needs it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pit_core::Repo;
use pit_core::actions;
use pit_core::related::RelatedLane;
use pit_core::runs::RunEvent;
use tokio::sync::watch;

use super::Supervisor;

/// A setup command to run: where, and for which lane.
#[derive(Debug, Clone)]
pub(super) struct Due {
    root: PathBuf,
    name: String,
    branch: String,
    worktree: PathBuf,
    command: String,
}

/// How a run's setup went, in words for its agent; none while it runs.
pub(super) type Watch = watch::Receiver<Option<String>>;

/// The setup commands due in the run's worktree and in its related repositories'.
pub(super) fn due(r: &Repo, branch: &str, worktree: &Path, related: &[RelatedLane]) -> Vec<Due> {
    let of = |r: &Repo, branch: &str, worktree: &Path| {
        actions::setup_due(r, branch).map(|command| Due { root: r.root.clone(), name: r.name.clone(), branch: branch.to_owned(), worktree: worktree.to_owned(), command })
    };
    let mut out: Vec<Due> = of(r, branch, worktree).into_iter().collect();
    for l in related {
        if let Ok(rr) = pit_core::related::open(r, &l.root) {
            out.extend(of(&rr, &l.branch, &l.worktree));
        }
    }
    out
}

/// What the agent is told of the setup running beside it.
pub(super) fn briefing(setups: &[Due]) -> String {
    let list: Vec<String> = setups.iter().map(|d| format!("- {}: `{}`", d.name, d.command)).collect();
    format!(
        "\n## The setup is still running\n\nPitlane runs it in the background while you start:\n\n{}\n\nNever run it yourself. Read and edit meanwhile; before the first test, build or script that needs what it installs, call the setup tool, which waits for it and tells how it went.\n",
        list.join("\n")
    )
}

/// A run's setup in the background. It ends with the run: dropped, it is cancelled.
pub(super) struct Running {
    over: Arc<AtomicBool>,
    done: Watch,
}

impl Running {
    /// Stops the setup, if it still runs, and waits until its processes are gone.
    pub(super) async fn cancel(&self) {
        self.over.store(true, Ordering::SeqCst);
        let _ = self.done.clone().wait_for(Option::is_some).await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.over.store(true, Ordering::SeqCst);
    }
}

impl Supervisor {
    /// Starts the run's setup commands, one after the other, each said in the run's log. Stopping
    /// the run, or its end, stops them.
    pub(super) fn begin_setup(self: &Arc<Self>, id: &str, setups: Vec<Due>) -> Running {
        let over = Arc::new(AtomicBool::new(false));
        let (tx, done) = watch::channel((setups.is_empty()).then(|| "No setup is running: go on.".to_owned()));
        if let Some(l) = self.live().get_mut(id) {
            l.setup = Some(done.clone());
        }
        if !setups.is_empty() {
            let (me, id, ended) = (Arc::clone(self), id.to_owned(), Arc::clone(&over));
            tokio::task::spawn_blocking(move || {
                let (watcher, run) = (Arc::clone(&me), id.clone());
                let cancelled = Arc::new(move || ended.load(Ordering::SeqCst) || watcher.stop_requested(&run));
                let said = pit_core::procs::watched(cancelled.clone(), || setups.iter().map(|d| me.set_up(&id, d, &*cancelled)).collect::<Vec<_>>());
                let _ = tx.send(Some(said.join("\n\n")));
            });
        }
        Running { over, done }
    }

    fn set_up(&self, id: &str, d: &Due, cancelled: &dyn Fn() -> bool) -> String {
        let note = |text: String| self.emit(id, RunEvent::Note { text });
        let wait = || note(format!("The setup of {} waits its turn", d.name));
        let Some(_turn) = self.heavy.turn(&|| self.perf.slack(), cancelled, wait) else {
            return format!("`{}` did not start in {}: the run ended.", d.command, d.name);
        };
        note(format!("Setting up {} beside the agent: {}", d.name, d.command));
        let t = std::time::Instant::now();
        let ran = Repo::open(&d.root, &super::home_dir(), &self.cfg.home).and_then(|r| actions::run_setup(&r, &d.branch, &d.worktree));
        let took = t.elapsed().as_secs();
        match ran {
            Ok((true, _)) => {
                note(format!("{} is set up ({took} s)", d.name));
                format!("`{}` finished in {}: go on.", d.command, d.name)
            }
            Ok((false, tail)) => {
                note(format!("The setup of {} failed ({took} s): {}", d.name, tail.lines().last().unwrap_or_default()));
                format!("`{}` failed in {}. The end of what it printed:\n{tail}", d.command, d.name)
            }
            Err(e) => {
                note(format!("The setup of {} did not finish: {e:#}", d.name));
                format!("`{}` did not finish in {}: {e:#}", d.command, d.name)
            }
        }
    }

    /// Waits for the run's setup to end; how it went, in words for its agent.
    pub async fn setup_wait(&self, id: &str) -> String {
        let watch = self.live().get(id).and_then(|l| l.setup.clone());
        let Some(mut watch) = watch else { return "No setup is running: go on.".to_owned() };
        match watch.wait_for(Option::is_some).await {
            Ok(said) => said.clone().unwrap_or_default(),
            Err(_) => "The setup ended with the run.".to_owned(),
        }
    }
}
