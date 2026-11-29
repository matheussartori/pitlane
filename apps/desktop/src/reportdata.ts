// What the Reports screen and its PDF both read from a report: its cards by application (Claude's
// outline, with what it left out under Other) and its screenshots with their titles.
import type { Report } from "./api";
import { t } from "./i18n";

export type ReportCard = Report["cards"][number];

/** A screenshot of a report, with its card and, once Claude has outlined the report, a title. */
export interface ReportShotItem {
  key: string;
  run: string;
  file: string;
  card: ReportCard;
  title?: string;
  summary?: string;
}

/** An application the batch worked on, with its cards, screenshots and suggestions (by index). */
export interface AppGroup {
  name: string;
  summary: string;
  cards: ReportCard[];
  shots: ReportShotItem[];
  ideas: number[];
  cost: number;
}

/** The first sentence of a suggestion's spec, for when Claude's line is not there. */
export const firstLine = (body: string) => {
  const line = body.replace(/[#*_`>]/g, "").split(/\n+/).map((l) => l.trim()).find(Boolean) ?? "";
  const cut = line.search(/[.!?](\s|$)/);
  return cut > 0 ? line.slice(0, cut + 1) : line;
};

/** A suggestion's one line: Claude's, or the start of its spec. */
export const ideaLine = (r: Report, i: number) => r.digest?.suggestions[i] || firstLine(r.suggestions?.[i]?.body ?? "");

/** The screenshots of `cards`, in their order, titled from the outline when it has them. */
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

/** The report's applications, in Claude's order; cards it placed nowhere go last, under Other.
 *  Empty until the outline is written. */
export function appGroups(r: Report): AppGroup[] {
  const o = r.outline;
  if (!o) return [];
  const byId = new Map(r.cards.map((c) => [c.id, c]));
  const placed = new Set<number>();
  const raw = o.groups.map((g) => {
    const cards = g.cards.map((id) => byId.get(id)).filter((c): c is ReportCard => !!c && !placed.has(c.id));
    cards.forEach((c) => placed.add(c.id));
    return { name: g.name, summary: g.summary, cards };
  });
  const rest = r.cards.filter((c) => !placed.has(c.id));
  if (rest.length) raw.push({ name: t("Other"), summary: "", cards: rest });
  return raw
    .filter((g) => g.cards.length > 0)
    .map((g) => {
      const ids = new Set(g.cards.map((c) => c.id));
      return {
        ...g,
        shots: shotsOf(r, g.cards),
        ideas: (r.suggestions ?? []).flatMap((s, i) => (ids.has(s.card) ? [i] : [])),
        cost: g.cards.reduce((n, c) => n + c.cost_usd, 0),
      };
    });
}

/** The caption of a screenshot when Claude has not titled it: its card. */
export const shotTitle = (s: ReportShotItem) => s.title ?? `#${s.card.id} ${s.card.title}`;
