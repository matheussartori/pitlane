// Run all, as the app shows it. Working the Queued column is the daemon's (`pitd` keeps the batch,
// starts what can start and ends it), so reloading the window loses nothing and the CLI and the
// phone drive the same one: here it is read, told and asked for. Step one, Claude reading the
// cards and you answering its questions, belongs to the window you answer in.
import { createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { api, isLive, type BatchTold, type BatchView, type Plan } from "./api";
import { cardsOf, openQuestions } from "./cards";
import { setAgentsWatch } from "./store/agents";
import { toast, type Toast } from "./ui";
import { plural, t } from "./i18n";
import { money, msg } from "./format";
import { cards, loadCards, loadQueue, loadReports, loadRuns, repo, runs } from "./store/repo";
import type { SheetState, Tab } from "./App";

/** Where Run all lands the work, as chosen in its sheet. */
export interface RunAllChoice {
  /** null: the repository's flow (a lane per card from the base, shipped through each stage). */
  into: string | null;
  direct: boolean;
  /** What happens around and after the work, in the person's words; every agent reads it, and a
   * closing session does the "when it is all done" part when the delivery is concluded. */
  instructions: string;
}

/** The shell's part in a session: the questions sheet, the Reports screen, and going to a repository. */
interface Shell {
  sheet: () => SheetState;
  setSheet: (s: SheetState) => void;
  setTab: (t: Tab) => void;
  /** Opens another repository in the window (its session, if any, keeps going either way). */
  switchTo: (path: string) => void | Promise<void>;
  /** The repository's name as the menu shows it. */
  nameOf: (path: string) => string | undefined;
}

type Phase = "idle" | "analyzing" | "asking" | "working" | "finishing";

/** Step one in a repository: the cards Claude reads, then the questions it left you. */
interface Reading {
  path: string;
  phase: "analyzing" | "asking";
  ids: number[];
}

const [readings, setReadings] = createSignal<Reading[]>([]);
const [views, setViews] = createSignal<BatchView[]>([], { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) });

const viewOf = (path: string | null) => views().find((b) => b.repo === path);
const readingOf = (path: string | null) => readings().find((r) => r.path === path);
/** The cards the open repository's working batch took, for the Board to follow. */
export const batchIds = () => viewOf(repo())?.cards ?? [];
/** Where Run all is in a repository, for the repository menu. */
export const phaseIn = (path: string): Phase => (viewOf(path) ? "working" : (readingOf(path)?.phase ?? "idle"));

/** The open repository's part of the agents while more than one repository works, for the Board. */
export function agentShare(): { mine: number; total: number; repos: number } | null {
  const b = viewOf(repo());
  return b && views().length > 1 ? { mine: b.share, total: b.total, repos: views().length } : null;
}

const baseName = (path: string) => path.replace(/\/+$/, "").split("/").pop() || path;
const list = (ids: number[]) => ids.map((x) => `#${x}`).join(", ");

/** Called once in the shell: reads the daemon's batches, tells what they did, and asks for what you press. */
export function createRunAll(shell: Shell) {
  const { sheet, setSheet, setTab, switchTo, nameOf } = shell;
  const isHere = (path: string) => path === repo();

  // While a Run all is on anywhere, the agents' list looks for new sessions every moment.
  createEffect(() => setAgentsWatch(views().length > 0 || readings().length > 0));

  // The open repository's queue: the Queued column, in board order, without the ones running now.
  const queue = createMemo(() => {
    const live = new Set((runs() ?? []).filter((r) => isLive(r.state)).flatMap(cardsOf));
    return (cards() ?? []).filter((c) => c.state === "queued" && !live.has(c.id)).map((c) => c.id);
  });

  /** A notice about a repository: when it is not the one on screen, the title names it. */
  function say(path: string, x: Omit<Toast, "id">, ms?: number) {
    toast(isHere(path) ? x : { ...x, title: `${nameOf(path) ?? baseName(path)} · ${x.title}` }, ms);
  }

  // The last thing told that was read; null before the first look, which tells no old news.
  let seen: number | null = null;
  let looking = false;
  async function look() {
    if (looking) return;
    looking = true;
    try {
      const now = await api.batches(seen ?? 0);
      const first = seen === null;
      // A lower number is another daemon, which counts from the start again.
      const told = first || now.seq < seen! ? [] : now.told;
      seen = now.seq;
      setViews(now.batches);
      // What waits on you is said again to a window that was not there to hear it.
      if (first) for (const b of now.batches) if (b.needs_key) askKey(b.repo, b.needs_key.cards, b.needs_key.why);
      for (const x of told) tell(x);
      if (told.some((x) => isHere(x.repo))) void Promise.allSettled([loadCards(), loadRuns(), loadQueue()]);
    } catch {
      /* no daemon: nothing works */
      setViews([]);
    } finally {
      looking = false;
    }
  }
  // Quick while something works; otherwise only to notice one the CLI or the phone began.
  let beat = 0;
  const timer = window.setInterval(() => (views().length > 0 || beat++ % 4 === 0) && void look(), 1500);
  onCleanup(() => clearInterval(timer));
  void look();

  function askKey(path: string, ids: number[], why: string) {
    say(
      path,
      {
        tone: "info",
        title: t("Only the API key can take {cards} now", { cards: list(ids) }),
        body: t("{why}. It is paid per token.", { why }),
        action: { label: t("Use the API key"), run: () => void ask(path, { do: "allow-key", cards: ids }) },
      },
      0,
    );
  }

  function tell(x: BatchTold) {
    const { repo: path } = x;
    switch (x.kind) {
      case "stayed":
        return say(path, { tone: "fail", title: t("{cards} stayed in the Backlog", { cards: list(x.cards) }), body: x.why }, 0);
      case "no-delivery":
        return say(path, { tone: "fail", title: t("The delivery was not recorded"), body: t("The cards are worked anyway. {error}", { error: x.why }) }, 0);
      case "started":
        return say(path, { tone: "done", title: t("Started {cards}", { cards: list(x.cards) }), body: x.left > 0 ? t("{n} more in the queue.", { n: x.left }) : t("The queue is empty.") });
      case "joined":
        // Their questions come up in front of you here: the sheet says it, a notice would repeat it.
        if (x.asking > 0 && isHere(path) && !sheet()) return void loadCards().then(() => setSheet({ kind: "questions" }));
        return say(path, {
          tone: "done",
          title: t("{cards} joined the batch", { cards: list(x.cards) }),
          body: x.asking > 0 ? t("Answer their questions and they start.") : t("They start as soon as there is room."),
        });
      case "unread":
        return say(path, { tone: "fail", title: t("Could not analyse {cards}", { cards: list(x.cards) }), body: x.why }, 0);
      case "needs-key":
        return askKey(path, x.cards, x.why);
      case "failed":
        return say(path, { tone: "fail", title: t("#{id} did not start", { id: x.card }), body: x.why }, 0);
      case "blocked":
        return say(path, { tone: "info", title: t("{cards} went to Blocked", { cards: list(x.cards) }), body: t("Each says why. The rest of the batch went on.") }, 0);
      case "split": {
        const over = x.parts.filter((p) => p.over && p.name !== x.name);
        const parts = t("{parts}, of {total} at once.", { parts: x.parts.map((p) => `${p.name} ${p.share}`).join(" · "), total: x.total });
        const rest =
          over.length > 0
            ? t("{repos} starts no new card until it is down to its share; its agents at work finish what they do.", { repos: over.map((p) => p.name).join(", ") })
            : t("A repository with nothing ready lends its share to the others.");
        return toast({ tone: "info", title: t("{n} repositories share the agents", { n: x.parts.length }), body: `${parts} ${rest}` }, 0);
      }
      case "done": {
        if (isHere(path)) void loadReports();
        const openReport = {
          label: t("Open the report"),
          run: () => void Promise.resolve(isHere(path) ? undefined : switchTo(path)).then(() => setTab("reports")),
        };
        if (x.error) return say(path, { tone: "fail", title: t("The report was not updated"), body: x.error, action: openReport }, 0);
        const round = plural(x.cards, "{n} card in this round.", "{n} cards in this round.");
        if (!x.into) return say(path, { tone: "done", title: t("Run all is done"), body: round }, 0);
        const all = t("The delivery into {branch} has {cards}, {cost}. Add more cards to it with Run all, or deliver it from the Board.", {
          branch: x.into,
          cards: plural(x.all, "{n} card", "{n} cards"),
          cost: money(x.cost_usd),
        });
        return say(path, { tone: "done", title: t("Run all is done"), body: `${round} ${all}`, action: openReport }, 0);
      }
    }
  }

  /** Asks the daemon, and shows what it answered at once. */
  async function ask(path: string, act: Parameters<typeof api.batch>[1]) {
    try {
      setViews((await api.batch(path, act)).batches);
    } catch (e) {
      say(path, { tone: "fail", title: act.do === "start" ? t("Run all did not start") : t("Run all did not answer"), body: msg(e) }, 0);
    }
    void look();
  }

  const setReading = (path: string, r: Reading | null) => setReadings((l) => [...l.filter((x) => x.path !== path), ...(r ? [r] : [])]);

  /** Step one: Claude reads each card not analysed yet; its questions are asked one at a time. */
  async function analyse(ids: number[]) {
    const path = repo();
    if (!path || phaseIn(path) !== "idle" || ids.length === 0) return;
    const mine: Reading = { path, phase: "analyzing", ids };
    setReading(path, mine);
    try {
      const r = await api.cardsAnalyze(path, ids);
      if (readingOf(path) !== mine) return; // stopped meanwhile
      const failed = r.analyzed.filter((a) => a.error && a.error !== "stopped before it started");
      if (failed.length > 0) say(path, { tone: "fail", title: t("Could not analyse {cards}", { cards: list(failed.map((f) => f.card)) }), body: failed[0]!.error }, 0);
    } catch (e) {
      if (readingOf(path) !== mine) return;
      say(path, { tone: "fail", title: t("The analysis did not run"), body: msg(e) }, 0);
    }
    const read = await api.cards(path).catch(() => null);
    if (isHere(path)) await loadCards();
    if (readingOf(path) !== mine) return;
    const asking = openQuestions((read?.cards ?? []).filter((c) => ids.includes(c.id)));
    if (asking.length === 0) return analysedIn(path);
    setReading(path, { ...mine, phase: "asking" });
    if (isHere(path)) setSheet({ kind: "questions" });
    else
      say(
        path,
        { tone: "info", title: t("Claude has questions"), body: t("The analysis is done. Answer them and the batch can start."), action: { label: t("Answer"), run: () => void switchTo(path) } },
        0,
      );
  }

  // Back in a repository whose analysis waits for answers: its questions come up.
  createEffect(
    on(repo, () => {
      if (readingOf(repo())?.phase === "asking" && sheet()?.kind !== "questions") setSheet({ kind: "questions" });
    }),
  );

  /** The analysis is over (and its questions answered or left for later): development is next. */
  function analysedIn(path: string) {
    setReading(path, null);
    say(path, { tone: "done", title: t("Analysis done"), body: t("Every card has its notes and decisions. Start development on the Board when you are ready.") });
  }
  function analysed() {
    const path = repo();
    if (path && readingOf(path)) analysedIn(path);
  }

  /** Step two: the cards move to Queued, and the agents work that column into the chosen branch, in board order. */
  async function startDev(ids: number[], c: RunAllChoice) {
    const path = repo();
    if (!path || phaseIn(path) !== "idle" || ids.length === 0) return;
    await ask(path, { do: "start", cards: ids, into: c.into, direct: c.direct, instructions: c.instructions });
    if (isHere(path)) void Promise.allSettled([loadCards(), loadReports()]);
  }

  async function finishBatch() {
    const path = repo();
    if (path) await ask(path, { do: "finish" });
  }

  function stopRunAll() {
    const path = repo();
    if (!path) return;
    if (sheet()?.kind === "questions") setSheet(null);
    if (viewOf(path)) return void ask(path, { do: "stop" });
    const wasAnalysing = readingOf(path)?.phase === "analyzing";
    setReading(path, null);
    // Stopping while Claude reads the cards stops those readings too.
    if (!wasAnalysing) return;
    // Another repository reading its cards keeps reading: only this one's readings stop then.
    if (readings().length === 0 && !views().some((b) => b.joining.length > 0)) return void api.runsStopAnalyses().catch(() => {});
    void api.sessions(path).then(
      (ss) => {
        for (const s of ss) if (s.kind === "analysis" && isLive(s.state)) void api.runStop(s.id).catch(() => {});
      },
      () => {},
    );
  }

  // The planner's word on what clashes, for the Board, while the open repository works.
  const [plan, setPlan] = createSignal<Plan | null>(null);
  createEffect(
    on([cards, () => !!viewOf(repo())], ([, working]) => {
      const path = repo();
      if (!path || !working) return void setPlan(null);
      void api.plan(path).then(
        (p) => isHere(path) && setPlan(p),
        () => {},
      );
    }),
  );

  return {
    plan,
    phase: (): Phase => phaseIn(repo() ?? ""),
    queue,
    joining: () => viewOf(repo())?.joining ?? [],
    analyse,
    analysed,
    startDev,
    finishBatch,
    stopRunAll,
  };
}
