//! Pitlane's Telegram bot: your calls, the runs and the board on your phone. Off until you turn it
//! on; then it obeys one private chat, paired with a code from the Mac, and nobody else. It lives
//! in the daemon, listens by long polling (no port is opened) and stops with it, saying so.
//!
//! What a person does through it goes through the same requests as the app: `handle` for the
//! daemon's, `pit_core::cards` for the board's.

pub mod api;
pub mod config;
mod actions;
mod view;
mod watch;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::supervisor::Supervisor;
use api::{Api, CallError};
use config::TelegramConfig;
use view::L;

/// How long a pairing code works, and how many wrong ones end it.
const PAIR_FOR: Duration = Duration::from_secs(600);
const PAIR_TRIES: u32 = 5;
/// How long one `getUpdates` waits for something to arrive.
const POLL_WAIT: Duration = Duration::from_secs(25);
/// A message older than this when it arrives was sent while Pitlane was closed: it is not acted on.
const STALE_SECS: u64 = 120;

pub struct Telegram {
    home: PathBuf,
    inner: Mutex<Inner>,
    /// Rings when the settings change, so the bot picks them up at once.
    wake: Notify,
    closed: AtomicBool,
}

#[derive(Default)]
struct Inner {
    pairing: Option<Pairing>,
    /// The bot's @username, once Telegram said who it is.
    bot: Option<String>,
    /// The token `bot` belongs to.
    bot_token: Option<String>,
    error: Option<String>,
    online: bool,
    actions: actions::Table,
    /// A message that waits for your reply (a free answer, a message to a run), by its id.
    prompts: HashMap<i64, actions::Prompt>,
    /// Topics could not be made: everything goes to the chat itself.
    topics_off: bool,
    watch: watch::Watch,
}

struct Pairing {
    code: String,
    until: Instant,
    tries: u32,
}

/// Where a message goes: the paired chat, and a topic of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct To {
    pub chat: i64,
    pub thread: Option<i64>,
}

impl Telegram {
    pub fn new(home: &Path) -> Arc<Self> {
        Arc::new(Self { home: home.to_owned(), inner: Mutex::new(Inner::default()), wake: Notify::new(), closed: AtomicBool::new(false) })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn config(&self) -> TelegramConfig {
        TelegramConfig::load(&self.home)
    }

    fn lang(&self) -> L {
        L::of(&self.home)
    }

    /// Starts listening and watching; both wait, doing nothing, while the bot is off.
    pub fn start(self: &Arc<Self>, sup: &Arc<Supervisor>) {
        let (me, s) = (Arc::clone(self), Arc::clone(sup));
        tokio::spawn(async move { me.listen(s).await });
        let (me, s) = (Arc::clone(self), Arc::clone(sup));
        tokio::spawn(async move { watch::run(me, s).await });
    }

    /// For the settings: whether it is on, which bot, who it obeys, and what went wrong.
    pub fn status(&self) -> Value {
        let cfg = self.config();
        let inner = self.inner();
        json!({
            "enabled": cfg.enabled,
            "has_token": cfg.token().is_some(),
            "token_from_env": std::env::var(config::ENV_TOKEN).is_ok_and(|t| !t.trim().is_empty()),
            "bot": inner.bot,
            "paired": cfg.chat.is_some(),
            "paired_as": cfg.paired_as,
            "online": cfg.enabled && inner.online,
            "error": if cfg.enabled { inner.error.clone() } else { None },
            "pairing": inner.pairing.as_ref().filter(|p| p.until > Instant::now()).map(|p| p.code.clone()),
        })
    }

    /// Changes the settings (`enabled`, `token`, `unpair`) and answers the status.
    pub fn set(&self, patch: &Value) -> Result<Value> {
        if let Some(t) = patch.get("token").and_then(Value::as_str)
            && !t.trim().is_empty()
            && !config::plausible_token(t.trim())
        {
            bail!("that is not a bot token: BotFather gives one like 123456789:AA… ");
        }
        let mut cfg = self.config();
        let before = cfg.clone();
        cfg.patch(patch);
        if cfg != before {
            cfg.save(&self.home)?;
        }
        if cfg.token != before.token || patch.get("unpair").is_some() {
            let mut inner = self.inner();
            inner.bot = None;
            inner.bot_token = None;
            inner.error = None;
            inner.topics_off = false;
            inner.watch = Default::default();
        }
        self.wake.notify_one();
        api::kill_poll();
        Ok(self.status())
    }

    /// A code to send the bot from your phone, valid ten minutes; turns the bot on.
    pub async fn pair(&self) -> Result<Value> {
        let mut cfg = self.config();
        let token = cfg.token().context("give the bot's token first: Settings → Telegram, or `pit telegram token`")?;
        let me = Api::new(token).call("getMe", &json!({})).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        let bot = me.get("username").and_then(Value::as_str).context("Telegram did not say the bot's name")?.to_owned();
        if !cfg.enabled {
            cfg.enabled = true;
            cfg.save(&self.home)?;
        }
        let n = uuid::Uuid::new_v4().as_u128() % 1_000_000;
        let code = format!("{n:06}");
        {
            let mut inner = self.inner();
            inner.pairing = Some(Pairing { code: code.clone(), until: Instant::now() + PAIR_FOR, tries: 0 });
            inner.bot = Some(bot.clone());
        }
        self.wake.notify_one();
        api::kill_poll();
        Ok(json!({ "code": code, "bot": bot, "link": format!("https://t.me/{bot}?start={code}"), "minutes": PAIR_FOR.as_secs() / 60 }))
    }

    /// The daemon is closing: the bot says so and stops listening.
    pub async fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        api::kill_poll();
        let cfg = self.config();
        let (Some(token), Some(chat), true) = (cfg.token(), cfg.chat, cfg.enabled) else { return };
        let l = self.lang();
        let text = format!("⏹ <b>{}</b>", l.t("Pitlane closed. The bot is off until it opens again.", "O Pitlane fechou. O bot fica desligado até ele abrir de novo."));
        let api = Api::new(token);
        match tokio::time::timeout(Duration::from_secs(5), send_raw(&api, To { chat, thread: None }, &text, None, true)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("pitd: telegram: could not say goodbye: {e}"),
            Err(_) => eprintln!("pitd: telegram: could not say goodbye in time"),
        }
    }

    /// Long-polls Telegram while the bot is on, and hands each update over.
    async fn listen(self: Arc<Self>, sup: Arc<Supervisor>) {
        let mut offset = 0i64;
        let mut fails = 0u32;
        let mut started = 0u64;
        loop {
            if self.closed.load(Ordering::SeqCst) {
                return;
            }
            let cfg = self.config();
            let Some(token) = cfg.token().filter(|_| cfg.enabled) else {
                self.inner().online = false;
                self.pause(Duration::from_secs(60)).await;
                continue;
            };
            let api = Api::new(token.clone());
            if self.inner().bot_token.as_deref() != Some(token.as_str()) {
                match self.introduce(&api).await {
                    Ok(bot) => {
                        let mut inner = self.inner();
                        inner.bot = Some(bot);
                        inner.bot_token = Some(token.clone());
                        inner.error = None;
                        offset = 0;
                        started = pit_core::time::now_secs();
                    }
                    Err(e) => {
                        self.failed(&e);
                        fails += 1;
                        self.pause(backoff(fails, &e)).await;
                        continue;
                    }
                }
            }
            match api.poll(offset, POLL_WAIT).await {
                Ok(updates) => {
                    fails = 0;
                    {
                        let mut inner = self.inner();
                        inner.online = true;
                        inner.error = None;
                    }
                    for u in updates.as_array().into_iter().flatten() {
                        offset = offset.max(u.get("update_id").and_then(Value::as_i64).unwrap_or(0) + 1);
                        if let Err(e) = self.on_update(&sup, &api, u, started).await {
                            eprintln!("pitd: telegram: {e:#}");
                        }
                    }
                }
                // Killed on purpose (the settings changed, or the daemon is closing).
                Err(CallError::Transport(_)) if self.closed.load(Ordering::SeqCst) => return,
                Err(e) => {
                    if matches!(e, CallError::Refused { code: 401, .. }) {
                        // A revoked token: Telegram is asked who the bot is again before anything else.
                        self.inner().bot_token = None;
                    }
                    self.failed(&e);
                    fails += 1;
                    self.pause(backoff(fails, &e)).await;
                }
            }
        }
    }

    /// Who the bot is, and its menu, settings and description, said once per token.
    async fn introduce(&self, api: &Api) -> Result<String, CallError> {
        let me = api.call("getMe", &json!({})).await?;
        let bot = me.get("username").and_then(Value::as_str).unwrap_or_default().to_owned();
        let l = self.lang();
        let commands = json!([
            { "command": "status", "description": l.t("What runs and what waits on you", "O que está rodando e o que espera você") },
            { "command": "questions", "description": l.t("Questions and permissions waiting on you", "Perguntas e permissões esperando você") },
            { "command": "tasks", "description": l.t("Your tasks, by column", "Suas tarefas, por coluna") },
            { "command": "runs", "description": l.t("Live runs: stop, message", "Runs ativas: parar, mandar mensagem") },
            { "command": "runall", "description": l.t("Work the queue, or see how it goes", "Trabalhar a fila, ou ver como vai") },
            { "command": "new", "description": l.t("A new task", "Uma tarefa nova") },
            { "command": "presence", "description": l.t("Here or Away: whether runs ask you", "Here ou Away: se as runs te perguntam") },
        ]);
        // Best effort: a bot without its menu or topics still works.
        let _ = api.call("setMyCommands", &json!({ "commands": commands })).await;
        let _ = api
            .call("setMySettings", &json!({ "can_join_groups": false, "has_topics_enabled": true, "allows_users_to_create_topics": false, "has_topic_sidebar": true }))
            .await;
        let _ = api
            .call("setMyShortDescription", &json!({ "short_description": l.t("Your Pitlane on your phone: answer runs, approve, start tasks.", "Seu Pitlane no celular: responda runs, aprove, inicie tarefas.") }))
            .await;
        Ok(bot)
    }

    fn failed(&self, e: &CallError) {
        let l = self.lang();
        let msg = match e {
            CallError::Refused { code: 401, .. } => l.t("Telegram refused the token: it was revoked or mistyped.", "O Telegram recusou o token: foi revogado ou digitado errado.").to_owned(),
            CallError::Refused { code: 409, .. } => l.t("Another program is reading this bot's messages (a second Pitlane, or a webhook).", "Outro programa está lendo as mensagens deste bot (outro Pitlane, ou um webhook).").to_owned(),
            e => e.to_string(),
        };
        let mut inner = self.inner();
        inner.online = false;
        inner.error = Some(msg);
    }

    async fn pause(&self, d: Duration) {
        tokio::select! {
            _ = tokio::time::sleep(d) => {}
            _ = self.wake.notified() => {}
        }
    }

    async fn on_update(&self, sup: &Arc<Supervisor>, api: &Api, u: &Value, started: u64) -> Result<()> {
        let cfg = self.config();
        if let Some(q) = u.get("callback_query") {
            let chat = q.pointer("/message/chat/id").and_then(Value::as_i64);
            let from = q.pointer("/from/id").and_then(Value::as_i64);
            let id = q.get("id").and_then(Value::as_str).unwrap_or_default();
            // Only the paired chat, and only its owner, presses buttons that do anything.
            if cfg.chat.is_none() || chat != cfg.chat || from != cfg.chat {
                let _ = api.call("answerCallbackQuery", &json!({ "callback_query_id": id })).await;
                return Ok(());
            }
            sup.presence.seen_remotely();
            let ctx = self.ctx(sup, api, &cfg, q.pointer("/message/message_thread_id").and_then(Value::as_i64));
            return actions::on_button(&ctx, q).await;
        }
        let Some(m) = u.get("message") else { return Ok(()) };
        let chat = m.pointer("/chat/id").and_then(Value::as_i64).unwrap_or(0);
        let private = m.pointer("/chat/type").and_then(Value::as_str) == Some("private");
        let text = m.get("text").and_then(Value::as_str).unwrap_or_default().trim().to_owned();
        if !private {
            return Ok(());
        }
        if cfg.chat != Some(chat) {
            return self.try_pairing(api, m, chat, &text).await;
        }
        let date = m.get("date").and_then(Value::as_u64).unwrap_or(0);
        let thread = m.get("message_thread_id").and_then(Value::as_i64);
        if date + STALE_SECS < started {
            let l = self.lang();
            let text = l.t("You sent this while Pitlane was closed; nothing was done. Send it again if it still stands.", "Você mandou isto com o Pitlane fechado; nada foi feito. Mande de novo se ainda vale.");
            let _ = send_raw(api, To { chat, thread }, text, None, true).await;
            return Ok(());
        }
        sup.presence.seen_remotely();
        let ctx = self.ctx(sup, api, &cfg, thread);
        actions::on_message(&ctx, m, &text).await
    }

    fn ctx<'a>(&'a self, sup: &'a Arc<Supervisor>, api: &'a Api, cfg: &TelegramConfig, thread: Option<i64>) -> actions::Ctx<'a> {
        actions::Ctx { tg: self, sup, api, to: To { chat: cfg.chat.unwrap_or_default(), thread }, l: self.lang() }
    }

    /// `/start <code>` from a chat not paired yet: the code from the Mac pairs it. Anything else
    /// from a stranger gets no answer, so the bot does not even say whose it is.
    async fn try_pairing(&self, api: &Api, m: &Value, chat: i64, text: &str) -> Result<()> {
        let given = text.strip_prefix("/start").map(|r| r.trim().to_owned()).unwrap_or_default();
        let paired_before = self.config().chat.is_some();
        let matched = {
            let mut inner = self.inner();
            match inner.pairing.as_mut() {
                Some(p) if p.until > Instant::now() && !given.is_empty() => {
                    if constant_eq(&p.code, &given) {
                        inner.pairing = None;
                        true
                    } else {
                        p.tries += 1;
                        if p.tries >= PAIR_TRIES {
                            inner.pairing = None;
                        }
                        false
                    }
                }
                _ => false,
            }
        };
        let l = self.lang();
        if !matched {
            if !paired_before && text.starts_with("/start") {
                let t = l.t(
                    "This bot belongs to a Pitlane. To pair it, open Pitlane → Settings → Telegram → Pair, or run <code>pit telegram pair</code>, and send the code here.",
                    "Este bot pertence a um Pitlane. Para parear, abra Pitlane → Ajustes → Telegram → Parear, ou rode <code>pit telegram pair</code>, e mande o código aqui.",
                );
                let _ = send_raw(api, To { chat, thread: None }, t, None, false).await;
            }
            return Ok(());
        }
        let who = m
            .pointer("/from/username")
            .and_then(Value::as_str)
            .map(|u| format!("@{u}"))
            .or_else(|| m.pointer("/from/first_name").and_then(Value::as_str).map(str::to_owned));
        let mut cfg = self.config();
        cfg.chat = Some(chat);
        cfg.paired_as = who;
        cfg.topics.clear();
        cfg.save(&self.home)?;
        {
            let mut inner = self.inner();
            inner.topics_off = false;
            inner.watch = Default::default();
        }
        let t = format!(
            "✅ <b>{}</b>\n\n{}",
            l.t("Paired with your Pitlane.", "Pareado com o seu Pitlane."),
            l.t(
                "From now on, what a run asks you, the permissions it waits on and how each one ends arrive here, one topic per repository. /status shows what runs; /new adds a task. Nothing reaches this chat while the bot is off.",
                "A partir de agora, o que uma run te perguntar, as permissões que ela esperar e como cada uma terminar chegam aqui, um tópico por repositório. /status mostra o que está rodando; /new cria uma tarefa. Nada chega aqui com o bot desligado."
            )
        );
        send_raw(api, To { chat, thread: None }, &t, None, false).await.map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(())
    }

    /// The topic of the chat for `repo`, made the first time; none when topics are off.
    pub(crate) async fn topic(&self, api: &Api, chat: i64, repo: &Path) -> Option<i64> {
        let key = repo.to_string_lossy().into_owned();
        if self.inner().topics_off {
            return None;
        }
        if let Some(t) = self.config().topics.get(&key) {
            return Some(*t);
        }
        let name = format!("📋 {}", view::repo_name(repo));
        match api.call("createForumTopic", &json!({ "chat_id": chat, "name": view::clip(&name, 120), "icon_color": 7322096 })).await {
            Ok(t) => {
                let id = t.get("message_thread_id").and_then(Value::as_i64)?;
                let mut cfg = self.config();
                cfg.topics.insert(key, id);
                let _ = cfg.save(&self.home);
                Some(id)
            }
            Err(e) => {
                eprintln!("pitd: telegram: no topics, writing to the chat itself: {e}");
                self.inner().topics_off = true;
                None
            }
        }
    }

    /// A topic Telegram no longer knows (you deleted it): forgotten, to be made again.
    pub(crate) fn forget_topic(&self, thread: i64) {
        let mut cfg = self.config();
        let before = cfg.topics.len();
        cfg.topics.retain(|_, t| *t != thread);
        if cfg.topics.len() != before {
            let _ = cfg.save(&self.home);
        }
    }

    /// The repositories the app has open, in its order.
    pub(crate) fn repos(&self) -> Vec<PathBuf> {
        let v: Value = std::fs::read_to_string(self.home.join(pit_core::prefs::FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        v.get("repos")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| r.get("path").and_then(Value::as_str).map(PathBuf::from))
            .filter(|p| p.is_dir())
            .collect()
    }
}

fn backoff(fails: u32, e: &CallError) -> Duration {
    if let CallError::Refused { retry_after: Some(s), .. } = e {
        return Duration::from_secs((*s).clamp(1, 300));
    }
    if let CallError::Refused { code: 401, .. } = e {
        return Duration::from_secs(300);
    }
    Duration::from_secs((2u64 << fails.min(5)).min(60))
}

fn constant_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Sends HTML to `to`; answers the message's id. `quiet`: without a sound on the phone.
pub(crate) async fn send_raw(api: &Api, to: To, html: &str, keys: Option<&Value>, quiet: bool) -> Result<i64, CallError> {
    let mut body = json!({
        "chat_id": to.chat,
        "text": html,
        "parse_mode": "HTML",
        "link_preview_options": { "is_disabled": true },
        "disable_notification": quiet,
    });
    if let Some(t) = to.thread {
        body["message_thread_id"] = json!(t);
    }
    if let Some(k) = keys {
        body["reply_markup"] = k.clone();
    }
    let sent = match api.call("sendMessage", &body).await {
        Err(CallError::Refused { retry_after: Some(s), .. }) if s <= 10 => {
            tokio::time::sleep(Duration::from_secs(s)).await;
            api.call("sendMessage", &body).await?
        }
        r => r?,
    };
    Ok(sent.get("message_id").and_then(Value::as_i64).unwrap_or(0))
}

/// Sends images to `to` without a sound, as one album: as photos, or as files when Telegram
/// will not take them as photos (too big, a format it refuses). At most ten, Telegram's limit.
pub(crate) async fn send_images(api: &Api, to: To, files: &[&Path]) -> Result<(), CallError> {
    let files = &files[..files.len().min(10)];
    if files.is_empty() {
        return Ok(());
    }
    match images_as(api, to, files, "photo").await {
        Err(CallError::Refused { .. }) => images_as(api, to, files, "document").await.map(drop),
        r => r.map(drop),
    }
}

async fn images_as(api: &Api, to: To, files: &[&Path], kind: &str) -> Result<Value, CallError> {
    let mut fields = vec![("chat_id", to.chat.to_string()), ("disable_notification", "true".to_owned())];
    if let Some(t) = to.thread {
        fields.push(("message_thread_id", t.to_string()));
    }
    if let [one] = files {
        let method = if kind == "photo" { "sendPhoto" } else { "sendDocument" };
        return api.upload(method, &fields, &[(kind.to_owned(), *one)]).await;
    }
    let media: Vec<Value> = (0..files.len()).map(|i| json!({ "type": kind, "media": format!("attach://f{i}") })).collect();
    fields.push(("media", Value::Array(media).to_string()));
    let parts: Vec<(String, &Path)> = files.iter().enumerate().map(|(i, p)| (format!("f{i}"), *p)).collect();
    api.upload("sendMediaGroup", &fields, &parts).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_compare_whole() {
        assert!(constant_eq("012345", "012345"));
        assert!(!constant_eq("012345", "012346"));
        assert!(!constant_eq("012345", "01234"));
    }

    #[tokio::test]
    async fn the_settings_refuse_a_token_that_is_not_one_and_forget_the_pairing_with_a_new_one() {
        let d = tempfile::tempdir().unwrap();
        let tg = Telegram::new(d.path());
        assert!(tg.set(&json!({ "token": "nope" })).is_err());
        let s = tg.set(&json!({ "token": "123:AAFakeTokenForTestsOnly0123456zzzzz", "enabled": true })).unwrap();
        assert_eq!((s["enabled"].as_bool(), s["has_token"].as_bool(), s["paired"].as_bool()), (Some(true), Some(true), Some(false)));
        let mut cfg = TelegramConfig::load(d.path());
        cfg.chat = Some(42);
        cfg.save(d.path()).unwrap();
        assert_eq!(tg.status()["paired"], true);
        tg.set(&json!({ "token": "456:AAFakeTokenForTestsOnly0123456zzzzz" })).unwrap();
        assert_eq!(tg.status()["paired"], false);
    }
}
