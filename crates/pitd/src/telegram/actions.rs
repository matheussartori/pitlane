//! What you do through the bot: commands, buttons and replies, each turned into the same request
//! the app would send. Buttons carry a short token; what it does stays here, in memory, so a
//! button can never be forged into something it was not, and an old one after a restart only
//! says it expired.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use pit_core::cards::{self, Card, CardState, MoveTo, NewCard, Question, Unblock};
use pit_core::protocol::{ReviewAction, Request, StartArgs};
use pit_core::runs::{Decision, RunMeta};
use serde_json::{Value, json};

use super::api::{Api, CallError};
use super::view::{self, L, button, esc, keyboard, styled};
use super::{Telegram, To, send_images, send_raw};
use crate::presence::Mode;
use crate::supervisor::Supervisor;

/// Buttons remembered at most: older ones say they expired.
const KEEP: usize = 4000;

#[derive(Debug, Clone)]
pub enum Action {
    Answer { root: PathBuf, card: u32, q: u32, option: Option<usize> },
    Decide { run: String, approval: String, decision: Decision },
    Card { root: PathBuf, card: u32 },
    Questions { root: PathBuf, card: u32 },
    Board { root: PathBuf },
    Column { root: PathBuf, state: CardState },
    PickRepo { then: Then },
    Start { root: PathBuf, card: u32 },
    Move { root: PathBuf, card: u32, to: MoveTo },
    Stop { run: String, sure: bool },
    Say { run: String },
    Review { root: PathBuf, card: u32, action: ReviewAction, sure: bool },
    Changes { root: PathBuf, card: u32 },
    Unblock { root: PathBuf, card: u32, action: Unblock },
    AddCard { root: PathBuf, text: String },
    Assist { root: PathBuf, text: String },
    NewCard { root: PathBuf },
    RunAll { root: PathBuf },
    /// `root`: whose Run all; `act`: what to do with it.
    Batch { root: PathBuf, act: pit_core::batch::Act },
    Presence { mode: Option<Mode> },
    PresenceView,
    Inbox,
    Runs,
    Dismiss,
}

/// What a repository picked is for.
#[derive(Debug, Clone, Copy)]
pub enum Then {
    Board,
    NewCard,
    RunAll,
}

/// A message that waits for your reply, and what the reply is.
#[derive(Debug, Clone)]
pub enum Prompt {
    Answer { root: PathBuf, card: u32, q: u32 },
    Say { run: String },
    Changes { root: PathBuf, card: u32 },
    NewCard { root: PathBuf },
}

pub struct Table {
    /// Random per daemon: a button from before a restart never matches a new one.
    epoch: String,
    next: u64,
    map: HashMap<u64, Action>,
    order: VecDeque<u64>,
}

impl Default for Table {
    fn default() -> Self {
        let epoch = uuid::Uuid::new_v4().simple().to_string()[..6].to_owned();
        Self { epoch, next: 0, map: HashMap::new(), order: VecDeque::new() }
    }
}

impl Table {
    fn put(&mut self, a: Action) -> String {
        self.next += 1;
        self.map.insert(self.next, a);
        self.order.push_back(self.next);
        while self.order.len() > KEEP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        format!("{}:{}", self.epoch, self.next)
    }

    fn get(&self, token: &str) -> Option<Action> {
        let (epoch, n) = token.split_once(':')?;
        if epoch != self.epoch {
            return None;
        }
        self.map.get(&n.parse().ok()?).cloned()
    }
}

pub struct Ctx<'a> {
    pub tg: &'a Telegram,
    pub sup: &'a Arc<Supervisor>,
    pub api: &'a Api,
    pub to: To,
    pub l: L,
}

impl Ctx<'_> {
    pub fn token(&self, a: Action) -> String {
        self.tg.inner().actions.put(a)
    }

    pub async fn send(&self, html: &str, keys: Option<&Value>) -> Option<i64> {
        self.send_to(self.to, html, keys, false).await
    }

    /// Sends to `to`; a topic Telegram no longer has is forgotten and the chat itself used.
    pub async fn send_to(&self, to: To, html: &str, keys: Option<&Value>, quiet: bool) -> Option<i64> {
        match send_raw(self.api, to, html, keys, quiet).await {
            Ok(id) => Some(id),
            Err(CallError::Refused { description, .. }) if to.thread.is_some() && description.contains("thread") => {
                self.tg.forget_topic(to.thread.unwrap_or_default());
                send_raw(self.api, To { thread: None, ..to }, html, keys, quiet).await.map_err(|e| eprintln!("pitd: telegram: {e}")).ok()
            }
            Err(e) => {
                eprintln!("pitd: telegram: {e}");
                None
            }
        }
    }

    /// Sends to the topic of `root`.
    pub async fn send_repo(&self, root: &Path, html: &str, keys: Option<&Value>, quiet: bool) -> Option<i64> {
        let thread = self.tg.topic(self.api, self.to.chat, root).await;
        self.send_to(To { chat: self.to.chat, thread }, html, keys, quiet).await
    }

    pub async fn edit(&self, msg: i64, html: &str, keys: Option<&Value>) {
        let mut body = json!({ "chat_id": self.to.chat, "message_id": msg, "text": html, "parse_mode": "HTML", "link_preview_options": { "is_disabled": true } });
        if let Some(k) = keys {
            body["reply_markup"] = k.clone();
        }
        quiet_edit(self.api.call("editMessageText", &body).await);
    }

    pub async fn edit_keys(&self, msg: i64, keys: &Value) {
        quiet_edit(self.api.call("editMessageReplyMarkup", &json!({ "chat_id": self.to.chat, "message_id": msg, "reply_markup": keys })).await);
    }

    async fn toast(&self, id: &str, text: &str, alert: bool) {
        let _ = self.api.call("answerCallbackQuery", &json!({ "callback_query_id": id, "text": view::clip(text, 190), "show_alert": alert })).await;
    }

    /// Asks for a reply: the phone opens its keyboard on it, and the reply goes to `p`.
    async fn prompt(&self, html: &str, placeholder: &str, p: Prompt) {
        let keys = json!({ "force_reply": true, "input_field_placeholder": view::clip(placeholder, 60) });
        if let Some(id) = self.send(html, Some(&keys)).await {
            self.remember(id, p);
        }
    }

    /// A reply to message `id` goes to `p`.
    pub fn remember(&self, id: i64, p: Prompt) {
        let mut inner = self.tg.inner();
        if inner.prompts.len() > KEEP {
            inner.prompts.clear();
        }
        inner.prompts.insert(id, p);
    }

    async fn request(&self, req: Request) -> Result<Value> {
        crate::handle(self.sup, req).await
    }

    fn repo(&self, root: &Path) -> Result<pit_core::Repo> {
        self.sup.repo(root)
    }

    /// The repository this chat's topic is about, if it is one.
    fn topic_repo(&self) -> Option<PathBuf> {
        let t = self.to.thread?;
        super::config::TelegramConfig::load(&self.tg.home).topics.into_iter().find(|(_, id)| *id == t).map(|(p, _)| PathBuf::from(p))
    }

    /// The repository meant: the topic's, or the only one open.
    fn one_repo(&self) -> Option<PathBuf> {
        self.topic_repo().or_else(|| {
            let all = self.tg.repos();
            (all.len() == 1).then(|| all[0].clone())
        })
    }
}

/// An edit that changes nothing, or of a message gone, is not worth a word.
fn quiet_edit(r: Result<Value, CallError>) {
    if let Err(e) = r {
        let s = e.to_string();
        if !s.contains("not modified") && !s.contains("not found") {
            eprintln!("pitd: telegram: {s}");
        }
    }
}

// ---- What arrives -------------------------------------------------------------------------

pub async fn on_message(ctx: &Ctx<'_>, m: &Value, text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    if let Some(to) = m.pointer("/reply_to_message/message_id").and_then(Value::as_i64) {
        let p = ctx.tg.inner().prompts.get(&to).cloned();
        if let Some(p) = p {
            return replied(ctx, p, text).await;
        }
    }
    if let Some(cmd) = text.strip_prefix('/') {
        let (name, rest) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
        let name = name.split('@').next().unwrap_or_default().to_ascii_lowercase();
        return command(ctx, &name, rest.trim()).await;
    }
    offer_card(ctx, text).await;
    Ok(())
}

async fn command(ctx: &Ctx<'_>, name: &str, rest: &str) -> Result<()> {
    let l = ctx.l;
    match name {
        "status" | "start" => status(ctx).await,
        "questions" | "inbox" => inbox(ctx).await,
        "runs" => runs(ctx).await,
        "presence" => presence(ctx).await,
        "runall" => match ctx.one_repo() {
            Some(root) => run_all(ctx, &root).await?,
            None => pick_repo(ctx, Then::RunAll).await,
        },
        "tasks" | "cards" | "board" => match ctx.one_repo() {
            Some(root) => board(ctx, &root, None).await,
            None => pick_repo(ctx, Then::Board).await,
        },
        "new" if !rest.is_empty() => offer_card(ctx, rest).await,
        "new" => match ctx.one_repo() {
            Some(root) => new_card_prompt(ctx, &root).await,
            None => pick_repo(ctx, Then::NewCard).await,
        },
        _ => {
            let t = l.t(
                "/status what runs and what waits on you\n/questions questions and permissions\n/tasks your tasks\n/runs live runs\n/runall work the queue, or see how it goes\n/new a task (or just write it)\n/presence Here or Away",
                "/status o que roda e o que espera você\n/questions perguntas e permissões\n/tasks suas tarefas\n/runs runs ativas\n/runall trabalhar a fila, ou ver como vai\n/new uma tarefa (ou só escreva)\n/presence Here ou Away",
            );
            ctx.send(t, None).await;
        }
    }
    Ok(())
}

pub async fn on_button(ctx: &Ctx<'_>, q: &Value) -> Result<()> {
    let id = q.get("id").and_then(Value::as_str).unwrap_or_default();
    let msg = q.pointer("/message/message_id").and_then(Value::as_i64).unwrap_or(0);
    let data = q.get("data").and_then(Value::as_str).unwrap_or_default();
    let l = ctx.l;
    let Some(action) = ctx.tg.inner().actions.get(data) else {
        ctx.toast(id, l.t("This button expired (Pitlane restarted). /questions shows what still waits.", "Este botão expirou (o Pitlane reiniciou). /questions mostra o que ainda espera."), true).await;
        return Ok(());
    };
    match pressed(ctx, msg, action).await {
        Ok(Some(said)) => ctx.toast(id, &said, false).await,
        Ok(None) => ctx.toast(id, "", false).await,
        Err(e) => ctx.toast(id, &format!("{e:#}"), true).await,
    }
    Ok(())
}

/// A button pressed on message `msg`; answers what to flash on the phone.
async fn pressed(ctx: &Ctx<'_>, msg: i64, a: Action) -> Result<Option<String>> {
    let l = ctx.l;
    match a {
        Action::Answer { root, card, q, option: Some(i) } => {
            let c = cards::get(&ctx.repo(&root)?, card)?;
            let question = c.questions.iter().find(|x| x.id == q).context("that question is gone")?;
            let text = question.options.get(i).context("that option is gone")?.trim().to_owned();
            answer(ctx, &root, card, q, &text).await.map(Some)
        }
        Action::Answer { root, card, q, option: None } => {
            let c = cards::get(&ctx.repo(&root)?, card)?;
            let question = c.questions.iter().find(|x| x.id == q).context("that question is gone")?;
            let html = format!("✍️ <b>{}</b>\n{}", l.t("Your answer to:", "Sua resposta para:"), esc(question.text.trim()));
            ctx.prompt(&html, l.t("Your answer", "Sua resposta"), Prompt::Answer { root, card, q }).await;
            Ok(None)
        }
        Action::Decide { run, approval, decision } => {
            let d = serde_json::to_value(decision)?.as_str().unwrap_or_default().to_owned();
            ctx.request(Request::Decide { run: run.clone(), approval: Some(approval.clone()), decision, message: None }).await?;
            let label = view::decision_label(l, &d);
            let shown = ctx.tg.inner().watch.settle_approval(&run, &approval);
            for m in shown.into_iter().chain([msg]) {
                ctx.edit_keys(m, &keyboard(vec![vec![view::settled(&label)]])).await;
            }
            Ok(Some(label))
        }
        Action::Card { root, card } => {
            card_view(ctx, &root, card, Some(msg)).await?;
            Ok(None)
        }
        Action::Questions { root, card } => {
            let c = cards::get(&ctx.repo(&root)?, card)?;
            for q in c.questions.iter().filter(|q| q.answer.is_none()) {
                send_question(ctx, &root, &c, q, None, false).await;
            }
            Ok(None)
        }
        Action::RunAll { root } => {
            run_all(ctx, &root).await?;
            Ok(None)
        }
        Action::Batch { root, act } => {
            ctx.request(Request::Batch { repo: root, act }).await?;
            ctx.edit_keys(msg, &keyboard(vec![vec![view::settled("✓")]])).await;
            Ok(Some("✓".into()))
        }
        Action::Board { root } => {
            board(ctx, &root, Some(msg)).await;
            Ok(None)
        }
        Action::Column { root, state } => {
            column(ctx, &root, state, msg).await?;
            Ok(None)
        }
        Action::PickRepo { then } => {
            pick_repo(ctx, then).await;
            Ok(None)
        }
        Action::Start { root, card } => {
            let r = ctx.request(Request::Start(StartArgs { repo: root.clone(), card, ..Default::default() })).await?;
            let run = r.get("run").and_then(Value::as_str).unwrap_or_default().to_owned();
            card_view(ctx, &root, card, Some(msg)).await?;
            Ok(Some(format!("▶ {} {run}", l.t("Started", "Iniciada"))))
        }
        Action::Move { root, card, to } => {
            ctx.request(Request::Move { repo: root.clone(), card, to, reason: None }).await?;
            card_view(ctx, &root, card, Some(msg)).await?;
            Ok(Some(match to {
                MoveTo::Queue => l.t("⏭ In Run all's queue", "⏭ Na fila do Run all").into(),
                _ => l.t("↩ Back in the backlog", "↩ De volta ao backlog").into(),
            }))
        }
        Action::Stop { run, sure: false } => {
            let m = ctx.sup.get(&run)?;
            let html = format!("⏹ {} <b>#{}</b> {}?", l.t("Stop the run of", "Parar a run da"), m.card, esc(&m.card_title));
            let keys = keyboard(vec![vec![
                styled(l.t("⏹ Stop it", "⏹ Parar"), &ctx.token(Action::Stop { run, sure: true }), "danger"),
                button(l.t("Cancel", "Cancelar"), &ctx.token(Action::Dismiss)),
            ]]);
            ctx.send(&html, Some(&keys)).await;
            Ok(None)
        }
        Action::Stop { run, sure: true } => {
            ctx.request(Request::Stop { run }).await?;
            let html = format!("⏹ {}", l.t("Stopping. Its task keeps what it did.", "Parando. A tarefa guarda o que ela fez."));
            ctx.edit(msg, &html, None).await;
            Ok(None)
        }
        Action::Say { run } => {
            let m = ctx.sup.get(&run)?;
            let html = format!("💬 {} <b>#{}</b> {}", l.t("Message to the run of", "Mensagem para a run da"), m.card, esc(&m.card_title));
            ctx.prompt(&html, l.t("What to tell it", "O que dizer"), Prompt::Say { run }).await;
            Ok(None)
        }
        Action::Review { root, card, action, sure: false } => {
            let c = cards::get(&ctx.repo(&root)?, card)?;
            let (what, style) = match action {
                ReviewAction::Approve => (l.t("Approve and send it to integration (dev)", "Aprovar e mandar para integração (dev)"), "success"),
                _ => (l.t("Discard the work and send the task back to Ready (its branch stays)", "Descartar o trabalho e voltar a tarefa para Pronto (o branch fica)"), "danger"),
            };
            let html = format!("{what}: {}?", view::card_line(&c));
            let keys = keyboard(vec![vec![
                styled(l.t("Yes", "Sim"), &ctx.token(Action::Review { root, card, action, sure: true }), style),
                button(l.t("Cancel", "Cancelar"), &ctx.token(Action::Dismiss)),
            ]]);
            ctx.send(&html, Some(&keys)).await;
            Ok(None)
        }
        Action::Review { root, card, action, sure: true } => {
            ctx.request(Request::Review { repo: root, card, action, message: None }).await?;
            let html = match action {
                ReviewAction::Approve => l.t("✅ Approved: on its way to integration.", "✅ Aprovado: a caminho da integração."),
                _ => l.t("🗑 Discarded.", "🗑 Descartado."),
            };
            ctx.edit(msg, html, None).await;
            Ok(None)
        }
        Action::Changes { root, card } => {
            let c = cards::get(&ctx.repo(&root)?, card)?;
            let html = format!("✏️ {} {}", l.t("What should change in", "O que deve mudar em"), view::card_line(&c));
            ctx.prompt(&html, l.t("The changes", "As mudanças"), Prompt::Changes { root, card }).await;
            Ok(None)
        }
        Action::Unblock { root, card, action } => {
            ctx.request(Request::Unblock { repo: root.clone(), card, action }).await?;
            card_view(ctx, &root, card, Some(msg)).await?;
            Ok(Some("✓".into()))
        }
        Action::AddCard { root, text } => {
            let c = add_card(ctx, &root, &text)?;
            let html = format!("➕ {} {}", l.t("Task added:", "Tarefa criada:"), view::card_line(&c));
            ctx.edit(msg, &html, Some(&card_keys(ctx, &root, &c, None))).await;
            Ok(None)
        }
        Action::Assist { root, text } => {
            ctx.request(Request::Assist { repo: root.clone(), text }).await?;
            let html = format!("🤖 {} · {}", l.t("Claude is on it; its tasks show up in Tasks.", "O Claude está nisso; as tarefas dele aparecem em Tarefas."), esc(&view::repo_name(&root)));
            ctx.edit(msg, &html, None).await;
            Ok(None)
        }
        Action::NewCard { root } => {
            new_card_prompt(ctx, &root).await;
            Ok(None)
        }
        Action::Presence { mode } => {
            let patch = match mode {
                Some(m) => json!({ "mode": m }),
                None => json!({ "auto": true }),
            };
            ctx.request(Request::PresenceSet { config: patch }).await?;
            let (html, keys) = presence_view(ctx);
            ctx.edit(msg, &html, Some(&keys)).await;
            Ok(None)
        }
        Action::PresenceView => {
            presence(ctx).await;
            Ok(None)
        }
        Action::Inbox => {
            inbox(ctx).await;
            Ok(None)
        }
        Action::Runs => {
            runs(ctx).await;
            Ok(None)
        }
        Action::Dismiss => {
            let _ = ctx.api.call("deleteMessage", &json!({ "chat_id": ctx.to.chat, "message_id": msg })).await;
            Ok(None)
        }
    }
}

async fn replied(ctx: &Ctx<'_>, p: Prompt, text: &str) -> Result<()> {
    let l = ctx.l;
    let r: Result<String> = async {
        match p {
            Prompt::Answer { root, card, q } => answer(ctx, &root, card, q, text).await,
            Prompt::Say { run } => {
                ctx.request(Request::Say { run, text: text.to_owned() }).await?;
                Ok(l.t("💬 Sent: the run reads it after its current step.", "💬 Enviado: a run lê depois do passo atual.").into())
            }
            Prompt::Changes { root, card } => {
                ctx.request(Request::Review { repo: root, card, action: ReviewAction::Changes, message: Some(text.to_owned()) }).await?;
                Ok(l.t("✏️ Sent back with your changes: the run picks them up.", "✏️ Devolvido com as mudanças: a run continua com elas.").into())
            }
            Prompt::NewCard { root } => {
                let c = add_card(ctx, &root, text)?;
                Ok(format!("➕ {} {}", l.t("Task added:", "Tarefa criada:"), view::card_line(&c)))
            }
        }
    }
    .await;
    let html = match r {
        Ok(s) => s,
        Err(e) => format!("⚠️ {}", esc(&format!("{e:#}"))),
    };
    ctx.send(&html, None).await;
    Ok(())
}

// ---- Doing it -----------------------------------------------------------------------------

/// Answers a card's question as the Inbox does, and frees the card when that was its last one.
async fn answer(ctx: &Ctx<'_>, root: &Path, card: u32, q: u32, text: &str) -> Result<String> {
    let l = ctx.l;
    let repo = ctx.repo(root)?;
    let c = cards::get(&repo, card)?;
    let question = c.questions.iter().find(|x| x.id == q).context("that question is gone")?;
    if let Some(a) = &question.answer {
        bail!("{} {a}", l.t("Already answered:", "Já respondida:"));
    }
    let done = cards::answer(&repo, card, q, text)?;
    if cards::wants_recheck(&done.card) {
        let _ = ctx.request(Request::Recheck { repo: root.to_owned(), card }).await;
    }
    let keys = view::question_settled(l, text, false, true);
    let shown = ctx.tg.inner().watch.settle_question(root, card, q);
    for m in shown {
        ctx.edit_keys(m, &keys).await;
    }
    Ok(format!("✅ {}", view::clip(text, 150)))
}

/// A card from what you wrote: the first line its title, the rest its description. Claude then
/// writes its summary, as for a card added in the app.
fn add_card(ctx: &Ctx<'_>, root: &Path, text: &str) -> Result<Card> {
    let text = text.trim();
    let (title, body) = text.split_once('\n').map(|(t, b)| (t.trim(), b.trim())).unwrap_or((text, ""));
    if title.is_empty() {
        bail!("{}", ctx.l.t("Write the task's title.", "Escreva o título da tarefa."));
    }
    let repo = ctx.repo(root)?;
    let c = cards::add(&repo, NewCard { title: title.to_owned(), body: body.to_owned(), ..Default::default() })?;
    let (sup, root, id) = (Arc::clone(ctx.sup), root.to_owned(), c.id);
    tokio::spawn(async move {
        if let Err(e) = crate::handle(&sup, Request::Describe { repo: root, card: id, title: true }).await {
            eprintln!("pitd: telegram: no summary for card #{id}: {e:#}");
        }
    });
    Ok(c)
}

// ---- Views --------------------------------------------------------------------------------

/// Sends a question with its buttons; replying to it answers it too. `waits`: until when the run
/// waits (unix seconds). Registers it with the watch, which settles it when it is answered elsewhere.
pub async fn send_question(ctx: &Ctx<'_>, root: &Path, c: &Card, q: &Question, waits: Option<u64>, in_topic: bool) -> Option<i64> {
    let html = view::question(ctx.l, root, c, q, waits);
    let keys = view::question_keys(ctx.l, q, |i| ctx.token(Action::Answer { root: root.to_owned(), card: c.id, q: q.id, option: i }));
    let to = if in_topic { To { chat: ctx.to.chat, thread: ctx.tg.topic(ctx.api, ctx.to.chat, root).await } } else { ctx.to };
    // What it asks you to look at goes first, so the question and its buttons come last.
    let shown: Vec<PathBuf> = match ctx.repo(root) {
        Ok(r) if !q.images.is_empty() => {
            let dir = cards::question_images_dir(&r, c.id);
            q.images.iter().filter(|f| pit_core::is_plain_name(f)).map(|f| dir.join(f)).filter(|p| p.is_file()).collect()
        }
        _ => Vec::new(),
    };
    if !shown.is_empty() {
        let files: Vec<&Path> = shown.iter().map(PathBuf::as_path).collect();
        if let Err(e) = send_images(ctx.api, to, &files).await {
            eprintln!("pitd: telegram: the question's images: {e}");
        }
    }
    let id = ctx.send_to(to, &html, Some(&keys), false).await?;
    ctx.remember(id, Prompt::Answer { root: root.to_owned(), card: c.id, q: q.id });
    ctx.tg.inner().watch.sent_question(root, c.id, q.id, id);
    Some(id)
}

pub async fn send_approval(ctx: &Ctx<'_>, meta: &RunMeta, a: &pit_core::runs::Approval, in_topic: bool) -> Option<i64> {
    let html = view::approval(ctx.l, meta, a);
    let keys = view::approval_keys(ctx.l, |d| {
        let decision = match d {
            "once" => Decision::Once,
            "run" => Decision::Run,
            "always" => Decision::Always,
            _ => Decision::Deny,
        };
        ctx.token(Action::Decide { run: meta.id.clone(), approval: a.id.clone(), decision })
    });
    let id = if in_topic { ctx.send_repo(&meta.repo, &html, Some(&keys), false).await } else { ctx.send(&html, Some(&keys)).await }?;
    ctx.tg.inner().watch.sent_approval(&meta.id, &a.id, id);
    Some(id)
}

/// The buttons a card's state allows.
pub fn card_keys(ctx: &Ctx<'_>, root: &Path, c: &Card, run: Option<&RunMeta>) -> Value {
    let l = ctx.l;
    let r = root.to_owned();
    let id = c.id;
    let t = |a: Action| ctx.token(a);
    let mut rows: Vec<Vec<Value>> = Vec::new();
    match c.state {
        CardState::Inbox | CardState::Ready | CardState::Queued => {
            let mut row = vec![styled(l.t("▶ Run now", "▶ Rodar agora"), &t(Action::Start { root: r.clone(), card: id }), "success")];
            if c.state == CardState::Queued {
                row.push(button(l.t("↩ Backlog", "↩ Backlog"), &t(Action::Move { root: r.clone(), card: id, to: MoveTo::Backlog })));
            } else {
                row.push(button(l.t("⏭ Run all's queue", "⏭ Fila do Run all"), &t(Action::Move { root: r.clone(), card: id, to: MoveTo::Queue })));
            }
            rows.push(row);
        }
        CardState::Running | CardState::Verifying => {
            if let Some(run) = run.filter(|m| m.state.is_live()) {
                rows.push(vec![
                    styled(l.t("⏹ Stop", "⏹ Parar"), &t(Action::Stop { run: run.id.clone(), sure: false }), "danger"),
                    button(l.t("💬 Message", "💬 Mensagem"), &t(Action::Say { run: run.id.clone() })),
                ]);
            }
        }
        CardState::Review => {
            rows.push(vec![styled(l.t("✅ Approve → dev", "✅ Aprovar → dev"), &t(Action::Review { root: r.clone(), card: id, action: ReviewAction::Approve, sure: false }), "success")]);
            rows.push(vec![
                button(l.t("✏️ Changes", "✏️ Mudanças"), &t(Action::Changes { root: r.clone(), card: id })),
                styled(l.t("🗑 Discard", "🗑 Descartar"), &t(Action::Review { root: r.clone(), card: id, action: ReviewAction::Discard, sure: false }), "danger"),
            ]);
        }
        CardState::Blocked => {
            rows.push(vec![
                styled(l.t("🔁 Try again", "🔁 Tentar de novo"), &t(Action::Unblock { root: r.clone(), card: id, action: Unblock::Retry }), "primary"),
                button(l.t("👀 To review", "👀 Para revisão"), &t(Action::Unblock { root: r.clone(), card: id, action: Unblock::Review })),
                button(l.t("↩ Backlog", "↩ Backlog"), &t(Action::Unblock { root: r.clone(), card: id, action: Unblock::Backlog })),
            ]);
        }
        CardState::InDev | CardState::Done => {}
    }
    let open = c.questions.iter().filter(|q| q.answer.is_none()).count();
    if open > 0 {
        rows.push(vec![styled(&format!("❓ {} ({open})", l.t("Answer", "Responder")), &t(Action::Questions { root: r.clone(), card: id }), "primary")]);
    }
    rows.push(vec![button(l.t("🔄 Refresh", "🔄 Atualizar"), &t(Action::Card { root: r.clone(), card: id })), button(l.t("🗂 Tasks", "🗂 Tarefas"), &t(Action::Board { root: r }))]);
    keyboard(rows)
}

fn latest_run(ctx: &Ctx<'_>, root: &Path, card: u32) -> Option<RunMeta> {
    ctx.sup.list(Some(root)).ok()?.into_iter().filter(|m| m.works(card)).max_by_key(|m| (m.started_at, m.round))
}

/// A card in full; edits message `msg` when given.
async fn card_view(ctx: &Ctx<'_>, root: &Path, card: u32, msg: Option<i64>) -> Result<()> {
    let c = cards::get(&ctx.repo(root)?, card)?;
    let run = latest_run(ctx, root, card);
    let html = view::card(ctx.l, root, &c, run.as_ref());
    let keys = card_keys(ctx, root, &c, run.as_ref());
    match msg {
        Some(m) => ctx.edit(m, &html, Some(&keys)).await,
        None => {
            ctx.send(&html, Some(&keys)).await;
        }
    }
    Ok(())
}

const COLUMNS: [CardState; 9] = [
    CardState::Blocked,
    CardState::Review,
    CardState::Running,
    CardState::Verifying,
    CardState::Queued,
    CardState::Ready,
    CardState::Inbox,
    CardState::InDev,
    CardState::Done,
];

/// A repository's board: how many cards in each column, a button for each.
async fn board(ctx: &Ctx<'_>, root: &Path, msg: Option<i64>) {
    let l = ctx.l;
    let (html, keys) = match ctx.repo(root).and_then(|r| cards::list(&r)) {
        Ok((all, _)) => {
            let mut html = format!("🗂 <b>{}</b>", esc(&view::repo_name(root)));
            let mut rows = Vec::new();
            for s in COLUMNS {
                let n = all.iter().filter(|c| c.state == s).count();
                if n == 0 {
                    continue;
                }
                html.push_str(&format!("\n{} {} · {n}", view::state_icon(s), view::state_name(l, s)));
                if s != CardState::Done {
                    rows.push(button(&format!("{} {} ({n})", view::state_icon(s), view::state_name(l, s)), &ctx.token(Action::Column { root: root.to_owned(), state: s })));
                }
            }
            let mut rows: Vec<Vec<Value>> = rows.chunks(2).map(|c| c.to_vec()).collect();
            rows.push(vec![button(l.t("➕ New task", "➕ Nova tarefa"), &ctx.token(Action::NewCard { root: root.to_owned() }))]);
            (html, keyboard(rows))
        }
        Err(e) => (format!("⚠️ {}", esc(&format!("{e:#}"))), keyboard(vec![])),
    };
    match msg {
        Some(m) => ctx.edit(m, &html, Some(&keys)).await,
        None => {
            ctx.send(&html, Some(&keys)).await;
        }
    }
}

/// One column's cards, a button each (the newest 30).
async fn column(ctx: &Ctx<'_>, root: &Path, state: CardState, msg: i64) -> Result<()> {
    let l = ctx.l;
    let (all, _) = cards::list(&ctx.repo(root)?)?;
    let mut list: Vec<&Card> = all.iter().filter(|c| c.state == state).collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.id));
    let html = format!("{} <b>{}</b> · {} · {}", view::state_icon(state), view::state_name(l, state), esc(&view::repo_name(root)), list.len());
    let mut rows: Vec<Vec<Value>> = list.iter().take(30).map(|c| vec![button(&view::clip(&format!("#{} {}", c.id, c.title), 60), &ctx.token(Action::Card { root: root.to_owned(), card: c.id }))]).collect();
    rows.push(vec![button(l.t("← Tasks", "← Tarefas"), &ctx.token(Action::Board { root: root.to_owned() }))]);
    ctx.edit(msg, &html, Some(&keyboard(rows))).await;
    Ok(())
}

/// Where Run all is in a repository, with what can be done now. From the phone it goes on into the
/// delivery already open; with none, a lane per card through the repository's flow.
async fn run_all(ctx: &Ctx<'_>, root: &Path) -> Result<()> {
    use pit_core::batch::Act;
    let l = ctx.l;
    let r = ctx.repo(root)?;
    let act = |act: Act| ctx.token(Action::Batch { root: r.root.clone(), act });
    let list = |ids: &[u32]| ids.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(", ");
    if let Some(b) = ctx.sup.batches_view(u64::MAX).batches.into_iter().find(|b| b.repo == r.root) {
        let html = format!("🏁 <b>{}</b> · {}\n{}", l.t("Run all is working", "O Run all está trabalhando"), esc(&b.name), esc(&list(&b.cards)));
        let keys = keyboard(vec![vec![styled(l.t("⏹ Stop", "⏹ Parar"), &act(Act::Stop), "danger")]]);
        ctx.send(&html, Some(&keys)).await;
        return Ok(());
    }
    let queued: Vec<u32> = cards::list(&r)?.0.iter().filter(|c| c.state == CardState::Queued).map(|c| c.id).collect();
    if queued.is_empty() {
        ctx.send(l.t("Nothing in Queued: move tasks there first.", "Nada em Queued: mova tarefas para lá primeiro."), None).await;
        return Ok(());
    }
    let mut open = pit_core::delivery::of_repo(&ctx.sup.cfg.home, &r.root).into_iter().filter(|d| d.closed_at.is_none());
    let into = open.next().filter(|_| open.next().is_none()).map(|d| d.branch);
    let place = match &into {
        Some(b) => format!("{} {b}", l.t("into", "em")),
        None => l.t("a branch per task", "um branch por tarefa").to_owned(),
    };
    let html = format!("🏁 <b>Run all</b> · {}\n{}\n{}", esc(&r.name), esc(&list(&queued)), esc(&place));
    let start = Act::Start { cards: queued, into, direct: false, instructions: String::new() };
    ctx.send(&html, Some(&keyboard(vec![vec![styled(l.t("▶ Start", "▶ Iniciar"), &act(start), "primary")]]))).await;
    Ok(())
}

async fn pick_repo(ctx: &Ctx<'_>, then: Then) {
    let l = ctx.l;
    let repos = ctx.tg.repos();
    if repos.is_empty() {
        ctx.send(l.t("No repository is open in Pitlane.", "Nenhum repositório aberto no Pitlane."), None).await;
        return;
    }
    let rows = repos
        .iter()
        .map(|r| {
            let a = match then {
                Then::Board => Action::Board { root: r.clone() },
                Then::NewCard => Action::NewCard { root: r.clone() },
                Then::RunAll => Action::RunAll { root: r.clone() },
            };
            vec![button(&format!("📋 {}", view::repo_name(r)), &ctx.token(a))]
        })
        .collect();
    ctx.send(l.t("Which repository?", "Qual repositório?"), Some(&keyboard(rows))).await;
}

async fn new_card_prompt(ctx: &Ctx<'_>, root: &Path) {
    let l = ctx.l;
    let html = format!(
        "➕ <b>{}</b> · {}\n{}",
        l.t("New task", "Nova tarefa"),
        esc(&view::repo_name(root)),
        l.t("First line: the title. Then, if you like, the description.", "Primeira linha: o título. Depois, se quiser, a descrição.")
    );
    ctx.prompt(&html, l.t("The task", "A tarefa"), Prompt::NewCard { root: root.to_owned() }).await;
}

/// Something written to the bot: a card, or the Board assistant's to turn into cards.
async fn offer_card(ctx: &Ctx<'_>, text: &str) {
    let l = ctx.l;
    let repos = match ctx.topic_repo() {
        Some(r) => vec![r],
        None => ctx.tg.repos(),
    };
    if repos.is_empty() {
        ctx.send(l.t("No repository is open in Pitlane.", "Nenhum repositório aberto no Pitlane."), None).await;
        return;
    }
    let rows = repos
        .iter()
        .map(|r| {
            let name = view::repo_name(r);
            vec![
                styled(&format!("➕ {} · {name}", l.t("Task", "Tarefa")), &ctx.token(Action::AddCard { root: r.clone(), text: text.to_owned() }), "primary"),
                button(&format!("🤖 {}", l.t("Assistant", "Assistente")), &ctx.token(Action::Assist { root: r.clone(), text: text.to_owned() })),
            ]
        })
        .chain([vec![button(l.t("Cancel", "Cancelar"), &ctx.token(Action::Dismiss))]])
        .collect();
    let html = format!(
        "{}\n{}",
        view::quote(text, false),
        l.t("➕ as a task (first line the title), or 🤖 to Claude, which splits it into tasks?", "➕ como tarefa (primeira linha é o título), ou 🤖 para o Claude, que divide em tarefas?")
    );
    ctx.send(&html, Some(&keyboard(rows))).await;
}

/// What runs and what waits on you, with the way to each.
async fn status(ctx: &Ctx<'_>) {
    let l = ctx.l;
    let live: Vec<RunMeta> = ctx.sup.list(None).unwrap_or_default().into_iter().filter(|m| m.state.is_live()).collect();
    let approvals = ctx.sup.approvals().len();
    let questions = open_questions(ctx).len();
    let mut html = format!("📊 <b>Pitlane</b>\n\n🏃 <b>{}</b> {}", live.len(), l.t("live run(s)", "run(s) ativa(s)"));
    for m in live.iter().take(10) {
        html.push_str(&format!("\n  • {} · <b>#{}</b> {}{}", esc(&view::repo_name(&m.repo)), m.card, esc(&view::clip(&m.card_title, 50)), view::run_numbers(m)));
    }
    html.push_str(&format!(
        "\n\n⏳ {}: {questions} {} · {approvals} {}",
        l.t("Waiting on you", "Esperando você"),
        l.t("question(s)", "pergunta(s)"),
        l.t("permission(s)", "permissão(ões)")
    ));
    html.push_str(&format!("\n{}", presence_line(ctx)));
    let t = |a: Action| ctx.token(a);
    let waiting = questions + approvals;
    let inbox = if waiting > 0 {
        styled(&format!("📥 {} ({waiting})", l.t("Questions", "Perguntas")), &t(Action::Inbox), "primary")
    } else {
        button(l.t("📥 Questions", "📥 Perguntas"), &t(Action::Inbox))
    };
    let keys = keyboard(vec![
        vec![inbox, button(l.t("🏃 Runs", "🏃 Runs"), &t(Action::Runs))],
        vec![button(l.t("🗂 Tasks", "🗂 Tarefas"), &t(Action::PickRepo { then: Then::Board })), button(l.t("🙋 Presence", "🙋 Presença"), &t(Action::PresenceView))],
    ]);
    ctx.send(&html, Some(&keys)).await;
}

/// Every open question on the boards: (repository, card, question).
fn open_questions(ctx: &Ctx<'_>) -> Vec<(PathBuf, Card, Question)> {
    let mut out = Vec::new();
    for root in ctx.tg.repos() {
        let Ok((all, _)) = ctx.repo(&root).and_then(|r| cards::list(&r)) else { continue };
        for c in all {
            for q in c.questions.iter().filter(|q| q.answer.is_none()) {
                out.push((root.clone(), c.clone(), q.clone()));
            }
        }
    }
    out
}

/// Everything that waits on you, one message each, with its buttons.
async fn inbox(ctx: &Ctx<'_>) {
    let l = ctx.l;
    let approvals = ctx.sup.approvals();
    let questions = open_questions(ctx);
    if approvals.is_empty() && questions.is_empty() {
        ctx.send(l.t("📥 Nothing waits on you. 🎉", "📥 Nada esperando você. 🎉"), None).await;
        return;
    }
    for (meta, a) in &approvals {
        send_approval(ctx, meta, a, false).await;
    }
    for (root, c, q) in questions.iter().take(20) {
        send_question(ctx, root, c, q, None, false).await;
    }
    if questions.len() > 20 {
        ctx.send(&format!("… {} {}", questions.len() - 20, l.t("more on the boards.", "a mais nos boards.")), None).await;
    }
}

/// The live runs, each with its stop and message buttons.
async fn runs(ctx: &Ctx<'_>) {
    let l = ctx.l;
    let live: Vec<RunMeta> = ctx.sup.list(None).unwrap_or_default().into_iter().filter(|m| m.state.is_live()).collect();
    if live.is_empty() {
        ctx.send(l.t("🏃 No run is live.", "🏃 Nenhuma run ativa."), None).await;
        return;
    }
    for m in live.iter().take(15) {
        let html = format!(
            "{} {} · <b>#{}</b> {}\n{}{}",
            view::run_icon(m.state),
            esc(&view::repo_name(&m.repo)),
            m.card,
            esc(&view::clip(&m.card_title, 70)),
            view::run_state_name(l, m.state),
            view::run_numbers(m)
        );
        let keys = keyboard(vec![vec![
            styled(l.t("⏹ Stop", "⏹ Parar"), &ctx.token(Action::Stop { run: m.id.clone(), sure: false }), "danger"),
            button(l.t("💬 Message", "💬 Mensagem"), &ctx.token(Action::Say { run: m.id.clone() })),
            button(l.t("🗂 Task", "🗂 Tarefa"), &ctx.token(Action::Card { root: m.repo.clone(), card: m.card })),
        ]]);
        if let Some(id) = ctx.send(&html, Some(&keys)).await {
            ctx.remember(id, Prompt::Say { run: m.id.clone() });
        }
    }
}

fn presence_line(ctx: &Ctx<'_>) -> String {
    let l = ctx.l;
    let cfg = ctx.sup.presence.config();
    let mode = ctx.sup.presence.effective(ctx.sup.perf.config().away_minutes);
    let now = match mode {
        Mode::Here => l.t("🙋 Here: runs ask you and wait", "🙋 Here: as runs te perguntam e esperam"),
        Mode::Away => l.t("🌙 Away: runs go with their recommendation", "🌙 Away: as runs seguem a recomendação"),
    };
    if cfg.auto { format!("{now} ({})", l.t("switches by itself", "troca sozinho")) } else { now.to_owned() }
}

fn presence_view(ctx: &Ctx<'_>) -> (String, Value) {
    let l = ctx.l;
    let cfg = ctx.sup.presence.config();
    let html = format!(
        "{}\n\n{} {} min.",
        presence_line(ctx),
        l.t("A run waits for your answer up to", "Uma run espera sua resposta até"),
        cfg.wait_minutes
    );
    let pick = |label: &str, on: bool, a: Action| if on { styled(&format!("● {label}"), &ctx.token(a), "primary") } else { button(label, &ctx.token(a)) };
    let keys = keyboard(vec![vec![
        pick(l.t("🙋 Here", "🙋 Here"), !cfg.auto && cfg.mode == Mode::Here, Action::Presence { mode: Some(Mode::Here) }),
        pick(l.t("🌙 Away", "🌙 Away"), !cfg.auto && cfg.mode == Mode::Away, Action::Presence { mode: Some(Mode::Away) }),
        pick(l.t("🔄 Auto", "🔄 Auto"), cfg.auto, Action::Presence { mode: None }),
    ]]);
    (html, keys)
}

async fn presence(ctx: &Ctx<'_>) {
    let (html, keys) = presence_view(ctx);
    ctx.send(&html, Some(&keys)).await;
}
