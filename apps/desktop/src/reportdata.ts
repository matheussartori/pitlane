// What the Reports screen and its PDF both read from a report: what is done and what is not, the
// suggestions still open (the ones worth doing first on top) and the screenshots of a card.
import type { Report } from "./api";

export type ReportCard = Report["cards"][number];

/** A screenshot of a report, with its card and, in older reports, a title. */
export interface ReportShotItem {
  key: string;
  run: string;
  file: string;
  card: ReportCard;
  title?: string;
  summary?: string;
}

/** The first sentence of a suggestion's spec. */
const firstLine = (body: string) => {
  const line = body.replace(/[#*_`>]/g, "").split(/\n+/).map((l) => l.trim()).find(Boolean) ?? "";
  const cut = line.search(/[.!?](\s|$)/);
  return cut > 0 ? line.slice(0, cut + 1) : line;
};

/** A suggestion's one line. */
export const ideaLine = (r: Report, i: number) => r.digest?.suggestions?.[i] || firstLine(r.suggestions?.[i]?.body ?? "");

/** The suggestions nobody has settled, by index: the picks first, in their order. */
export function openIdeas(r: Report): number[] {
  const picks = r.digest?.picks ?? [];
  const rank = (i: number) => {
    const at = picks.indexOf(r.suggestions![i]!.title);
    return at < 0 ? picks.length : at;
  };
  return (r.suggestions ?? [])
    .flatMap((s, i) => (s.made == null && !s.dismissed ? [i] : []))
    .sort((a, b) => rank(a) - rank(b) || a - b);
}

export const isDone = (c: ReportCard) => c.state === "done" || c.state === "in-dev";

/** The cards, what did not finish first. */
export const byOutcome = (r: Report) => [...r.cards.filter((c) => !isDone(c)), ...r.cards.filter(isDone)];

/** The screenshots of `cards`, in their order. */
export function shotsOf(r: Report, cards: ReportCard[]): ReportShotItem[] {
  const notes = new Map((r.outline?.shots ?? []).map((s) => [`${s.run}/${s.file}`, s]));
  return cards.flatMap((card) =>
    (card.shots ?? []).map((s) => {
      const key = `${s.run}/${s.file}`;
      const n = notes.get(key);
      return { key, run: s.run, file: s.file, card, title: n?.title, summary: n?.summary || undefined };
    }),
  );
}

/** The caption of a screenshot: its title, else its card. */
export const shotTitle = (s: ReportShotItem) => s.title ?? `#${s.card.id} ${s.card.title}`;
