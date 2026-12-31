// Where a card's lane is, in the words the Lanes screen uses: in the card's sheet, beside a run,
// and, only when it matters, on the card's tile.
import { Show } from "solid-js";
import type { Card, Yard } from "./api";
import { where } from "./lane";
import { t } from "./i18n";

const laneOf = (yard: Yard | null, branch: string | undefined) => (branch ? yard?.lanes.find((l) => l.branch === branch) : undefined);

export function MiniTrack(props: { card: Card; yard: Yard | null; now: number }) {
  return <LaneTrack branch={props.card.lane} yard={props.yard} now={props.now} />;
}

/** "Pushed · not in dev yet": how far the lane on `branch` got, and what is left. */
export function LaneTrack(props: { branch: string | undefined; yard: Yard | null; now: number }) {
  const at = () => {
    const l = laneOf(props.yard, props.branch);
    return l && props.yard ? where(l, props.yard, props.now) : null;
  };
  return (
    <Show when={at()}>
      {(w) => (
        <span class="mini-track" data-tone={w().tone} title={w().detail}>
          <b>{w().text}</b>
          <Show when={w().rest.length > 0}> · {w().rest.join(" · ")}</Show>
        </span>
      )}
    </Show>
  );
}

/** The one thing about a card's lane worth saying on its tile ("Mixed with dev", "next: main"), or nothing. */
export function LaneWord(props: { card: Card; yard: Yard | null; now: number }) {
  const word = () => {
    const l = laneOf(props.yard, props.card.lane);
    if (!l || !props.yard) return null;
    const w = where(l, props.yard, props.now);
    if (w.tone === "failed") return { text: w.text, bad: true };
    if (l.status === "needs-production") return { text: t("next: {stage}", { stage: props.yard.production }), bad: false };
    if (l.sync.kind === "behind" || l.sync.kind === "diverged") return { text: t("{n} to pull", { n: l.sync.behind }), bad: false };
    return null;
  };
  return <Show when={word()}>{(w) => <span class="lane-word" data-bad={w().bad ? "" : undefined}>{w().text}</span>}</Show>;
}
