// Who works a card: the AI, then its model, then how hard it thinks. The lists are what each CLI
// says it has on this computer; a name that is not on them can be typed.
import { For, Show, createSignal, onMount } from "solid-js";
import type { Engine } from "./api";
import { modelLabel } from "./console";
import { t } from "./i18n";
import { AGENTS, AGENT_NAME, missing, modelsOf, needPlans } from "./store/plans";

const LEVEL: Record<string, string> = { none: "None", low: "Low", medium: "Medium", high: "High", xhigh: "Very high", max: "Maximum" };
export const effortLabel = (e: string) => (LEVEL[e] ? t(LEVEL[e]) : e);

/** `Codex · GPT-6.3 Astra · Low`. */
export const engineLabel = (e: Engine) => [AGENT_NAME[e.agent], e.model ? modelLabel(e.model) : null, e.effort ? effortLabel(e.effort) : null].filter(Boolean).join(" · ");

const OTHER = "\u0000other";

export function EnginePicker(props: { id: string; value: Engine | null; /** What nothing picked means; without it something is always picked. */ own?: Engine; disabled?: boolean; onChange: (e: Engine | null) => void }) {
  const [typing, setTyping] = createSignal(false);
  onMount(needPlans);
  const e = () => props.value;
  const models = () => (e() ? modelsOf(e()!.agent) : []);
  const model = () => models().find((m) => m.id === e()?.model);
  // Without a model there is no list of efforts to trust: the ones every model of it takes.
  const efforts = () => {
    if (model()) return model()!.efforts;
    const all = models();
    return all.length ? all[0]!.efforts.filter((x) => all.every((m) => m.efforts.includes(x))) : [];
  };
  const agent = (a: string) => (setTyping(false), props.onChange(a ? { agent: a as Engine["agent"] } : null));
  const pick = (id: string) => {
    if (id === OTHER) return setTyping(true);
    setTyping(false);
    const next = models().find((m) => m.id === id);
    const keep = e()!.effort && (!next || next.efforts.includes(e()!.effort!)) ? e()!.effort : null;
    props.onChange({ agent: e()!.agent, model: id || null, effort: keep });
  };
  const why = (a: Engine["agent"]) => (missing(a) === "missing" ? ` (${t("not installed")})` : missing(a) === "signed_out" ? ` (${t("not signed in")})` : "");
  return (
    <div class="engine">
      <select id={props.id} class="select" disabled={props.disabled} value={e()?.agent ?? ""} onChange={(x) => agent(x.currentTarget.value)}>
        <Show when={props.own}>{(own) => <option value="">{t("Project's own ({who})", { who: engineLabel(own()) })}</option>}</Show>
        <For each={AGENTS}>
          {(a) => (
            <option value={a} disabled={!!missing(a) && e()?.agent !== a}>
              {AGENT_NAME[a]}
              {why(a)}
            </option>
          )}
        </For>
      </select>
      <Show when={e()}>
        <div class="engine-more">
          <Show
            when={!typing()}
            fallback={
              <input
                class="input input-mono"
                aria-label={t("Model")}
                placeholder={t("The model's name")}
                autofocus
                value={e()!.model ?? ""}
                onChange={(x) => {
                  setTyping(false);
                  props.onChange({ ...e()!, model: x.currentTarget.value.trim() || null });
                }}
                onBlur={() => setTyping(false)}
              />
            }
          >
            <select class="select" aria-label={t("Model")} disabled={props.disabled} value={e()!.model ?? ""} onChange={(x) => pick(x.currentTarget.value)}>
              <option value="">{t("Its default model")}</option>
              <For each={models()}>{(m) => <option value={m.id} selected={m.id === e()!.model}>{m.name}</option>}</For>
              <Show when={e()!.model && !model()}>
                <option value={e()!.model!} selected>
                  {e()!.model}
                </option>
              </Show>
              <option value={OTHER}>{t("Another…")}</option>
            </select>
          </Show>
          <Show when={efforts().length > 0 || e()!.effort}>
            <select class="select" aria-label={t("Effort")} disabled={props.disabled} value={e()!.effort ?? ""} onChange={(x) => props.onChange({ ...e()!, effort: x.currentTarget.value || null })}>
              <option value="">{t("Default")}</option>
              <For each={efforts()}>{(l) => <option value={l} selected={l === e()!.effort}>{effortLabel(l)}</option>}</For>
              <Show when={e()!.effort && !efforts().includes(e()!.effort!)}>
                <option value={e()!.effort!} selected>
                  {effortLabel(e()!.effort!)}
                </option>
              </Show>
            </select>
          </Show>
        </div>
      </Show>
    </div>
  );
}
