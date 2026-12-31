// Every Claude Code session Pitlane starts (runs, Run all's analyses, judges), live: one row per
// card in the Terminal screen, its sessions and their subagents inside it. You can write to a session while it works and stop it with Ctrl+C. A session closes
// itself a moment after it ends, unless you talked to it.
import { AGENT_NAME, agentOf } from "./store/plans";
import { FarLine, far, farWords } from "./progress";
import { For, Show, onMount, type JSX } from "solid-js";
import { api, type RunMeta } from "./api";
import { ensureTimeline, timelineOf } from "./store/timelines";
import { agentGroups, agentSessions, backgroundOf, closeAll, keep, kindLabel, live, look, now, refreshAgents, selectAgent, selected, sessions, since, stopAllAgents, subagentsOf, whole, type AgentGroup, type Look } from "./store/agents";
import { Icon } from "./icons";
import { t } from "./i18n";
import { toast } from "./ui";
import { AgentConsole } from "./console";
import { money, msg } from "./format";


function StopAll() {
  return (
    <Show when={agentSessions().some(live)}>
      <button type="button" class="pane-btn ag-stop-all" aria-label={t("Stop all")} data-tip={t("Stop every agent Pitlane started")} onClick={() => void stopAllAgents()}>
        <Icon name="stop" small />
      </button>
    </Show>
  );
}

// ---------------------------------------------------------------- the list in the Terminal screen

/** A state as one mark: a spinner while it works, the lit dot when it waits on you. */
function StateMark(props: { l: Look }) {
  return (
    <span class="ag-state" data-s={props.l.s} aria-hidden="true">
      <Show when={props.l.s === "work"} fallback={<Show when={props.l.s === "needs"} fallback={<Icon name={props.l.icon} small />}><span class="ag-lit" /></Show>}>
        <span class="ag-spin" />
      </Show>
    </span>
  );
}

const holds = (g: AgentGroup) => g.sessions.some((m) => m.id === selected()?.id);
const name = (g: AgentGroup) => (g.card === 0 && g.sessions[0]?.kind === "assist" ? t("Assistant") : g.title);

/** One row per card (or delivery): its title and what is going on, in plain words. The sessions
 *  and subagents that do it show inside, in the pane's own bar. */
export function AgentList(props: { compact: boolean; actions?: JSX.Element }) {
  // Keyed by the group, not by the objects rebuilt on every refresh: rows keep their DOM while
  // agents work, so a click is never lost to a re-render.
  const rows = () => (
    <For each={agentGroups().map((g) => g.key)}>
      {(key) => {
        const g = () => agentGroups().find((x) => x.key === key);
        return <Show when={g()}>{(g) => <Row g={g()} compact={props.compact} />}</Show>;
      }}
    </For>
  );
  return (
    <Show when={agentGroups().length > 0}>
      <Show when={!props.compact} fallback={rows()}>
        <div class="ag-list" role="tablist" aria-label={t("Agents")} aria-orientation="vertical">
          <div class="ag-head">
            <span class="terms-title">{t("Agents")}</span>
            <CloseEnded />
            <StopAll />
            {props.actions}
          </div>
          {rows()}
        </div>
      </Show>
    </Show>
  );
}

function Row(props: { g: AgentGroup; compact: boolean }) {
  const w = () => whole(props.g);
  const over = () => !props.g.sessions.some(live);
  // Waiting for you says so instead: nothing moves until you answer.
  const farNow = () => (w().look.s === "work" ? far(w().m, now()) : null);
  onMount(() => props.g.sessions.forEach((m) => void ensureTimeline(m.id)));
  return (
    <div class="tt" classList={{ "ag-row": !props.compact, "ag-chip": props.compact }} data-active={holds(props.g) ? "" : undefined} data-ended={over() ? "" : undefined}>
      <button type="button" role="tab" class="tt-main" aria-selected={holds(props.g)} title={name(props.g)} onClick={() => selectAgent(w().m.id)}>
        <StateMark l={w().look} />
        <Show when={!props.compact} fallback={<span class="tt-name">{name(props.g)}</span>}>
          <span class="tt-text">
            <span class="tt-name">{name(props.g)}</span>
            <span class="tt-sub" title={farNow()?.doing ?? undefined}>{farNow() ? farWords(farNow()!) : [w().says, live(w().m) ? since(w().m) : null].filter(Boolean).join(" · ")}</span>
            <FarLine far={farNow()} />
          </span>
        </Show>
      </button>
      <Show when={over() && !props.compact}>
        <button type="button" class="tt-close" aria-label={t("Close this session")} title={t("Close")} onClick={() => closeAll(props.g.sessions.map((m) => m.id))}>
          <Icon name="close" small />
        </button>
      </Show>
    </div>
  );
}

/** The folded sidebar's agents: one mark per card, in the list's order; the rest shows on hover. */
export function AgentRail() {
  return (
    <For each={agentGroups().map((g) => g.key)}>
      {(key) => {
        const g = () => agentGroups().find((x) => x.key === key);
        return (
          <Show when={g()}>
            {(g) => {
              const w = () => whole(g());
              const tip = () => `${name(g())}\n${w().says}`;
              return (
                <button type="button" role="tab" class="rail-btn" aria-selected={holds(g())} data-active={holds(g()) ? "" : undefined} data-tip={tip()} aria-label={tip()} onClick={() => selectAgent(w().m.id)}>
                  <StateMark l={w().look} />
                </button>
              );
            }}
          </Show>
        );
      }}
    </For>
  );
}

/** Inside a card: its sessions and what each one opened, when there is more than one thing to
 *  look at. Nothing Pitlane runs is out of reach here. */
function Inside(props: { m: RunMeta }) {
  const g = () => agentGroups().find((g) => g.sessions.some((m) => m.id === props.m.id));
  const parts = () =>
    (g()?.sessions ?? [props.m]).flatMap((m) => [
      { key: m.id, m, sub: null as string | null, label: m.kind === "finish" ? t(m.card_title) : kindLabel(m), work: look(m).s === "work", tip: look(m).word },
      ...subagentsOf(m).filter((s) => s.state === "work" || selected()?.sub === s.id).map((s) => ({ key: s.id, m, sub: s.id, label: s.label, work: s.state === "work", tip: t("Subagent") })),
      ...backgroundOf(m).map((b) => ({ key: b.id, m, sub: null, label: b.description || b.id, work: true, tip: b.kind === "local_agent" ? t("Subagent in the background") : t("Shell in the background") })),
    ]);
  const on = (p: { key: string; m: RunMeta; sub: string | null }) => (selected()?.sub ? selected()!.sub === p.sub : p.key === selected()?.id);
  return (
    <Show when={parts().length > 1}>
      <div class="ag-inside" role="tablist" aria-label={t("What works on this task")}>
        <For each={parts().map((p) => p.key)}>
          {(key) => {
            const p = () => parts().find((x) => x.key === key);
            return (
              <Show when={p()}>
                {(p) => (
                  <button type="button" role="tab" class="ag-part" aria-selected={on(p())} title={p().tip} onClick={() => selectAgent(p().m.id, p().sub)}>
                    <Show when={p().work}>
                      <span class="ag-spin" />
                    </Show>
                    <span>{p().label}</span>
                  </button>
                )}
              </Show>
            );
          }}
        </For>
      </div>
    </Show>
  );
}

function close(id: string) {
  closeAll([id]);
}

/** Close every session that ended, in one go. */
function CloseEnded() {
  const ended = () => agentSessions().filter((m) => !live(m));
  return (
    <Show when={ended().length > 0}>
      <button type="button" class="pane-btn" aria-label={t("Close ended")} data-tip={t("Close every session that ended")} onClick={() => closeAll(ended().map((m) => m.id))}>
        <Icon name="close" small />
      </button>
    </Show>
  );
}

// ---------------------------------------------------------------- one session, as a terminal

export function AgentPane(props: { onOpenRun: (id: string) => void; onContinue?: (id: string) => Promise<boolean> }) {
  const m = () => sessions().find((x) => x.id === selected()?.id) ?? null;
  // Resume in Claude Code: only a card's run that ended, so two Claude Codes never write the same
  // session and nothing live (its background tasks, a delivery's closing step) is cut short.
  const resumable = (m: RunMeta) => !live(m) && (m.kind ?? "run") === "run" && !!m.session_id;
  const resume = async (id: string) => {
    if (!props.onContinue) return;
    keep(id, true);
    await props.onContinue(id);
  };

  return (
    <Show when={m()}>
      {(mm) => (
        <div class="ag-pane">
          <div class="ag-bar">
            <span class="ag-dot" data-s={look(mm()).s} />
            <span class="ag-bar-title">
              <Show when={mm().card > 0}>
                <span class="ag-num">#{mm().card}</span>{" "}
              </Show>
              {mm().card_title}
            </span>
            <span class="ag-bar-meta">
              {[far(mm(), now()) ? farWords(far(mm(), now())!) : null, since(mm()), money(mm().cost_usd)].filter(Boolean).join("  ·  ")}
            </span>
            <span class="ag-bar-fill" />
            <Show when={props.onContinue && resumable(mm())}>
              <button type="button" class="btn btn-ghost" title={t("Go on with this conversation in {name}, in a terminal tab", { name: AGENT_NAME[agentOf(mm().agent)] })} onClick={() => void resume(mm().id)}>
                <Icon name="spark" small /> {t("Go on in the terminal")}
              </button>
            </Show>
            <Show when={(mm().kind ?? "run") === "run"}>
              <button type="button" class="btn btn-ghost" onClick={() => props.onOpenRun(mm().id)}>
                {t("Open run")}
              </button>
            </Show>
            <Show
              when={live(mm())}
              fallback={
                <button type="button" class="btn btn-ghost" onClick={() => close(mm().id)}>
                  {t("Close")}
                </button>
              }
            >
              <button type="button" class="btn btn-ghost" title={t("Stop this agent (Ctrl+C)")} onClick={() => void api.runStop(mm().id).catch((e) => toast({ tone: "fail", title: t("Could not stop it"), body: msg(e) }))}>
                <Icon name="stop" small /> {t("Stop")}
              </button>
            </Show>
            <FarLine far={far(mm(), now())} />
          </div>
          <Inside m={mm()} />
          <AgentConsole
            m={mm()}
            events={timelineOf(mm().id) ?? []}
            sub={selected()?.sub ?? null}
            onSub={(s) => selectAgent(mm().id, s)}
            kind={kindLabel(mm())}
            ended={look(mm()).word}
            onTalked={() => (keep(mm().id, true), void refreshAgents())}
            onResumed={(next) => {
              keep(next.id, true);
              void refreshAgents().then(() => selectAgent(next.id));
            }}
          />
        </div>
      )}
    </Show>
  );
}

