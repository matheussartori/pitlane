// Analysing cards on their own, outside Run all: one card from its tile or sheet, or every
// backlog card not analysed yet from the column's head. It works whatever Run all is doing in the
// repository, and nothing starts after it: the card only gets its notes and questions.
import { createSignal } from "solid-js";
import { api, isLive } from "../api";
import { plural, t } from "../i18n";
import { msg } from "../format";
import { dropToast, toast, toastShown } from "../ui";

const [reading, setReading] = createSignal<Record<string, number[]>>({});
/** Cards of this repository Claude reads now, outside Run all. */
export const analysing = (path: string | null | undefined) => (path ? (reading()[path] ?? []) : []);

type Ask = (path: string, ids: number[]) => void;
let asker: { auto: (path: string, ids: number[]) => boolean; open: Ask } = { auto: () => false, open: () => {} };
/** How the app shows the questions an analysis left (its questions sheet): `auto` when the
 *  analysis ends, true when they are in front of you now (the sheet came up, joined the one you
 *  are answering, or the Inbox you are on lists them); `open` when you ask for them. */
export const setAnalysisAsker = (a: { auto: (path: string, ids: number[]) => boolean; open: Ask }) => (asker = a);

/** What the analyses ended while you were elsewhere told, per repository: one notice that grows
 *  instead of one per card. It starts over once that notice is gone. */
const told: Record<string, { cards: number[]; asked: number[]; questions: number }> = {};
const noticeKey = (path: string) => `analysed:${path}`;

function openQuestionsOf(path: string) {
  const ids = told[path]?.asked ?? [];
  delete told[path];
  dropToast(noticeKey(path));
  asker.open(path, ids);
}

/** Claude reads these cards (the ones not read yet nor being read); then their questions come up. */
export async function analyseCards(path: string, ids: number[], onChanged: () => void): Promise<void> {
  const busy = analysing(path);
  const fresh = ids.filter((id) => !busy.includes(id));
  if (fresh.length === 0) return;
  setReading((r) => ({ ...r, [path]: [...(r[path] ?? []), ...fresh] }));
  onChanged();
  try {
    const r = await api.cardsAnalyze(path, fresh);
    const stopped = r.analyzed.filter((a) => a.error && /\bstopped\b/i.test(a.error));
    const failed = r.analyzed.filter((a) => a.error && !stopped.includes(a));
    const done = r.analyzed.filter((a) => !a.error);
    const asked = done.filter((a) => (a.questions ?? 0) > 0);
    if (failed.length > 0)
      toast({ tone: "fail", title: t("Could not analyse {cards}", { cards: failed.map((f) => `#${f.card}`).join(", ") }), body: failed[0]!.error }, 0);
    if (done.length > 0) {
      const ids = asked.map((a) => a.card);
      // Its questions came up where you are (or you are answering already): nothing to tell.
      if (asker.auto(path, ids)) {
        if (told[path]) told[path].asked = told[path].asked.filter((id) => !ids.includes(id));
      } else {
        const key = noticeKey(path);
        const was = toastShown(key) ? told[path] : undefined;
        const now = (told[path] = {
          cards: [...(was?.cards ?? []), ...done.map((a) => a.card)],
          asked: [...(was?.asked ?? []), ...ids],
          questions: (was?.questions ?? 0) + asked.reduce((n, a) => n + (a.questions ?? 0), 0),
        });
        const cards = now.cards.map((id) => `#${id}`).join(", ");
        toast(
          now.asked.length > 0
            ? {
                key,
                tone: "info",
                title: t("{cards} analysed", { cards }),
                body: plural(now.questions, "Claude has {n} question before it starts.", "Claude has {n} questions before it starts."),
                action: { label: t("Answer"), run: () => openQuestionsOf(path) },
              }
            : { key, tone: "done", title: t("{cards} analysed", { cards }), body: t("Its notes are on the card; nothing started.") },
          now.asked.length > 0 ? 0 : 7000,
        );
      }
    }
  } catch (e) {
    toast({ tone: "fail", title: t("The analysis did not run"), body: msg(e) }, 0);
  } finally {
    setReading((r) => ({ ...r, [path]: (r[path] ?? []).filter((id) => !fresh.includes(id)) }));
    onChanged();
  }
}

/** Stops the readings of these cards (all of this repository's when none are named). A card still
 *  waiting for a slot has no session yet: it is stopped once it gets one, until none is left. */
export async function stopAnalysing(path: string, ids?: number[]): Promise<void> {
  const which = ids ?? analysing(path);
  const left = () => analysing(path).filter((id) => which.includes(id));
  try {
    for (let i = 0; i < 120 && left().length > 0; i++) {
      const ss = await api.sessions(path);
      await Promise.allSettled(ss.filter((s) => s.kind === "analysis" && isLive(s.state) && left().includes(s.card)).map((s) => api.runStop(s.id)));
      await new Promise((ok) => setTimeout(ok, 1000));
    }
  } catch (e) {
    toast({ tone: "fail", title: t("Could not stop the analysis"), body: msg(e) });
  }
}
