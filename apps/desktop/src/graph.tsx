// Lanes as a graph: each delivery drawn as its cards joining its branch, then the branch going into
// the stages (dev, main). A stop is one dot: full once everything is there, half when only some
// repositories are, empty before that; the words under it say which are missing. The branches no
// delivery made follow, then the last deliveries that went out.
import { For, Show, createResource, createSignal } from "solid-js";
import { api, type GraphAt, type GraphDelivery, type GraphNode, type ProjectGraph } from "./api";
import { ErrorLine, Spinner } from "./ui";
import { Icon } from "./icons";
import { ago, msg } from "./format";
import { plural, t, tx } from "./i18n";

/** How a branch stands somewhere, in one repository. */
type Cell = "done" | "work" | "empty" | "none" | "fail";
/** The same, over every repository of the project. */
type Dot = "all" | "some" | "no" | "idle" | "fail";

const ROW = 52;
/** Where the cards stand (their names end left of it). */
const LX = 290;
const STEP = 190;

const has = (c: Cell) => c !== "none" && c !== "empty";
function dotOf(cells: Cell[]): Dot {
  if (cells.includes("fail")) return "fail";
  const here = cells.filter(has);
  if (!here.length) return "idle";
  const done = here.filter((c) => c === "done").length;
  return done === here.length ? "all" : done > 0 ? "some" : "no";
}

function Stop(props: { x: number; y: number; dot: Dot; title: string }) {
  return (
    <g class="g-stop" data-s={props.dot} transform={`translate(${props.x} ${props.y})`}>
      <title>{props.title}</title>
      <circle r="6.5" />
      <Show when={props.dot === "some"}>
        <path d="M 0 -6.5 A 6.5 6.5 0 0 0 0 6.5 Z" />
      </Show>
    </g>
  );
}

const cellOf = (a: GraphAt | null, done: (a: GraphAt) => boolean): Cell => {
  if (!a) return "none";
  if (a.status === "contaminated") return "fail";
  if (done(a)) return "done";
  return a.ahead > 0 ? "work" : "empty";
};

/** The repositories that still lack it, when some have it or more than one does not. */
function missing(cells: Cell[], repos: string[]): string {
  return repos.filter((_, i) => has(cells[i]!) && cells[i] !== "done").join(", ");
}

/** Where a set of repositories stands, in words: "missing demo-games". */
function words(cells: Cell[], repos: string[]): string {
  const d = dotOf(cells);
  if (d === "idle") return t("nothing to take");
  if (d === "all") return t("has all of it");
  if (d === "fail") return t("needs you");
  return d === "some" ? t("missing {repos}", { repos: missing(cells, repos) }) : t("not yet");
}

function DeliveryGraph(props: { d: GraphDelivery; g: ProjectGraph }) {
  const repos = () => props.g.repos;
  const stages = () => [...props.g.stages, props.g.production];
  const lanes = () => props.d.lanes;
  const hasLanes = () => lanes().length > 0;
  const x0 = () => (hasLanes() ? LX + STEP : 70);
  const xs = () => [x0(), ...stages().map((_, i) => x0() + STEP * (i + 1))];
  const h = () => Math.max(Math.max(1, lanes().length) * ROW + 20, mid() + 56);
  const mid = () => (Math.max(1, lanes().length) * ROW) / 2 + 10;
  const ownWork = () => props.d.node.at.map((a) => (!a ? ("none" as Cell) : a.status === "contaminated" ? ("fail" as Cell) : a.ahead > 0 ? ("work" as Cell) : ("empty" as Cell)));
  const at = (stage: string) => props.d.node.at.map((a) => cellOf(a, (x) => x.in_production || x.stages.includes(stage)));
  const laneCells = (l: GraphDelivery["lanes"][number]) => l.node.at.map((a, i): Cell => (!a ? "none" : l.joined[i] ? "done" : a.status === "contaminated" ? "fail" : a.ahead > 0 ? "work" : "empty"));
  const gone = () => props.d.node.at.every((a) => !a) && lanes().every((l) => l.node.at.every((a) => !a));
  const sent = () => props.d.sent.filter((s) => props.g.stages.includes(s.to));
  const work = () => ownWork().filter((c) => c === "work" || c === "fail").length;
  const branchDot = (): Dot => (ownWork().includes("fail") ? "fail" : work() ? "all" : "idle");
  return (
    <article class="dgraph" data-open={props.d.open ? "" : undefined}>
      <header class="dgraph-head">
        <span class="dgraph-branch">{props.d.node.name}</span>
        <span class="chip" data-state={props.d.open ? "running" : "done"}>
          {props.d.open ? tx("Open", "delivery") : t("Delivered {when}", { when: ago(Date.now() - (props.d.closed_at ?? 0) * 1000) })}
        </span>
        <span class="dgraph-meta">
          {plural(lanes().length, "{n} task branch", "{n} task branches")}
          <Show when={sent().length > 0}> · {t("sent to {stage} {n}×", { stage: [...new Set(sent().map((s) => s.to))].join(", "), n: sent().length })}</Show>
          <Show when={!props.d.open && gone()}> · {t("its branches are gone")}</Show>
        </span>
      </header>
      <Show when={!gone()}>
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
                <Stop x={LX} y={y()} dot={cells().includes("fail") ? "fail" : joined() ? "all" : "no"} title={l.node.name} />
              </g>
            );
          }}
        </For>
        {/* The branch going into each stage. */}
        <For each={stages()}>
          {(s, i) => <path class="g-edge g-edge-stage" data-on={dotOf(at(s)) === "all" ? "" : undefined} d={`M ${xs()[i()]! + 22} ${mid()} L ${xs()[i() + 1]! - 22} ${mid()}`} />}
        </For>
        <Stop x={xs()[0]!} y={mid()} dot={branchDot()} title={props.d.node.name} />
        <text class="g-label g-name" x={xs()[0]!} y={mid() + 28} text-anchor="middle">
          {t("branch")}
        </text>
        <text class="g-sub" x={xs()[0]!} y={mid() + 45} text-anchor="middle">
          {work() ? (repos().length > 1 ? plural(work(), "work in {n} repository", "work in {n} repositories") : t("its own work")) : t("no work of its own")}
        </text>
        <For each={stages()}>
          {(s, i) => (
            <g>
              <Stop x={xs()[i() + 1]!} y={mid()} dot={dotOf(at(s))} title={`${s}: ${words(at(s), repos())}`} />
              <text class="g-label g-name" x={xs()[i() + 1]!} y={mid() + 28} text-anchor="middle">
                {s}
              </text>
              <text class="g-sub" x={xs()[i() + 1]!} y={mid() + 45} text-anchor="middle">
                {words(at(s), repos())}
              </text>
            </g>
          )}
        </For>
      </svg>
      </Show>
    </article>
  );
}

/** The branches no delivery made: where each has work, and what is left of it. */
function Loose(props: { g: ProjectGraph }) {
  const word = (a: GraphAt): { s: Dot; w: string } => {
    if (a.status === "contaminated") return { s: "fail", w: t("mixed with {stage}", { stage: props.g.stages.join(", ") }) };
    if (a.in_production) return { s: "all", w: t("in {stage}", { stage: props.g.production }) };
    if (a.stages.length) return { s: a.in_integration ? "all" : "some", w: t("in {stage}", { stage: a.stages.join(", ") }) };
    if (a.ahead === 0) return { s: "idle", w: t("nothing of its own") };
    return { s: "no", w: plural(a.ahead, "{n} commit not shipped", "{n} commits not shipped") };
  };
  return (
    <section class="gloose" aria-labelledby="gloose-title">
      <h2 id="gloose-title" class="group-head">
        <span class="group-title">{t("Branches outside any delivery")}</span>
        <span class="count">{props.g.loose.length}</span>
      </h2>
      <ul class="gloose-list">
        <For each={props.g.loose}>
          {(n: GraphNode) => (
            <li>
              <span class="gloose-branch" title={n.name}>
                {n.name}
              </span>
              <span class="gloose-at">
                <For each={props.g.repos.map((r, i) => ({ r, a: n.at[i] })).filter((x): x is { r: string; a: GraphAt } => !!x.a)}>
                  {({ r, a }) => {
                    const x = word(a);
                    return (
                      <span data-s={x.s} title={`${a.worktree ? t("has a worktree") : t("no worktree")}${a.dirty ? ` · ${plural(a.dirty, "{n} file changed", "{n} files changed")}` : ""} · ${t("idle {n}d", { n: a.idle_days })}`}>
                        <Show when={x.s === "all"}>
                          <Icon name="done" small />
                        </Show>
                        {props.g.repos.length > 1 ? `${r}: ${x.w}` : x.w}
                      </span>
                    );
                  }}
                </For>
              </span>
            </li>
          )}
        </For>
      </ul>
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
            <For each={g().problems}>{(p) => <ErrorLine>{p}</ErrorLine>}</For>
            <Show when={open().length > 0} fallback={<p class="field-help">{t("No delivery is open. Run all into a branch starts one.")}</p>}>
              <For each={open()}>{(d) => <DeliveryGraph d={d} g={g()} />}</For>
            </Show>
            <Show when={g().loose.length > 0}>
              <Loose g={g()} />
            </Show>
            <Show when={closed().length > 0}>
              <h2 class="group-head">
                <span class="group-title">{t("Delivered lately")}</span>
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
