// The Board's open deliveries as tracks: each delivery's branch, then the stages it goes into
// (dev, main), one row per repository of the project, and the move that comes next.
import { For, Show, createResource } from "solid-js";
import { api, type DeliveryTrack, type Report, type RepoTrack } from "./api";
import { Icon } from "./icons";
import { ErrorLine, Spinner } from "./ui";
import { plural, t } from "./i18n";
import { ago, msg } from "./format";

/** What a delivery's next move is, from where it stands in every repository. */
export type DeliveryMove = "send" | "conclude" | "close";

/** The next move: work not in integration yet is sent there; all of it there goes to production. */
export function nextMove(tr: DeliveryTrack): DeliveryMove {
  const stages = tr.stages;
  const lacks = (stage: string) => tr.repos.some((r) => r.lanes > 0 || (r.missing.find(([s]) => s === stage)?.[1] ?? 0) > 0);
  if (stages.length > 1 && lacks(stages[0]!)) return "send";
  return lacks(stages[stages.length - 1]!) ? "conclude" : "close";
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
    const ours = i === first && ((move === "send" && i === 0) || (move === "conclude" && i === tr.stages.length - 1));
    return { stage: s, state: ours ? "next" : "count", fig: n > 0 ? String(n) : "·", title: n > 0 ? plural(n, "{n} commit not in {stage}", "{n} commits not in {stage}", { stage: s }) : t("The lanes join first") };
  });
  return [own, ...rest];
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
  onMove: (r: Report, move: DeliveryMove) => void;
}) {
  return (
    <section class="dtracks" aria-label={t("Open deliveries")}>
      <For each={props.deliveries}>{(r) => <DeliveryRow {...props} report={r} />}</For>
    </section>
  );
}

function DeliveryRow(props: { repo: string; report: Report; concluding: string | null; busy: boolean; version: unknown; onMove: (r: Report, move: DeliveryMove) => void }) {
  const [track] = createResource(
    () => ({ id: props.report.id, v: props.version, c: props.concluding }),
    (k) => api.deliveryTrack(props.repo, k.id),
  );
  const here = () => props.concluding === props.report.id;
  const sentNote = (tr: DeliveryTrack) => {
    const first = tr.stages.length > 1 ? tr.stages[0]! : null;
    const sent = first ? tr.sent.filter((s) => s.to === first) : [];
    if (!sent.length) return null;
    return t("sent to {stage} {n}× · last {ago}", { stage: first!, n: sent.length, ago: ago(Date.now() - sent[sent.length - 1]!.at * 1000) });
  };
  return (
    <div class="dtrack">
      <div class="dtrack-head">
        <Icon name="branch" small />
        <span class="dtrack-branch">{props.report.into}</span>
        <span class="dtrack-meta">
          {plural(props.report.cards.length, "{n} card", "{n} cards")}
          <Show when={track() && sentNote(track()!)}>{(n) => <> · {n()}</>}</Show>
        </span>
        <span class="spacer" />
        <Show when={track()}>
          {(tr) => {
            const move = () => nextMove(tr());
            const stage0 = () => tr().stages[0]!;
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
                    onClick={() => props.onMove(props.report, "send")}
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
      <Show when={track()} fallback={<Show when={track.loading}><div class="dtrack-grid dtrack-loading" aria-hidden="true" /></Show>}>
        {(tr) => (
          <div class="dtrack-grid" style={{ "--stops": tr().stages.length + 1 }}>
            <span />
            <span class="rail rail-head dtrack-rail">
              <span>{t("branch")}</span>
              <For each={tr().stages}>{(s) => <span>{s}</span>}</For>
            </span>
            <For each={tr().repos}>
              {(r) => (
                <>
                  <span class="dtrack-repo">{r.name}</span>
                  <span class="rail dtrack-rail" role="img" aria-label={stops(r, tr(), nextMove(tr())).map((s) => `${s.stage}: ${s.title}`).join(", ")}>
                    <For each={stops(r, tr(), nextMove(tr()))}>
                      {(s) => (
                        <span class="node" data-state={s.state} title={`${s.stage}: ${s.title}`}>
                          <span class="dot" aria-hidden="true" />
                          <span class="fig">{s.fig}</span>
                        </span>
                      )}
                    </For>
                  </span>
                </>
              )}
            </For>
          </div>
        )}
      </Show>
    </div>
  );
}
