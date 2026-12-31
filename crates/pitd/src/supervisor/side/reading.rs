//! A blocked card read again: are its answers enough to go on, or what would get its agent going?

use super::*;
use crate::supervisor::StartOpts;

impl Supervisor {
    /// A card blocked on its questions, all answered now: a read-only Claude Code session reads it
    /// again with the answers. Nothing left open: the card goes on by itself. Something still open: the new questions go
    /// on the card, which keeps waiting for you. Returns at once; the reading goes on behind.
    pub fn recheck(self: &Arc<Self>, repo: PathBuf, id: u32) -> Result<bool> {
        let r = self.repo(&repo)?;
        let card = cards::get(&r, id)?;
        if !cards::wants_recheck(&card) {
            return Ok(false);
        }
        // Its agent asked for your look and you gave it: nothing to read again, the next run
        // hears your answer in its own session.
        if card.blocked.as_ref().is_some_and(|b| b.reason == cards::BlockReason::Check) {
            self.go_on(&r, id);
            return Ok(true);
        }
        // Its own session is there to resume: the agent that asked hears the answers itself, and
        // asks again if something is still open. Nobody has to read them first.
        if card.paused.is_some() {
            self.go_on(&r, id);
            return Ok(true);
        }
        self.reread(r, id, Reading::Recheck)
    }

    /// A card you answered goes on by itself, in its agent's session: you never press Run for it.
    /// When nothing can start now it goes where its next run takes it from, and says why.
    fn go_on(self: &Arc<Self>, r: &Repo, id: u32) {
        let Err(e) = self.start(r.root.clone(), id, None, StartOpts::default()) else { return };
        let batch = self.latest_run(&r.root, id).is_some_and(|m| m.autopilot);
        let (state, place) = if batch { (CardState::Queued, "the queue") } else { (CardState::Ready, "the Backlog") };
        let _ = cards::update(r, id, CardPatch { state: Some(state), ..Default::default() });
        let _ = cards::note(r, id, "pitlane", &format!("You answered, but the card could not go on now ({e:#}): it is in {place}, and its next run picks up the agent's session with your answers."));
    }

    /// A card whose agent stopped blocked without asking: a read-only session turns what stopped
    /// it into questions for you, and the card then waits on them like any other. When nothing you
    /// could answer would help, the card is run again once by itself, with what the reading noted.
    pub fn triage(self: &Arc<Self>, repo: &Path, id: u32) -> Result<bool> {
        let r = self.repo(repo)?;
        let c = cards::get(&r, id)?;
        if !c.blocked.as_ref().is_some_and(|b| b.reason == cards::BlockReason::Stuck && b.checking.is_none()) {
            return Ok(false);
        }
        self.reread(r, id, Reading::Triage)
    }

    fn reread(self: &Arc<Self>, r: Repo, id: u32, kind: Reading) -> Result<bool> {
        // One reading at a time per card (an answer from the app and one from pit, say).
        if !self.analysing.lock().unwrap().insert((r.root.clone(), id)) {
            return Ok(false);
        }
        let card = match cards::set_checking(&r, id, true) {
            Ok(c) => c,
            Err(e) => {
                self.analysing.lock().unwrap().remove(&(r.root.clone(), id));
                return Err(e);
            }
        };
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let _busy = Release(&me.analysing, (r.root.clone(), id));
            let out = async {
                let choice = me.side_choice(&r.root)?;
                let _slot = me.analysis_gate.acquire().await;
                let (limit, told) = me.ask_limit();
                let (prompt, rules) = match kind {
                    Reading::Recheck => (pit_core::analyze::recheck_prompt(&r, &card), pit_core::analyze::RECHECK_RULES),
                    Reading::Triage => (pit_core::analyze::triage_prompt(&r, &card), pit_core::analyze::TRIAGE_RULES),
                };
                let prompt = format!("{prompt}{told}");
                let (a, _) = me.analyst(&r.root, &card, &prompt, rules, choice.as_ref(), r.flow.run.claude_model().as_deref()).await?;
                pit_core::analyze::record_recheck(&r, id, a, limit)
            }
            .await;
            // Moved by hand meanwhile: what it is now stands.
            let still = cards::get(&r, id).is_ok_and(|c| c.blocked.as_ref().is_some_and(|b| b.checking.is_some()));
            if !still {
                return;
            }
            let note = |text: &str| {
                let _ = cards::note(&r, id, "pitlane", text);
            };
            match (kind, out) {
                (Reading::Recheck, Ok(true)) => {
                    note("Read again with your answers: nothing else is open, so the card goes on.");
                    me.go_on(&r, id);
                }
                // Questions to answer: from here it is a card blocked on questions like any other.
                (_, Ok(false)) => {
                    let _ = cards::edit_block(&r, id, |b| {
                        b.reason = cards::BlockReason::Questions;
                        b.checking = None;
                        Ok(())
                    });
                }
                (Reading::Triage, Ok(true)) => {
                    let again = cards::get(&r, id).is_ok_and(|c| c.retries < STUCK_RETRIES);
                    let _ = cards::edit_block(&r, id, |b| {
                        b.checking = None;
                        b.retry_at = again.then(now_secs);
                        Ok(())
                    });
                    note(if again {
                        "Nothing you could answer would get the agent going, so Pitlane runs the card again, with what the reading noted."
                    } else {
                        "Nothing you could answer would get the agent going, and it already got stuck after a second try: the card waits for you (edit the spec, try again, or send it back to the Backlog)."
                    });
                }
                (_, Err(e)) => {
                    note(&format!("Could not read the card again ({e:#}). Try again, or move it back to the Backlog when it is ready."));
                    let _ = cards::set_checking(&r, id, false);
                }
            }
        });
        Ok(true)
    }
}

/// What a reading of a blocked card is for.
#[derive(Clone, Copy)]
enum Reading {
    /// Its questions are answered: can the work go on?
    Recheck,
    /// Its agent stopped without asking: what would get it going?
    Triage,
}

/// Times a card whose agent got stuck is run again by itself before it waits for you.
const STUCK_RETRIES: u32 = 1;
