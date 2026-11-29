// Reports: what each Run all came to, card by card, and what its closing step did. Claude's
// outline sorts it by application (a switch puts it back together) and titles its screenshots;
// Export PDF writes it as a document of its own (reportpdf.ts).
import { For, Show, createEffect, createMemo, createResource, createSignal } from "solid-js";
import { api, type Report } from "./api";
import { locale, plural, t } from "./i18n";
import { Icon } from "./icons";
import { Spinner, toast } from "./ui";
import { ImageViewer } from "./viewer";
import { ago, clock, money, msg } from "./format";
import { appGroups, ideaLine, shotTitle, shotsOf, type AppGroup, type ReportCard, type ReportShotItem } from "./reportdata";

const GROUPED_KEY = "pitlane.reports.grouped";

/** A screenshot's picture, read once per screen and shared by its tile and the viewer. */
const shotSrcs = new Map<string, Promise<string>>();
const shotSrc = (run: string, file: string) => {
  const key = `${run}/${file}`;
  let p = shotSrcs.get(key);
  if (!p) shotSrcs.set(key, (p = api.runShot(run, file).catch(() => "")));
  return p;
};

/** A screenshot's tile: the picture, its title and line. Opens the viewer at it. */
function ShotTile(props: { shot: ReportShotItem; onOpen: () => void }) {
  const [src] = createResource(() => props.shot, (s) => shotSrc(s.run, s.file));
  return (
    <figure class="report-shot">
      <button type="button" class="report-shot-thumb" title={t("Open full size")} onClick={() => props.onOpen()}>
        <Show when={src()} fallback={<span class="report-shot-wait" />}>
          {(u) => <img src={u()} alt={shotTitle(props.shot)} loading="lazy" />}
        </Show>
      </button>
      <figcaption>
        <span class="report-shot-title">{shotTitle(props.shot)}</span>
        <Show when={props.shot.summary}>
          <span class="report-shot-line">{props.shot.summary}</span>
        </Show>
      </figcaption>
    </figure>
  );
}

/** Screenshots under their cards' names, so a long run of them reads by card. */
function Screens(props: { shots: ReportShotItem[]; onOpen: (s: ReportShotItem) => void }) {
  const byCard = createMemo(() => {
    const out: { card: ReportCard; shots: ReportShotItem[] }[] = [];
    for (const s of props.shots) {
      const last = out.at(-1);
      if (last && last.card.id === s.card.id) last.shots.push(s);
      else out.push({ card: s.card, shots: [s] });
    }
    return out;
  });
  return (
    <div class="report-screens">
      <For each={byCard()}>
        {(g) => (
          <div class="report-screens-card">
            <div class="report-screens-head">
              <span class="card-id">#{g.card.id}</span>
              <span class="report-screens-name">{g.card.title}</span>
            </div>
            <div class="report-shots">
              <For each={g.shots}>{(s) => <ShotTile shot={s} onOpen={() => props.onOpen(s)} />}</For>
            </div>
          </div>
        )}
      </For>
    </div>
  );
}

/** The suggestions at `indexes` as tiles that each make a card in one click. */
function Ideas(props: { r: Report; indexes: number[]; making: string | null; onMake: (i: number) => void }) {
  return (
    <div class="report-ideas">
      <For each={props.indexes}>
        {(i) => {
          const s = () => props.r.suggestions![i]!;
          const busy = () => props.making === `${props.r.id}:${i}`;
          return (
            <button
              type="button"
              class="report-idea"
              data-made={s().made != null ? "" : undefined}
              disabled={s().made != null || props.making != null}
              aria-busy={busy()}
              title={s().made != null ? t("Card #{id}", { id: s().made! }) : t("Make a card from this suggestion")}
              onClick={() => props.onMake(i)}
            >
              <span class="report-idea-title">{s().title}</span>
              <span class="report-idea-line">{ideaLine(props.r, i)}</span>
              <span class="report-idea-foot">
                <Show when={s().made == null} fallback={<><Icon name="done" small /> {t("Card #{id}", { id: s().made! })}</>}>
                  <Show when={busy()} fallback={<Icon name="plus" small />}>
                    <Spinner />
                  </Show>
                  {t("Make a card")}
                </Show>
              </span>
            </button>
          );
        }}
      </For>
    </div>
  );
}

/** Each card's outcome, figures, the agent's words and the files it changed. */
function CardRows(props: { cards: ReportCard[] }) {
  return (
    <For each={props.cards}>
      {(c) => (
        <div class="report-card">
          <div class="report-card-head">
            <span class="card-id">#{c.id}</span>
            <span class="report-card-title">{c.title}</span>
            <span class="report-state" data-state={c.state}>
              {c.state}
            </span>
          </div>
          <p class="report-card-meta">
            {[
              c.lane ? (c.target && c.target !== c.lane ? `${c.lane} → ${c.target}` : c.lane) : null,
              c.verdict ? t("judge: {verdict}", { verdict: c.verdict }) : null,
              plural(c.runs, "{n} run", "{n} runs"),
              c.duration_ms ? clock(Math.round(c.duration_ms / 1000)) : null,
              money(c.cost_usd),
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
          <Show when={c.summary}>
            <p class="report-summary">{c.summary}</p>
          </Show>
          <Show when={c.files.length > 0}>
            <ul class="report-files">
              <For each={c.files}>
                {(f) => (
                  <li>
                    <span class="report-path">{f.path}</span>
                    <span class="report-add">+{f.added}</span>
                    <span class="report-del">−{f.removed}</span>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </div>
      )}
    </For>
  );
}

const when = (secs: number) => new Date(secs * 1000).toLocaleString(locale(), { dateStyle: "medium", timeStyle: "short" });
const anchor = (r: Report, i: number) => `report-${r.id}-app-${i}`;

export function ReportsView(props: { reports: Report[] | null; now: number; onChanged: () => void; onCardMade?: () => void }) {
  const [picked, setPicked] = createSignal<string | null>(null);
  const report = createMemo(() => {
    const all = props.reports ?? [];
    return all.find((r) => r.id === picked()) ?? all[0] ?? null;
  });
  // By application or all together; remembered across reports and launches.
  const [grouped, setGroupedSignal] = createSignal(localStorage.getItem(GROUPED_KEY) !== "off");
  const setGrouped = (on: boolean) => {
    setGroupedSignal(on);
    try {
      localStorage.setItem(GROUPED_KEY, on ? "on" : "off");
    } catch {
      /* private window: for this launch only */
    }
  };

  // Claude's digest (Sonnet) and outline (Haiku), each asked for once per report the first time
  // it is shown without one.
  type Ask = Record<string, "busy" | "failed">;
  const asker = (call: (repo: string, id: string) => Promise<Report>) => {
    const [state, setState] = createSignal<Ask>({});
    const ask = (r: Report) => {
      setState((d) => ({ ...d, [r.id]: "busy" }));
      call(r.repo, r.id).then(
        () => {
          setState((d) => {
            const { [r.id]: _, ...rest } = d;
            return rest;
          });
          props.onChanged();
        },
        () => setState((d) => ({ ...d, [r.id]: "failed" })),
      );
    };
    return [state, ask] as const;
  };
  const [digesting, digest] = asker(api.reportDigest);
  const [outlining, outline] = asker(api.reportOutline);
  createEffect(() => {
    const r = report();
    if (!r) return;
    if (!r.digest && !digesting()[r.id]) digest(r);
    if (!r.outline && r.cards.length > 1 && !outlining()[r.id]) outline(r);
  });

  const [making, setMaking] = createSignal<string | null>(null);
  const makeCard = async (r: Report, index: number) => {
    if (making()) return;
    setMaking(`${r.id}:${index}`);
    try {
      const c = await api.reportSuggestCard(r.repo, r.id, index);
      props.onChanged();
      props.onCardMade?.();
      toast({ tone: "done", title: t("#{id} is in the backlog", { id: c.id }), body: t("Analyse it on the Board; once its questions are answered it joins the next batch, or the one running.") });
    } catch (e) {
      toast({ tone: "fail", title: t("The card was not made"), body: msg(e) });
    } finally {
      setMaking(null);
    }
  };
  const remove = async (r: Report) => {
    const name = t("Run all on {repo}", { repo: r.repo_name });
    try {
      await api.reportDelete(r.id);
      if (picked() === r.id) setPicked(null);
      props.onChanged();
      toast(
        {
          tone: "done",
          title: t("Report deleted"),
          body: `${name} · ${when(r.ended_at)}`,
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

  // A delivery is concluded from its report: first the closing step, if it has one and the
  // person wants it, then its report stops changing and Run all offers it no more.
  const [asking, setAsking] = createSignal<string | null>(null);
  const [closing, setClosing] = createSignal<string | null>(null);
  const conclude = async (r: Report, finish: boolean) => {
    if (closing()) return;
    setAsking(null);
    setClosing(r.id);
    if (finish) toast({ tone: "info", title: t("The closing step started"), body: t("Claude does what you asked for the end. Follow it in Terminal › Agents.") });
    try {
      const out = await api.deliveryClose(r.repo, r.id, finish);
      props.onChanged();
      const failed = finish && out.finish != null && !out.finish.ok;
      toast(
        {
          tone: failed ? "fail" : "done",
          title: failed ? t("Delivery concluded, the closing step did not finish") : t("Delivery concluded"),
          body: `${r.into ?? ""} · ${plural(out.cards.length, "{n} card", "{n} cards")} · ${money(out.cost_usd)}`,
        },
        failed ? 0 : undefined,
      );
    } catch (e) {
      toast({ tone: "fail", title: t("The delivery was not concluded"), body: msg(e) }, 0);
    } finally {
      setClosing(null);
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
  const isOpen = (r: Report) => !!r.delivery && r.delivery.closed_at == null;

  const [exporting, setExporting] = createSignal(false);
  const exportPdf = async (r: Report, groups: AppGroup[] | null) => {
    if (exporting()) return;
    setExporting(true);
    try {
      const { reportPdf } = await import("./reportpdf");
      const { data, name } = await reportPdf(r, groups, (s) => shotSrc(s.run, s.file));
      if (await api.saveImage(data, name)) toast({ tone: "done", title: t("PDF saved"), body: name });
    } catch (e) {
      toast({ tone: "fail", title: t("Could not export the PDF"), body: msg(e) });
    } finally {
      setExporting(false);
    }
  };

  return (
    <div class="reports">
      <header class="screen-head">
        <h1 class="title">{t("Reports")}</h1>
        <Show when={(props.reports?.length ?? 0) > 0}>
          <p class="summary">{t("One per Run all, newest first.")}</p>
        </Show>
      </header>
      <Show when={props.reports} fallback={<div class="loading-line"><Spinner /> {t("Reading the reports")}</div>}>
        <Show
          when={props.reports!.length > 0}
          fallback={
            <div class="empty">
              <div class="empty-title">{t("No reports yet")}</div>
              <p class="empty-body">{t("When a Run all ends, its report lands here: what each card came to, what changed, what it cost, and what the closing step did.")}</p>
            </div>
          }
        >
          <div class="reports-body">
            <nav class="reports-list" aria-label={t("Reports")}>
              <For each={props.reports!}>
                {(r) => (
                  <button type="button" class="reports-item" aria-current={report()?.id === r.id ? "true" : undefined} onClick={() => setPicked(r.id)}>
                    <span class="reports-item-title">{plural(r.cards.length, "{n} card", "{n} cards")}{r.into ? ` ${t("into {branch}", { branch: r.into })}` : ""}</span>
                    <span class="reports-item-meta">
                      {ago(props.now - r.ended_at * 1000)} · {money(r.cost_usd)}
                      {isOpen(r) ? ` · ${t("in progress")}` : ""}
                    </span>
                  </button>
                )}
              </For>
            </nav>
            <Show when={report()} keyed>
              {(r) => {
                const groups = createMemo(() => appGroups(r));
                const canGroup = () => groups().length > 1;
                const byApp = () => grouped() && canGroup();
                const allShots = createMemo(() => shotsOf(r, r.cards));
                // The viewer steps through the screenshots in the order the page shows them.
                const order = createMemo(() => (byApp() ? groups().flatMap((g) => g.shots) : allShots()));
                const [at, setAt] = createSignal<number | null>(null);
                const current = () => {
                  const i = at();
                  return i == null ? null : (order()[i] ?? null);
                };
                const [src] = createResource(current, (s) => shotSrc(s.run, s.file));
                const appOf = (s: ReportShotItem) => groups().find((g) => g.cards.some((c) => c.id === s.card.id))?.name;
                const open = (s: ReportShotItem) => setAt(Math.max(0, order().findIndex((x) => x.key === s.key)));
                const ideasAll = () => (r.suggestions ?? []).map((_, i) => i);
                return (
                  <article class="report-doc">
                    <header class="report-head">
                      <div class="report-head-text">
                        <h2 class="report-title">
                          <Show when={r.delivery} fallback={<>{t("Run all on {repo}", { repo: r.repo_name })}{r.into ? ` ${t("into {branch}", { branch: r.into })}` : ""}</>}>
                            {t("Delivery into {branch}", { branch: r.into ?? "" })}
                          </Show>
                        </h2>
                        <p class="report-meta">
                          <Show when={r.delivery}>
                            {(d) => (
                              <>
                                <Show
                                  when={d().closed_at == null}
                                  fallback={
                                    <span class="chip" data-state="done">
                                      <Icon name="done" small /> {t("Concluded")}
                                    </span>
                                  }
                                >
                                  <span class="chip" data-state="running">
                                    <Icon name="run" small /> {t("In progress")}
                                  </span>
                                </Show>{" "}
                                · {plural(d().rounds.length, "{n} round", "{n} rounds")} ·{" "}
                              </>
                            )}
                          </Show>
                          {t("{from} to {to}", { from: when(r.started_at), to: when(r.ended_at) })} · {plural(r.cards.length, "{n} card", "{n} cards")} · {plural(r.sessions, "{n} agent session", "{n} agent sessions")} ·{" "}
                          {money(r.cost_usd)}
                          {r.direct ? ` · ${t("worked directly in the branch")}` : ""}
                        </p>
                      </div>
                      <div class="report-actions">
                        <Show when={canGroup()}>
                          <div class="seg" role="group" aria-label={t("Arrange the report")}>
                            <button type="button" aria-pressed={byApp()} onClick={() => setGrouped(true)}>
                              {t("By application")}
                            </button>
                            <button type="button" aria-pressed={!byApp()} onClick={() => setGrouped(false)}>
                              {t("All together")}
                            </button>
                          </div>
                        </Show>
                        <Show when={outlining()[r.id] === "busy"}>
                          <span class="report-meta report-outlining">
                            <Spinner /> {t("Sorting by application")}
                          </span>
                        </Show>
                        <button type="button" class="btn" disabled={exporting()} aria-busy={exporting()} onClick={() => void exportPdf(r, byApp() ? groups() : null)}>
                          <Show when={exporting()} fallback={<Icon name="download" small />}>
                            <Spinner />
                          </Show>
                          {t("Export PDF")}
                        </button>
                        <Show when={isOpen(r)}>
                          <button type="button" class="btn" disabled={closing() != null} aria-busy={closing() === r.id} onClick={() => setAsking(asking() === r.id ? null : r.id)}>
                            <Show when={closing() === r.id} fallback={<Icon name="done" small />}>
                              <Spinner />
                            </Show>
                            {t("Conclude delivery")}
                          </button>
                        </Show>
                        <Show when={r.delivery && !isOpen(r)}>
                          <button type="button" class="btn" title={t("New cards can join it again with Run all")} onClick={() => void reopen(r)}>
                            <Icon name="undo" small /> {t("Reopen")}
                          </button>
                        </Show>
                        <button type="button" class="btn" title={t("Delete this report (you can undo)")} onClick={() => void remove(r)}>
                          <Icon name="trash" small /> {t("Delete")}
                        </button>
                      </div>
                    </header>

                    <Show when={isOpen(r) && r.delivery?.shipped && asking() !== r.id && closing() !== r.id}>
                      <p class="report-shipped">
                        <Icon name="done" small /> {t("{branch} is in {to} already.", { branch: r.into ?? "", to: r.delivery!.shipped! })}{" "}
                        <button type="button" class="link-btn" onClick={() => setAsking(r.id)}>
                          {t("Conclude the delivery?")}
                        </button>
                      </p>
                    </Show>
                    <Show when={closing() === r.id}>
                      <div class="loading-line">
                        <Spinner /> {t("Concluding the delivery")}
                      </div>
                    </Show>
                    <Show when={asking() === r.id && closing() == null}>
                      <section class="report-sec report-conclude">
                        <h3>{t("Conclude the delivery into {branch}", { branch: r.into ?? "" })}</h3>
                        <p class="report-meta">{t("Its report stops changing and Run all offers it no more. You can reopen it.")}</p>
                        <Show when={r.instructions}>
                          <p class="report-meta">{t("What you asked for when it is all done:")}</p>
                          <p class="report-quote">{r.instructions}</p>
                        </Show>
                        <div class="report-conclude-actions">
                          <Show
                            when={r.instructions}
                            fallback={
                              <button type="button" class="btn btn-primary" onClick={() => void conclude(r, false)}>
                                <Icon name="done" small /> {t("Conclude")}
                              </button>
                            }
                          >
                            <button type="button" class="btn btn-primary" onClick={() => void conclude(r, true)}>
                              <Icon name="play" small /> {t("Do it and conclude")}
                            </button>
                            <button type="button" class="btn" onClick={() => void conclude(r, false)}>
                              {t("Conclude without it")}
                            </button>
                          </Show>
                          <button type="button" class="btn btn-ghost" onClick={() => setAsking(null)}>
                            {t("Cancel")}
                          </button>
                        </div>
                      </section>
                    </Show>

                    <section class="report-sec report-digest" aria-busy={digesting()[r.id] === "busy"}>
                      <h3>{t("Summary")}</h3>
                      <Show
                        when={r.digest}
                        fallback={
                          <Show when={digesting()[r.id] === "failed"} fallback={<div class="loading-line"><Spinner /> {t("Claude is summarizing this run")}</div>}>
                            <p class="report-meta">
                              {t("The summary could not be written.")}{" "}
                              <button type="button" class="link-btn" onClick={() => digest(r)}>
                                {t("Try again")}
                              </button>
                            </p>
                          </Show>
                        }
                      >
                        {(d) => (
                          <>
                            <p class="report-headline">{d().headline}</p>
                            <Show when={d().points.length > 0}>
                              <ul class="report-points">
                                <For each={d().points}>{(p) => <li>{p}</li>}</For>
                              </ul>
                            </Show>
                          </>
                        )}
                      </Show>
                      <Show when={byApp()}>
                        <nav class="report-apps" aria-label={t("Applications")}>
                          <For each={groups()}>
                            {(g, i) => (
                              <a class="report-app-chip" href={`#${anchor(r, i())}`} onClick={(e) => (e.preventDefault(), document.getElementById(anchor(r, i()))?.scrollIntoView({ behavior: "smooth", block: "start" }))}>
                                {g.name}
                                <span class="report-app-chip-n">{g.cards.length}</span>
                              </a>
                            )}
                          </For>
                        </nav>
                      </Show>
                    </section>

                    <Show
                      when={byApp()}
                      fallback={
                        <>
                          <Show when={allShots().length > 0}>
                            <section class="report-sec">
                              <h3>
                                {t("Screens")} <span class="report-count">{allShots().length}</span>
                              </h3>
                              <Screens shots={allShots()} onOpen={open} />
                            </section>
                          </Show>
                          <Show when={ideasAll().length > 0}>
                            <section class="report-sec">
                              <h3>
                                {t("Suggestions")} <span class="report-count">{ideasAll().length}</span>
                              </h3>
                              <Ideas r={r} indexes={ideasAll()} making={making()} onMake={(i) => void makeCard(r, i)} />
                            </section>
                          </Show>
                        </>
                      }
                    >
                      <For each={groups()}>
                        {(g, i) => (
                          <section class="report-app" id={anchor(r, i())}>
                            <header class="report-app-head">
                              <h3 class="report-app-name">{g.name}</h3>
                              <span class="report-meta">
                                {[plural(g.cards.length, "{n} card", "{n} cards"), g.shots.length ? plural(g.shots.length, "{n} screen", "{n} screens") : null, money(g.cost)].filter(Boolean).join(" · ")}
                              </span>
                            </header>
                            <Show when={g.summary}>
                              <p class="report-app-summary">{g.summary}</p>
                            </Show>
                            <Show when={g.shots.length > 0}>
                              <Screens shots={g.shots} onOpen={open} />
                            </Show>
                            <Show when={g.ideas.length > 0}>
                              <div class="report-sec">
                                <h4 class="report-sub">
                                  {t("Suggestions")} <span class="report-count">{g.ideas.length}</span>
                                </h4>
                                <Ideas r={r} indexes={g.ideas} making={making()} onMake={(n) => void makeCard(r, n)} />
                              </div>
                            </Show>
                            <details class="report-more report-app-cards">
                              <summary>
                                {t("Cards")}
                                <span class="report-meta">
                                  {" · "}
                                  {plural(g.cards.length, "{n} card", "{n} cards")} · {plural(g.cards.reduce((n, c) => n + c.files.length, 0), "{n} file", "{n} files")}
                                </span>
                              </summary>
                              <div class="report-more-body">
                                <CardRows cards={g.cards} />
                              </div>
                            </details>
                          </section>
                        )}
                      </For>
                    </Show>

                    <details class="report-more">
                      <summary>
                        {t("Details")}
                        <span class="report-meta">
                          {" · "}
                          {plural(r.cards.length, "{n} card", "{n} cards")} · {plural(r.cards.reduce((n, c) => n + c.files.length, 0), "{n} file", "{n} files")}
                        </span>
                      </summary>
                      <div class="report-more-body">
                        <Show when={r.instructions}>
                          <section class="report-sec">
                            <h3>{t("What you asked for")}</h3>
                            <p class="report-quote">{r.instructions}</p>
                          </section>
                        </Show>
                        <Show when={!byApp()}>
                          <section class="report-sec">
                            <h3>{t("Cards")}</h3>
                            <Show when={r.cards.length === 0}>
                              <p class="report-meta">{t("No card was recorded in this run.")}</p>
                            </Show>
                            <CardRows cards={r.cards} />
                          </section>
                        </Show>
                        <Show when={r.finish}>
                          {(f) => (
                            <section class="report-sec">
                              <h3>{t("When it was all done")}</h3>
                              <p class="report-summary" data-fail={f().ok ? undefined : ""}>
                                {f().summary ?? (f().ok ? t("Done.") : t("It did not finish."))}
                              </p>
                            </section>
                          )}
                        </Show>
                      </div>
                    </details>

                    <ImageViewer
                      open={current() != null}
                      src={src() ?? ""}
                      name={current()?.file}
                      alt={current() ? shotTitle(current()!) : ""}
                      label={t("Screenshot")}
                      caption={
                        current()
                          ? {
                              title: shotTitle(current()!),
                              body: current()!.summary,
                              note: [appOf(current()!), current()!.title ? `#${current()!.card.id} ${current()!.card.title}` : null].filter(Boolean).join(" · ") || undefined,
                            }
                          : undefined
                      }
                      nav={{ at: at() ?? 0, count: order().length, go: setAt }}
                      onClose={() => setAt(null)}
                    />
                  </article>
                );
              }}
            </Show>
          </div>
        </Show>
      </Show>
    </div>
  );
}
