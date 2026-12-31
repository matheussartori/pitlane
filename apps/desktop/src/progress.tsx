// How far a card is, as shown on the Board and on the Terminal: a thin line, the percentage and
// about how long is left. The same sums as `pit_core::pace`, which records what they start from.
import { Show, createResource } from "solid-js";
import { api, type Card, type RunMeta } from "./api";
import { t } from "./i18n";
import { repo, reports } from "./store/repo";

const WORKED = 90;

export interface Far {
  percent: number;
  /** `about 8 min left`; none when there is no telling. */
  left: string | null;
  doing: string | null;
}

/** `about 8 min`, `about 1h30`: never closer than the estimate is. */
export function about(seconds: number): string {
  const m = seconds / 60;
  if (m < 1.5) return t("about a minute");
  const near = m < 10 ? Math.round(m) : Math.round(m / 5) * 5;
  if (near < 60) return t("about {n} min", { n: near });
  return t("about {n}", { n: `${Math.floor(near / 60)}h${near % 60 ? String(near % 60).padStart(2, "0") : ""}` });
}

/** How far a run at work is; null for what has no progress to show. */
export function far(m: RunMeta | null | undefined, nowMs: number): Far | null {
  const p = m?.progress;
  if (!m || !p || (m.state !== "running" && m.state !== "verifying")) return null;
  if (m.state === "verifying") return { percent: WORKED, left: null, doing: t("Checking the work") };
  const spent = Math.max(0, (p.held ?? nowMs / 1000) - p.at);
  const x = p.left ? spent / p.left : 0;
  const gone = x <= 0.8 ? x : 1 - 0.2 * Math.exp(-(x - 0.8) / 0.2);
  const left = p.left - spent;
  return {
    percent: Math.floor(p.percent + Math.max(0, WORKED - p.percent) * gone),
    // Past what it should have taken: the number would only be made up.
    left: left > 20 ? t("{about} left", { about: about(left) }) : null,
    doing: p.doing ?? null,
  };
}

/** `40% · about 8 min left`. */
export const farWords = (f: Far) => [`${f.percent}%`, f.left].filter(Boolean).join(" · ");

export function FarLine(props: { far: Far | null }) {
  return (
    <Show when={props.far}>
      {(f) => (
        <span class="far-line" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={f().percent} aria-label={t("How far it is")}>
          <i style={{ transform: `scaleX(${f().percent / 100})` }} />
        </span>
      )}
    </Show>
  );
}

// What a medium card of this repository usually takes, read again when a report comes in.
const [pace] = createResource(
  () => (repo() ? `${repo()}\n${reports()?.length ?? 0}` : null),
  (k) => api.pace(k.split("\n")[0]!).catch(() => null),
);
const SHARE = { small: 0.5, medium: 1, large: 2 } as const;
/** How long a card that has not started should take, once its size is known. */
export function guess(card: Card): string | null {
  const p = pace.latest;
  return p && card.size ? about(p * SHARE[card.size]) : null;
}
