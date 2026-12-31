//! What the bot tells you without being asked: a run's question or permission the moment it
//! waits on you, a run that starts or ends, a card that blocks or lands. Each question and
//! permission message is settled in place (its buttons become how it ended) when it is answered,
//! here or on the Mac. It looks every few seconds, as the app does.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use pit_core::batch::{Act, What};
use pit_core::cards::{self, CardState};
use pit_core::runs::RunState;

use super::actions::{self, Action, Ctx, Prompt};
use super::api::Api;
use super::view::{self, button, esc, keyboard, styled};
use super::{Telegram, To};
use crate::supervisor::Supervisor;

const EVERY: Duration = Duration::from_secs(4);

type QKey = (PathBuf, u32, u32);
type AKey = (String, String);

#[derive(Default)]
pub struct Watch {
    /// The first look only learns what is there: what already waited is not news, except what
    /// a live run waits on now.
    seeded: bool,
    known_q: HashSet<QKey>,
    /// Messages showing an open question, to settle when it is answered.
    questions: HashMap<QKey, Vec<i64>>,
    known_a: HashSet<AKey>,
    approvals: HashMap<AKey, Vec<i64>>,
    runs: HashMap<String, RunState>,
    cards: HashMap<(PathBuf, u32), CardState>,
    /// The last thing a Run all said that was passed on.
    batch: u64,
}

impl Watch {
    pub fn sent_question(&mut self, root: &Path, card: u32, q: u32, msg: i64) {
        let k = (root.to_owned(), card, q);
        self.known_q.insert(k.clone());
        self.questions.entry(k).or_default().push(msg);
    }

    /// The messages that showed the question, now that it is answered.
    pub fn settle_question(&mut self, root: &Path, card: u32, q: u32) -> Vec<i64> {
        self.questions.remove(&(root.to_owned(), card, q)).unwrap_or_default()
    }

    pub fn sent_approval(&mut self, run: &str, id: &str, msg: i64) {
        let k = (run.to_owned(), id.to_owned());
        self.known_a.insert(k.clone());
        self.approvals.entry(k).or_default().push(msg);
    }

    pub fn settle_approval(&mut self, run: &str, id: &str) -> Vec<i64> {
        self.approvals.remove(&(run.to_owned(), id.to_owned())).unwrap_or_default()
    }
}

pub async fn run(tg: Arc<Telegram>, sup: Arc<Supervisor>) {
    loop {
        tokio::time::sleep(EVERY).await;
        if tg.closed.load(Ordering::SeqCst) {
            return;
        }
        let cfg = tg.config();
        let (Some(token), Some(chat), true) = (cfg.token(), cfg.chat, cfg.enabled) else { continue };
        if !tg.inner().online {
            continue;
        }
        let api = Api::new(token);
        let ctx = Ctx { tg: &tg, sup: &sup, api: &api, to: To { chat, thread: None }, l: tg.lang() };
        tick(&ctx).await;
    }
}

async fn tick(ctx: &Ctx<'_>) {
    let l = ctx.l;
    let seeded = ctx.tg.inner().watch.seeded;
    let all_runs = ctx.sup.list(None).unwrap_or_default();
    let live: HashSet<&str> = all_runs.iter().filter(|m| m.state.is_live()).map(|m| m.id.as_str()).collect();

    // Permissions a run waits on.
    let approvals = ctx.sup.approvals();
    let current: HashSet<AKey> = approvals.iter().map(|(m, a)| (m.id.clone(), a.id.clone())).collect();
    let fresh: Vec<_> = {
        let w = &ctx.tg.inner().watch;
        approvals.iter().filter(|(m, a)| !w.known_a.contains(&(m.id.clone(), a.id.clone()))).cloned().collect()
    };
    for (meta, a) in &fresh {
        ctx.tg.inner().watch.known_a.insert((meta.id.clone(), a.id.clone()));
        actions::send_approval(ctx, meta, a, true).await;
    }
    let gone: Vec<Vec<i64>> = {
        let w = &mut ctx.tg.inner().watch;
        let keys: Vec<AKey> = w.approvals.keys().filter(|k| !current.contains(*k)).cloned().collect();
        keys.iter().filter_map(|k| w.approvals.remove(k)).collect()
    };
    for msgs in gone {
        let keys = keyboard(vec![vec![view::settled(&view::decision_label(l, ""))]]);
        for m in msgs {
            ctx.edit_keys(m, &keys).await;
        }
    }

    // Questions on the boards, and the cards' moves.
    let wait = u64::from(ctx.sup.presence.config().wait_minutes) * 60;
    let mut ended_cards: HashSet<(PathBuf, u32)> = HashSet::new();
    let mut seen_q: HashSet<QKey> = HashSet::new();

    // Runs that started or ended.
    for m in &all_runs {
        let prev = ctx.tg.inner().watch.runs.insert(m.id.clone(), m.state);
        if !seeded {
            continue;
        }
        let t = |a: Action| ctx.token(a);
        match prev {
            None if m.state.is_live() => {
                let html = format!(
                    "▶ <b>{}</b> · {} · <b>#{}</b> {}",
                    l.t("Run started", "Run iniciada"),
                    esc(&view::repo_name(&m.repo)),
                    m.card,
                    esc(&view::clip(&m.card_title, 70))
                );
                let keys = keyboard(vec![vec![
                    styled(l.t("⏹ Stop", "⏹ Parar"), &t(Action::Stop { run: m.id.clone(), sure: false }), "danger"),
                    button(l.t("💬 Message", "💬 Mensagem"), &t(Action::Say { run: m.id.clone() })),
                    button(l.t("🗂 Task", "🗂 Tarefa"), &t(Action::Card { root: m.repo.clone(), card: m.card })),
                ]]);
                if let Some(id) = ctx.send_repo(&m.repo, &html, Some(&keys), true).await {
                    ctx.remember(id, Prompt::Say { run: m.id.clone() });
                }
            }
            Some(p) if p.is_live() && !m.state.is_live() => {
                ended_cards.extend(m.cards().map(|c| (m.repo.clone(), c)));
                let card = ctx.sup.repo(&m.repo).and_then(|r| cards::get(&r, m.card)).ok();
                let mut html = view::run_ended(l, m);
                if let Some(c) = &card {
                    html.push_str(&format!("\n\n{} {}", view::state_icon(c.state), view::state_name(l, c.state)));
                }
                let keys = card.as_ref().map(|c| actions::card_keys(ctx, &m.repo, c, Some(m)));
                let quiet = m.state == RunState::Stopped;
                ctx.send_repo(&m.repo, &html, keys.as_ref(), quiet).await;
            }
            _ => {}
        }
    }

    // A Run all that ended, or waits for a yes to the paid key; its runs speak for themselves.
    let from = ctx.tg.inner().watch.batch;
    let said = ctx.sup.batches_view(from);
    ctx.tg.inner().watch.batch = said.seq;
    for t in said.told.iter().filter(|_| seeded) {
        let (html, keys) = match &t.what {
            What::Done { cards, into, cost_usd, .. } => {
                let into = into.as_deref().map(|b| format!(" → <code>{}</code>", esc(b))).unwrap_or_default();
                (format!("🏁 <b>{}</b> · {}\n{cards} {}{into}\n{} ${cost_usd:.2}", l.t("Run all is done", "Run all terminou"), esc(&t.name), l.t("task(s) in this round", "tarefa(s) nesta rodada"), l.t("The delivery so far:", "A entrega até aqui:")), None)
            }
            What::NeedsKey { cards, why } => {
                let list = cards.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(", ");
                let yes = ctx.token(Action::Batch { root: t.repo.clone(), act: Act::AllowKey { cards: cards.clone() } });
                (
                    format!("💳 <b>{}</b> · {}\n{list}\n{} {}", l.t("Only the API key can take these now", "Só a chave de API pode pegar estes agora"), esc(&t.name), esc(why), l.t("It is paid per token.", "É pago por token.")),
                    Some(keyboard(vec![vec![button(l.t("Use the API key", "Usar a chave de API"), &yes)]])),
                )
            }
            _ => continue,
        };
        ctx.send_repo(&t.repo, &html, keys.as_ref(), false).await;
    }

    for root in ctx.tg.repos() {
        let Ok((list, _)) = ctx.sup.repo(&root).and_then(|r| cards::list(&r)) else { continue };
        for c in &list {
            for q in &c.questions {
                let k: QKey = (root.clone(), c.id, q.id);
                seen_q.insert(k.clone());
                match &q.answer {
                    None => {
                        let known = ctx.tg.inner().watch.known_q.contains(&k);
                        if known {
                            continue;
                        }
                        ctx.tg.inner().watch.known_q.insert(k);
                        let waiting = q.run.as_deref().is_some_and(|r| live.contains(r));
                        if seeded || waiting {
                            let until = waiting.then(|| pit_core::time::now_secs() + wait);
                            actions::send_question(ctx, &root, c, q, until, true).await;
                        }
                    }
                    Some(a) => {
                        let msgs = ctx.tg.inner().watch.settle_question(&root, c.id, q.id);
                        let keys = view::question_settled(l, a, q.auto, false);
                        for m in msgs {
                            ctx.edit_keys(m, &keys).await;
                        }
                    }
                }
            }
            let prev = ctx.tg.inner().watch.cards.insert((root.clone(), c.id), c.state);
            if !seeded || prev.is_none() || prev == Some(c.state) || ended_cards.contains(&(root.clone(), c.id)) {
                continue;
            }
            let (headline, quiet) = match c.state {
                CardState::Blocked => (l.t("Blocked", "Bloqueado"), false),
                CardState::Review => (l.t("Ready for your review", "Pronto para sua revisão"), false),
                CardState::InDev => (l.t("Landed in dev", "Entrou em dev"), true),
                CardState::Done => (l.t("Done", "Concluído"), true),
                _ => continue,
            };
            let html = format!("{} <b>{headline}</b> · {}\n{}", view::state_icon(c.state), esc(&view::repo_name(&root)), view::card_line(c));
            let keys = actions::card_keys(ctx, &root, c, None);
            ctx.send_repo(&root, &html, Some(&keys), quiet).await;
        }
    }

    // Questions whose card is gone.
    let vanished: Vec<Vec<i64>> = {
        let w = &mut ctx.tg.inner().watch;
        let keys: Vec<QKey> = w.questions.keys().filter(|k| !seen_q.contains(*k)).cloned().collect();
        keys.iter().filter_map(|k| w.questions.remove(k)).collect()
    };
    for msgs in vanished {
        for m in msgs {
            ctx.edit_keys(m, &serde_json::json!({ "inline_keyboard": [] })).await;
        }
    }

    ctx.tg.inner().watch.seeded = true;
}
