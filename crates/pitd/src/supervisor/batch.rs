//! Run all: works a repository's Queued column until it is empty, starting what can start as work
//! lands. It lives here and not in a window: reloading the app does not lose it, and the CLI and
//! the phone drive the same one. It ends with the daemon, like everything Pitlane starts.
//!
//! One loop passes over every batch in turn, so two repositories never take the same last room.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Result, bail};
use pit_core::batch::{self, Act, Batches, NeedsKey, Part, Told, View, What};
use pit_core::cards::{self, Card, CardPatch, CardState, MoveTo};
use pit_core::runs::{RunMeta, RunState, SessionKind};

use super::{NEEDS_API_KEY, StartOpts, Supervisor};

/// A card comes back at most this often: a run that never finishes it does not spend the night on it.
const AGAIN: u32 = 5;
/// A card whose run does not even start is tried this often, further apart each time.
const TRIES: u32 = 3;
/// After a run ends, its next step (a fix round, landing) takes a moment to show.
const SETTLE_MS: u64 = 45_000;
/// A blocked card Pitlane tries again within this long (seconds) keeps the batch open.
const RETRY_SOON: u64 = 15 * 60;
/// A look with nothing said: answers and moves are written straight to the board.
const LOOK: Duration = Duration::from_secs(5);
/// What is kept of what the batches said.
const TOLD: usize = 100;

pub(super) struct Hub {
    batches: Mutex<Vec<Batch>>,
    told: Mutex<(u64, VecDeque<Told>)>,
    wake: tokio::sync::Notify,
    pub(super) settle_ms: std::sync::atomic::AtomicU64,
}

impl Default for Hub {
    fn default() -> Self {
        Self { batches: Mutex::default(), told: Mutex::default(), wake: tokio::sync::Notify::new(), settle_ms: SETTLE_MS.into() }
    }
}

#[derive(Debug, Clone, Default)]
struct Batch {
    /// This very batch: one stopped and started again in the same repository is another.
    id: u64,
    repo: PathBuf,
    name: String,
    since: u64,
    into: Option<String>,
    direct: bool,
    instructions: String,
    delivery: Option<String>,
    cards: Vec<u32>,
    joining: Vec<u32>,
    /// Read and not understood: not read again in this batch.
    unread: HashSet<u32>,
    /// How many times each card came back to the queue and was taken again.
    again: HashMap<u32, u32>,
    /// Starts that failed: how many, when to try again, and why.
    failed: HashMap<u32, (u32, u64, String)>,
    key_ok: HashSet<u32>,
    needs_key: Option<NeedsKey>,
    /// It has cards ready and fewer agents than its share: the others leave it the free ones.
    hungry: bool,
    /// Its first pass is over: what comes to Queued from here on joined it.
    passed: bool,
}

/// A session that counts as one of the agents at work: a card's run, until only the judge has it.
fn takes_place(m: &RunMeta) -> bool {
    m.state.is_live() && !m.judging && m.kind == SessionKind::Run
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The Queued column without the cards at work, in board order.
fn queue_of(all: &[Card], live: &[u32]) -> Vec<u32> {
    all.iter().filter(|c| c.state == CardState::Queued && !live.contains(&c.id)).map(|c| c.id).collect()
}

fn live_cards(runs: &[RunMeta]) -> Vec<u32> {
    runs.iter().filter(|r| r.state.is_live()).flat_map(|r| r.cards()).collect()
}

impl Supervisor {
    pub(super) fn wake_batches(&self) {
        self.batch.wake.notify_one();
    }

    fn batches(&self) -> MutexGuard<'_, Vec<Batch>> {
        self.batch.batches.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell_batch(&self, repo: &Path, name: &str, what: What) {
        let mut t = self.batch.told.lock().unwrap_or_else(PoisonError::into_inner);
        t.0 += 1;
        let told = Told { seq: t.0, at: now_ms() / 1000, repo: repo.to_owned(), name: name.to_owned(), what };
        t.1.push_back(told);
        while t.1.len() > TOLD {
            t.1.pop_front();
        }
    }

    /// The batch `id` as it is now; `None` once it was stopped or ended.
    fn batch_now(&self, id: u64) -> Option<Batch> {
        self.batches().iter().find(|b| b.id == id).cloned()
    }

    fn change_batch(&self, id: u64, f: impl FnOnce(&mut Batch)) {
        if let Some(b) = self.batches().iter_mut().find(|b| b.id == id) {
            f(b);
        }
    }

    /// How many agents may work at once now: the governor's number, else the setting.
    fn agents_at_once(&self) -> u32 {
        if self.perf.enabled() { self.perf.allowed() } else { pit_core::prefs::Prefs::load(&self.cfg.home).max_agents.clamp(1, 16) }
    }

    /// The batches at work, and what they said after number `from`.
    pub fn batches_view(&self, from: u64) -> Batches {
        let total = self.agents_at_once();
        let list = self.batches();
        let n = list.len();
        let batches = list
            .iter()
            .enumerate()
            .map(|(i, b)| View {
                repo: b.repo.clone(),
                name: b.name.clone(),
                since: b.since,
                into: b.into.clone(),
                direct: b.direct,
                delivery: b.delivery.clone(),
                cards: b.cards.clone(),
                joining: b.joining.clone(),
                share: batch::share(total, n, i),
                total,
                needs_key: b.needs_key.clone(),
            })
            .collect();
        drop(list);
        let t = self.batch.told.lock().unwrap_or_else(PoisonError::into_inner);
        Batches { batches, told: t.1.iter().filter(|x| x.seq > from).cloned().collect(), seq: t.0 }
    }

    /// How long the batch waits after a run ended before it says a card will not move, for tests.
    pub fn batch_settle(&self, ms: u64) {
        self.batch.settle_ms.store(ms, Ordering::SeqCst);
    }

    pub fn batch_act(self: &Arc<Self>, repo: PathBuf, act: Act) -> Result<Batches> {
        self.still_open()?;
        let r = self.repo(&repo)?;
        match act {
            Act::Start { cards, into, direct, instructions } => self.start_batch(&r, cards, into, direct, instructions)?,
            Act::AllowKey { cards } => {
                let mut list = self.batches();
                let Some(b) = list.iter_mut().find(|b| b.repo == r.root) else { bail!("Run all is not working in {}", r.name) };
                b.key_ok.extend(cards);
                b.needs_key = None;
            }
            Act::Finish => {
                let b = self.batches().iter().find(|b| b.repo == r.root).cloned();
                match b {
                    Some(b) => self.end_batch(&b),
                    None => bail!("Run all is not working in {}", r.name),
                }
            }
            Act::Stop => {
                let gone: Vec<Batch> = self.batches().extract_if(.., |b| b.repo == r.root).collect();
                for b in gone {
                    self.tell_batch(&b.repo, &b.name, What::Stopped);
                }
            }
        }
        self.wake_batches();
        Ok(self.batches_view(u64::MAX))
    }

    /// Stop all: no batch starts anything more either.
    pub(super) fn stop_batches(&self) {
        let gone = std::mem::take(&mut *self.batches());
        for b in gone {
            self.tell_batch(&b.repo, &b.name, What::Stopped);
        }
    }

    fn start_batch(self: &Arc<Self>, r: &pit_core::Repo, ids: Vec<u32>, into: Option<String>, direct: bool, instructions: String) -> Result<()> {
        if ids.is_empty() {
            bail!("no card to work");
        }
        if self.batches().iter().any(|b| b.repo == r.root) {
            bail!("Run all already works in {}: move cards to Queued and it takes them", r.name);
        }
        // Into the Queued column first: what the batch works is on the board, whoever watches it.
        let (all, _) = cards::list(r)?;
        let (mut stayed, mut why) = (Vec::new(), String::new());
        for &id in &ids {
            if all.iter().any(|c| c.id == id && c.state == CardState::Queued) {
                continue;
            }
            if let Err(e) = self.move_card(r.root.clone(), id, MoveTo::Queue, None) {
                stayed.push(id);
                why = format!("{e:#}");
            }
        }
        let took: Vec<u32> = ids.into_iter().filter(|id| !stayed.contains(id)).collect();
        if took.is_empty() {
            bail!("{why}");
        }
        if !stayed.is_empty() {
            self.tell_batch(&r.root, &r.name, What::Stayed { cards: stayed, why });
        }
        // The delivery of that branch, joined or begun: its report grows with this round.
        let mut delivery = None;
        if let Some(into) = &into {
            match pit_core::delivery::begin(r, &self.cfg.home, into, direct, &instructions, &took) {
                Ok(d) => delivery = Some(d.id),
                Err(e) => self.tell_batch(&r.root, &r.name, What::NoDelivery { why: format!("{e:#}") }),
            }
        }
        let now = now_ms();
        let total = self.agents_at_once();
        {
            let mut list = self.batches();
            // Asked twice at the same moment: the first one works.
            if list.iter().any(|b| b.repo == r.root) {
                return Ok(());
            }
            let id = self.batch.told.lock().unwrap_or_else(PoisonError::into_inner).0 ^ (now << 12);
            list.push(Batch { id, repo: r.root.clone(), name: r.name.clone(), since: now / 1000, into, direct, instructions, delivery, cards: took, ..Default::default() });
        }
        let list = self.batches().clone();
        if list.len() > 1 {
            let at_work = self.places();
            let parts = list
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let share = batch::share(total, list.len(), i);
                    Part { name: b.name.clone(), share, over: at_work.iter().filter(|x| **x == b.repo).count() as u32 > share }
                })
                .collect();
            self.tell_batch(&r.root, &r.name, What::Split { parts, total });
        }
        Ok(())
    }

    /// The repositories of the sessions that take an agent's place now, one per session.
    fn places(&self) -> Vec<PathBuf> {
        self.live().values().filter(|l| takes_place(&l.meta)).map(|l| l.meta.repo.clone()).collect()
    }

    pub fn start_batches(self: &Arc<Self>) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                if me.batches().is_empty() {
                    me.batch.wake.notified().await;
                } else {
                    let _ = tokio::time::timeout(LOOK, me.batch.wake.notified()).await;
                }
                // Reading the boards and starting runs is plain blocking work.
                let sup = Arc::clone(&me);
                let _ = tokio::task::spawn_blocking(move || sup.pass_batches()).await;
            }
        });
    }

    fn pass_batches(self: &Arc<Self>) {
        let ids: Vec<u64> = self.batches().iter().map(|b| b.id).collect();
        for id in ids {
            if self.still_open().is_err() {
                return;
            }
            if let Err(e) = self.pass(id) {
                eprintln!("pitd: Run all: {e:#}");
            }
        }
    }

    /// Starts every Queued card that can start now: read, no open question, nothing that must
    /// land first, and room for it. With nothing left that moves, the batch ends.
    fn pass(self: &Arc<Self>, id: u64) -> Result<()> {
        let Some(b) = self.batch_now(id) else { return Ok(()) };
        let r = self.repo(&b.repo)?;
        let (all, _) = cards::list(&r)?;
        let runs: Vec<RunMeta> = self.sessions(Some(&b.repo))?;
        let live = live_cards(&runs);
        let last_here = |c: u32| {
            runs.iter().filter(|m| m.kind == SessionKind::Run && m.works(c) && m.started_at + 5 >= b.since).max_by_key(|m| (m.started_at, m.round))
        };
        // You stopped its run in this batch: it waits in Queued for the next Start.
        let stopped = |c: u32| last_here(c).is_some_and(|m| m.state == RunState::Stopped);
        let now = now_ms() / 1000;
        let queued = queue_of(&all, &live);
        let get = |c: u32| all.iter().find(|x| x.id == c);

        // Cards nobody read yet are read first; their questions are asked, and then they start.
        let unread: Vec<u32> = queued.iter().copied().filter(|c| get(*c).is_some_and(|x| x.analyzed.is_none()) && !b.unread.contains(c) && !b.joining.contains(c)).collect();
        if !unread.is_empty() && b.joining.is_empty() {
            self.read_joining(&b, unread);
        }
        let q: Vec<u32> = queued
            .iter()
            .copied()
            .filter(|c| get(*c).is_some_and(|x| x.analyzed.is_some()) && !stopped(*c) && b.again.get(c).copied().unwrap_or(0) < AGAIN)
            .collect();
        let more: Vec<u32> = q.iter().copied().filter(|c| !b.cards.contains(c)).collect();
        if !more.is_empty() {
            self.change_batch(id, |b| b.cards.extend(&more));
            if b.passed {
                let asking = more.iter().filter(|c| get(**c).is_some_and(|x| x.open_questions() > 0)).count();
                self.tell_batch(&b.repo, &b.name, What::Joined { cards: more.clone(), asking });
            }
        }
        let mine_all: Vec<u32> = b.cards.iter().chain(&more).copied().collect();
        let ready: Vec<u32> = q
            .iter()
            .copied()
            .filter(|c| get(*c).is_some_and(|x| x.open_questions() == 0))
            .filter(|c| b.failed.get(c).is_none_or(|(n, at, _)| *n < TRIES && *at <= now))
            .collect();

        let total = self.agents_at_once();
        let (n, i, others_hungry) = {
            let list = self.batches();
            let i = list.iter().position(|x| x.id == id).unwrap_or(0);
            (list.len(), i, list.iter().any(|x| x.id != id && x.hungry))
        };
        let share = batch::share(total, n, i);
        let way = batch::on_its_way(&all, &live, &q, &mine_all);
        let mut busy = live.clone();
        let mut started: Vec<u32> = Vec::new();
        let mut hungry = false;
        let mut need_key = None;
        for (at, &c) in ready.iter().enumerate() {
            if self.batch_now(id).is_none() {
                return Ok(());
            }
            if started.contains(&c) {
                continue;
            }
            // Read again for each: a session counts from the moment it starts, everywhere.
            let places = self.places();
            let (on_mac, mine) = (places.len() as u32, places.iter().filter(|x| **x == b.repo).count() as u32);
            if on_mac >= total {
                hungry = mine < share;
                break;
            }
            if mine >= share && others_hungry {
                break;
            }
            // Directly in one branch: one card at a time, in board order.
            if b.direct && (!started.is_empty() || live.iter().any(|x| get(*x).is_some_and(|x| x.target == b.into))) {
                break;
            }
            if batch::held(c, &all, &busy, &way).is_some() {
                continue;
            }
            let waiting: Vec<u32> = ready.iter().copied().filter(|x| *x != c && !started.contains(x)).collect();
            let free = (total - on_mac).min(share.saturating_sub(mine));
            let crowded = waiting.iter().filter(|x| batch::held(**x, &all, &busy, &way).is_none()).count() as u32 + 1 > free;
            let opts = StartOpts {
                allow_api_key: self.batch_now(id).is_some_and(|b| b.key_ok.contains(&c)),
                into: b.into.clone(),
                direct: b.direct,
                instructions: Some(b.instructions.clone()).filter(|s| !s.trim().is_empty()),
                autopilot: true,
                beside: waiting,
                crowded,
                ..Default::default()
            };
            match self.start(b.repo.clone(), c, None, opts) {
                Ok(m) => {
                    let took: Vec<u32> = m.cards().collect();
                    self.change_batch(id, |b| {
                        for x in &took {
                            // Taken again: its run closed one stage of a larger card, or it was freed.
                            if last_here(*x).is_some() {
                                *b.again.entry(*x).or_default() += 1;
                            }
                            b.failed.remove(x);
                        }
                    });
                    started.extend(&took);
                    busy.extend(&took);
                }
                Err(e) => {
                    let text = format!("{e:#}");
                    if let Some(why) = text.strip_prefix(NEEDS_API_KEY) {
                        // Asked once, and tried again at each pass: the limit may have lifted.
                        let need = NeedsKey { cards: ready[at..].iter().copied().filter(|x| !started.contains(x)).collect(), why: why.to_owned() };
                        if b.needs_key.is_none() {
                            self.tell_batch(&b.repo, &b.name, What::NeedsKey { cards: need.cards.clone(), why: need.why.clone() });
                        }
                        need_key = Some(need);
                        break;
                    }
                    let why = text.lines().next().unwrap_or_default().to_owned();
                    let tries = b.failed.get(&c).map_or(1, |f| f.0 + 1);
                    if tries == 1 {
                        self.tell_batch(&b.repo, &b.name, What::Failed { card: c, why: why.clone() });
                    }
                    self.change_batch(id, |b| {
                        b.failed.insert(c, (tries, now + 15 * u64::from(tries), why));
                    });
                }
            }
        }
        self.change_batch(id, |b| {
            b.hungry = hungry;
            b.passed = true;
            b.needs_key = need_key;
        });
        if !started.is_empty() {
            let left = q.iter().filter(|c| !started.contains(c)).count();
            self.tell_batch(&b.repo, &b.name, What::Started { cards: started, left });
            return Ok(());
        }
        self.close_if_still(id)
    }

    /// Nothing at work and nothing landing: whatever still waits waits on something that will not
    /// move by itself. Run all never stalls in silence: each such card goes to Blocked with why,
    /// and the batch ends. What waits on you (questions, the API key) keeps it open.
    fn close_if_still(self: &Arc<Self>, id: u64) -> Result<()> {
        // Read again: what happened during the pass counts.
        let Some(b) = self.batch_now(id) else { return Ok(()) };
        let r = self.repo(&b.repo)?;
        let runs = self.sessions(Some(&b.repo))?;
        let landing = self.queue_list(Some(&b.repo)).iter().any(|j| j.state.is_open());
        if landing || !b.joining.is_empty() || b.needs_key.is_some() || runs.iter().any(|m| m.state.is_live()) {
            return Ok(());
        }
        let ended = runs.iter().filter(|m| m.cards().any(|c| b.cards.contains(&c))).filter_map(|m| m.ended_at).max().unwrap_or(0);
        if now_ms().saturating_sub(ended * 1000) < self.batch.settle_ms.load(Ordering::SeqCst) {
            return Ok(());
        }
        let (all, _) = cards::list(&r)?;
        let stopped = |c: u32| {
            runs.iter().filter(|m| m.kind == SessionKind::Run && m.works(c) && m.started_at + 5 >= b.since).max_by_key(|m| (m.started_at, m.round)).is_some_and(|m| m.state == RunState::Stopped)
        };
        let queued = queue_of(&all, &[]);
        let way = batch::on_its_way(&all, &[], &queued, &[]);
        let why = |c: &Card| -> Option<String> {
            match c.state {
                CardState::Queued if stopped(c.id) => None,
                CardState::Queued if b.again.get(&c.id).copied().unwrap_or(0) >= AGAIN => Some(format!("It came back {AGAIN} times without being finished.")),
                CardState::Queued if c.analyzed.is_none() => Some("Claude could not analyse it.".into()),
                CardState::Queued if b.failed.get(&c.id).is_some_and(|f| f.0 >= TRIES) => Some(format!("It did not start: {}.", b.failed[&c.id].2.trim_end_matches('.'))),
                // Open questions are yours already: the batch waits for the answers.
                CardState::Queued if c.open_questions() > 0 => None,
                CardState::Queued => batch::held(c.id, &all, &[], &way).map(|h| format!("{h}.")),
                CardState::Review if b.cards.contains(&c.id) => Some(format!("Its work did not land in {}. See the run and the notes above.", b.into.as_deref().unwrap_or("its branch"))),
                CardState::Running | CardState::Verifying if b.cards.contains(&c.id) => Some("Its run ended without handing the card back.".into()),
                _ => None,
            }
        };
        let stuck: Vec<(u32, String)> = all.iter().filter_map(|c| Some((c.id, why(c)?))).collect();
        for (c, why) in &stuck {
            cards::note(&r, *c, "pitlane", &format!("Run all could not take this card further: {why} It waits for you in Blocked; the rest of the batch went on."))?;
            cards::update(&r, *c, CardPatch { state: Some(CardState::Blocked), ..Default::default() })?;
        }
        if !stuck.is_empty() {
            self.tell_batch(&b.repo, &b.name, What::Blocked { cards: stuck.iter().map(|x| x.0).collect() });
        }
        // What is left in Queued and may still go: with questions open, or tried again in a moment.
        let soon = now_ms() / 1000 + RETRY_SOON;
        let left = queued.iter().any(|c| !stuck.iter().any(|s| s.0 == *c) && !stopped(*c))
            // Pitlane tries it again by itself in a moment (a network that failed): still this round.
            || all.iter().any(|c| c.state == CardState::Blocked && b.cards.contains(&c.id) && c.blocked.as_ref().and_then(|x| x.retry_at).is_some_and(|at| at <= soon));
        if !left {
            self.end_batch(&b);
        }
        Ok(())
    }

    /// The round is over and joins its delivery's report. What the person asked for the end runs
    /// when they deliver it.
    fn end_batch(self: &Arc<Self>, b: &Batch) {
        // Only who takes it out ends it: a pass and a person may both ask at the same moment.
        if self.batches().extract_if(.., |x| x.id == b.id).next().is_none() {
            return;
        }
        let done = |all, cost_usd, error| What::Done { cards: b.cards.len(), into: b.into.clone(), all, cost_usd, error };
        let what = match &b.delivery {
            None => done(b.cards.len(), 0.0, None),
            Some(d) => match self.repo(&b.repo).and_then(|r| pit_core::delivery::end_round(&r, &self.cfg.home, d, &b.cards)) {
                Ok(r) => done(r.cards.len(), r.cost_usd, None),
                Err(e) => done(b.cards.len(), 0.0, Some(format!("{e:#}"))),
            },
        };
        self.tell_batch(&b.repo, &b.name, what);
        self.wake_batches();
    }

    /// Claude reads cards that came to Queued unread; the batch takes them once it did.
    fn read_joining(self: &Arc<Self>, b: &Batch, ids: Vec<u32>) {
        self.change_batch(b.id, |b| b.joining = ids.clone());
        let (me, b) = (Arc::clone(self), b.clone());
        tokio::spawn(async move {
            let read = me.analyze(b.repo.clone(), ids.clone()).await;
            let why = match &read {
                Err(e) => Some(format!("{e:#}")),
                Ok(v) => v["analyzed"].as_array().into_iter().flatten().find_map(|a| a["error"].as_str().map(str::to_owned)),
            };
            let still: Vec<u32> = match me.repo(&b.repo) {
                Ok(r) => ids.iter().copied().filter(|c| cards::get(&r, *c).is_ok_and(|c| c.analyzed.is_none())).collect(),
                Err(_) => ids,
            };
            if !still.is_empty() && me.batch_now(b.id).is_some() {
                me.tell_batch(&b.repo, &b.name, What::Unread { cards: still.clone(), why: why.unwrap_or_default() });
            }
            me.change_batch(b.id, |b| {
                b.joining.clear();
                b.unread.extend(still);
            });
            me.wake_batches();
        });
    }
}
