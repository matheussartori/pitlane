// Reports: what each Run all came to. It reads from the top: what was delivered in a sentence,
// what the agents suggest next (each a card in one click, or dismissed), then the cards, one line
// each. A card's words, files and screenshots open with it, so nothing is read before it is asked.
import { For, Show, createEffect, createMemo, createResource, createSignal } from "solid-js";
import { api, type Report } from "./api";
import { locale, plural, t } from "./i18n";
import { Icon } from "./icons";
import { Prose } from "./prose";
import { Spinner, toast } from "./ui";
import { ImageViewer } from "./viewer";
import { ago, clock, money, msg } from "./format";
import { byOutcome, ideaLine, isDone, openIdeas, shotTitle, shotsOf, type ReportCard, type ReportShotItem } from "./reportdata";

/** How many suggestions and cards show before "Show all". */
const FIRST_IDEAS = 5;
const FIRST_CARDS = 12;

/** A screenshot's picture, read once per screen and shared by its tile and the viewer. */
const shotSrcs = new Map<string, Promise<string>>();
const shotSrc = (run: string, file: string) => {
  const key = `${run}/${file}`;
  let p = shotSrcs.get(key);
  if (!p) shotSrcs.set(key, (p = api.runShot(run, file).catch(() => "")));
  return p;
};

/** A screenshot's tile: the picture, and its title when it has one. Opens the viewer at it. */
function ShotTile(props: { shot: ReportShotItem; onOpen: () => void }) {
  const [src] = createResource(() => props.shot, (s) => shotSrc(s.run, s.file));
  return (
    <figure class="report-shot">
      <button type="button" class="report-shot-thumb" title={t("Open full size")} onClick={() => props.onOpen()}>
        <Show when={src()} fallback={<span class="report-shot-wait" />}>
          {(u) => <img src={u()} alt={shotTitle(props.shot)} loading="lazy" />}
        </Show>
      </button>
      <Show when={props.shot.title}>
        <figcaption title={props.shot.summary}>{props.shot.title}</figcaption>
      </Show>
    </figure>
  );
}

/** A suggestion: what it is and why in a line, opening to its spec; made a card or dismissed. */
function IdeaRow(props: { r: Report; index: number; open: boolean; busy: boolean; locked: boolean; onToggle: () => void; onMake: () => void; onDismiss: () => void }) {
  const s = () => props.r.suggestions![props.index]!;
  return (
    <li class="report-idea">
      <button type="button" class="report-row-main" aria-expanded={props.open} onClick={() => props.onToggle()}>
        <span class="report-idea-title">{s().title}</span>
        <Show when={!props.open}>
          <span class="report-idea-line">{ideaLine(props.r, props.index)}</span>
        </Show>
      </button>
      <div class="report-idea-acts">
        <button type="button" class="btn" disabled={props.locked} aria-busy={props.busy} onClick={() => props.onMake()}>
          <Show when={props.busy} fallback={<Icon name="plus" small />}>
            <Spinner />
          </Show>
          {t("Make a card")}
        </button>
        <button type="button" class="report-x" disabled={props.locked} title={t("Dismiss")} aria-label={t("Dismiss")} onClick={() => props.onDismiss()}>
          <Icon name="close" small />
        </button>
      </div>
      <Show when={props.open}>
        <div class="report-open">
          <Prose text={s().body} />
          <p class="report-meta">{t("from #{id}", { id: s().card })}</p>
        </div>
      </Show>
    </li>
  );
}

const outcome = (c: ReportCard) => (c.state === "done" ? t("Done") : c.state === "in-dev" ? t("In dev") : c.state === "blocked" ? t("Blocked") : t("Not finished"));

/** A card: its outcome in a line, opening to the agent's words, its screenshots and its files. */
function CardRow(props: { r: Report; card: ReportCard; open: boolean; onToggle: () => void; onShot: (s: ReportShotItem) => void }) {
  const c = () => props.card;
  const shots = createMemo(() => shotsOf(props.r, [c()]));
  return (
    <li class="report-card">
      <button type="button" class="report-card-head" aria-expanded={props.open} onClick={() => props.onToggle()}>
        <span class="report-dot" data-state={isDone(c()) ? "done" : c().state === "blocked" ? "blocked" : "left"} aria-hidden="true" />
        <span class="card-id">#{c().id}</span>
        <span class="report-card-title">{c().title}</span>
        <Show when={shots().length > 0}>
          <span class="report-meta">{plural(shots().length, "{n} screen", "{n} screens")}</span>
        </Show>
        <span class="report-state">{outcome(c())}</span>
        <Icon name="chevron-right" small />
      </button>
      <Show when={props.open}>
        <div class="report-open">
          <Show when={c().summary} fallback={<p class="report-meta">{t("The agent left no words on it.")}</p>}>
            {(text) => <Prose text={text()} />}
          </Show>
          <Show when={shots().length > 0}>
            <div class="report-shots">
              <For each={shots()}>{(s) => <ShotTile shot={s} onOpen={() => props.onShot(s)} />}</For>
            </div>
          </Show>
          <p class="report-meta">
            {[
              c().lane ? (c().target && c().target !== c().lane ? `${c().lane} → ${c().target}` : c().lane) : null,
              plural(c().runs, "{n} run", "{n} runs"),
              c().duration_ms ? clock(Math.round(c().duration_ms / 1000)) : null,
              money(c().cost_usd),
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
          <Show when={c().files.length > 0}>
            <details class="report-more">
              <summary>{plural(c().files.length, "{n} file", "{n} files")}</summary>
              <ul class="report-files">
                <For each={c().files}>
                  {(f) => (
                    <li>
                      <span class="report-path">{f.path}</span>
                      <span class="report-add">+{f.added}</span>
                      <span class="report-del">−{f.removed}</span>
                    </li>
                  )}
                </For>
              </ul>
            </details>
          </Show>
        </div>
      </Show>
    </li>
  );
}

const when = (secs: number) => new Date(secs * 1000).toLocaleString(locale(), { dateStyle: "medium", timeStyle: "short" });
const isOpen = (r: Report) => !!r.delivery && r.delivery.closed_at == null;
/** A Run all of it is going on now: what it came to is not known yet. */
const running = (r: Report) => isOpen(r) && r.delivery!.rounds.some((x) => x.ended_at == null);

export function ReportsView(props: { reports: Report[] | null; now: number; onChanged: () => void; onCardMade?: () => void; onOpenCard: (id: number) => void }) {
  const [picked, setPicked] = createSignal<string | null>(null);
  const report = createMemo(() => {
    const all = props.reports ?? [];
    return all.find((r) => r.id === picked()) ?? all[0] ?? null;
  });
  // What is open or shown whole, by report: a reload (each card made does one) keeps the place.
  const [opened, setOpened] = createSignal<ReadonlySet<string>>(new Set());
  const has = (key: string) => opened().has(key);
  const toggle = (key: string) =>
    setOpened((o) => {
      const next = new Set(o);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  // Claude's summary: written once by itself, the first time a finished report is opened, and
  // again only when asked for.
  const [digesting, setDigesting] = createSignal<Record<string, "busy" | "failed">>({});
  const digest = (r: Report) => {
    setDigesting((d) => ({ ...d, [r.id]: "busy" }));
    api.reportDigest(r.repo, r.id).then(
      () => {
        setDigesting(({ [r.id]: _, ...rest }) => rest);
        props.onChanged();
      },
      () => setDigesting((d) => ({ ...d, [r.id]: "failed" })),
    );
  };
  createEffect(() => {
    const r = report();
    if (r && !r.digest && r.cards.length > 1 && !running(r) && !digesting()[r.id]) digest(r);
  });

  const [making, setMaking] = createSignal<string | null>(null);
  const makeCard = async (r: Report, index: number) => {
    if (making()) return;
    setMaking(`${r.id}:${index}`);
    try {
      const c = await api.reportSuggestCard(r.repo, r.id, index);
      props.onChanged();
      props.onCardMade?.();
      toast({ tone: "done", title: t("#{id} is in the backlog", { id: c.id }), action: { label: t("Open"), run: () => props.onOpenCard(c.id) } });
    } catch (e) {
      toast({ tone: "fail", title: t("The card was not made"), body: msg(e) });
    } finally {
      setMaking(null);
    }
  };
  const dismiss = async (r: Report, index: number, on = true) => {
    try {
      await api.reportDismiss(r.id, index, on);
      props.onChanged();
      if (on) toast({ tone: "done", title: t("Suggestion dismissed"), body: r.suggestions![index]!.title, action: { label: t("Undo"), run: () => void dismiss(r, index, false) } });
    } catch (e) {
      toast({ tone: "fail", title: t("Could not change the suggestion"), body: msg(e) });
    }
  };
  const remove = async (r: Report) => {
    try {
      await api.reportDelete(r.id);
      if (picked() === r.id) setPicked(null);
      props.onChanged();
      toast(
        {
          tone: "done",
          title: t("Report deleted"),
          body: `${r.into ?? r.repo_name} · ${when(r.ended_at)}`,
          action: {
            label: t("Undo"),
            run: () => void api.reportRestore(r.id).then(props.onChanged, (e) => toast({ tone: "fail", title: t("Could not restore the report"), body: msg(e) })),
          },
        },
        12000,
      );
    } catch (e) {
      toast({ tone: "fail", title: t("Could not delete the report"), body: msg(e) });
    }
  };

  const reopen = async (r: Report) => {
    try {
      await api.deliveryReopen(r.repo, r.id);
      props.onChanged();
      toast({ tone: "done", title: t("Delivery reopened"), body: t("Run all offers it again: new cards join it and its report.") });
    } catch (e) {
      toast({ tone: "fail", title: t("The delivery was not reopened"), body: msg(e) }, 0);
    }
  };

  const [exporting, setExporting] = createSignal(false);
  const exportPdf = async (r: Report) => {
    if (exporting()) return;
    setExporting(true);
    try {
      const { reportPdf } = await import("./reportpdf");
      const { data, name } = await reportPdf(r, (s) => shotSrc(s.run, s.file));
      if (await api.saveImage(data, name)) toast({ tone: "done", title: t("PDF saved"), body: name });
    } catch (e) {
      toast({ tone: "fail", title: t("Could not export the PDF"), body: msg(e) });
    } finally {
      setExporting(false);
    }
  };

  // The viewer steps through the screenshots of the card it was opened from.
  const [shown, setShown] = createSignal<{ shots: ReportShotItem[]; at: number } | null>(null);
  const current = () => {
    const s = shown();
    return s ? (s.shots[s.at] ?? null) : null;
  };
  const [src] = createResource(current, (s) => shotSrc(s.run, s.file));

  const done = (r: Report) => t("{done} of {n} cards done", { done: r.cards.filter(isDone).length, n: r.cards.length });

  return (
    <div class="reports">
      <header class="screen-head">
        <h1 class="title">{t("Reports")}</h1>
      </header>
      <Show when={props.reports} fallback={<div class="loading-line"><Spinner /> {t("Reading the reports")}</div>}>
        <Show
          when={report()}
          fallback={
            <div class="empty">
              <div class="empty-title">{t("No reports yet")}</div>
              <p class="empty-body">{t("When a Run all ends, its report lands here: what was delivered, what is left, and what the agents suggest next.")}</p>
            </div>
          }
        >
          {(r) => {
            const key = (k: string) => `${r().id}:${k}`;
            const ideas = createMemo(() => openIdeas(r()));
            const ideasShown = () => (has(key("ideas")) ? ideas() : ideas().slice(0, FIRST_IDEAS));
            const settled = () => (r().suggestions ?? []).filter((s) => s.made != null);
            const cards = createMemo(() => byOutcome(r()));
            const cardsShown = () => (has(key("cards")) ? cards() : cards().slice(0, FIRST_CARDS));
            const state = () => digesting()[r().id];
            return (
              <div class="reports-body">
                <nav class="reports-list" aria-label={t("Reports")}>
                  <For each={props.reports!}>
                    {(x) => (
                      <button type="button" class="reports-item" aria-current={r().id === x.id ? "true" : undefined} onClick={() => setPicked(x.id)}>
                        <span class="reports-item-title">{x.into ?? x.repo_name}</span>
                        <span class="reports-item-meta">
                          {plural(x.cards.length, "{n} card", "{n} cards")} · {isOpen(x) ? t("in progress") : ago(props.now - x.ended_at * 1000)}
                        </span>
                      </button>
                    )}
                  </For>
                </nav>
                <article class="report-doc">
                  <header class="report-head">
                    <div class="report-head-text">
                      <p class="report-meta">
                        {r().into ?? r().repo_name} · {done(r())} · {ago(props.now - r().ended_at * 1000)}
                      </p>
                      <h2 class="report-title">{r().digest?.headline ?? done(r())}</h2>
                    </div>
                    <div class="report-actions">
                      <Show when={r().delivery && !isOpen(r())}>
                        <button type="button" class="btn" title={t("New cards can join it again with Run all")} onClick={() => void reopen(r())}>
                          {t("Reopen")}
                        </button>
                      </Show>
                      <button type="button" class="btn" disabled={exporting()} aria-busy={exporting()} onClick={() => void exportPdf(r())}>
                        <Show when={exporting()} fallback={<Icon name="download" small />}>
                          <Spinner />
                        </Show>
                        {t("Export PDF")}
                      </button>
                      <button type="button" class="report-x" title={t("Delete this report (you can undo)")} aria-label={t("Delete this report (you can undo)")} onClick={() => void remove(r())}>
                        <Icon name="trash" small />
                      </button>
                    </div>
                  </header>

                  <Show when={(r().digest?.points.length ?? 0) > 0}>
                    <ul class="report-points">
                      <For each={r().digest!.points}>{(p) => <li>{p}</li>}</For>
                    </ul>
                  </Show>
                  <Show when={state() === "busy" || state() === "failed" || !r().digest || r().digest!.stale}>
                    <p class="report-meta report-digest-line">
                      <Show
                        when={state() !== "busy"}
                        fallback={
                          <>
                            <Spinner /> {t("Claude is summarizing this run")}
                          </>
                        }
                      >
                        {state() === "failed" ? t("The summary could not be written.") : r().digest ? t("Cards changed since this summary.") : ""}
                        <button type="button" class="link-btn" onClick={() => digest(r())}>
                          {state() === "failed" ? t("Try again") : r().digest ? t("Write it again") : t("Write a summary")}
                        </button>
                      </Show>
                    </p>
                  </Show>
                  <Show when={isOpen(r()) && r().delivery?.shipped}>
                    <p class="report-shipped">
                      <Icon name="done" small /> {t("{branch} is in {to} already.", { branch: r().into ?? "", to: r().delivery!.shipped! })} {t("Conclude it from the Board.")}
                    </p>
                  </Show>

                  <Show when={ideas().length > 0 || settled().length > 0}>
                    <section class="report-sec">
                      <h3>
                        {t("Suggested next")} <span class="report-count">{ideas().length}</span>
                      </h3>
                      <ul class="report-list">
                        <For each={ideasShown()}>
                          {(i) => (
                            <IdeaRow
                              r={r()}
                              index={i}
                              open={has(key(`idea-${i}`))}
                              busy={making() === key(String(i))}
                              locked={making() != null}
                              onToggle={() => toggle(key(`idea-${i}`))}
                              onMake={() => void makeCard(r(), i)}
                              onDismiss={() => void dismiss(r(), i)}
                            />
                          )}
                        </For>
                      </ul>
                      <Show when={ideas().length > FIRST_IDEAS}>
                        <button type="button" class="link-btn report-all" onClick={() => toggle(key("ideas"))}>
                          {has(key("ideas")) ? t("Show less") : t("Show all {n}", { n: ideas().length })}
                        </button>
                      </Show>
                      <Show when={settled().length > 0}>
                        <p class="report-meta">
                          {t("Already cards:")}{" "}
                          <For each={settled()}>
                            {(s) => (
                              <button type="button" class="link-btn report-made" title={s.title} onClick={() => props.onOpenCard(s.made!)}>
                                #{s.made}
                              </button>
                            )}
                          </For>
                        </p>
                      </Show>
                    </section>
                  </Show>

                  <section class="report-sec">
                    <h3>
                      {t("Cards")} <span class="report-count">{cards().length}</span>
                    </h3>
                    <Show when={cards().length > 0} fallback={<p class="report-meta">{t("No card was recorded in this run.")}</p>}>
                      <ul class="report-list">
                        <For each={cardsShown()}>
                          {(c) => (
                            <CardRow
                              r={r()}
                              card={c}
                              open={has(key(`card-${c.id}`))}
                              onToggle={() => toggle(key(`card-${c.id}`))}
                              onShot={(s) => {
                                const shots = shotsOf(r(), [c]);
                                setShown({ shots, at: Math.max(0, shots.findIndex((x) => x.key === s.key)) });
                              }}
                            />
                          )}
                        </For>
                      </ul>
                      <Show when={cards().length > FIRST_CARDS}>
                        <button type="button" class="link-btn report-all" onClick={() => toggle(key("cards"))}>
                          {has(key("cards")) ? t("Show less") : t("Show all {n}", { n: cards().length })}
                        </button>
                      </Show>
                    </Show>
                  </section>

                  <details class="report-more">
                    <summary>{t("Details")}</summary>
                    <div class="report-more-body">
                      <p class="report-meta">
                        {[
                          t("{from} to {to}", { from: when(r().started_at), to: when(r().ended_at) }),
                          r().delivery ? plural(r().delivery!.rounds.length, "{n} round", "{n} rounds") : null,
                          plural(r().sessions, "{n} agent session", "{n} agent sessions"),
                          money(r().cost_usd),
                          r().direct ? t("worked directly in the branch") : null,
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      </p>
                      <Show when={r().instructions}>
                        <section class="report-sec">
                          <h3>{t("What you asked for")}</h3>
                          <p class="report-quote">{r().instructions}</p>
                        </section>
                      </Show>
                      <Show when={r().finish}>
                        {(f) => (
                          <section class="report-sec">
                            <h3>{t("When it was all done")}</h3>
                            <p class="report-summary" data-fail={f().ok ? undefined : ""}>
                              {f().summary ?? (f().ok ? t("Done.") : t("It did not finish."))}
                            </p>
                            <Show when={f().before}>
                              <p class="report-meta">{t("Passed first: {step}", { step: f().before! })}</p>
                            </Show>
                            <Show when={[f().shipped ?? []].flat().length}>
                              <p class="report-meta">{t("Shipped to {to}.", { to: [f().shipped ?? []].flat().join(", ") })}</p>
                            </Show>
                            <Show when={f().merged?.length}>
                              <p class="report-meta">{t("Merged: {branches}", { branches: f().merged!.join(", ") })}</p>
                            </Show>
                          </section>
                        )}
                      </Show>
                    </div>
                  </details>
                </article>
              </div>
            );
          }}
        </Show>
      </Show>
      <ImageViewer
        open={current() != null}
        src={src() ?? ""}
        name={current()?.file}
        alt={current() ? shotTitle(current()!) : ""}
        label={t("Screenshot")}
        caption={current() ? { title: shotTitle(current()!), body: current()!.summary, note: current()!.title ? `#${current()!.card.id} ${current()!.card.title}` : undefined } : undefined}
        nav={{ at: shown()?.at ?? 0, count: shown()?.shots.length ?? 0, go: (at) => setShown((s) => (s ? { ...s, at } : s)) }}
        onClose={() => setShown(null)}
      />
    </div>
  );
}
