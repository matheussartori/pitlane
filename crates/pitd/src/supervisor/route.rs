//! The route: which account and model a run gets, and where a card goes when its run hits a usage
//! limit.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use pit_core::Repo;
use pit_core::accounts::{self, Choice, Pick, Routing, Situation, SwitchAt, Usage};
use pit_core::cards::Card;
use pit_core::engine::{Agent, Engine};
use pit_core::runs::{RunEvent, RunMeta, RunState};

use super::card::{block_card, checkpoint};
use super::{NEEDS_API_KEY, StartOpts, Supervisor, home_dir};

impl Supervisor {
    /// Usage per account, in percent, from the last events seen. A window that has reset since
    /// says nothing any more.
    fn usage(&self) -> HashMap<String, Usage> {
        let now = pit_core::time::now_secs();
        let mut all: HashMap<String, Usage> = self
            .quota
            .lock()
            .unwrap()
            .iter()
            .map(|(acct, evs)| {
                let mut u = Usage::default();
                for e in evs {
                    if let RunEvent::Quota { window, used, resets_at } = e
                        && (*resets_at == 0 || *resets_at > now)
                    {
                        match window.as_str() {
                            "five_hour" => u.five_hour = Some(used * 100.0),
                            "seven_day" => u.seven_day = Some(used * 100.0),
                            _ => {}
                        }
                    }
                }
                (acct.clone(), u)
            })
            .collect();
        // Codex and Antigravity: their own meters, for what no run has said yet. A meter of some
        // models only says nothing about the others.
        for s in self.usage_seen().into_iter().filter(|s| s.provider != Agent::Claude) {
            let u = all.entry(s.provider.id().to_owned()).or_default();
            for m in s.meters.iter().filter(|m| m.group.is_none() && (m.resets_at == 0 || m.resets_at > now)) {
                match m.window.as_str() {
                    "5h" => u.five_hour = u.five_hour.or(Some(m.used)),
                    "week" => u.seven_day = u.seven_day.or(Some(m.used)),
                    _ => {}
                }
            }
        }
        all
    }

    /// Who works `card`: what you picked on it, as long as that can run; else the repository's
    /// own agent and model; else the route. A resumed run keeps its agent and account (the
    /// session lives there); a continuation skips the ones that hit their limit.
    pub(super) fn choose(
        &self,
        r: &Repo,
        card: &Card,
        resume: Option<&RunMeta>,
        opts: &StartOpts,
    ) -> Result<(Choice, String, Vec<String>)> {
        let routing = Routing::load(&self.cfg.home)?;
        if let Some(prev) = resume {
            let agent = prev.engine();
            // A model or an effort you picked on the card meanwhile counts from here on.
            let yours = card.engine.clone().filter(|e| e.agent == agent).unwrap_or_default();
            let model = yours.model.or_else(|| prev.model.clone());
            let effort = yours.effort.or_else(|| prev.effort.clone());
            let choice = match agent {
                Agent::Claude => routing
                    .account(&prev.account)
                    .with_context(|| format!("account {} is gone from routing.toml", prev.account))?
                    .choice(model, effort, &self.cfg.home),
                _ => Choice::other(&Engine { agent, model, effort }),
            };
            return Ok((
                choice,
                format!("resumes {} in the same session", prev.id),
                prev.exhausted.clone(),
            ));
        }
        let exhausted = match &opts.handoff_from {
            Some(prev) => {
                let p = self.get(prev)?;
                let mut e = p.exhausted.clone();
                e.push(p.account.clone());
                e
            }
            None => Vec::new(),
        };
        // The repository's agent first, when it is not Claude Code: the route is Claude's. A
        // choice of the route that names no model takes the repository's.
        let own = r.flow.run.engine();
        own.check()?;
        let mut choices = routing.choices(&r.root, &home_dir(), &self.cfg.home)?;
        for c in choices.iter_mut().filter(|c| c.agent == own.agent) {
            if c.model.is_none() {
                c.model = own.model.clone();
            }
            c.effort = c.effort.take().or_else(|| own.effort.clone());
        }
        if own.agent != Agent::Claude {
            choices.retain(|c| c.agent != own.agent);
            choices.insert(0, Choice::other(&own));
        }
        let running: HashMap<String, usize> =
            self.live()
                .values()
                .fold(HashMap::new(), |mut m, l| {
                    *m.entry(l.meta.account.clone()).or_default() += 1;
                    m
                });
        let max_parallel: HashMap<String, u32> = routing
            .accounts
            .iter()
            .filter_map(|a| a.max_parallel.map(|n| (a.id.clone(), n)))
            .collect();
        let usage = self.usage();
        let claude = self.cfg.claude_bin.clone();
        let home = self.cfg.home.clone();
        let routing_ref = &routing;
        // Signed out only when the official CLI says so; when it cannot tell, the run will say.
        let seen = self.usage_seen();
        let logged_in = move |c: &Choice| {
            if c.agent != Agent::Claude {
                use pit_core::usage::Standing;
                return !seen.iter().any(|s| s.provider == c.agent && matches!(s.standing, Standing::Missing | Standing::SignedOut));
            }
            routing_ref.account(&c.account).is_none_or(|a| {
                let s = accounts::status(a, &home, &claude);
                s.logged_in || s.problem.is_some()
            })
        };
        let now = Situation {
            usage: &usage,
            running: &running,
            max_parallel: &max_parallel,
            logged_in: &logged_in,
            allow_api_key: opts.allow_api_key,
            skip: &exhausted,
        };
        let mut moved = String::new();
        if let Some(e) = &card.engine {
            e.check()?;
            let c = routing.choice_of(e, &r.root, &home_dir(), &self.cfg.home)?;
            // You asked for it: only a limit already hit moves the card, not one that is near.
            match accounts::why_not(&c, &SwitchAt { five_hour: 100.0, seven_day: 100.0 }, &now) {
                Some(why) => moved = format!(" The card asks for {}, but {why}.", c.label()),
                None if c.kind.is_api_key() && !opts.allow_api_key => bail!("{NEEDS_API_KEY}{}: the card asks for it", c.label()),
                None => return Ok((c.clone(), format!("{}: picked on the card", c.label()), exhausted)),
            }
        }
        match accounts::pick(&choices, &routing.route.run.switch_at, &now) {
            Pick::Run { choice, reason } => Ok((choice, format!("{reason}{}{moved}", if moved.is_empty() { "" } else { "." }), exhausted)),
            Pick::NeedsApiKey { reason, .. } => bail!("{NEEDS_API_KEY}{reason}"),
            Pick::Nothing { reason } => bail!("{reason}{moved}"),
        }
    }

    /// The run hit a usage limit: commit what it did, close it, and continue the card with the
    /// route's next option. When that option is an API key, it waits for the person's yes.
    pub(super) async fn hand_off(
        self: Arc<Self>,
        id: String,
        repo: PathBuf,
        card: u32,
        code: Option<i32>,
    ) -> Result<()> {
        let meta = self.get(&id)?;
        let worktree = meta.worktree.clone();
        let label = meta.card;
        let also: Vec<PathBuf> = meta.related.iter().map(|l| l.worktree.clone()).collect();
        let checkpoint = tokio::task::spawn_blocking(move || {
            for w in &also {
                let _ = checkpoint(w, label);
            }
            checkpoint(&worktree, label)
        })
        .await?;
        if let Ok(Some(sha)) = &checkpoint {
            self.emit(
                &id,
                RunEvent::Note {
                    text: format!("Committed the work so far as {sha} before handing off."),
                },
            );
        }
        let why = format!("Hit the usage limit on {}.", meta.account);
        self.end_session(&id, RunState::Failed, code, |m| m.error = Some(why.clone()));

        match self.start(
            repo,
            card,
            None,
            StartOpts {
                allow_api_key: false,
                handoff_from: Some(id.clone()),
                round: meta.round,
                autopilot: meta.autopilot,
                extensions: meta.extensions,
                ..Default::default()
            },
        ) {
            Ok(next) => {
                let text = format!(
                    "{why} Continues as run {} with {}.",
                    next.id,
                    next.reason.clone().unwrap_or_default()
                );
                self.update_disk(&id, |m| m.error = Some(text.clone()));
                Ok(())
            }
            Err(e) => {
                let e = format!("{e:#}");
                let (next, text) = match e.strip_prefix(NEEDS_API_KEY) {
                    // The reason reads "<option>: <why the others were passed over>".
                    Some(reason) => {
                        let option = reason
                            .split_once(':')
                            .map_or(reason, |(o, _)| o)
                            .trim()
                            .to_owned();
                        (
                            Some(option.clone()),
                            format!(
                                "{why} The next option, {option}, is paid per token and waits for your yes."
                            ),
                        )
                    }
                    None => (
                        None,
                        format!("{why} Nothing else in the route can take it now: {e}"),
                    ),
                };
                // The card first: whoever sees the run's next option finds the card already waiting.
                let home = self.cfg.home.clone();
                let detail = text.clone();
                let reason = if next.is_some() { pit_core::cards::BlockReason::ApiKey } else { pit_core::cards::BlockReason::NoRoute };
                tokio::task::spawn_blocking(move || block_card(&meta, reason, &detail, &home))
                .await??;
                self.update_disk(&id, |m| {
                    m.error = Some(text.clone());
                    m.next = next.clone();
                });
                Ok(())
            }
        }
    }

    /// Continues a run that hit its limit; `allow_api_key` is the person's yes to the paid option.
    pub fn continue_run(self: &Arc<Self>, id: &str, allow_api_key: bool) -> Result<RunMeta> {
        let prev = self.get(id)?;
        if prev.state.is_live() {
            bail!("run {id} is still running");
        }
        let next = self.start(
            prev.repo.clone(),
            prev.card,
            None,
            StartOpts {
                allow_api_key,
                handoff_from: Some(prev.id.clone()),
                round: prev.round,
                ..Default::default()
            },
        )?;
        self.update_disk(id, |m| m.next = None);
        Ok(next)
    }
}
