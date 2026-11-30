// Lanes as a graph: every repository of the project at once. Each delivery is drawn as its cards'
// lanes joining its branch, then the branch going into the stages (dev, main); each stop is a
// stack with one layer per repository, so what went everywhere, what went somewhere and what is
// not there at all reads at a glance. The branches no delivery made follow, then the last
// concluded deliveries.
import { For, Show, createResource, createSignal } from "solid-js";
import { api, type GraphAt, type GraphDelivery, type GraphNode, type ProjectGraph } from "./api";
import { ErrorLine, Spinner } from "./ui";
import { ago, msg } from "./format";
import { plural, t, tx } from "./i18n";

/** How one layer of a stop reads. */
type Cell = "done" | "work" | "empty" | "none" | "fail";

const CELL_WORD: Record<Cell, string> = {
  done: "in",
  work: "not yet",
  empty: "nothing of its own",
  none: "not there",
  fail: "needs you",
};

const SQ = 16;
const SHIFT = 6;
const ROW = 56;
/** Where the cards' lanes stand (their names end left of it). */
const LX = 270;

/** One stop: a stack of squares, one per repository, the first at the front. */
function Stack(props: { x: number; y: number; cells: Cell[]; title: string }) {
  const n = () => props.cells.length;
  return (
    <g class="g-stack" transform={`translate(${props.x} ${props.y})`}>
      <title>{props.title}</title>
      {/* Drawn back to front: the project's own repository sits in front. */}
      <For each={[...props.cells].map((c, i) => ({ c, i })).reverse()}>
        {({ c, i }) => <rect class="g-cell" data-s={c} x={i * SHIFT - ((n() - 1) * SHIFT) / 2 - SQ / 2} y={-i * SHIFT + ((n() - 1) * SHIFT) / 2 - SQ / 2} width={SQ} height={SQ} rx="2" />}
      </For>
    </g>
  );
}

const cellOf = (a: GraphAt | null, done: (a: GraphAt) => boolean): Cell => {
  if (!a) return "none";
  if (a.status === "contaminated") return "fail";
  if (done(a)) return "done";
  return a.ahead > 0 ? "work" : "empty";
};

function stopTitle(name: string, repos: string[], cells: Cell[], what: string): string {
  return `${name} · ${what}\n` + repos.map((r, i) => `${r}: ${t(CELL_WORD[cells[i]!])}`).join("\n");
}

/** Three words for where a set of layers stands: "2 of 3 in dev". */
function tally(cells: Cell[], stage: string): string {
  const here = cells.filter((c) => c !== "none" && c !== "empty");
  const done = here.filter((c) => c === "done").length;
  if (!here.length) return t("nothing to take");
  return done === here.length ? t("all in {stage}", { stage }) : t("{n} of {m} in {stage}", { n: done, m: here.length, stage });
}

function DeliveryGraph(props: { d: GraphDelivery; g: ProjectGraph }) {
  const repos = () => props.g.repos;
  const stages = () => [props.g.integration, props.g.production].filter((s): s is string => !!s);
  const lanes = () => props.d.lanes;
  const hasLanes = () => lanes().length > 0;
  const x0 = () => (hasLanes() ? LX + 170 : 60);
  const xs = () => [x0(), ...stages().map((_, i) => x0() + 170 * (i + 1))];
  const h = () => Math.max(1, lanes().length) * ROW + 60;
  const mid = () => (Math.max(1, lanes().length) * ROW) / 2 + 10;
  const ownWork = () => props.d.node.at.map((a) => (!a ? ("none" as Cell) : a.status === "contaminated" ? ("fail" as Cell) : a.ahead > 0 ? ("work" as Cell) : ("empty" as Cell)));
  const at = (stage: string) => props.d.node.at.map((a) => cellOf(a, (x) => (stage === props.g.production ? x.in_production : x.in_integration || x.in_production)));
  const laneCells = (l: GraphDelivery["lanes"][number]) => l.node.at.map((a, i): Cell => (!a ? "none" : l.joined[i] ? "done" : a.status === "contaminated" ? "fail" : a.ahead > 0 ? "work" : "empty"));
  const gone = () => props.d.node.at.every((a) => !a) && lanes().every((l) => l.node.at.every((a) => !a));
  const sent = () => props.d.sent.filter((s) => s.to === props.g.integration);
  // A stage edge is drawn in ink once every repository with work has it there.
  const reached = (cells: Cell[]) => cells.every((c) => c === "done" || c === "none" || c === "empty") && cells.some((c) => c === "done");
  return (
    <article class="dgraph" data-open={props.d.open ? "" : undefined}>
      <header class="dgraph-head">
        <span class="dgraph-branch">{props.d.node.name}</span>
        <span class="chip" data-state={props.d.open ? "running" : "done"}>
          {props.d.open ? tx("Open", "delivery") : t("Concluded {when}", { when: ago(Date.now() - (props.d.closed_at ?? 0) * 1000) })}
        </span>
        <span class="dgraph-meta">
          {plural(lanes().length, "{n} card lane", "{n} card lanes")}
          <Show when={sent().length > 0}> · {t("sent to {stage} {n}×", { stage: props.g.integration ?? "", n: sent().length })}</Show>
          <Show when={!props.d.open && gone()}> · {t("its branches are gone")}</Show>
        </span>
      </header>
      <svg class="dgraph-svg" viewBox={`0 0 ${xs()[xs().length - 1]! + 60} ${h()}`} style={{ "max-width": `${xs()[xs().length - 1]! + 60}px` }} role="img" aria-label={t("{branch} across {n} repositories", { branch: props.d.node.name, n: repos().length })}>
        {/* Card lanes joining the delivery's branch. */}
        <For each={lanes()}>
          {(l, i) => {
            const y = () => ROW * i() + ROW / 2 + 10;
            const cells = () => laneCells(l);
            const joined = () => cells().every((c) => c !== "work" && c !== "fail");
            return (
              <g>
                <path class="g-edge" data-on={joined() ? "" : undefined} d={`M ${LX + 22} ${y()} C ${x0() - 70} ${y()}, ${x0() - 90} ${mid()}, ${x0() - 22} ${mid()}`} />
                <text class="g-label" x={LX - 24} y={y() - 3} text-anchor="end">
                  {l.card ? `#${l.card} ` : ""}
                  {(l.title || l.node.name).slice(0, 30)}
                  {(l.title || l.node.name).length > 30 ? "…" : ""}
                </text>
                <text class="g-sub" x={LX - 24} y={y() + 13} text-anchor="end">
                  {joined() ? t("joined") : t("not joined yet")}
                </text>
                <Stack x={LX} y={y()} cells={cells()} title={stopTitle(l.node.name, repos(), cells(), joined() ? t("all of it is in the delivery's branch") : t("work not in the delivery's branch yet"))} />
              </g>
            );
          }}
        </For>
        {/* The branch going into each stage. */}
        <For each={stages()}>
          {(s, i) => <path class="g-edge g-edge-stage" data-on={reached(at(s)) ? "" : undefined} d={`M ${xs()[i()]! + 22} ${mid()} L ${xs()[i() + 1]! - 22} ${mid()}`} />}
        </For>
        <Stack x={xs()[0]!} y={mid()} cells={ownWork()} title={stopTitle(props.d.node.name, repos(), ownWork(), t("the delivery's branch"))} />
        <text class="g-label g-mono" x={xs()[0]!} y={mid() + 32} text-anchor="middle">
          {t("branch")}
        </text>
        <text class="g-sub" x={xs()[0]!} y={mid() + 47} text-anchor="middle">
          {(() => {
            const w = ownWork().filter((c) => c === "work").length;
            return w ? plural(w, "work in {n} repository", "work in {n} repositories") : t("no work of its own");
          })()}
        </text>
        <For each={stages()}>
          {(s, i) => (
            <g>
              <Stack x={xs()[i() + 1]!} y={mid()} cells={at(s)} title={stopTitle(s, repos(), at(s), tally(at(s), s))} />
              <text class="g-label g-mono" x={xs()[i() + 1]!} y={mid() + 32} text-anchor="middle">
                {s}
              </text>
              <text class="g-sub" x={xs()[i() + 1]!} y={mid() + 47} text-anchor="middle">
                {tally(at(s), s)}
              </text>
            </g>
          )}
        </For>
      </svg>
    </article>
  );
}

/** The branches no delivery made: one row each, a cell per repository. */
function Loose(props: { g: ProjectGraph }) {
  const word = (a: GraphAt | null): { s: Cell; w: string } => {
    if (!a) return { s: "none", w: "—" };
    if (a.status === "contaminated") return { s: "fail", w: t("mixed with {stage}", { stage: props.g.integration ?? "" }) };
    if (a.in_production) return { s: "done", w: t("in {stage}", { stage: props.g.production }) };
    if (a.in_integration) return { s: "done", w: t("in {stage}", { stage: props.g.integration ?? "" }) };
    if (a.ahead === 0) return { s: "empty", w: t("nothing of its own") };
    return { s: "work", w: plural(a.ahead, "{n} commit not shipped", "{n} commits not shipped") };
  };
  return (
    <section class="gloose" aria-labelledby="gloose-title">
      <h2 id="gloose-title" class="group-head">
        <span class="group-title">{t("Branches outside any delivery")}</span>
        <span class="count">{props.g.loose.length}</span>
      </h2>
      <div class="gloose-grid" style={{ "--repos": props.g.repos.length }}>
        <span />
        <For each={props.g.repos}>{(r) => <span class="gloose-repo">{r}</span>}</For>
        <For each={props.g.loose}>
          {(n: GraphNode) => (
            <>
              <span class="gloose-branch" title={n.name}>
                {n.name}
              </span>
              <For each={n.at}>
                {(a) => {
                  const x = word(a);
                  return (
                    <span class="gloose-cell" data-s={x.s} title={a ? `${a.worktree ? t("has a worktree") : t("no worktree")}${a.dirty ? ` · ${plural(a.dirty, "{n} file changed", "{n} files changed")}` : ""} · ${t("idle {n}d", { n: a.idle_days })}` : t("not there")}>
                      <i aria-hidden="true" />
                      {x.w}
                    </span>
                  );
                }}
              </For>
            </>
          )}
        </For>
      </div>
    </section>
  );
}

export function ProjectGraphView(props: { repo: string; version: unknown }) {
  const [tick, setTick] = createSignal(0);
  const [graph] = createResource(
    () => ({ repo: props.repo, v: props.version, n: tick() }),
    (k) => api.projectGraph(k.repo, false),
  );
  const open = () => graph()?.deliveries.filter((d) => d.open) ?? [];
  const closed = () => graph()?.deliveries.filter((d) => !d.open) ?? [];
  return (
    <div class="pgraph">
      <Show when={graph.error}>
        <ErrorLine>
          {msg(graph.error)}{" "}
          <button type="button" class="btn btn-ghost" onClick={() => setTick((n) => n + 1)}>
            {t("Try again")}
          </button>
        </ErrorLine>
      </Show>
      <Show when={graph()} fallback={<Show when={graph.loading}><div class="loading-line"><Spinner /> {t("Reading every repository")}</div></Show>}>
        {(g) => (
          <>
            <div class="pgraph-legend">
              <span class="pgraph-layers">
                {t("Each stop is a stack, one layer per repository, front to back:")} <b>{g().repos.join(" · ")}</b>
              </span>
              <span class="pgraph-keys">
                <For each={["done", "work", "empty", "none", "fail"] as Cell[]}>
                  {(c) => (
                    <span class="pgraph-key" data-s={c}>
                      <i aria-hidden="true" />
                      {t(CELL_WORD[c])}
                    </span>
                  )}
                </For>
              </span>
            </div>
            <For each={g().problems}>{(p) => <ErrorLine>{p}</ErrorLine>}</For>
            <Show when={open().length > 0} fallback={<p class="field-help">{t("No delivery is open. Run all into a branch starts one.")}</p>}>
              <For each={open()}>{(d) => <DeliveryGraph d={d} g={g()} />}</For>
            </Show>
            <Show when={g().loose.length > 0}>
              <Loose g={g()} />
            </Show>
            <Show when={closed().length > 0}>
              <h2 class="group-head">
                <span class="group-title">{t("Concluded lately")}</span>
                <span class="count">{closed().length}</span>
              </h2>
              <For each={closed()}>{(d) => <DeliveryGraph d={d} g={g()} />}</For>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
