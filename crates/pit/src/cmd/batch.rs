//! `pit run-all`: the same Run all the app and the phone drive; it lives in the daemon.

use std::process::ExitCode;

use anyhow::{Result, bail};
use pit_core::batch::{Act, Batches, Told, What};
use pit_core::cards::{self, CardState};
use pit_core::Repo;

use super::daemon;
use crate::cli::RunAllCmd;
use crate::term::{ACCENT, DONE, FAIL, MUTED, paint};

pub fn run_all(repo: &Repo, cmd: Option<RunAllCmd>) -> Result<ExitCode> {
    let act = match cmd {
        None => return status(repo, &daemon()?.batches(0)?),
        Some(RunAllCmd::Start { cards: ids, into, direct, instructions, detach }) => {
            let ids = if ids.is_empty() { cards::list(repo)?.0.iter().filter(|c| c.state == CardState::Queued).map(|c| c.id).collect() } else { ids };
            if ids.is_empty() {
                bail!("nothing in Queued: name the cards, or move them there first");
            }
            if direct && into.is_none() {
                bail!("--direct works in the branch --into names");
            }
            let mut c = daemon()?;
            let from = c.batch(&repo.root, Act::Start { cards: ids, into, direct, instructions: instructions.unwrap_or_default() })?.seq;
            println!("{} Run all works in {}", paint(DONE, "✓"), repo.name);
            if detach {
                println!("  see it with: pit run-all");
                return Ok(ExitCode::SUCCESS);
            }
            println!("{}", paint(MUTED, "  following. Ctrl-C leaves it running; pit run-all stop stops it"));
            return follow(repo, from.saturating_sub(1));
        }
        Some(RunAllCmd::AllowKey) => {
            let view = daemon()?.batches(0)?;
            let Some(need) = view.batches.iter().find(|b| b.repo == repo.root).and_then(|b| b.needs_key.clone()) else { bail!("nothing here waits for the API key") };
            Act::AllowKey { cards: need.cards }
        }
        Some(RunAllCmd::Finish) => Act::Finish,
        Some(RunAllCmd::Stop) => Act::Stop,
    };
    daemon()?.batch(&repo.root, act)?;
    println!("{} done", paint(DONE, "✓"));
    Ok(ExitCode::SUCCESS)
}

fn list(ids: &[u32]) -> String {
    ids.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(", ")
}

fn status(repo: &Repo, all: &Batches) -> Result<ExitCode> {
    match all.batches.iter().find(|b| b.repo == repo.root) {
        None => println!("Run all is not working in {}", repo.name),
        Some(b) => {
            println!("{} {} into {}, {} of {} agents", paint(DONE, "working"), list(&b.cards), b.into.as_deref().unwrap_or("each card's lane"), b.share, b.total);
            if let Some(n) = &b.needs_key {
                println!("  {} {}: {}. Paid per token; pit run-all allow-key says yes", paint(ACCENT, "only the API key can take"), list(&n.cards), n.why);
            }
        }
    }
    for t in all.told.iter().filter(|t| t.repo == repo.root) {
        println!("  {}", line(t));
    }
    Ok(ExitCode::SUCCESS)
}

fn follow(repo: &Repo, mut from: u64) -> Result<ExitCode> {
    loop {
        let now = daemon()?.batches(from)?;
        from = now.seq;
        for t in now.told.iter().filter(|t| t.repo == repo.root) {
            println!("  {}", line(t));
            if let What::Done { error, .. } = &t.what {
                return Ok(if error.is_none() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
            }
        }
        if !now.batches.iter().any(|b| b.repo == repo.root) {
            return Ok(ExitCode::SUCCESS);
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

fn line(t: &Told) -> String {
    match &t.what {
        What::Stayed { cards, why } => format!("{} stayed in the Backlog: {why}", list(cards)),
        What::NoDelivery { why } => format!("the delivery was not recorded: {why}"),
        What::Started { cards, left } => format!("started {} ({left} more in the queue)", list(cards)),
        What::Joined { cards, asking: 0 } => format!("{} joined", list(cards)),
        What::Joined { cards, asking } => format!("{} joined, {asking} with questions to answer", list(cards)),
        What::Unread { cards, why } => format!("{} could not analyse {}: {why}", paint(FAIL, "✕"), list(cards)),
        What::NeedsKey { cards, why } => format!("{} {}: {why}. pit run-all allow-key says yes (paid per token)", paint(ACCENT, "only the API key can take"), list(cards)),
        What::Failed { card, why } => format!("{} #{card} did not start: {why}", paint(FAIL, "✕")),
        What::Blocked { cards } => format!("{} went to Blocked; each says why", list(cards)),
        What::Split { parts, total } => format!("the agents are shared: {} of {total}", parts.iter().map(|p| format!("{} {}", p.name, p.share)).collect::<Vec<_>>().join(", ")),
        What::Done { cards, error: Some(e), .. } => format!("{} done with {cards} card(s), but the report was not updated: {e}", paint(FAIL, "✕")),
        What::Done { cards, all, cost_usd, .. } => format!("{} done: {cards} card(s) in this round, {all} in the delivery, ${cost_usd:.2}", paint(DONE, "✓")),
        What::Stopped => "stopped; the runs at work go on".into(),
    }
}
