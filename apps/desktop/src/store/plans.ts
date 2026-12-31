// Each AI's plan and models as last read, kept for the app's whole life: Usage shows them at once
// and the pickers of who works a card have their lists.
import { createSignal } from "solid-js";
import { api, type Engine, type PlanUsage } from "../api";

export const [plans, setPlans] = createSignal<PlanUsage[] | null>(null);

export const AGENTS = ["claude", "codex", "antigravity"] as const;
export const AGENT_NAME: Record<Engine["agent"], string> = { claude: "Claude Code", codex: "Codex", antigravity: "Antigravity" };

/** The agent of a run's record (`claude-code`, `codex`, `antigravity`). */
export const agentOf = (id: string | undefined): Engine["agent"] => (id === "codex" || id === "antigravity" ? id : "claude");

let asked = false;
/** Reads them once, for a screen that needs the lists. */
export function needPlans() {
  if (asked || plans()) return;
  asked = true;
  const read = (left: number) =>
    void api.usage().then(
      (u) => {
        setPlans(u.sources);
        // The first reading ever is still on its way.
        if (u.reading && left > 0) setTimeout(() => read(left - 1), 1500);
      },
      () => (asked = false),
    );
  read(10);
}

const of = (agent: Engine["agent"]) => (plans() ?? []).filter((p) => p.provider === agent);
export const modelsOf = (agent: Engine["agent"]) => of(agent).find((p) => p.models?.length)?.models ?? [];
/** Why it cannot work here, when its CLI said so. */
export const missing = (agent: Engine["agent"]) => {
  const all = of(agent);
  return all.length > 0 && all.every((p) => p.standing === "missing") ? "missing" : all.length > 0 && all.every((p) => p.standing === "signed_out") ? "signed_out" : null;
};

/** A model by its CLI's own name for it; Antigravity's carry the effort at the end. */
export function modelName(id: string): string | null {
  for (const p of plans() ?? []) {
    const m = p.models?.find((x) => x.id === id) ?? p.models?.find((x) => x.efforts.some((e) => id === `${x.id}-${e}`));
    if (m) return m.name;
  }
  return null;
}
