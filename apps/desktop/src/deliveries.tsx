// The open deliveries, on the Board and on Lanes: where each stands in one sentence, what every
// stage still lacks in words, and the one move that comes next.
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

/** What one stage still lacks, in words: how much, and in which repositories when there are several. */
export function lacking(tr: DeliveryTrack, stage: string): string | null {
  const short = tr.repos.filter((r) => r.exists && (r.lanes > 0 || missingIn(r, stage) > 0));
  if (!short.length) return null;
  const commits = short.reduce((n, r) => n + missingIn(r, stage), 0);
  const lanes = short.reduce((n, r) => n + r.lanes, 0);
  const what = [
    commits > 0 ? plural(commits, "{n} commit", "{n} commits") : "",
    lanes > 0 ? plural(lanes, "{n} card lane", "{n} card lanes") : "",
  ].filter(Boolean).join(" + ");
  return tr.repos.length > 1 ? t("missing {what} from {repos}", { what, repos: short.map((r) => r.name).join(", ") }) : t("missing {what}", { what });
}

const missingIn = (r: RepoTrack, stage: string) => r.missing.find(([s]) => s === stage)?.[1] ?? 0;

/** Where the delivery stands, in one sentence. */
function standing(tr: DeliveryTrack): string {
  const last = tr.stages[tr.stages.length - 1]!;
  const send = sendStage(tr);
  if (send) return tr.sent.some((s) => s.to === send) ? t("New work since it was sent to {stage}", { stage: send }) : t("Ready to send to {stage}", { stage: send });
  if (nextMove(tr) === "close") return t("{stage} has all of it", { stage: last });
  const before = tr.stages.slice(0, -1);
  return before.length ? t("In {done}, ready for {stage}", { done: before.join(", "), stage: last }) : t("Ready for {stage}", { stage: last });
}

/** The stages, each with what it still lacks. */
function Stages(props: { tr: DeliveryTrack }) {
  return (
    <ul class="dtrack-stages">
      <For each={props.tr.stages}>
        {(s) => {
          const lack = () => lacking(props.tr, s);
          return (
            <li>
              <Show when={!lack()}><Icon name="done" small /></Show>
              <b>{s}</b> {lack() ?? t("has all of it")}
            </li>
          );
        }}
      </For>
    </ul>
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
        <div class="dtrack-main">
          <div class="dtrack-head">
            <span class="dtrack-title">{track() ? standing(track()!) : props.report.into}</span>
            <span class="dtrack-meta">
              <Show when={track()}>{props.report.into} · </Show>
              {plural(props.report.cards.length, "{n} card", "{n} cards")}
              <Show when={track() && sentNote(track()!)}>{(n) => <> · {n()}</>}</Show>
            </span>
          </div>
          <Show when={track()} fallback={<Show when={track.loading}><span class="dtrack-loading" aria-hidden="true" /></Show>}>
            {(tr) => <Stages tr={tr()} />}
          </Show>
        </div>
        <span class="spacer" />
        <Show when={track()}>
          {(tr) => {
            const move = () => nextMove(tr());
            const stage0 = () => sendStage(tr());
            const last = () => tr().stages[tr().stages.length - 1]!;
            const off = () => props.busy || !!props.concluding;
            return (
              <Show
                when={!here()}
                fallback={
                  <span class="dtrack-busy">
                    <Spinner /> {t("Concluding")}
                  </span>
                }
              >
                <div class="dtrack-acts">
                  <Show when={props.busy}><span class="dtrack-busy">{t("Run all is working; deliver when it ends")}</span></Show>
                  <button
                    type="button"
                    class={move() === "send" ? "btn btn-ghost" : "btn"}
                    disabled={off()}
                    title={t("Take it into {stage} in every repository and conclude it: its branches and worktrees go once they are in {stage}.", { stage: last() })}
                    onClick={() => props.onMove(props.report, move() === "close" ? "close" : "conclude")}
                  >
                    {move() === "close" ? t("Conclude…") : t("Conclude into {stage}…", { stage: last() })}
                  </button>
                  <Show when={stage0()}>
                    {(st) => (
                      <button
                        type="button"
                        class="btn"
                        disabled={off()}
                        title={t("Merge what is pending into {branch} and send it to {stage} through the merge queue, in every repository. The delivery stays open: work more on it and send it again.", { branch: tr().branch, stage: st() })}
                        onClick={() => props.onMove(props.report, "send", st())}
                      >
                        <Icon name="ship" small />
                        {t("Send to {stage}", { stage: st() })}
                      </button>
                    )}
                  </Show>
                </div>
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
