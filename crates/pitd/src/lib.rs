//! `pit daemon`: owns the agent runs, so closing the app or the terminal never kills one.
//! Speaks JSON, one message per line, on a Unix socket only this user can open.
//!
//! Requests: `ping`, `start {repo, card, fresh?}`, `resume {run}`, `list {repo?}`, `get {run}`,
//! `say {run, text}`, `tune {run, model?, effort?}`, `stop {run}`, `stop_all`, `perf`, `perf_set {config}`, `perf_hold {run, hold}`, `presence`, `presence_set {config}`, `consult {run, question, costly}`, `shutdown`, `hold` (the app; its end stops all
//! and ends the daemon), `quota`, `ask {run, tool, input, tool_use_id}` (waits for a
//! person), `decide {run, approval?, decision, message?}`, `approvals`, and `follow {run, from}`, which streams
//! `{i, event}` lines and ends with `{end: <run>}`. The messages are typed in
//! `pit_core::protocol`.

mod peer;
pub mod perf;
pub mod presence;
pub mod supervisor;
pub mod telegram;
mod temps;

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use pit_core::protocol::{
    self, AnswerReply, ApprovalsReply, Changed, Decided, Done, JobReply, JobsReply, Pong, QuotaReply, Request, RunReply, RunsReply, SessionsReply,
    StartArgs, Stopped, Waiting,
};
use pit_core::runs::{self, RunEvent};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::broadcast::error::RecvError;

pub use supervisor::{Config, Supervisor};

/// `pit_core::sys::OwnGroup` for the daemon's async commands: a process group of their own (on
/// Windows a new process group and no console window).
pub(crate) trait OwnGroup {
    fn own_group(&mut self) -> &mut Self;
}

impl OwnGroup for tokio::process::Command {
    fn own_group(&mut self) -> &mut Self {
        #[cfg(unix)]
        return self.process_group(0);
        #[cfg(windows)]
        return self.creation_flags(pit_core::sys::OWN_GROUP_FLAGS);
    }
}

/// Binds the socket and serves until the process ends. Refuses to start twice.
pub async fn serve(cfg: Config) -> Result<()> {
    let sock = runs::socket_path(&cfg.home);
    std::fs::create_dir_all(&cfg.home)?;
    // One daemon per home, decided by a lock the OS drops when the process ends: two daemons
    // started at once (the app and the CLI) would otherwise both bind, and the second's
    // recovery would end the first one's agents. Held for as long as `serve` runs.
    let _single = single_instance(&cfg.home)?;
    let listener = Listener::bind(&sock).await?;

    let sup = Supervisor::new(cfg);
    sup.start_queue();
    sup.start_batches();
    sup.start_unblocker();
    sup.start_perf();
    sup.start_usage();
    let recovered = sup.recover()?;
    sup.start_housekeeping();
    sup.telegram.start(&sup);
    eprintln!("pitd: listening on {} ({recovered} interrupted run(s) recovered)", sock.display());
    // Asked to end (kill, a closed terminal, Ctrl+C), it stops what it started first: agents are
    // in groups of their own and would otherwise go on with nobody watching.
    let mut end = EndSignals::new()?;
    loop {
        let accepted = tokio::select! {
            a = listener.accept() => a,
            _ = end.recv() => break,
        };
        match accepted {
            Ok(stream) => {
                let sup = Arc::clone(&sup);
                tokio::spawn(async move {
                    if let Err(e) = listener_connection(sup, stream).await {
                        eprintln!("pitd: connection: {e:#}");
                    }
                });
            }
            // Out of descriptors, or a client that left while connecting: the daemon stays.
            Err(e) => {
                eprintln!("pitd: accept: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
    eprintln!("pitd: asked to end; stopping what it started");
    sup.shutdown().await;
    Ok(())
}

/// Takes `pitd.lock` in `home` for good, or fails when another daemon holds it.
fn single_instance(home: &std::path::Path) -> Result<std::fs::File> {
    let path = home.join("pitd.lock");
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).with_context(|| format!("could not open {}", path.display()))?;
    if !pit_core::sys::try_lock(&f) {
        bail!("a Pitlane daemon is already running for {}", home.display());
    }
    Ok(f)
}

/// What a request's answer is written to.
type Writer = Box<dyn tokio::io::AsyncWrite + Unpin + Send>;

/// Where clients connect: a Unix socket only this user can open.
#[cfg(unix)]
struct Listener(tokio::net::UnixListener);

#[cfg(unix)]
impl Listener {
    async fn bind(sock: &std::path::Path) -> Result<Self> {
        if tokio::net::UnixStream::connect(sock).await.is_ok() {
            bail!("a Pitlane daemon is already running on {}", sock.display());
        }
        let _ = std::fs::remove_file(sock);
        let l = tokio::net::UnixListener::bind(sock).with_context(|| format!("could not listen on {}", sock.display()))?;
        pit_core::sys::make_private(sock)?;
        Ok(Self(l))
    }

    async fn accept(&self) -> std::io::Result<tokio::net::UnixStream> {
        self.0.accept().await.map(|(s, _)| s)
    }
}

#[cfg(unix)]
async fn listener_connection(sup: Arc<Supervisor>, stream: tokio::net::UnixStream) -> Result<()> {
    // Asked once per connection: a process does not leave a session while it holds a socket.
    let pid = stream.peer_cred().ok().and_then(|c| c.pid());
    let (read, write) = stream.into_split();
    connection(sup, pid, read, Box::new(write)).await
}

/// Where clients connect on Windows: a loopback port, written with a secret into the socket file
/// (`pit_core::sys::connect` reads both); a client that does not send the secret first is dropped.
#[cfg(windows)]
struct Listener(tokio::net::TcpListener, String);

#[cfg(windows)]
impl Listener {
    async fn bind(sock: &std::path::Path) -> Result<Self> {
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.context("could not listen on the loopback")?;
        let secret = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        pit_core::fsutil::write_private(sock, format!("{} {secret}\n", l.local_addr()?.port()))?;
        Ok(Self(l, secret))
    }

    async fn accept(&self) -> std::io::Result<(tokio::net::TcpStream, String)> {
        self.0.accept().await.map(|(s, _)| (s, self.1.clone()))
    }
}

#[cfg(windows)]
async fn listener_connection(sup: Arc<Supervisor>, (stream, secret): (tokio::net::TcpStream, String)) -> Result<()> {
    let pid = peer::tcp_peer_pid(&stream);
    let _ = stream.set_nodelay(true);
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let mut line = String::new();
    let got = tokio::time::timeout(std::time::Duration::from_secs(5), read.read_line(&mut line)).await;
    if !matches!(got, Ok(Ok(n)) if n > 0) || line.trim() != secret {
        bail!("a client without the daemon's secret was turned away");
    }
    write.write_all(b"ok\n").await?;
    connection(sup, pid, read, Box::new(write)).await
}

/// What ends the daemon: kill, a closed terminal, Ctrl+C (on Windows: Ctrl+C, Ctrl+Break, a
/// closed console, logging off, shutting down).
#[cfg(unix)]
struct EndSignals([tokio::signal::unix::Signal; 3]);

#[cfg(unix)]
impl EndSignals {
    fn new() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self([signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?, signal(SignalKind::hangup())?]))
    }

    async fn recv(&mut self) {
        let [a, b, c] = &mut self.0;
        tokio::select! {
            _ = a.recv() => {},
            _ = b.recv() => {},
            _ = c.recv() => {},
        }
    }
}

#[cfg(windows)]
struct EndSignals(tokio::signal::windows::CtrlC, tokio::signal::windows::CtrlBreak, tokio::signal::windows::CtrlClose, tokio::signal::windows::CtrlShutdown);

#[cfg(windows)]
impl EndSignals {
    fn new() -> std::io::Result<Self> {
        use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close, ctrl_shutdown};
        Ok(Self(ctrl_c()?, ctrl_break()?, ctrl_close()?, ctrl_shutdown()?))
    }

    async fn recv(&mut self) {
        tokio::select! {
            _ = self.0.recv() => {},
            _ = self.1.recv() => {},
            _ = self.2.recv() => {},
            _ = self.3.recv() => {},
        }
    }
}

async fn connection<R: tokio::io::AsyncRead + Unpin>(sup: Arc<Supervisor>, pid: Option<i32>, read: R, mut write: Writer) -> Result<()> {
    // A peer whose pid cannot be read is treated as one of the sessions'.
    let agent = match pid {
        Some(pid) => peer::from_agent(pid, std::process::id() as i32, &sup.session_groups()),
        None => true,
    };
    let mut lines = Requests::new(BufReader::new(read));
    while let Some(line) = lines.next_line().await? {
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                send(&mut write, &json!({ "error": format!("not JSON: {e}") })).await?;
                continue;
            }
        };
        // A request that does not read is refused for what it is, whoever sent it: it does nothing.
        let req = match Request::from_value(req) {
            Ok(r) => r,
            Err(e) => {
                send(&mut write, &json!({ "error": format!("{e:#}") })).await?;
                continue;
            }
        };
        if let Request::Relay { repo, card, text } = &req {
            // From a session, only a Board assistant passes messages on (what the person asked it
            // to tell a card's agent): a run never steers another run.
            let assistant = if agent { pid.and_then(|p| sup.assistant_of(p)) } else { None };
            let answer = if agent && assistant.is_none() {
                json!({ "error": "only the Board assistant passes messages on to a card's agent; tell the person what to say instead" })
            } else {
                match sup.relay(repo.clone(), *card, text, assistant.as_deref()).await {
                    Ok(run) => reply(protocol::Relayed { run })?,
                    Err(e) => json!({ "error": format!("{e:#}") }),
                }
            };
            send(&mut write, &answer).await?;
            continue;
        }
        if agent && !req.agent_safe() {
            let op = req.op();
            send(&mut write, &json!({ "error": format!("{op:?} is not open to a session's own processes: it is yours to do, from Pitlane or pit") })).await?;
            continue;
        }
        if let Request::Hold = req {
            // The desktop app holds this connection while it is open. When it closes (quit,
            // crash, force quit), everything the daemon started stops and the daemon ends.
            // More than one app can hold (the installed one and a dev build on the same home):
            // the daemon goes with the last of them, not the first.
            sup.holders.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            send(&mut write, &reply(Done { ok: true })?).await?;
            while let Ok(Some(_)) = lines.next_line().await {}
            if sup.holders.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                sup.shutdown().await;
            }
            return Ok(());
        }
        if let Request::Shutdown = req {
            // Answered once everything is stopped, so whoever asked (the app, as it quits) can
            // wait for that: nothing the daemon started is still there when it hears back.
            sup.close().await;
            let _ = send(&mut write, &reply(Done { ok: true })?).await;
            std::process::exit(0);
        }
        if let Request::Follow { run, from } = &req {
            // A follow takes over the connection until the run ends.
            return follow(&sup, run, *from, &mut write).await;
        }
        // An approval or a question waits for a person, maybe long: when the asker hangs up
        // meanwhile (Claude Code cancelled it, or its session ended), the wait is dropped so it
        // leaves your list. Its clients send one request per connection, so nothing else comes.
        let waits = matches!(req, Request::Ask { .. } | Request::Consult { .. } | Request::SetupWait { .. });
        let answer = if waits {
            tokio::select! {
                r = handle(&sup, req) => r,
                _ = lines.next_line() => return Ok(()),
            }
        } else {
            // On a thread of its own: most requests read files or run git, and done on the
            // runtime's workers that would hold up what the workers are for (reading every
            // agent's output, answering the other connections).
            let (s, rt) = (Arc::clone(&sup), tokio::runtime::Handle::current());
            match tokio::task::spawn_blocking(move || rt.block_on(handle(&s, req))).await {
                Ok(r) => r,
                Err(e) => Err(anyhow::anyhow!("the request could not be answered: {e}")),
            }
        };
        let answer = match answer {
            Ok(v) => v,
            Err(e) => json!({ "error": format!("{e:#}") }),
        };
        send(&mut write, &answer).await?;
    }
    Ok(())
}

/// The longest request a connection may send: far past any card with its images named by path,
/// short of one line taking the daemon's memory.
const MAX_REQUEST: usize = 32 << 20;

/// A connection's requests, one per line, none longer than `MAX_REQUEST`.
struct Requests<R> {
    reader: R,
    line: Vec<u8>,
}

impl<R: tokio::io::AsyncBufRead + Unpin> Requests<R> {
    fn new(reader: R) -> Self {
        Self { reader, line: Vec::new() }
    }

    /// The next line, or none when the other side hung up. Safe to drop mid-read (a `select!`):
    /// what was read of an unfinished line stays for the next call. A line past the limit is an
    /// error, which ends the connection.
    async fn next_line(&mut self) -> std::io::Result<Option<String>> {
        loop {
            let room = (MAX_REQUEST + 1).saturating_sub(self.line.len()) as u64;
            let n = (&mut self.reader).take(room).read_until(b'\n', &mut self.line).await?;
            if self.line.last() == Some(&b'\n') {
                let mut line = std::mem::take(&mut self.line);
                line.pop();
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
            }
            if self.line.len() > MAX_REQUEST {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("a request longer than {} MB", MAX_REQUEST >> 20)));
            }
            if n == 0 {
                // The end of the input: what is left is a last line without its newline.
                let line = std::mem::take(&mut self.line);
                return Ok((!line.is_empty()).then(|| String::from_utf8_lossy(&line).into_owned()));
            }
        }
    }
}

async fn send(w: &mut Writer, v: &Value) -> Result<()> {
    w.write_all(format!("{v}\n").as_bytes()).await?;
    w.flush().await?;
    Ok(())
}

/// The run a request names; only a plain name, so it never reaches outside `runs/`.
fn run_arg(run: &str) -> Result<&str> {
    if !pit_core::is_plain_name(run) {
        bail!("{run:?} is not a run");
    }
    Ok(run)
}

/// A reply as it goes on the wire.
fn reply(r: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(r)?)
}

pub(crate) async fn handle(sup: &Arc<Supervisor>, req: Request) -> Result<Value> {
    let ok = || reply(Done { ok: true });
    match req {
        Request::Ping => reply(Pong { ok: true, version: env!("CARGO_PKG_VERSION").into(), pid: std::process::id(), protocol: protocol::fingerprint() }),
        Request::Start(a) => {
            // Run all's cards run on autopilot (fix rounds, more turns and landing need nobody), and
            // a card stopped mid-work resumes its session unless the person starts over (`fresh`).
            let StartArgs { repo, card, allow_api_key, no_brief, into, direct, instructions, autopilot, fresh, beside, crowded } = a;
            let opts = supervisor::StartOpts { allow_api_key, no_brief, into, direct, instructions, autopilot, fresh, beside, crowded, ..Default::default() };
            reply(RunReply { run: sup.start(repo, card, None, opts)? })
        }
        Request::Batch { repo, act } => {
            let me = Arc::clone(sup);
            reply(tokio::task::spawn_blocking(move || me.batch_act(repo, act)).await??)
        }
        Request::Batches { from } => reply(sup.batches_view(from)),
        Request::Analyze { repo, cards } => sup.analyze(repo, cards).await,
        Request::Recheck { repo, card } => reply(Changed { changed: sup.recheck(repo, card)? }),
        Request::Unblock { repo, card, action } => Ok(json!({ "run": sup.unblock(repo, card, action, false)? })),
        Request::Move { repo, card, to, reason } => Ok(serde_json::to_value(pit_core::cards::CardOut::from(sup.move_card(repo, card, to, reason)?))?),
        Request::ReportDigest { repo, id } => sup.report_digest(repo, id).await,
        Request::Describe { repo, card, title } => {
            sup.describe_later(repo, card, title);
            ok()
        }
        Request::Talk { repo, card, question, message } => sup.talk(repo, card, question, message).await,
        Request::StopTalk { repo, card } => reply(Stopped { stopped: sup.stop_talk(&repo, card) }),
        Request::Finish { repo, cards, instructions, into, merge, before, to } => sup.finish(repo, cards, instructions, into, merge, before, to).await,
        Request::Conclude { repo, delivery, targets, merge, before, instructions, keep_open, clean, sync } => {
            let how = supervisor::Concluding { keep_open, clean, sync };
            Ok(serde_json::to_value(sup.conclude(repo, delivery, targets, merge, before, instructions, how).await?)?)
        }
        Request::Assist { repo, text } => {
            let text = text.trim().to_owned();
            if text.is_empty() {
                bail!("say what you want on the board");
            }
            sup.assist(repo, text).await?;
            ok()
        }
        Request::Resume { run, message } => {
            let prev = sup.get(run_arg(&run)?)?;
            let message = message.filter(|m| !m.trim().is_empty());
            // Written to while stopped: it goes on as it was going (a Run all card stays Run all's).
            let opts = supervisor::StartOpts { said: message.is_some(), message, autopilot: prev.autopilot, ..Default::default() };
            reply(RunReply { run: sup.start(prev.repo.clone(), prev.card, Some(prev.id), opts)? })
        }
        Request::List { repo } => reply(RunsReply { runs: sup.list(repo.as_deref())? }),
        Request::Sessions { repo } => reply(SessionsReply { sessions: sup.sessions(repo.as_deref())? }),
        Request::Get { run } => reply(RunReply { run: sup.get(run_arg(&run)?)? }),
        Request::Say { run, text } => {
            sup.message(run_arg(&run)?, &text).await?;
            ok()
        }
        Request::Aside { run, text } => {
            let id = sup.aside(run_arg(&run)?, &text).await?;
            reply(RunReply { run: sup.get(&id)? })
        }
        Request::Tune { run, model, effort } => {
            sup.tune(run_arg(&run)?, model.as_deref(), effort.as_deref()).await?;
            ok()
        }
        Request::Stop { run } => {
            sup.stop(run_arg(&run)?)?;
            ok()
        }
        Request::StopAll => reply(Stopped { stopped: sup.stop_all() }),
        Request::Perf => Ok(sup.perf.snapshot()),
        Request::PerfSet { config } => Ok(json!({ "config": sup.perf.set(&config)? })),
        Request::PerfHold { run, hold } => reply(Changed { changed: sup.perf_hold(run_arg(&run)?, hold)? }),
        Request::Presence => Ok(sup.presence.snapshot(sup.perf.config().away_minutes)),
        Request::PresenceSet { config } => {
            sup.presence.set(&config)?;
            Ok(sup.presence.snapshot(sup.perf.config().away_minutes))
        }
        Request::Telegram => Ok(sup.telegram.status()),
        Request::TelegramSet { config } => sup.telegram.set(&config),
        Request::TelegramPair => sup.telegram.pair().await,
        Request::Progress { run, percent, minutes, doing } => reply(sup.progress(run_arg(&run)?, percent, minutes, doing)?),
        Request::Tell { run, card, text } => reply(protocol::Relayed { run: sup.tell(run_arg(&run)?, card, &text).await? }),
        Request::Consult { run, question, costly } => Ok(json!({ "text": sup.consult(run_arg(&run)?, question, costly).await })),
        Request::SetupWait { run } => Ok(json!({ "text": sup.setup_wait(run_arg(&run)?).await })),
        Request::StopAnalyses => reply(Stopped { stopped: sup.stop_where(|m| m.kind == pit_core::runs::SessionKind::Analysis) }),
        // Taken by the connection itself, which answers only once everything has stopped.
        Request::Shutdown => ok(),
        Request::Quota => reply(QuotaReply { quota: sup.quota() }),
        Request::Usage { refresh } => reply(sup.plans(refresh)),
        Request::Review { repo, card, action, message } => sup.review(repo, card, action, message).await,
        Request::Enqueue { repo, branch, to } => reply(JobReply { job: sup.enqueue(&repo, &branch, to.as_deref())? }),
        Request::Queue { repo } => reply(JobsReply { jobs: sup.queue_list(repo.as_deref()) }),
        Request::QueueResume => {
            sup.resume_queue()?;
            ok()
        }
        Request::Dequeue { id } => {
            sup.dequeue(&id)?;
            ok()
        }
        Request::Continue { run, allow_api_key } => reply(RunReply { run: sup.continue_run(run_arg(&run)?, allow_api_key)? }),
        Request::Ask { run, tool, input, tool_use_id } => reply(AnswerReply { answer: sup.ask(run_arg(&run)?, &tool, input, tool_use_id).await }),
        Request::Decide { run, approval, decision, message } => reply(Decided { approval: sup.decide(run_arg(&run)?, approval.as_deref(), decision, message)? }),
        Request::Approvals => {
            let approvals = sup.approvals().into_iter().map(|(m, a)| Waiting { run: m.id, card: m.card, card_title: m.card_title, approval: a }).collect();
            reply(ApprovalsReply { approvals })
        }
        // `connection` takes these over before they get here.
        Request::Hold | Request::Follow { .. } | Request::Relay { .. } => bail!("unknown op {:?}", req.op()),
    }
}

async fn follow(sup: &Arc<Supervisor>, run: &str, from: usize, w: &mut Writer) -> Result<()> {
    let id = match run_arg(run) {
        Ok(id) => id.to_owned(),
        Err(e) => return send(w, &json!({ "error": e.to_string() })).await,
    };
    let sub = match sup.subscribe(&id, from) {
        Ok(s) => s,
        Err(e) => return send(w, &json!({ "error": format!("{e:#}") })).await,
    };
    let mut next = from;
    for (i, ev) in sub.replay {
        send(w, &json!({ "i": i, "event": ev })).await?;
        next = i + 1;
    }
    // Live now: keep listening, whatever exits the replay held. A session written to again once
    // it ended (the Board assistant) goes on in the same timeline, one exit per turn, and stopping
    // at an earlier one dropped what came after it, its last answer included. A session ending
    // right now closes the channel, which ends this too.
    if let Some(mut rx) = sub.rx {
        loop {
            match rx.recv().await {
                Ok((i, ev)) if i >= next => {
                    let done = matches!(ev, RunEvent::Exited { .. });
                    send(w, &json!({ "i": i, "event": ev })).await?;
                    next = i + 1;
                    if done {
                        break;
                    }
                }
                Ok(_) => {}
                // Fell behind: catch up from the timeline on disk, then keep listening.
                Err(RecvError::Lagged(_)) => {
                    let sub = sup.subscribe(&id, next)?;
                    for (i, ev) in sub.replay {
                        send(w, &json!({ "i": i, "event": ev })).await?;
                        next = i + 1;
                    }
                    // The run ended in what was caught up on: nothing more will come.
                    if sub.rx.is_none() {
                        break;
                    }
                }
                Err(RecvError::Closed) => break,
            }
        }
    }
    send(w, &json!({ "end": sup.get(&id)? })).await
}
