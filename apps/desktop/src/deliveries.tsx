// The open deliveries on the Lanes screen, one line each: the delivery's branch, then the stages it
// goes into (dev, main). Each stop carries one square per repository of the project and a tally, so
// where it stands everywhere reads in one glance; the move that comes next sits at the end.
import { For, Show, createMemo, createResource } from "solid-js";
import { api, type DeliveryTrack, type Report, type RepoTrack } from "./api";
import { Icon } from "./icons";
import { ErrorLine, Spinner } from "./ui";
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

type Stop = { stage: string; state: "on" | "next" | "count" | "off"; fig: string; title: string };

/** One repository's track: the delivery's branch, then each stage. */
function stops(r: RepoTrack, tr: DeliveryTrack, move: DeliveryMove): Stop[] {
  const own: Stop = !r.exists
    ? { stage: tr.branch, state: "off", fig: "—", title: t("{branch} is not in {repo}", { branch: tr.branch, repo: r.name }) }
    : r.lanes > 0
      ? { stage: tr.branch, state: "count", fig: plural(r.lanes, "{n} lane", "{n} lanes"), title: plural(r.lanes, "{n} card lane still has to join it", "{n} card lanes still have to join it") }
      : { stage: tr.branch, state: "on", fig: r.ahead > 0 ? `+${r.ahead}` : t("no changes"), title: r.ahead > 0 ? plural(r.ahead, "{n} commit not in production", "{n} commits not in production") : t("Nothing of its own: nothing to ship from here") };
  const first = tr.stages.findIndex((s) => r.lanes > 0 || (r.missing.find(([x]) => x === s)?.[1] ?? 0) > 0);
  const rest = tr.stages.map((s, i): Stop => {
    const n = r.missing.find(([x]) => x === s)?.[1] ?? 0;
    if (!r.exists) return { stage: s, state: "off", fig: "—", title: t("{branch} is not in {repo}", { branch: tr.branch, repo: r.name }) };
    if (n === 0 && r.lanes === 0) return { stage: s, state: "on", fig: "✓", title: t("{stage} has all of it", { stage: s }) };
    const ours = i === first && ((move === "send" && s === sendStage(tr)) || (move === "conclude" && i === tr.stages.length - 1));
    return { stage: s, state: ours ? "next" : "count", fig: n > 0 ? String(n) : "·", title: n > 0 ? plural(n, "{n} commit not in {stage}", "{n} commits not in {stage}", { stage: s }) : t("The lanes join first") };
  });
  return [own, ...rest];
}

/** How a square reads, the same words as the graph's. */
const CELL: Record<Stop["state"], string> = { on: "done", next: "next", count: "work", off: "none" };

/** The stops of one delivery: per stop, a square per repository and what it adds up to. */
function Stops(props: { tr: DeliveryTrack }) {
  const move = () => nextMove(props.tr);
  const per = () => props.tr.repos.map((r) => ({ r, stops: stops(r, props.tr, move()) }));
  const names = () => [props.tr.branch, ...props.tr.stages];
  const figure = (k: number) => {
    const here = per().filter((p) => p.r.exists);
    if (!here.length) return "—";
    if (k === 0) {
      const lanes = here.reduce((n, p) => n + p.r.lanes, 0);
      if (lanes > 0) return plural(lanes, "{n} lane", "{n} lanes");
      const ahead = here.reduce((n, p) => n + p.r.ahead, 0);
      return ahead > 0 ? `+${ahead}` : t("no changes");
    }
    const done = here.filter((p) => p.stops[k]!.state === "on").length;
    return done === here.length ? "✓" : `${done}/${here.length}`;
  };
  const cell = (p: { r: RepoTrack; stops: Stop[] }, k: number) => {
    const s = p.stops[k]!;
    return k === 0 && s.state === "on" && p.r.ahead === 0 ? "empty" : CELL[s.state];
  };
  return (
    <span class="dtrack-stops">
      <For each={names()}>
        {(name, k) => {
          const title = () => `${name}\n` + per().map((p) => `${p.r.name}: ${p.stops[k()]!.title}`).join("\n");
          const next = () => per().some((p) => p.stops[k()]!.state === "next");
          return (
            <>
              <Show when={k() > 0}>
                <span class="dtrack-arrow" aria-hidden="true" />
              </Show>
              <span class="dtrack-stop" data-next={next() ? "" : undefined} title={title()} role="img" aria-label={title().replace(/\n/g, ", ")}>
                <span class="dtrack-stage">{k() === 0 ? t("branch") : name}</span>
                <span class="dtrack-cells" aria-hidden="true">
                  <For each={per()}>{(p) => <i data-s={cell(p, k())} />}</For>
                </span>
                <span class="dtrack-fig">{figure(k())}</span>
              </span>
            </>
          );
        }}
      </For>
    </span>
  );
}

export function DeliveryTracks(props: {
  repo: string;
  deliveries: Report[];
  /** The delivery being concluded now, if any. */
  concluding: string | null;
  /** Run all works here: nothing is concluded meanwhile. */
  busy: boolean;
  /** Changes when the branches may have moved (the yard was read again). */
  version: unknown;
  /** `stage`: the one a "send" goes into. */
  onMove: (r: Report, move: DeliveryMove, stage?: string) => void;
}) {
  return (
    <section class="dtracks" aria-label={t("Open deliveries")}>
      <For each={props.deliveries}>{(r) => <DeliveryRow {...props} report={r} />}</For>
    </section>
  );
}

function DeliveryRow(props: { repo: string; report: Report; concluding: string | null; busy: boolean; version: unknown; onMove: (r: Report, move: DeliveryMove, stage?: string) => void }) {
  // The key changes only when one of its parts does: `concluding` is read off the agent sessions,
  // polled every 1.5 s while any agent works, and a fresh object each time restarted the read
  // before it could answer (it takes a couple of seconds on a big delivery), so it never showed.
  const key = createMemo(
    () => ({ id: props.report.id, v: props.version, c: props.concluding }),
    undefined,
    { equals: (a, b) => a.id === b.id && a.v === b.v && a.c === b.c },
  );
  const [track] = createResource(key, (k) => api.deliveryTrack(props.repo, k.id));
  const here = () => props.concluding === props.report.id;
  const sentNote = (tr: DeliveryTrack) => {
    const sent = tr.sent.filter((s) => tr.stages.slice(0, -1).includes(s.to));
    if (!sent.length) return null;
    return t("sent to {stage} {n}× · last {ago}", { stage: [...new Set(sent.map((s) => s.to))].join(", "), n: sent.length, ago: ago(Date.now() - sent[sent.length - 1]!.at * 1000) });
  };
  return (
    <div class="dtrack">
      <div class="dtrack-line">
        <Icon name="branch" small />
        <span class="dtrack-branch">{props.report.into}</span>
        <span class="dtrack-meta">
          {plural(props.report.cards.length, "{n} card", "{n} cards")}
          <Show when={track() && sentNote(track()!)}>{(n) => <> · {n()}</>}</Show>
        </span>
        <Show when={track()} fallback={<Show when={track.loading}><span class="dtrack-stops dtrack-loading" aria-hidden="true" /></Show>}>
          {(tr) => <Stops tr={tr()} />}
        </Show>
        <span class="spacer" />
        <Show when={track()}>
          {(tr) => {
            const move = () => nextMove(tr());
            const stage0 = () => sendStage(tr()) ?? tr().stages[0]!;
            const last = () => tr().stages[tr().stages.length - 1]!;
            const why = () => (props.busy ? t("Run all is going here: conclude once it is done") : "");
            return (
              <Show
                when={!here()}
                fallback={
                  <span class="dtrack-busy">
                    <Spinner /> {t("Concluding")}
                  </span>
                }
              >
                <Show when={tr().stages.length > 1}>
                  <button
                    type="button"
                    class="btn btn-ghost dtrack-act"
                    data-next={move() === "send" ? "" : undefined}
                    disabled={props.busy || !!props.concluding}
                    title={why() || t("Merge what is pending into {branch} and send it to {stage} through the merge queue, in every repository. The delivery stays open: work more on it and send it again.", { branch: tr().branch, stage: stage0() })}
                    onClick={() => props.onMove(props.report, "send", stage0())}
                  >
                    <Icon name="ship" small />
                    {t("Send to {stage}", { stage: stage0() })}
                  </button>
                </Show>
                <button
                  type="button"
                  class="btn btn-ghost dtrack-act"
                  data-next={move() !== "send" ? "" : undefined}
                  disabled={props.busy || !!props.concluding}
                  title={why() || t("Take it into {stage} in every repository and conclude it: its branches and worktrees go once they are in {stage}.", { stage: last() })}
                  onClick={() => props.onMove(props.report, move() === "close" ? "close" : "conclude")}
                >
                  <Icon name="done" small />
                  {move() === "close" ? t("Conclude…") : t("Conclude into {stage}…", { stage: last() })}
                </button>
              </Show>
            );
          }}
        </Show>
      </div>
      <Show when={track.error}>
        <ErrorLine>{msg(track.error)}</ErrorLine>
      </Show>
    </div>
  );
}
