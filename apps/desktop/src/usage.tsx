// Usage: how much of each AI's plan is used and when it fills again, then what the cards spent.
// It opens at once with the last reading and its age; a new one comes in behind it.
import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { api, openExternal, type PlanMeter, type PlanUsage, type RunMeta } from "./api";
import { Icon } from "./icons";
import { LedgerView } from "./ledger";
import { locale, plural, t } from "./i18n";
import { msg, timeOfDay } from "./format";
import { Spinner, toast } from "./ui";

const NAME = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" } as const;
const SIGN_IN = { claude: "claude auth login", codex: "codex login", antigravity: "agy" } as const;

// Kept for the app's whole life: coming back to the screen shows what was there.
const [plans, setPlans] = createSignal<PlanUsage[] | null>(null);

/** `max_20x` → `Max 20x`, `prolite` → `Prolite`; the plan's own name when it has one. */
const planName = (p: string) => p.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());

function windowName(w: string): string {
  if (w === "5h") return t("5 hours");
  if (w === "week") return t("Week");
  return w;
}

function age(at: number, now: number): string {
  const s = Math.max(0, now - at);
  if (s < 60) return t("just now");
  if (s < 3600) return t("{n} min ago", { n: Math.floor(s / 60) });
  if (s < 86400) return t("{n} h ago", { n: Math.floor(s / 3600) });
  return t("{n} d ago", { n: Math.floor(s / 86400) });
}

/** When a meter fills again: how long, and the hour or the day. */
function resets(at: number, now: number): string {
  if (!at) return "";
  const left = at - now;
  if (left <= 0) return t("has reset");
  if (left < 86400) {
    const h = Math.floor(left / 3600);
    const m = Math.max(1, Math.floor((left % 3600) / 60));
    return t("resets in {left}, at {time}", { left: h > 0 ? `${h} h ${m} min` : `${m} min`, time: timeOfDay(at) });
  }
  return t("resets {day}, {time}", { day: new Date(at * 1000).toLocaleDateString(locale(), { weekday: "short", day: "numeric", month: "short" }), time: timeOfDay(at) });
}

function Meter(props: { m: PlanMeter; now: number }) {
  const left = () => Math.max(0, Math.round(100 - props.m.used));
  // Past its reset, what was read says nothing about now.
  const over = () => props.m.resets_at > 0 && props.m.resets_at <= props.now;
  return (
    <div class="plan-meter" data-level={over() ? undefined : left() <= 5 ? "out" : left() <= 20 ? "low" : undefined}>
      <span class="plan-window">{windowName(props.m.window)}</span>
      <span class="plan-left">{over() ? "" : t("{n}% left", { n: left() })}</span>
      <span class="plan-track" role="meter" aria-valuenow={over() ? 100 : left()} aria-valuemin="0" aria-valuemax="100" aria-label={windowName(props.m.window)}>
        <span style={{ "--v": String((over() ? 100 : left()) / 100) }} />
      </span>
      <span class="plan-reset">{resets(props.m.resets_at, props.now)}</span>
    </div>
  );
}

const day = (at: number) => new Date(at * 1000).toLocaleDateString(locale(), { day: "numeric", month: "long" });

/** The limit resets you were given and have not used: shown, never used from here. */
function Resets(props: { p: PlanUsage }) {
  const r = () => props.p.resets;
  return (
    <Show
      when={r()}
      fallback={
        // Antigravity has none; Claude Code has them and does not always say.
        <Show when={props.p.provider === "claude"}>
          <p class="plan-note">
            {t("Claude Code did not say whether you have a limit reset.")}{" "}
            <button type="button" class="link-btn" onClick={() => void openExternal("https://claude.ai/settings/usage")}>
              {t("See on claude.ai")}
            </button>
          </p>
        </Show>
      }
    >
      {(r) => (
        <div class="plan-resets" data-some={r().left > 0 ? "" : undefined}>
          <span class="plan-resets-head">{r().left > 0 ? plural(r().left, "{n} limit reset available", "{n} limit resets available") : t("No limit reset available")}</span>
          <For each={r().left > 0 ? r().each : []}>
            {(x) => (
              <span class="plan-reset-one" title={x.about ?? undefined}>
                <span>{x.title ?? t("Limit reset")}</span>
                <span class="plan-reset-when">
                  {[x.given_at ? t("given {day}", { day: day(x.given_at) }) : null, x.expires_at ? t("use by {day}", { day: day(x.expires_at) }) : t("does not expire")].filter(Boolean).join(" · ")}
                </span>
              </span>
            )}
          </For>
        </div>
      )}
    </Show>
  );
}

function Plan(props: { p: PlanUsage; now: number; named: boolean }) {
  // The plan's own meters first, then the ones that count some models only.
  const groups = () => {
    const out: { name: string | null; meters: PlanMeter[] }[] = [];
    for (const m of props.p.meters) {
      const name = m.group ?? null;
      let g = out.find((x) => x.name === name);
      if (!g) out.push((g = { name, meters: [] }));
      g.meters.push(m);
    }
    return out.sort((a, b) => Number(a.name !== null) - Number(b.name !== null));
  };
  const copy = (text: string) => {
    void navigator.clipboard.writeText(text);
    toast({ tone: "done", title: t("Copied"), body: t("Run it in a terminal.") });
  };
  return (
    <section class="plan" data-standing={props.p.standing}>
      <header class="plan-head">
        <h2 class="plan-name">{NAME[props.p.provider]}</h2>
        <span class="plan-tier">{[props.named ? props.p.account : null, props.p.plan ? planName(props.p.plan) : null].filter(Boolean).join(" · ")}</span>
        <Show when={props.p.at > 0}>
          <span class="plan-age">{age(props.p.at, props.now)}</span>
        </Show>
      </header>
      <For each={groups()}>
        {(g) => (
          <div class="plan-group">
            <Show when={g.name}>
              <span class="plan-group-name">{g.name}</span>
            </Show>
            <For each={g.meters}>{(m) => <Meter m={m} now={props.now} />}</For>
          </div>
        )}
      </For>
      <Show when={props.p.standing !== "missing" && props.p.standing !== "signed_out"}>
        <Resets p={props.p} />
      </Show>
      <Show when={props.p.standing === "missing"}>
        <p class="plan-note">{t("Not installed on this computer.")}</p>
      </Show>
      <Show when={props.p.standing === "signed_out"}>
        <p class="plan-note">{t("Nobody is signed in. Sign in with its own command:")}</p>
        <button type="button" class="btn plan-copy" onClick={() => copy(SIGN_IN[props.p.provider])}>
          <Icon name="copy" small /> {SIGN_IN[props.p.provider]}
        </button>
      </Show>
      <Show when={props.p.standing === "failed"}>
        <p class="plan-note" title={props.p.error ?? undefined}>
          {props.p.at > 0 ? t("It did not answer this time; these are the last figures.") : t("It did not answer: {why}", { why: props.p.error ?? "" })}
        </p>
      </Show>
    </section>
  );
}

export function UsageView(props: { runs: RunMeta[] | null; now: number; onOpen: (id: string) => void; onAccounts: () => void }) {
  const [reading, setReading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let gone = false;
  let timer: number | undefined;
  const now = () => Math.floor(props.now / 1000);

  // While a reading is on its way each provider shows as it answers; then once a minute.
  async function look(refresh = false) {
    clearTimeout(timer);
    try {
      const u = await api.usage(refresh);
      if (gone) return;
      setPlans(u.sources);
      setReading(u.reading);
      setError(null);
    } catch (e) {
      if (gone) return;
      setReading(false);
      setError(msg(e));
    }
    timer = window.setTimeout(() => void look(), reading() ? 700 : 60_000);
  }
  onMount(() => void look());
  onCleanup(() => {
    gone = true;
    clearTimeout(timer);
  });
  const several = () => (plans() ?? []).filter((p) => p.provider === "claude").length > 1;

  return (
    <div class="usage-screen">
      <header class="screen-head">
        <h1 class="title">{t("Usage")}</h1>
        <span class="spacer" />
        <button type="button" class="btn btn-ghost" onClick={props.onAccounts}>
          {t("Accounts")}
        </button>
        <button type="button" class="btn" disabled={reading()} onClick={() => (setReading(true), void look(true))}>
          <Show when={reading()} fallback={<Icon name="refresh" small />}>
            <Spinner />
          </Show>
          {reading() ? t("Reading") : t("Read again")}
        </button>
      </header>
      <Show when={error()}>{(e) => <p class="plan-note">{e()}</p>}</Show>
      <div class="plans">
        <Show when={(plans() ?? []).length > 0} fallback={<Show when={!error()}><div class="loading-line"><Spinner /> {t("Asking each AI for the first time")}</div></Show>}>
          <For each={plans()!.map((p) => `${p.provider}:${p.account}`)}>
            {(key) => {
              const p = () => plans()!.find((x) => `${x.provider}:${x.account}` === key);
              return <Show when={p()}>{(p) => <Plan p={p()} now={now()} named={p().provider === "claude" && several()} />}</Show>;
            }}
          </For>
        </Show>
      </div>
      <LedgerView runs={props.runs} now={props.now} onOpen={props.onOpen} />
    </div>
  );
}
