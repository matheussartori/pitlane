// The open deliveries, on the Board and on Lanes: where each stands in one sentence, what every
// stage still lacks in words, and the one move that comes next.
import { For, Show, createMemo, createResource, createSignal } from "solid-js";
import { api, type Card, type CardState, type DeliveryTrack, type Report, type RepoTrack } from "./api";
import { Icon } from "./icons";
import { ErrorLine, Spinner, dismissable } from "./ui";
import { plural, t } from "./i18n";
import { ago, msg } from "./format";

/** What a delivery's next move is, from where it stands in every repository. */
export type DeliveryMove = "send" | "conclude" | "close";

/** The first stage before production that lacks some of its work, or null. */
export function sendStage(tr: DeliveryTrack): string | null {
  return tr.stages.slice(0, -1).find((s) => lacksIn(tr, s)) ?? null;
}

const lacksIn = (tr: DeliveryTrack, stage: string) => tr.repos.some((r) => r.lanes > 0 || (r.missing.find(([s]) => s === stage)?.[1] ?? 0) > 0);

/** The next move: work a stage lacks is sent there, stage by stage; in all of them, it goes to production. */
export function nextMove(tr: DeliveryTrack): DeliveryMove {
  if (sendStage(tr)) return "send";
  return lacksIn(tr, tr.stages[tr.stages.length - 1]!) ? "conclude" : "close";
}

/** What still has to go into a stage, in words; null when it has everything. */
export function lacking(tr: DeliveryTrack, stage: string): string | null {
  const short = tr.repos.filter((r) => r.exists && (r.lanes > 0 || missingIn(r, stage) > 0));
  if (!short.length) return null;
  const commits = short.reduce((n, r) => n + missingIn(r, stage), 0);
  const lanes = short.reduce((n, r) => n + r.lanes, 0);
  const what = [commits > 0 ? plural(commits, "{n} commit", "{n} commits") : "", lanes > 0 ? plural(lanes, "{n} task branch", "{n} task branches") : ""].filter(Boolean).join(" + ");
  return tr.repos.length > 1 ? t("{what} to go, in {repos}", { what, repos: short.map((r) => r.name).join(", ") }) : t("{what} to go", { what });
}

const missingIn = (r: RepoTrack, stage: string) => r.missing.find(([s]) => s === stage)?.[1] ?? 0;

/** Its cards, with how each stands on the board now. */
function cardsOf(r: Report, cards: Card[]) {
  return r.cards.map((c) => {
    const now = cards.find((x) => x.id === c.id);
    return { id: c.id, title: now?.title ?? c.title, state: (now?.state ?? c.state) as CardState, here: !!now };
  });
}
type Of = ReturnType<typeof cardsOf>[number];
const ready = (c: Of) => c.state === "done" || c.state === "in-dev";

/** Where the delivery stands, in one sentence: its cards first, then the branches. */
function standing(tr: DeliveryTrack, cards: Of[]): string {
  const left = cards.filter((c) => !ready(c)).length;
  if (left > 0) return t("{ready} of {n} tasks ready", { ready: cards.length - left, n: cards.length });
  const last = tr.stages[tr.stages.length - 1]!;
  const send = sendStage(tr);
  if (send) return tr.sent.some((s) => s.to === send) ? t("New work to send to {stage}", { stage: send }) : t("Everything done, ready for {stage}", { stage: send });
  if (nextMove(tr) === "close") return t("Delivered: {stage} has all of it", { stage: last });
  const before = tr.stages.slice(0, -1);
  return before.length ? t("In {done}, ready for {stage}", { done: before.join(", "), stage: last }) : t("Everything done, ready for {stage}", { stage: last });
}

interface Common {
  repo: string;
  cards: Card[];
  /** The delivery being concluded now, if any. */
  concluding: string | null;
  /** Run all works here: nothing is concluded meanwhile. */
  busy: boolean;
  /** Changes when the branches may have moved (the yard was read again). */
  version: unknown;
  /** `stage`: the one a "send" goes into. */
  onMove: (r: Report, move: DeliveryMove, stage?: string) => void;
  onOpenCard: (id: number) => void;
}

/** A delivery stays in sight for a day after it went out, unless you put it away. */
const LATELY = 24 * 3600;
const [away, setAway] = createSignal<string[]>(JSON.parse(localStorage.getItem("deliveries-away") ?? "[]"));
function putAway(id: string) {
  const next = [...away(), id].slice(-50);
  setAway(next);
  localStorage.setItem("deliveries-away", JSON.stringify(next));
}

/** The deliveries to show: the open ones, then those that went out in the last day. */
export function shownDeliveries(reports: Report[], nowMs: number): Report[] {
  const of = reports.filter((r) => r.delivery);
  return [
    ...of.filter((r) => r.delivery!.closed_at == null),
    ...of.filter((r) => r.delivery!.closed_at != null && nowMs / 1000 - r.delivery!.closed_at! < LATELY && !away().includes(r.id)),
  ];
}

export function DeliveryTracks(props: Common & { deliveries: Report[] }) {
  return (
    <section class="dtracks" aria-label={t("Deliveries")}>
      <For each={props.deliveries.map((r) => r.id)}>
        {(id) => {
          const r = () => props.deliveries.find((x) => x.id === id);
          return <Show when={r()}>{(r) => <Show when={r().delivery?.closed_at == null} fallback={<Delivered report={r()} cards={props.cards} onOpenCard={props.onOpenCard} />}><DeliveryRow {...props} report={r()} /></Show>}</Show>;
        }}
      </For>
    </section>
  );
}

const WORD: Partial<Record<CardState, string>> = { done: "Ready", review: "Waiting for your review", running: "Working", verifying: "Checking", queued: "Queued", blocked: "Needs you", "in-dev": "Ready" };

/** Its cards, one line each: unfinished first. */
function Cards(props: { cards: Of[]; onOpenCard: (id: number) => void }) {
  const sorted = () => [...props.cards].sort((a, b) => Number(ready(a)) - Number(ready(b)) || a.id - b.id);
  return (
    <ul class="dtrack-cards">
      <For each={sorted()}>
        {(c) => (
          <li>
            <button type="button" class="dtrack-card" disabled={!c.here} onClick={() => props.onOpenCard(c.id)}>
              <span class="card-id">#{c.id}</span>
              <span class="dtrack-card-title">{c.title}</span>
              <span class="dtrack-card-state" data-ready={ready(c) ? "" : undefined}>
                <Show when={ready(c)}><Icon name="done" small /></Show>
                {t(WORD[c.state] ?? "Not started")}
              </span>
            </button>
          </li>
        )}
      </For>
    </ul>
  );
}

function CardsToggle(props: { n: number; open: boolean; onToggle: () => void }) {
  return (
    <button type="button" class="dtrack-toggle" aria-expanded={props.open} onClick={props.onToggle}>
      {plural(props.n, "{n} task", "{n} tasks")} <Icon name="chevron-right" small />
    </button>
  );
}

/** One that went out: what, where and when, so it is seen before it leaves the screen. */
function Delivered(props: { report: Report; cards: Card[]; onOpenCard: (id: number) => void }) {
  const [open, setOpen] = createSignal(false);
  const d = () => props.report.delivery!;
  const to = () => [props.report.finish?.shipped ?? []].flat().join(", ");
  return (
    <div class="dtrack" data-out="">
      <div class="dtrack-line">
        <Icon name="done" />
        <div class="dtrack-main">
          <div class="dtrack-head">
            <span class="dtrack-title">{to() ? t("Delivered to {stage}", { stage: to()! }) : t("Delivery closed")}</span>
            <span class="dtrack-meta">
              {ago(Date.now() - d().closed_at! * 1000)} · {props.report.into} · <CardsToggle n={props.report.cards.length} open={open()} onToggle={() => setOpen(!open())} />
            </span>
          </div>
        </div>
        <span class="spacer" />
        <div class="dtrack-acts">
          <button type="button" class="btn btn-ghost" onClick={() => (location.hash = "reports")}>{t("See the report")}</button>
          <button type="button" class="btn btn-ghost btn-icon" aria-label={t("Put away")} data-tip={t("Put away")} onClick={() => putAway(props.report.id)}>
            <Icon name="close" small />
          </button>
        </div>
      </div>
      <Show when={open()}><Cards cards={cardsOf(props.report, props.cards)} onOpenCard={props.onOpenCard} /></Show>
    </div>
  );
}

function DeliveryRow(props: Common & { report: Report }) {
  // The key changes only when one of its parts does: `concluding` is read off the agent sessions,
  // polled every 1.5 s while any agent works, and a fresh object each time restarted the read
  // before it could answer (it takes a couple of seconds on a big delivery), so it never showed.
  const key = createMemo(
    () => ({ id: props.report.id, v: props.version, c: props.concluding }),
    undefined,
    { equals: (a, b) => a.id === b.id && a.v === b.v && a.c === b.c },
  );
  const [read] = createResource(key, (k) => api.deliveryTrack(props.repo, k.id));
  // What was read stays while it is read again: the row never empties under you.
  const track = () => (read.error ? undefined : read.latest);
  const [open, setOpen] = createSignal(false);
  const [menu, setMenu] = createSignal(false);
  let box: HTMLDivElement | undefined;
  dismissable(() => box, menu, () => setMenu(false));
  const cards = () => cardsOf(props.report, props.cards);
  const allReady = () => cards().every(ready);
  const here = () => props.concluding === props.report.id;
  const off = () => props.busy || !!props.concluding;
  const sentNote = (tr: DeliveryTrack) => {
    const sent = tr.sent.filter((s) => tr.stages.slice(0, -1).includes(s.to));
    const last = sent[sent.length - 1];
    return last ? t("last sent to {stage} {ago}", { stage: last.to, ago: ago(Date.now() - last.at * 1000) }) : null;
  };
  return (
    <div class="dtrack">
      <div class="dtrack-line">
        <div class="dtrack-main">
          <div class="dtrack-head">
            <span class="dtrack-title">{track() ? standing(track()!, cards()) : props.report.into}</span>
            <span class="dtrack-meta">
              <Show when={track()}>{props.report.into} · </Show>
              <CardsToggle n={props.report.cards.length} open={open()} onToggle={() => setOpen(!open())} />
              <Show when={track() && sentNote(track()!)}>{(n) => <> · {n()}</>}</Show>
            </span>
          </div>
          <Show when={track()} fallback={<Show when={read.loading}><span class="dtrack-loading" aria-hidden="true" /></Show>}>
            {(tr) => (
              <ul class="dtrack-stages">
                <For each={tr().stages}>
                  {(s) => (
                    <li>
                      <Show when={!lacking(tr(), s)}><Icon name="done" small /></Show>
                      <b>{s}</b> {lacking(tr(), s) ?? t("has all of it")}
                    </li>
                  )}
                </For>
              </ul>
            )}
          </Show>
        </div>
        <span class="spacer" />
        <Show when={track()}>
          {(tr) => {
            const move = () => nextMove(tr());
            const stage = () => sendStage(tr());
            const last = () => tr().stages[tr().stages.length - 1]!;
            // The one move that comes next; what else can be done is in the menu.
            const next = () => (stage() ? t("Send to {stage}…", { stage: stage()! }) : move() === "close" ? t("Close the delivery…") : t("Deliver to {stage}…", { stage: last() }));
            return (
              <Show
                when={!here()}
                fallback={
                  <span class="dtrack-busy">
                    <Spinner /> {t("Delivering")}
                  </span>
                }
              >
                <div class="dtrack-acts">
                  <Show when={props.busy}><span class="dtrack-busy">{t("Run all is working; deliver when it ends")}</span></Show>
                  <button
                    type="button"
                    class={allReady() && !off() ? "btn btn-primary" : "btn"}
                    disabled={off()}
                    title={
                      stage()
                        ? t("Merge what is pending into {branch} and send it to {stage} through the merge queue, in every repository. The delivery stays open: work more on it and send it again.", { branch: tr().branch, stage: stage()! })
                        : t("Take it into {stage} in every repository and close it: its branches and worktrees go once they are in {stage}.", { stage: last() })
                    }
                    onClick={() => props.onMove(props.report, move(), stage() ?? undefined)}
                  >
                    <Icon name={move() === "close" ? "done" : "ship"} small />
                    {next()}
                  </button>
                  <Show when={stage()}>
                    <div class="anchor" ref={box}>
                      <button type="button" class="btn btn-ghost btn-icon" aria-label={t("More for this delivery")} aria-expanded={menu()} disabled={off()} onClick={() => setMenu(!menu())}>
                        <Icon name="more" small />
                      </button>
                      <Show when={menu()}>
                        <div class="pop dtrack-pop" role="menu">
                          <button type="button" class="menu-item" role="menuitem" onClick={() => (setMenu(false), props.onMove(props.report, "conclude"))}>
                            <Icon name="ship" small />
                            <span>{t("Deliver straight to {stage}…", { stage: last() })}</span>
                          </button>
                        </div>
                      </Show>
                    </div>
                  </Show>
                </div>
              </Show>
            );
          }}
        </Show>
      </div>
      <Show when={open()}><Cards cards={cards()} onOpenCard={props.onOpenCard} /></Show>
      <Show when={read.error}>
        <ErrorLine>{msg(read.error)}</ErrorLine>
      </Show>
    </div>
  );
}
