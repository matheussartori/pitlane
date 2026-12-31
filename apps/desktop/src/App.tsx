// The shell: top bar, the current screen, the Tower. Inbox, Board and Lanes read the repository; Ledger arrives with runs.
import { For, Match, Show, Switch, createEffect, createSignal, on, onCleanup, onMount } from "solid-js";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { systemNotify } from "./notify";
import { NEEDS_API_KEY, api, dictation, isLive, onRun, type Lane, type Report, type RepoEntry, type RunMeta, type Settings, byRecent, isOpenJob } from "./api";
import { AccountsSheet } from "./accounts";
import { UsageView } from "./usage";
import { PerformanceView } from "./performance";
import { ReviewScreen } from "./review";
import { RunScreen } from "./run";
import { BoardView, NewCardSheet } from "./board";
import { CardSheet, QuestionsSheet } from "./cardsheet";
import { openQuestions, place, works } from "./cards";
import { Palette, type Command } from "./palette";
import { InboxView } from "./inbox";
import { Icon, type IconName } from "./icons";
import { LanesView, Tower, queuedGroup } from "./lanes";
import { TerminalScreen, openTerminal, startTerminals, terminalAt, terminalsWanting } from "./terminals";
import { st as termFold, toggleFold } from "./terminals/model";
import { agentSessions, agentsWanting, agentsWorking, kindLabel, selectAgent, setAgentsRepo, startAgents } from "./store/agents";
import { setAnalysisAsker } from "./store/analysis";
import { PreviewScreen } from "./preview";
import { CodeScreen, prewarmCode, rethemeCode, setCodePlaces } from "./code";
import { codeRoot, openInCode, resetCodeRoot } from "./store/code";
import { SettingsScreen } from "./settings";
import { ReportsView } from "./reports";
import { loadPrefs, prefs } from "./prefs";
import { CleanSheet, ConcludeSheet, NewLaneSheet, ProjectSheet, RunAllSheet, ShipSheet } from "./sheets";
import { DeliveryTracks, shownDeliveries, type DeliveryMove } from "./deliveries";
import { ScreenBoundary, Toasts, dismissable, installTips, toast } from "./ui";
import { TOWER_W } from "./layout";
import { plural, t } from "./i18n";
import { money, msg, tilde } from "./format";
import { cards, dropCardPoll, dropLoads, error, fetchedAt, fetching, isLanding, jobs, load, loadCards, loadQueue, loadReports, loadRuns, problems, queueAll, dequeue, quota, reports, repo, runs, setCards, setError, setFetchedAt, setFetching, setJobs, setProblems, setQuota, setRepo, setReports, setRuns, setYard, yard } from "./store/repo";
import { createRunAll, batchIds, phaseIn, agentShare } from "./runall";
import { shortcuts } from "./shortcuts";
import { inTerminal, isMac, keyLabel, onlyMod } from "./platform";

export type Tab = "inbox" | "board" | "lanes" | "ledger" | "reports" | "performance" | "code" | "preview" | "terminal" | "settings";
export type SheetState =
  | { kind: "ship"; lane: Lane; to: string }
  | { kind: "clean" }
  | { kind: "new" }
  | { kind: "card"; id: number }
  | { kind: "new-card" }
  | { kind: "accounts" }
  | { kind: "project" }
  /** `cards`: questions from cards analysed on their own (not Run all's). */
  | { kind: "questions"; cards?: number[] }
  | { kind: "run-all"; ids: number[] }
  | { kind: "conclude"; id?: string; move?: DeliveryMove; stage?: string }
  | null;

/** How a delivery is concluded, as chosen on the Board. */
export interface ConcludeChoice {
  report: Report;
  /** The branches picked to take the work, in order: stages (dev, main) or other lanes. */
  targets: string[];
  /** The ones of them that will get something: the others have it all already. */
  to: string[];
  merge: boolean;
  /** What must pass first, before anything goes into the targets; empty: nothing. */
  before: string;
  /** What the closing session does once everything is in; empty: nothing. */
  instructions: string;
  /** It stays open once it got there: sent to dev to try it. */
  keepOpen?: boolean;
  /** Once in production: its branches and worktrees go, in every repository. */
  clean?: boolean;
  /** Once in production: production goes into integration. */
  sync?: boolean;
  /** How many branches were pending when the sheet closed. */
  pending: number;
}

const TAB_KEY = "pitlane.tab";
const isTab = (t: string | null): t is Tab => t === "inbox" || t === "board" || t === "lanes" || t === "ledger" || t === "reports" || t === "performance" || t === "code" || t === "preview" || t === "terminal" || t === "settings";
/** The screen lives in the URL hash (#board), falling back to the last one used. */
function savedTab(): Tab {
  const hash = location.hash.replace(/^#\/?/, "");
  if (isTab(hash)) return hash;
  try {
    const t = localStorage.getItem(TAB_KEY);
    return isTab(t) ? t : "lanes";
  } catch {
    return "lanes";
  }
}

/** `/Users/me/Projects/a/b/c/repo` → `~/Projects/…/c/repo`: short, and still the right folder. */
function shortPath(p: string): string {
  const home = tilde(p);
  const parts = home.split("/").filter(Boolean);
  return parts.length > 4 ? [parts[0], parts[1], "…", ...parts.slice(-2)].join("/") : home;
}


export default function App() {
  const [settings, setSettings] = createSignal<Settings>({ repos: [], last: null });
  const [tab, setTabSignal] = createSignal<Tab>(savedTab());
  // The Tower stays folded until you open it; the rail's Lanes count already says when a lane needs you.
  const [towerOpen, setTowerOpenSignal] = createSignal((() => {
    try {
      return localStorage.getItem("pitlane.tower") === "open";
    } catch {
      return false;
    }
  })());
  const toggleTower = () => {
    const open = !towerOpen();
    setTowerOpenSignal(open);
    try {
      localStorage.setItem("pitlane.tower", open ? "open" : "closed");
    } catch {
      /* private window: the choice simply is not remembered */
    }
  };
  // On the Terminal screen, which has no Tower, ⌘\ and the rail's button fold its sidebar instead.
  const sideFolds = () => tab() === "terminal";
  const toggleSide = () => (sideFolds() ? toggleFold() : toggleTower());
  const towerHere = () => towerOpen() && !["lanes", "terminal", "code", "preview", "settings"].includes(tab());
  const setTab = (t: Tab) => {
    setTabSignal(t);
    setRunView(null);
    setReviewView(null);
    history.replaceState(null, "", `#${t}`);
    try {
      localStorage.setItem(TAB_KEY, t);
    } catch {
      /* private window: the tab simply is not remembered */
    }
  };
  const runFromHash = () => {
    const m = /^#run\/(.+)$/.exec(location.hash);
    return m ? decodeURIComponent(m[1]!) : null;
  };
  const [runView, setRunView] = createSignal<string | null>(runFromHash());
  const openRun = (id: string) => {
    location.hash = `#run/${encodeURIComponent(id)}`;
  };
  const reviewFromHash = () => {
    const m = /^#review\/(\d+)$/.exec(location.hash);
    return m ? Number(m[1]) : null;
  };
  const [reviewView, setReviewView] = createSignal<number | null>(reviewFromHash());
  const openReview = (card: number) => {
    location.hash = `#review/${card}`;
  };
  /** The card's latest run: the highest review round, then the newest. */
  const lastRun = (card: number) =>
    (runs() ?? []).filter((r) => works(r, card)).sort((a, b) => (b.round ?? 0) - (a.round ?? 0) || b.started_at - a.started_at)[0];
  const [now, setNow] = createSignal(Date.now());
  const [selected, setSelected] = createSignal<string | null>(null);
  // The browser preview opens a sheet from the address (`?sheet=accounts`), to look at it without clicking.
  const [sheet, setSheet] = createSignal<SheetState>(import.meta.env.DEV && new URLSearchParams(location.search).get("sheet") === "accounts" ? { kind: "accounts" } : null);
  const [menu, setMenu] = createSignal(false);
  const [repoFilter, setRepoFilter] = createSignal("");
  /** The switcher's list: pinned, then the latest opened; filtered when the list is long. */
  const switcherRepos = () => {
    const q = repoFilter().trim().toLowerCase();
    const all = byRecent(settings().repos);
    return q ? all.filter((r) => r.name.toLowerCase().includes(q) || r.path.toLowerCase().includes(q)) : all;
  };
  const [palette, setPalette] = createSignal(false);
  /** Presence in force, read each time ⌘K opens so its entry offers the other mode. */
  const [presence, setPresence] = createSignal<"here" | "away" | null>(null);
  createEffect(on(palette, (open) => open && void api.presence().then((p) => setPresence(p.mode)).catch(() => setPresence(null))));
  let repoBox: HTMLDivElement | undefined;
  dismissable(() => repoBox, menu, () => setMenu(false));
  const [booted, setBooted] = createSignal(false);
  const [checkingOut, setCheckingOut] = createSignal<string | null>(null);

  async function checkout(lane: Lane) {
    const path = repo();
    if (!path || checkingOut()) return;
    setCheckingOut(lane.branch);
    try {
      const r = await api.newLane(path, lane.branch);
      toast(
        {
          tone: r.setup_ok === false ? "fail" : "done",
          title: t("{branch} checked out, tracking {base}", { branch: r.branch, base: r.base }),
          body: r.setup_ok === false ? t("{path}. The setup command failed.", { path: r.path }) : r.path,
          action: { label: t("Copy path"), run: () => void navigator.clipboard.writeText(r.path) },
        },
        12000,
      );
      await load(false);
    } catch (e) {
      toast({ tone: "fail", title: t("{branch} not checked out", { branch: lane.branch }), body: msg(e) });
    } finally {
      setCheckingOut(null);
    }
  }

  // Lanes shows the open deliveries and their moves, and Run all on the Board chooses among them.
  createEffect(on([tab, repo], ([t]) => (t === "reports" || t === "board" || t === "lanes") && void loadReports()));
  createEffect(() => dictation.setRepo(repo() ?? null));

  /** A file of a lane (its worktree) or of the repository, in the Code screen. */
  function codeFile(branch: string | null | undefined, file: string) {
    const path = repo();
    if (!path) return;
    const wt = yard()?.lanes.find((l) => l.branch === branch)?.worktree?.path;
    openInCode(wt ?? path, file);
    setRunView(null);
    setReviewView(null);
    setTab("code");
  }

  // A screen change closes the repository menu.
  createEffect(on(tab, () => setMenu(false), { defer: true }));

  // VS Code loads in the background on the repository, so the Code tab opens at once.
  createEffect(on(repo, (r) => r && prewarmCode(r)));
  createEffect(on(repo, resetCodeRoot, { defer: true }));
  createEffect(on(repo, (r) => setAgentsRepo(r)));
  // VS Code's own folder picker offers the repository and the lanes' worktrees.
  createEffect(() => {
    const r = repo();
    if (r) setCodePlaces(r, current()?.name ?? t("repository"), yard()?.lanes ?? [], yard()?.head);
  });

  async function terminalIn(lane: Lane | undefined) {
    const path = repo();
    if (!path) return;
    const ok = lane?.worktree
      ? await openTerminal(lane.worktree.path, lane.branch)
      : await openTerminal(path, current()?.name ?? t("repository"));
    if (ok) setTab("terminal");
  }

  /** Lanes that finished while you were away, told together once the last one ends. */
  const doneAway: RunMeta[] = [];

  function notify(run: string, detail: string) {
    if (!prefs().notify_approvals) return;
    void systemNotify(() => {
      const m = (runs() ?? []).find((r) => r.id === run);
      return m ? t("#{card} {title} is waiting for you", { card: m.card, title: m.card_title }) : t("An agent is waiting for you");
    }, detail);
  }

  /** `fresh`: start over instead of resuming the card's stopped session. */
  async function startRun(card: number, allowApiKey = false, fresh = false) {
    const path = repo();
    if (!path) return;
    try {
      const m = await api.runStart(path, card, allowApiKey, null, false, null, false, fresh);
      void api.runFollow(m.id, 0).catch(() => {});
      await loadRuns();
      void loadCards();
      // The run works in the background: the card closes and you stay where you were.
      setSheet(null);
      toast({ tone: "done", title: t("#{card} is running", { card }), body: t("Claude Code works it in the background."), action: { label: t("Open the run"), run: () => openRun(m.id) } });
    } catch (e) {
      const text = msg(e);
      if (text.startsWith(NEEDS_API_KEY)) {
        // The route reached a paid option: never taken without a yes.
        toast(
          {
            tone: "info",
            title: t("Only the API key can take this card now"),
            body: t("{why}. It is paid per token.", { why: text.slice(NEEDS_API_KEY.length) }),
            action: { label: t("Use the API key"), run: () => void startRun(card, true, fresh) },
          },
          0,
        );
        return;
      }
      toast({ tone: "fail", title: t("Card #{card} did not start", { card }), body: text });
    }
  }

  // Run all: its session, its steps and the effects that keep it going live in runall.ts.
  const { plan, phase, queue, joining, analyse, analyseInto, analysed, startDev, finishBatch, stopRunAll } = createRunAll({ sheet, setSheet, setTab, switchTo, nameOf: (path) => settings().repos.find((r) => r.path === path)?.name });

  // Concluding a delivery, from the Board: its pending branches are merged, the closing session
  // runs, then it is concluded. It takes a while (Claude may resolve conflicts); the Board shows it.
  const openDeliveries = () => (reports() ?? []).filter((r) => r.delivery && r.delivery.closed_at == null);
  const [asked, setConcluding] = createSignal<string | null>(null);
  // The daemon carries a conclusion out as a session of its own: one at work says so too, after
  // the app reloaded or when it was started elsewhere.
  const concluding = () => asked() ?? agentSessions().find((m) => m.kind === "conclude" && isLive(m.state) && openDeliveries().some((d) => d.id === m.delivery))?.delivery ?? null;
  async function conclude(c: ConcludeChoice) {
    const r = c.report;
    if (concluding()) return;
    setConcluding(r.id);
    const branch = r.into ?? "";
    const to = c.to.join(", ");
    if (c.to.length || (c.merge && c.pending > 0) || c.before || c.instructions)
      toast({
        tone: "info",
        title: c.keepOpen ? t("Sending {branch} to {to}", { branch, to }) : t("Delivering {branch}", { branch }),
        body: c.before
          ? c.to.length
            ? t("Claude does what must pass first until it passes, then {branch} goes into {to}. Follow it in Terminal › Agents and Lanes.", { branch, to })
            : t("Claude does what must pass first until it passes. Follow it in Terminal › Agents.")
          : c.to.length
            ? t("What is pending joins {branch}, Claude resolves any conflict, then {branch} goes into {to}. Follow it in Terminal › Agents and Lanes.", { branch, to })
            : c.merge && c.pending > 0
              ? plural(c.pending, "{n} branch is merged into {to} first; Claude resolves any conflict. Follow it in Terminal › Agents.", "{n} branches are merged into {to} first; Claude resolves any conflict. Follow it in Terminal › Agents.", { to: branch })
              : t("Claude does what you asked for the end. Follow it in Terminal › Agents."),
      });
    try {
      const out = await api.deliveryClose(r.repo, r.id, c.targets, c.merge, c.before, c.instructions, { keepOpen: c.keepOpen, clean: c.clean, sync: c.sync });
      if (c.keepOpen) {
        toast({ tone: "done", title: c.to.length ? t("{branch} is in {to}; the delivery stays open", { branch, to }) : t("Nothing to send: {branch} is all there already", { branch }) });
        return;
      }
      const failed = out.finish != null && !out.finish.ok;
      const merged = out.finish?.merged?.length ?? 0;
      const went = [out.finish?.shipped ?? []].flat();
      toast(
        {
          tone: failed ? "fail" : "done",
          title: failed
            ? t("Delivered, but the closing step did not finish")
            : went.length
              ? t("Delivered: {branch} is in {to}", { branch, to: went.join(", ") })
              : t("Delivery closed"),
          body:
            (merged > 0 ? plural(merged, "{n} branch merged into {to}.", "{n} branches merged into {to}.", { to: branch }) + " " : "") +
            `${branch} · ${plural(out.cards.length, "{n} card", "{n} cards")} · ${money(out.cost_usd)}`,
          action: { label: t("Open the report"), run: () => setTab("reports") },
        },
        failed ? 0 : undefined,
      );
    } catch (e) {
      toast({ tone: "fail", title: t("The delivery did not go through"), body: msg(e) }, 0);
    } finally {
      setConcluding(null);
      void loadReports();
      void loadCards();
      void loadQueue();
    }
  }
  // One this app did not wait for (it reloaded meanwhile) ended: the report and the Board catch up.
  createEffect(
    on(concluding, (now, before) => {
      if (before && !now && !asked()) {
        void loadReports();
        void loadCards();
        void loadQueue();
      }
    }),
  );

  // Cards analysed on their own: their questions come up once the cards are read again, at once
  // when you are in that repository with nothing else open, else from the toast's Answer. While
  // you answer (the questions sheet, or the Inbox) they join what you answer, quietly: no sheet
  // over the Inbox, no notice about what is already in front of you.
  setAnalysisAsker({
    auto: (path, ids) => {
      if (path !== repo()) return false;
      const s = sheet();
      const answering = (s?.kind === "questions" && !!s.cards) || (!s && here("inbox"));
      if (answering) {
        if (ids.length > 0 && s?.kind === "questions" && s.cards) setSheet({ kind: "questions", cards: [...new Set([...s.cards, ...ids])] });
        if (ids.length > 0) void loadCards();
        return true;
      }
      if (s || ids.length === 0) return false;
      void loadCards().then(() => path === repo() && !sheet() && setSheet({ kind: "questions", cards: ids }));
      return true;
    },
    open: (path, ids) => void Promise.resolve(path === repo() ? loadCards() : switchTo(path)).then(() => setSheet({ kind: "questions", cards: ids })),
  });

  async function switchTo(path: string) {
    setMenu(false);
    if (path === repo()) return;
    // A card, review, run or sheet belongs to the repository it opened in: the next one opens clean,
    // on the same screen (else it would say the card is not found).
    if (repo()) {
      setSheet(null);
      if (runView() || reviewView() != null) setTab(tab());
    }
    const at = Math.floor(Date.now() / 1000);
    setSettings((s) => ({ ...s, repos: s.repos.map((r) => (r.path === path ? { ...r, opened: at } : r)) }));
    // Run all belongs to the repository it started in, and keeps going there while another one is open.
    dropLoads();
    setRepo(path);
    setYard(null);
    setCards(null);
    setRuns(null);
    // Nothing of the last repository stays on screen while this one's loads.
    setJobs([]);
    setQuota(null);
    setReports(null);
    setProblems([]);
    setError(null);
    setFetchedAt(null);
    setSelected(null);
    setFetching(false);
    void api.selectRepo(path).catch(() => {});
    void loadCards();
    void loadRuns();
    void loadQueue();
    await load(false); // local refs first: instant
    await load(true); // then fetch and GitHub
  }

  /** After the list changed: if the open repository left it, open the next one. */
  async function reposChanged(s: Settings) {
    setSettings(s);
    if (repo() && !s.repos.some((r) => r.path === repo())) {
      const next = s.last ?? s.repos[0]?.path;
      if (next) await switchTo(next);
    }
  }

  async function forgetRepo(r: RepoEntry) {
    if (!window.confirm(t("Take {name} off Pitlane’s list? Nothing on disk changes, and you can add it again.", { name: r.name }))) return;
    try {
      await reposChanged(await api.removeRepo(r.path));
    } catch (e) {
      toast({ tone: "fail", title: t("Not removed"), body: msg(e) });
    }
  }

  async function pinRepo(r: RepoEntry) {
    try {
      setSettings(await api.pinRepo(r.path, !r.pinned));
    } catch (e) {
      toast({ tone: "fail", title: t("Not pinned"), body: msg(e) });
    }
  }

  async function addRepo() {
    setMenu(false);
    const dir = await openDialog({ directory: true, multiple: false, title: t("Choose a git repository") });
    if (typeof dir !== "string") return;
    try {
      const entry = await api.addRepo(dir);
      setSettings(await api.settings());
      await switchTo(entry.path);
    } catch (e) {
      toast({ tone: "fail", title: t("Not added"), body: msg(e) });
    }
  }

  onMount(() => {
    installTips();
    void startTerminals();
    void startAgents();
    // Boot without holding the listeners below: the first fetch can be slow or offline.
    void (async () => {
      try {
        const s = await api.settings();
        setSettings(s);
        loadPrefs(s.prefs);
        const start = s.last ?? s.repos[0]?.path;
        if (start) await switchTo(start);
      } catch (e) {
        setError(msg(e));
      } finally {
        setBooted(true);
      }
      // A daemon from another build (started by an older pit): said, never restarted from here.
      try {
        const other = await api.daemonMismatch();
        if (other)
          toast(
            {
              tone: "fail",
              title: t("The daemon is from another build of Pitlane"),
              body: t("It may not understand this app. Once its agents finish, quit and reopen Pitlane so it starts its own. ({detail})", { detail: other }),
            },
            0,
          );
      } catch {
        /* the browser preview */
      }
      // Pitlane closed with work in the merge queue: it waits for a yes.
      try {
        const n = await api.queuePaused();
        if (n > 0)
          toast(
            {
              tone: "info",
              title: t("The merge queue is paused ({n} waiting)", { n }),
              body: t("It paused when Pitlane closed. Nothing ships until you resume it."),
              action: { label: t("Resume"), run: () => void api.queueResume().then(() => loadQueue(), (e) => toast({ tone: "fail", title: t("Could not resume the queue"), body: msg(e) })) },
            },
            0,
          );
      } catch {
        /* the browser preview */
      }
    })();

    // The clock ticks every second while an agent runs, every 30 s otherwise.
    const tick = setInterval(() => {
      if ((runs() ?? []).some((r) => isLive(r.state)) || Date.now() - now() >= 30_000) setNow(Date.now());
    }, 1000);
    let offRun = () => {};
    let unmounted = false;
    void onRun(
      (run, _i, e) => {
        if (e.kind !== "approval" && e.kind !== "decided" && e.kind !== "progress") return;
        void loadRuns();
        // Not looking at Pitlane: say so where the person is.
        if (e.kind === "approval" && !document.hasFocus()) notify(run, e.approval.detail || e.approval.tool);
      },
      async (_run, m) => {
        const fresh = loadRuns();
        const cardsFresh = loadCards();
        void load(false);
        if (!m || !prefs().notify_runs || document.hasFocus()) return;
        // A failure needs you now. A finished lane waits until every running lane is done:
        // one notification when the whole batch is ready, not one per card.
        if (m.state === "failed") {
          // Unless Pitlane carries on by itself: more turns in the same session, or a retry it set.
          if (m.goes_on) return;
          await cardsFresh;
          if (m.repo === repo() && cards()?.find((c) => c.id === m.card)?.blocked?.retry_at) return;
          void systemNotify(t("#{card} {title} stopped", { card: m.card, title: m.card_title }), t("The run failed. Open it in Pitlane to see why."));
          return;
        }
        if (m.state !== "done") return;
        doneAway.push(m);
        await fresh;
        if ((runs() ?? []).some((r) => r.id !== m.id && isLive(r.state))) return;
        const done = doneAway.splice(0);
        if (done.length === 1)
          void systemNotify(
            t("#{card} {title} is ready for review", { card: m.card, title: m.card_title }),
            m.verdict === "changes" ? t("The judge still asks for changes. Its findings and what to do next are on the review.") : t("The agent finished. Its checks and the review are waiting in Pitlane."),
          );
        else void systemNotify(t("All {n} lanes finished", { n: done.length }), done.map((d) => `#${d.card} ${d.card_title}`).join(" · "));
      },
    ).then((off) => {
      // Unmounted before the listener came back: let it go at once.
      if (unmounted) off();
      else offRun = off;
    });
    const onHash = () => {
      const r = runFromHash();
      setRunView(r);
      const rv = reviewFromHash();
      setReviewView(rv);
      if (!r && rv == null) {
        const t = location.hash.replace(/^#\/?/, "");
        if (isTab(t)) setTabSignal(t);
      }
    };
    window.addEventListener("hashchange", onHash);
    // A file opened from a terminal (or elsewhere) shows the Code screen.
    const onShowCode = () => {
      setRunView(null);
      setReviewView(null);
      setTab("code");
    };
    window.addEventListener("pitlane-show-code", onShowCode);
    // A card made elsewhere (a failed command in a terminal) asks to be opened.
    const onOpenCard = (e: Event) => setSheet({ kind: "card", id: (e as CustomEvent<number>).detail });
    window.addEventListener("pitlane-open-card", onOpenCard);
    const onTheme = () => rethemeCode();
    window.addEventListener("pitlane-theme", onTheme);
    // Coming back to the window: recheck local state (cheap, no network).
    const onFocus = () => {
      doneAway.length = 0; // you are back: the board shows what finished
      void loadCards();
      void loadRuns();
      void loadQueue();
      if (!fetching() && !sheet()) void load(false);
    };
    // Agents write cards through MCP while the app is open: pick them up within a few seconds.
    // One of each at a time: a new read drops the answer of the one on its way, so when the daemon
    // answers slower than the pace (a loaded Mac) polling over it would never show anything.
    const reading = new Set<string>();
    const once = (what: string, read: () => Promise<void>) => {
      if (reading.has(what)) return;
      reading.add(what);
      void read().finally(() => reading.delete(what));
    };
    const poll = setInterval(() => {
      if (document.visibilityState !== "visible") return;
      if ((tab() === "inbox" || tab() === "board") && !sheet()) once("cards", loadCards);
      if ((runs() ?? []).some((r) => isLive(r.state))) once("runs", loadRuns);
      if (jobs().some(isOpenJob)) once("queue", loadQueue);
    }, 4000);
    const onKey = shortcuts({ tab, setTab, sheet, setSheet, selected, setMenu, toggleTower: toggleSide, terminalIn });
    // ⌘P everywhere (Warp's key), ⌘K too except on the Terminal, where it clears the screen. Taken
    // while capturing, so no field that keeps its keys (an agent's prompt, a terminal) hides it.
    const onPaletteKey = (e: KeyboardEvent) => {
      const k = e.key.toLowerCase();
      // Off a Mac, Ctrl+J / Ctrl+P in a terminal are the shell's: there the app takes Ctrl+Shift.
      const shellKey = !isMac && inTerminal(e);
      const shiftOk = shellKey ? e.shiftKey : !e.shiftKey;
      if (onlyMod(e) && k === "j" && shiftOk && !e.altKey) {
        e.preventDefault();
        e.stopPropagation();
        void terminalHere();
        return;
      }
      if (!onlyMod(e) || !shiftOk || e.altKey || !(k === "p" || (k === "k" && !here("terminal")))) return;
      e.preventDefault();
      e.stopPropagation();
      setPalette((p) => !p);
    };
    window.addEventListener("keydown", onPaletteKey, true);
    window.addEventListener("focus", onFocus);
    window.addEventListener("keydown", onKey);
    onCleanup(() => {
      clearInterval(tick);
      unmounted = true;
      offRun();
      window.removeEventListener("hashchange", onHash);
      window.removeEventListener("pitlane-show-code", onShowCode);
      window.removeEventListener("pitlane-open-card", onOpenCard);
      window.removeEventListener("pitlane-theme", onTheme);
      clearInterval(poll);
      window.removeEventListener("keydown", onPaletteKey, true);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("keydown", onKey);
    });
  });

  const current = (): RepoEntry | undefined => settings().repos.find((r) => r.path === repo());
  const reviewing = () => (cards() ?? []).filter((c) => c.state === "review" && c.lane).map((c) => c.lane!);
  const needs = () =>
    yard()?.lanes.filter(
      (l) =>
        queuedGroup(l, jobs(), reviewing()) === "waiting" ||
        (runs() ?? []).some((r) => r.branch === l.branch && isLive(r.state) && r.waiting.length > 0),
    ).length ?? 0;
  const approvals = () =>
    (runs() ?? []).filter((r) => isLive(r.state)).flatMap((r) => r.waiting.map((approval) => ({ run: r, approval })));
  /** The screen in view, for the rail (a run or a review sits over the screen it came from). */
  const here = (t: Tab) => !runView() && reviewView() == null && tab() === t;
  const asking = () => openQuestions(cards() ?? []).length + approvals().length;
  const openCard = () => {
    const s = sheet();
    return s?.kind === "card" ? (cards() ?? []).find((c) => c.id === s.id) : undefined;
  };
  const select = (b: string) => {
    setSelected(b);
    setTab("lanes");
  };

  /** A screen, leaving a run or a review that sits over it. */
  const leaveTo = (to: Tab) => {
    setRunView(null);
    setReviewView(null);
    setTab(to);
    if (location.hash.startsWith("#run/") || location.hash.startsWith("#review/")) location.hash = `#${to}`;
  };

  // The Dock icon counts what waits on you (the Inbox and terminals that want you), as Mail counts
  // unread: seen from any Space without opening Pitlane. Nothing waiting, no badge.
  createEffect(
    on(
      () => asking() + terminalsWanting(),
      (n) => {
        if (!("__TAURI_INTERNALS__" in window)) return;
        void getCurrentWindow()
          .setBadgeCount(n > 0 ? n : undefined)
          .catch(() => {});
      },
    ),
  );

  /** ⌘J: a terminal where you are. A run or a card in review: its worktree; an open card: its lane's;
   *  Lanes: the selected lane's; Code: the folder it shows; anywhere else, the repository. On the
   *  Terminal it goes back where you came from. */
  let beforeTerminal: { tab: Tab; hash: string } | null = null;
  async function terminalHere() {
    const path = repo();
    if (!path) return;
    if (tab() === "terminal" && !runView() && reviewView() == null) {
      if (beforeTerminal) location.hash = beforeTerminal.hash || `#${beforeTerminal.tab}`;
      if (beforeTerminal && !beforeTerminal.hash.startsWith("#run/") && !beforeTerminal.hash.startsWith("#review/")) setTab(beforeTerminal.tab);
      beforeTerminal = null;
      return;
    }
    const lanes = yard()?.lanes ?? [];
    const byBranch = (b: string | null | undefined) => (b ? lanes.find((l) => l.branch === b && l.worktree) : undefined);
    const run = runView() ? (runs() ?? []).find((r) => r.id === runView()) : undefined;
    const card = reviewView() != null ? (cards() ?? []).find((c) => c.id === reviewView()) : openCard();
    let place: { path: string; label: string } | undefined;
    if (run?.worktree) place = { path: run.worktree, label: run.branch || t("Run") };
    else if (card && byBranch(card.lane)) place = { path: byBranch(card.lane)!.worktree!.path, label: card.lane! };
    else if (tab() === "lanes" && byBranch(selected())) place = { path: byBranch(selected())!.worktree!.path, label: selected()! };
    else if (tab() === "code" && codeRoot()) {
      const lane = lanes.find((l) => l.worktree?.path === codeRoot());
      place = { path: codeRoot()!, label: lane?.branch ?? current()?.name ?? t("repository") };
    }
    place ??= { path, label: current()?.name ?? t("repository") };
    const from = { tab: tab(), hash: location.hash };
    if (await terminalAt(place.path, place.label)) {
      if (sheet()) setSheet(null);
      beforeTerminal = from;
      leaveTo("terminal");
    }
  }

  /** Everything ⌘K reaches, built when it opens. */
  const commands = (): Command[] => {
    const out: Command[] = [];
    const go = (to: Tab) => () => leaveTo(to);
    const has = !!repo();
    if (has) {
      out.push(
        { id: "a-card", group: t("Actions"), icon: "plus", title: t("New card"), keys: "C", run: () => setSheet({ kind: "new-card" }) },
        { id: "a-lane", group: t("Actions"), icon: "branch", title: t("New lane"), keys: "N", run: () => setSheet({ kind: "new" }) },
        { id: "a-here", group: t("Actions"), icon: "term", title: t("Terminal where you are"), keys: "⌘J", run: () => void terminalHere() },
        { id: "a-term", group: t("Actions"), icon: "term", title: t("Terminal in the repository"), keys: "⌘T", searchOnly: true, run: () => void terminalIn(undefined) },
        { id: "a-fetch", group: t("Actions"), icon: "refresh", title: t("Fetch the remote"), keys: "⌘R", run: () => void (fetching() || load(true)) },
      );
    }
    out.push(
      sideFolds()
        ? { id: "a-tower", group: t("Actions"), icon: termFold.fold ? "side-open" : "side-close", title: termFold.fold ? t("Show the sidebar") : t("Hide the sidebar"), keys: "⌘\\", run: toggleSide }
        : { id: "a-tower", group: t("Actions"), icon: "tower", title: towerOpen() ? t("Fold the Tower") : t("Open the Tower"), keys: "⌘\\", run: toggleTower },
      { id: "a-settings", group: t("Actions"), icon: "settings", title: t("Settings"), keys: "⌘,", run: go("settings") },
    );
    const mode = presence();
    if (mode)
      out.push({
        id: "a-presence",
        group: t("Actions"),
        icon: "person",
        title: mode === "here" ? t("Go away (agents take their recommendation)") : t("I'm here (agents ask me their calls)"),
        run: () =>
          void api
            .presenceSet({ mode: mode === "here" ? "away" : "here" })
            .then((p) => toast({ tone: "done", title: p.mode === "here" ? t("You're here: agents ask you their calls") : t("Away: agents take their recommendation") }))
            .catch((e) => toast({ tone: "fail", title: t("Presence not changed"), body: msg(e) })),
      });
    if (has) {
      out.push(
        { id: "a-accounts", group: t("Actions"), icon: "person", title: t("Accounts"), searchOnly: true, run: () => setSheet({ kind: "accounts" }) },
        { id: "a-project", group: t("Actions"), icon: "note", title: t("Project context"), searchOnly: true, run: () => setSheet({ kind: "project" }) },
      );
    }
    // Agents at work: the ones waiting on you first.
    const liveRuns = (runs() ?? []).filter((r) => isLive(r.state)).sort((a, b) => b.waiting.length - a.waiting.length || b.started_at - a.started_at);
    for (const r of liveRuns)
      out.push({
        id: `r-${r.id}`,
        group: t("Agents"),
        icon: r.waiting.length ? "needs" : "run",
        title: `#${r.card} ${r.card_title}`,
        sub: r.waiting.length ? t("Needs you") : kindLabel(r),
        words: r.branch ?? "",
        run: () => openRun(r.id),
        alt: { label: t("in Terminal › Agents"), run: () => (selectAgent(r.id), go("terminal")()) },
      });
    // Cards: the ones that need you first, then in progress and the Backlog; landed ones only when searched for.
    const order = { needs: 0, progress: 1, queued: 2, backlog: 3, landed: 4 } as const;
    const placed = (cards() ?? []).map((c) => ({ c, p: place(c, yard(), isLanding(c)) })).sort((x, y) => order[x.p.column] - order[y.p.column]);
    for (const { c, p } of placed) {
      const last = lastRun(c.id);
      out.push({
        id: `c-${c.id}`,
        group: t("Cards"),
        icon: p.icon,
        title: `#${c.id} ${c.title}`,
        sub: p.label,
        words: `${c.id} ${c.lane ?? ""}`,
        searchOnly: p.column === "landed",
        run: () => (c.state === "review" && c.lane ? openReview(c.id) : setSheet({ kind: "card", id: c.id })),
        alt: last ? { label: t("its last run"), run: () => openRun(last.id) } : undefined,
      });
    }
    for (const l of yard()?.lanes ?? [])
      out.push({
        id: `l-${l.branch}`,
        group: t("Lanes"),
        icon: "branch",
        title: l.branch,
        sub: l.worktree ? shortPath(l.worktree.path) : t("no worktree"),
        searchOnly: true,
        run: () => select(l.branch),
        alt: l.worktree ? { label: t("a terminal in its worktree"), run: () => void terminalIn(l) } : undefined,
      });
    const screens: [Tab, IconName, string, string][] = [
      ["inbox", "inbox", t("Inbox"), "⌥1"],
      ["board", "board", t("Board"), "⌥2"],
      ["lanes", "lanes", t("Lanes"), "⌥3"],
      ["terminal", "term", t("Terminal"), "⌥4"],
      ["code", "code", t("Code"), "⌥5"],
      ["preview", "preview", t("Preview"), "⌥6"],
      ["ledger", "ledger", t("Usage"), "⌥7"],
      ["reports", "note", t("Reports"), "⌥8"],
      ["performance", "gauge", t("Performance"), "⌥9"],
    ];
    for (const [to, icon, title, keys] of screens) out.push({ id: `s-${to}`, group: t("Go to"), icon, title, keys, run: go(to) });
    return out;
  };

  return (
    <div class="app">
      <div class="strip" data-tauri-drag-region>
        {/* the browser preview stands in for macOS's own traffic lights, so its screenshots look like the app */}
        <Show when={!("__TAURI_INTERNALS__" in window)}>
          <span class="strip-lights" aria-hidden="true"><i /><i /><i /></span>
        </Show>
          <div class="anchor strip-repo" ref={repoBox}>
            <button
              type="button"
              class="strip-repo-btn"
              aria-haspopup="menu"
              aria-expanded={menu()}
              title={current() ? t("Switch repository ({path})", { path: shortPath(current()!.path) }) : t("Add a repository")}
              onClick={() => (setRepoFilter(""), setMenu(!menu()))}
            >
              <Icon name="folder" small />
              <span class="strip-repo-name">{current()?.name ?? t("Add a repository")}</span>
              <Icon name="chev" small />
            </button>
            <Show when={menu()}>
              <div class="pop strip-pop" role="menu">
                <Show when={settings().repos.length > 7}>
                  <input
                    class="input strip-filter"
                    type="search"
                    placeholder={t("Filter repositories")}
                    aria-label={t("Filter repositories")}
                    value={repoFilter()}
                    onInput={(e) => setRepoFilter(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && switcherRepos()[0]) switchTo(switcherRepos()[0]!.path);
                    }}
                  />
                </Show>
                <div class="strip-repos">
                  <For each={switcherRepos()} fallback={<Show when={repoFilter()}><p class="strip-none">{t("No repository matches.")}</p></Show>}>
                    {(r) => (
                      <div
                        class="menu-item strip-repo-item"
                        role="menuitem"
                        tabindex="0"
                        aria-current={r.path === repo()}
                        title={r.path}
                        onClick={() => switchTo(r.path)}
                        onKeyDown={(e) => e.key === "Enter" && e.target === e.currentTarget && switchTo(r.path)}
                      >
                        <Icon name="folder" small />
                        <span class="repo-entry">
                          <span class="repo-name">{r.name}</span>
                          <Show when={phaseIn(r.path) !== "idle"}>
                            <span class="repo-run" title={t("Run all is going in this repository")}>
                              {phaseIn(r.path) === "working" ? t("Run all") : phaseIn(r.path) === "asking" ? t("Questions") : t("Analysing")}
                            </span>
                          </Show>
                          <span class="repo-path">{shortPath(r.path)}</span>
                        </span>
                        <span class="repo-acts">
                          <button
                            type="button"
                            class="repo-act"
                            data-on={r.pinned ? "" : undefined}
                            aria-pressed={!!r.pinned}
                            aria-label={r.pinned ? t("Unpin {name}", { name: r.name }) : t("Pin {name}", { name: r.name })}
                            title={r.pinned ? t("Unpin") : t("Pin to the top")}
                            onClick={(e) => {
                              e.stopPropagation();
                              void pinRepo(r);
                            }}
                          >
                            <Icon name="pin" small />
                          </button>
                          <button
                            type="button"
                            class="repo-act"
                            disabled={phaseIn(r.path) !== "idle"}
                            aria-label={t("Remove {name} from the list", { name: r.name })}
                            title={phaseIn(r.path) !== "idle" ? t("Run all is going in this repository") : t("Remove from the list")}
                            onClick={(e) => {
                              e.stopPropagation();
                              void forgetRepo(r);
                            }}
                          >
                            <Icon name="close" small />
                          </button>
                        </span>
                      </div>
                    )}
                  </For>
                </div>
                <Show when={settings().repos.length > 0}>
                  <div class="menu-sep" />
                </Show>
                <Show when={repo()}>
                  <div
                    class="menu-item"
                    role="menuitem"
                    tabindex="0"
                    onClick={() => {
                      setMenu(false);
                      setSheet({ kind: "accounts" });
                    }}
                    onKeyDown={(e) => e.key === "Enter" && (setMenu(false), setSheet({ kind: "accounts" }))}
                  >
                    <Icon name="person" small />
                    {t("Accounts")}
                  </div>
                  <div
                    class="menu-item"
                    role="menuitem"
                    tabindex="0"
                    onClick={() => {
                      setMenu(false);
                      setSheet({ kind: "project" });
                    }}
                    onKeyDown={(e) => e.key === "Enter" && (setMenu(false), setSheet({ kind: "project" }))}
                  >
                    <Icon name="note" small />
                    {t("Project context")}
                  </div>
                </Show>
                <div class="menu-item" role="menuitem" tabindex="0" onClick={addRepo} onKeyDown={(e) => e.key === "Enter" && addRepo()}>
                  <Icon name="plus" small />
                  {t("Add repository")}
                </div>
              </div>
            </Show>
          </div>
        <nav class="nav" aria-label="Pitlane">
          <NavItem label="Inbox" keys="⌥1" current={here("inbox")} onClick={() => setTab("inbox")} count={asking()} lit />
          <NavItem label="Board" keys="⌥2" current={here("board")} onClick={() => setTab("board")} />
          <NavItem label="Lanes" keys="⌥3" current={here("lanes")} onClick={() => setTab("lanes")} count={needs()} />
          <NavItem
            label="Terminal"
            keys="⌥4 · ⌘T new"
            current={here("terminal")}
            onClick={() => setTab("terminal")}
            count={terminalsWanting() + agentsWanting()}
            live={agentsWorking() > 0}
            liveLabel={plural(agentsWorking(), "{n} agent working", "{n} agents working")}
          />
          <NavItem label="Code" keys="⌥5" current={here("code")} onClick={() => setTab("code")} />
        </nav>
        <span class="spacer" data-tauri-drag-region />
        <div class="nav-tools">
          <Show when={quota() && quota()!.events.length > 0 ? quota() : null}>
            {(qa) => (
              <button
                type="button"
                class="navrail-quota"
                aria-label={t("Usage of the {account} account. Open Usage", { account: qa().account })}
                title={qa()
                  .events.map((q) => `${q.window === "five_hour" ? t("5-hour") : q.window === "seven_day" ? t("7-day") : q.window}: ${Math.round(q.used * 100)}%`)
                  .join("\n")}
                onClick={() => setTab("ledger")}
              >
                <For each={qa().events}>
                  {(q) => (
                    <span
                      class="navrail-meter"
                      data-level={q.used >= 0.95 ? "out" : q.used * 100 >= (q.window === "seven_day" ? qa().seven_day_at : qa().five_hour_at) ? "high" : undefined}
                    >
                      <span class="navrail-meter-fill" style={{ "--v": String(q.used) }} />
                    </span>
                  )}
                </For>
              </button>
            )}
          </Show>
          <NavTool icon="search" label="Search" keys="⌘K" onClick={() => setPalette(true)} />
          <NavTool
            icon={(sideFolds() ? termFold.fold : !towerOpen()) ? "side-open" : "side-close"}
            label={(sideFolds() ? termFold.fold : !towerOpen()) ? "Show the sidebar" : "Hide the sidebar"}
            keys="⌘\\"
            onClick={toggleSide}
          />
          <NavMore tab={tab()} setTab={setTab} />
        </div>
      </div>

      {/* On Lanes the screen is the Tower at full width, so the docked one folds away. */}
      <div class="panel">
      <div class="body" data-tower={towerHere() ? "" : undefined} style={{ "--tower-w": `${TOWER_W.get()}px` }}>
        <main class="main" data-flush={(tab() === "terminal" || tab() === "code" || tab() === "preview" || tab() === "settings") && !runView() && reviewView() == null ? "" : undefined}>
          <Show
            when={tab() !== "settings"}
            fallback={
              <SettingsScreen
                repo={repo()}
                repoName={current()?.name ?? t("repository")}
                repos={settings().repos}
                onAddRepo={addRepo}
                onReposChanged={async () => reposChanged(await api.settings())}
                onAccounts={() => setSheet({ kind: "accounts" })}
              />
            }
          >
          <Show
            when={repo()}
            fallback={
              <Show when={booted()}>
                <div class="empty">
                  <div class="empty-title">{t("Every lane in view")}</div>
                  <p class="empty-body">
                    {t("Add a git repository to see each branch, its worktree and where it has really landed.")}
                  </p>
                  <button type="button" class="btn btn-primary btn-lg" onClick={addRepo}>
                    <Icon name="folder" small />
                    {t("Add repository")}
                  </button>
                </div>
              </Show>
            }
          >
            {(path) => (
              <ScreenBoundary resetOn={`${path()}|${tab()}|${runView() ?? ""}|${reviewView() ?? ""}`}>
              <Switch>
                <Match when={reviewView() != null && reviewView()}>
                  {(card) => (
                    <ReviewScreen
                      repo={path()}
                      card={(cards() ?? []).find((c) => c.id === card())}
                      run={lastRun(card())}
                      runIds={(runs() ?? []).filter((r) => works(r, card())).sort((a, b) => (b.round ?? 0) - (a.round ?? 0) || b.started_at - a.started_at).map((r) => r.id)}
                      now={now()}
                      stages={yard()?.stages ?? []}
                      production={yard()?.production ?? null}
                      onBack={() => setTab("board")}
                      onOpenRun={openRun}
                      onOpenFile={(branch, file) => codeFile(branch, file)}
                      onChanged={() => {
                        void loadQueue();
                        void loadRuns();
                        void loadCards();
                        void load(false);
                      }}
                    />
                  )}
                </Match>
                <Match when={runView()}>
                  {(id) => (
                    <RunScreen
                      repo={path()}
                      card={(cards() ?? []).find((c) => c.id === (runs() ?? []).find((r) => r.id === id())?.card)}
                      onOpenCard={(cid) => setSheet({ kind: "card", id: cid })}
                      meta={(runs() ?? []).find((r) => r.id === id())}
                      yard={yard()}
                      now={now()}
                      onOpenFile={(branch, file) => codeFile(branch, file)}
                      onTerminal={(wt, label) => void openTerminal(wt, label).then((ok) => ok && leaveTo("terminal"))}
                      onCode={(wt) => (openInCode(wt, ""), leaveTo("code"))}
                      onBack={() => setTab(tab() === "lanes" ? "board" : tab())}
                      onChanged={() => {
                        void loadQueue();
                        void loadRuns();
                        void loadCards();
                      }}
                    />
                  )}
                </Match>
                <Match when={tab() === "lanes"}>
                  <LanesView
                    repo={repo() ?? null}
                    yard={yard()}
                    fetching={fetching()}
                    error={error()}
                    fetchedAt={fetchedAt()}
                    now={now()}
                    selected={selected()}
                    onSelect={setSelected}
                    onRefresh={() => void load(true)}
                    onShip={(lane, to) => setSheet({ kind: "ship", lane, to })}
                    onCheckout={checkout}
                    onTerminal={(l) => void terminalIn(l)}
                    checkingOut={checkingOut()}
                    onClean={() => setSheet({ kind: "clean" })}
                    onNew={() => setSheet({ kind: "new" })}
                    jobs={jobs()}
                    reviewing={reviewing()}
                    onQueueAll={(ls, to) => void queueAll(ls, to)}
                    onDequeue={(id) => void dequeue(id)}
                    deliveries={shownDeliveries(reports() ?? [], now())}
                    cards={cards() ?? []}
                    onOpenCard={(id) => setSheet({ kind: "card", id })}
                    concluding={concluding()}
                    busy={phase() !== "idle"}
                    onDelivery={(r, move, stage) => setSheet({ kind: "conclude", id: r.id, move, stage })}
                  />
                  <Switch>
                    <Match when={sheet()?.kind === "ship" && (sheet() as { lane: Lane; to: string })}>
                      {(s) => (
                        <ShipSheet
                          repo={path()}
                          lane={s().lane}
                          to={s().to}
                          onDone={() => void loadQueue()}
                          onClose={() => setSheet(null)}
                        />
                      )}
                    </Match>
                    <Match when={sheet()?.kind === "clean"}>
                      <CleanSheet repo={path()} onDone={() => void load(false)} onClose={() => setSheet(null)} />
                    </Match>
                  </Switch>
                </Match>
                <Match when={tab() === "inbox"}>
                  <InboxView
                    repo={path()}
                    cards={cards()}
                    active={tab() === "inbox" && !sheet()}
                    onChanged={() => void loadCards()}
                    onOpenCard={(id) => setSheet({ kind: "card", id })}
                    approvals={approvals()}
                    onOpenRun={openRun}
                    runs={runs() ?? []}
                    now={now()}
                  />
                </Match>
                <Match when={tab() === "board"}>
                  <div class="board-pane">
                  <div class="board-scroll">
                  <BoardView
                    repo={repo()}
                    onAgents={() => setTab("terminal")}
                    deliveries={
                      <Show when={shownDeliveries(reports() ?? [], now()).length > 0 ? repo() : null}>
                        {(r) => (
                          <DeliveryTracks
                            repo={r()}
                            cards={cards() ?? []}
                            onOpenCard={(id) => setSheet({ kind: "card", id })}
                            deliveries={shownDeliveries(reports() ?? [], now())}
                            concluding={concluding()}
                            busy={phase() !== "idle"}
                            version={yard()}
                            onMove={(d, move, stage) => setSheet({ kind: "conclude", id: d.id, move, stage })}
                          />
                        )}
                      </Show>
                    }
                    onChanged={() => void loadCards()}
                    cards={cards()}
                    problems={problems()}
                    yard={yard()}
                    now={now()}
                    runs={runs() ?? []}
                    plan={plan()}
                    onOpen={(id) => {
                      const live = (runs() ?? []).find((r) => works(r, id) && isLive(r.state));
                      if (live) openRun(live.id);
                      else if ((cards() ?? []).find((c) => c.id === id)?.state === "review") openReview(id);
                      else setSheet({ kind: "card", id });
                    }}
                    onNew={() => setSheet({ kind: "new-card" })}
                    onAnalyse={(ids) => void analyse(ids)}
                    onQuestions={() => setSheet({ kind: "questions" })}
                    onJoin={(ids) => void analyseInto(ids)}
                    batch={batchIds()}
                    joining={joining()}
                    onStartDev={(ids) => (void loadReports(), setSheet({ kind: "run-all", ids }))}
                    onFinish={() => void finishBatch()}
                    onStopAll={stopRunAll}
                    phase={phase()}
                    queued={queue()}
                    share={agentShare()}
                    onReorder={(ids) => {
                      const path = repo();
                      if (!path) return;
                      // A card poll already on its way would bring back the old order: drop it.
                      dropCardPoll();
                      void api.cardReorder(path, ids).then(
                        () => loadCards(),
                        (e) => toast({ tone: "fail", title: t("The order was not saved"), body: msg(e) }),
                      );
                    }}
                  />
                  </div>
                  </div>
                </Match>
                <Match when={tab() === "reports"}>
                  <ReportsView reports={reports()} now={now()} onChanged={() => void loadReports()} onCardMade={() => void loadCards()} onOpenCard={(id) => setSheet({ kind: "card", id })} />
                </Match>
                <Match when={tab() === "performance"}>
                  <PerformanceView onOpen={openRun} />
                </Match>
                <Match when={tab() === "ledger"}>
                  <UsageView runs={runs()} now={now()} onOpen={openRun} onAccounts={() => setSheet({ kind: "accounts" })} />
                </Match>
                <Match when={tab() === "preview"}>
                  <PreviewScreen onTerminal={() => void terminalHere()} />
                </Match>
                <Match when={tab() === "code"}>
                  <CodeScreen repo={path()} repoName={current()?.name ?? t("repository")} lanes={yard()?.lanes ?? []} />
                </Match>
                <Match when={tab() === "terminal"}>
                  <TerminalScreen repo={path()} repoName={current()?.name ?? t("repository")} lanes={yard()?.lanes ?? []} onOpenRun={openRun} />
                </Match>
              </Switch>
              </ScreenBoundary>
            )}
          </Show>
          </Show>
          <Show when={repo() ? openCard() : undefined}>
            {(card) => (
              <CardSheet
                repo={repo()!}
                card={card()}
                yard={yard()}
                now={now()}
                runs={(runs() ?? []).filter((r) => works(r, card().id))}
                onRun={(fresh) => void startRun(card().id, false, fresh)}
                onOpenRun={(id) => {
                  setSheet(null);
                  openRun(id);
                }}
                onChanged={() => void loadCards()}
                onClose={() => setSheet(null)}
              />
            )}
          </Show>
          <Show when={sheet()?.kind === "run-all" && (sheet() as { ids: number[] })}>
            {(s) => (
              <RunAllSheet
                repo={repo() ?? ""}
                count={s().ids.length}
                yard={yard()?.lanes ?? []}
                base={yard()?.production ?? "main"}
                production={yard()?.production ?? "main"}
                stages={yard()?.stages ?? []}
                selected={selected()}
                deliveries={openDeliveries()}
                onClose={() => setSheet(null)}
                onStart={(c) => {
                  const ids = s().ids;
                  setSheet(null);
                  void startDev(ids, c);
                }}
              />
            )}
          </Show>
          <Show when={sheet()?.kind === "conclude" && repo()}>
            {(path) => (
              <ConcludeSheet
                repo={path()}
                deliveries={openDeliveries()}
                stages={[...(yard()?.stages ?? []), yard()?.production ?? "main"]}
                yard={yard()?.lanes ?? []}
                selected={selected()}
                id={(sheet() as { id?: string }).id}
                move={(sheet() as { move?: DeliveryMove }).move}
                stage={(sheet() as { stage?: string }).stage}
                onClose={() => setSheet(null)}
                onConclude={(c) => {
                  setSheet(null);
                  void conclude(c);
                }}
              />
            )}
          </Show>
          <Show when={sheet()?.kind === "questions" && repo()}>
            {(path) => (
              <Show
                when={(() => {
                  const s = sheet();
                  return s?.kind === "questions" ? s.cards : undefined;
                })()}
                fallback={
                  <QuestionsSheet
                    repo={path()}
                    cards={(cards() ?? []).filter((c) => queue().includes(c.id))}
                    onChanged={() => void loadCards()}
                    onDone={() => {
                      setSheet(null);
                      if (phase() === "asking") analysed();
                    }}
                    onStop={stopRunAll}
                  />
                }
              >
                {(ids) => (
                  <QuestionsSheet
                    repo={path()}
                    cards={(cards() ?? []).filter((c) => ids().includes(c.id))}
                    onChanged={() => void loadCards()}
                    onDone={() => setSheet(null)}
                  />
                )}
              </Show>
            )}
          </Show>
          <Show when={sheet()?.kind === "project" && repo()}>
            {(path) => <ProjectSheet repo={path()} repoName={current()?.name ?? t("This repository")} onClose={() => setSheet(null)} />}
          </Show>
          <Show when={sheet()?.kind === "accounts" && repo()}>
            {(path) => (
              <AccountsSheet
                repo={path()}
                repoName={current()?.name ?? t("This repository")}
                onChanged={() => void loadRuns()}
                onClose={() => setSheet(null)}
              />
            )}
          </Show>
          <Show when={sheet()?.kind === "new-card" && repo()}>
            {(path) => (
              <NewCardSheet
                repo={path()}
                onDone={(id) => {
                  void loadCards();
                  if (tab() !== "board" && tab() !== "inbox") setTab("board");
                  void id;
                }}
                onClose={() => setSheet(null)}
              />
            )}
          </Show>
          <Show when={sheet()?.kind === "new" && repo()}>
            {(path) => (
              <NewLaneSheet
                repo={path()}
                base={yard()?.production ?? "main"}
                onDone={() => void load(false)}
                onClose={() => setSheet(null)}
              />
            )}
          </Show>
        </main>
        <Show when={towerHere()}>
          <Tower
            yard={yard()}
            runs={runs() ?? []}
            reviewing={reviewing()}
            jobs={jobs()}
            now={now()}
            selected={selected()}
            onSelect={select}
            onOpenRun={openRun}
          />
        </Show>
      </div>
      </div>
      <Show when={palette()}>
        <Palette commands={commands} onClose={() => setPalette(false)} />
      </Show>
      <Toasts />
    </div>
  );
}

/** One of the five screens in the bar, by name; its figure says how many things there wait on you. */
function NavItem(props: { label: string; keys: string; current: boolean; onClick: () => void; count?: number; lit?: boolean; live?: boolean; liveLabel?: string }) {
  return (
    <button
      type="button"
      class="nav-item"
      aria-current={props.current ? "page" : undefined}
      aria-label={[t(props.label), props.count ? t("{n} waiting", { n: props.count }) : "", props.live ? props.liveLabel ?? t("working") : ""].filter(Boolean).join(", ")}
      data-tip={[keyLabel(t(props.keys)), props.live ? props.liveLabel : ""].filter(Boolean).join(" · ")}
      onClick={props.onClick}
    >
      {t(props.label)}
      <Show when={props.count} fallback={<Show when={props.live}><span class="nav-live" aria-hidden="true" /></Show>}>
        <span class="nav-count" data-lit={props.lit ? "" : undefined} aria-hidden="true">{props.count! > 9 ? "9+" : props.count}</span>
      </Show>
    </button>
  );
}

function NavTool(props: { icon: IconName; label: string; keys: string; onClick: () => void }) {
  return (
    <button type="button" class="nav-tool" aria-label={t(props.label)} data-tip={`${t(props.label)}  ${keyLabel(props.keys)}`} onClick={props.onClick}>
      <Icon name={props.icon} />
    </button>
  );
}

const MORE: { to: Tab; icon: IconName; label: string; keys: string }[] = [
  { to: "preview", icon: "preview", label: "Preview", keys: "⌥6" },
  { to: "ledger", icon: "ledger", label: "Usage", keys: "⌥7" },
  { to: "reports", icon: "note", label: "Reports", keys: "⌥8" },
  { to: "performance", icon: "gauge", label: "Performance", keys: "⌥9" },
  { to: "settings", icon: "settings", label: "Settings", keys: "⌘," },
];

/** The screens you open now and then, by name, behind one button. */
function NavMore(props: { tab: Tab; setTab: (t: Tab) => void }) {
  const [open, setOpen] = createSignal(false);
  let box: HTMLDivElement | undefined;
  const away = (e: PointerEvent) => !box?.contains(e.target as Node) && setOpen(false);
  createEffect(() => {
    if (!open()) return;
    window.addEventListener("pointerdown", away);
    onCleanup(() => window.removeEventListener("pointerdown", away));
  });
  const go = (to: Tab) => (setOpen(false), props.setTab(to));
  return (
    <div class="anchor" ref={box} onKeyDown={(e) => e.key === "Escape" && open() && (e.stopPropagation(), setOpen(false))}>
      <button
        type="button"
        class="nav-tool"
        aria-haspopup="menu"
        aria-expanded={open()}
        aria-current={MORE.some((m) => m.to === props.tab) ? "page" : undefined}
        aria-label={t("More screens")}
        data-tip={open() ? undefined : t("More screens")}
        onClick={() => setOpen(!open())}
      >
        <Icon name="more" />
      </button>
      <Show when={open()}>
        <div class="pop nav-more" role="menu">
          <For each={MORE}>
            {(m) => (
              <div class="menu-item" role="menuitem" tabindex="0" aria-current={props.tab === m.to} onClick={() => go(m.to)} onKeyDown={(e) => e.key === "Enter" && go(m.to)}>
                <Icon name={m.icon} small />
                {t(m.label)}
                <span class="menu-keys">{keyLabel(m.keys)}</span>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}
