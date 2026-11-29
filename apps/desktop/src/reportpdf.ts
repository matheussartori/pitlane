// A report as a PDF of its own: white paper, Geist, one warm accent, the figures in mono. By
// application when the screen is (each one opens a page, numbered like a chapter), else in one
// piece. Loaded only when a report is exported (pdfmake is large).
import pdfMake from "pdfmake/build/pdfmake";
import type { Report } from "./api";
import { locale, plural, t } from "./i18n";
import { clock, money } from "./format";
import { ideaLine, shotTitle, shotsOf, type AppGroup, type ReportCard, type ReportShotItem } from "./reportdata";
import light from "./fonts/Geist-Light.ttf?url";
import regular from "./fonts/Geist-Regular.ttf?url";
import medium from "./fonts/Geist-Medium.ttf?url";
import semibold from "./fonts/Geist-SemiBold.ttf?url";
import mono from "./fonts/GeistMono-Regular.ttf?url";

// pdfmake's document is plain data; its types are not shipped with the browser build.
type Node = Record<string, unknown> | string | Node[];

const INK = "#17191c";
const INK_2 = "#41464d";
const MUTED = "#80868f";
const RULE = "#e3e5e8";
const ACCENT = "#d9692b";
const DONE = "#2f7d52";
const FAIL = "#b3372b";

const PAGE_W = 595.28;
const MARGIN_X = 56;
const WIDTH = PAGE_W - MARGIN_X * 2;
const GAP = 18;
const SHOT_W = (WIDTH - GAP) / 2;
const SHOT_H = 142;
/** Widest a screenshot is drawn into the file, in pixels: sharp in print, light on disk. */
const SHOT_PX = 1400;

let fontsReady: Promise<void> | null = null;
function loadFonts() {
  fontsReady ??= (async () => {
    const files: Record<string, string> = { "Geist-Light.ttf": light, "Geist-Regular.ttf": regular, "Geist-Medium.ttf": medium, "Geist-SemiBold.ttf": semibold, "GeistMono-Regular.ttf": mono };
    const vfs: Record<string, string> = {};
    for (const [name, url] of Object.entries(files)) vfs[name] = toBase64(await (await fetch(url)).arrayBuffer());
    pdfMake.addVirtualFileSystem(vfs);
    pdfMake.setFonts({
      Geist: { normal: "Geist-Regular.ttf", bold: "Geist-SemiBold.ttf", italics: "Geist-Regular.ttf", bolditalics: "Geist-SemiBold.ttf" },
      GeistLight: { normal: "Geist-Light.ttf", bold: "Geist-Regular.ttf", italics: "Geist-Light.ttf", bolditalics: "Geist-Regular.ttf" },
      GeistMedium: { normal: "Geist-Medium.ttf", bold: "Geist-SemiBold.ttf", italics: "Geist-Medium.ttf", bolditalics: "Geist-SemiBold.ttf" },
      GeistMono: { normal: "GeistMono-Regular.ttf", bold: "GeistMono-Regular.ttf", italics: "GeistMono-Regular.ttf", bolditalics: "GeistMono-Regular.ttf" },
    });
  })().catch((e) => {
    fontsReady = null;
    throw e;
  });
  return fontsReady;
}

function toBase64(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** A screenshot as a JPEG at most SHOT_PX wide (the PDF takes no WebP), or null when it will not load. */
function asJpeg(src: string): Promise<{ data: string; w: number; h: number } | null> {
  return new Promise((done) => {
    if (!src) return done(null);
    const img = new Image();
    img.onload = () => {
      const k = Math.min(1, SHOT_PX / img.naturalWidth);
      const w = Math.max(1, Math.round(img.naturalWidth * k));
      const h = Math.max(1, Math.round(img.naturalHeight * k));
      const c = document.createElement("canvas");
      c.width = w;
      c.height = h;
      const g = c.getContext("2d");
      if (!g) return done(null);
      g.fillStyle = "#fff";
      g.fillRect(0, 0, w, h);
      g.drawImage(img, 0, 0, w, h);
      done({ data: c.toDataURL("image/jpeg", 0.84), w, h });
    };
    img.onerror = () => done(null);
    img.src = src;
  });
}

// ---------------------------------------------------------------- pieces

const label = (text: string, color = MUTED): Node => ({ text: text.toUpperCase(), font: "GeistMono", fontSize: 7, characterSpacing: 0.9, color });
const rule = (top = 0, bottom = 0, color = RULE): Node => ({ canvas: [{ type: "line", x1: 0, y1: 0, x2: WIDTH, y2: 0, lineWidth: 0.6, lineColor: color }], margin: [0, top, 0, bottom] });
const accentBar = (bottom = 10): Node => ({ canvas: [{ type: "rect", x: 0, y: 0, w: 22, h: 2.2, color: ACCENT }], margin: [0, 0, 0, bottom] });
const clip = (s: string, n: number) => {
  const flat = s.replace(/[*_`#>]/g, "").replace(/\s+/g, " ").trim();
  return flat.length > n ? `${flat.slice(0, n - 1).trimEnd()}…` : flat;
};
const stateColor = (state: string) => (state === "done" || state === "in-dev" ? DONE : state === "blocked" ? FAIL : MUTED);
const pad2 = (n: number) => String(n).padStart(2, "0");

/** A titled block that opens on its own page: its number in accent, its name large. */
function opener(n: number | null, name: string, summary: string | null, meta: string): Node[] {
  return [
    {
      columns: [
        n == null ? { text: "", width: 0 } : { text: pad2(n), font: "GeistMono", fontSize: 9, color: ACCENT, width: 28, margin: [0, 9, 0, 0] },
        { text: name, font: "GeistLight", fontSize: 24, color: INK, lineHeight: 1.1 },
      ],
      columnGap: n == null ? 0 : 6,
    },
    summary ? { text: summary, fontSize: 10.5, color: INK_2, lineHeight: 1.4, margin: [n == null ? 0 : 34, 8, 0, 0] } : "",
    { text: meta, font: "GeistMono", fontSize: 7.5, color: MUTED, margin: [n == null ? 0 : 34, 8, 0, 0] },
    rule(14, 18),
  ];
}

function shotCell(s: ReportShotItem, img: { data: string; w: number; h: number } | undefined): Node {
  const k = img ? Math.min(SHOT_W / img.w, SHOT_H / img.h) : 1;
  return {
    unbreakable: true,
    stack: [
      img
        ? {
            // Every frame the same size, the picture centred in it, so captions line up.
            table: { widths: [SHOT_W - 1.2], heights: [SHOT_H], body: [[{ image: img.data, width: img.w * k, height: img.h * k, alignment: "center", fillColor: "#f4f5f6", margin: [0, (SHOT_H - img.h * k) / 2, 0, 0] }]] },
            layout: { hLineWidth: () => 0.6, vLineWidth: () => 0.6, hLineColor: () => RULE, vLineColor: () => RULE, paddingLeft: () => 0, paddingRight: () => 0, paddingTop: () => 0, paddingBottom: () => 0 },
          }
        : { text: t("Screenshot not found"), fontSize: 8, color: MUTED },
      { text: shotTitle(s), font: "GeistMedium", fontSize: 8.8, color: INK, margin: [0, 7, 0, 0] },
      s.summary ? { text: s.summary, fontSize: 8, color: INK_2, lineHeight: 1.35, margin: [0, 2, 0, 0] } : "",
      s.title ? { text: `#${s.card.id}  ${clip(s.card.title, 70)}`, font: "GeistMono", fontSize: 6.6, color: MUTED, margin: [0, 4, 0, 0] } : "",
    ],
  };
}

function screens(shots: ReportShotItem[], imgs: Map<string, { data: string; w: number; h: number } | null>): Node[] {
  const rows: Node[] = [];
  for (let i = 0; i < shots.length; i += 2) {
    const pair = shots.slice(i, i + 2);
    rows.push({
      columns: pair.map((s) => ({ width: SHOT_W, ...(shotCell(s, imgs.get(s.key) ?? undefined) as object) })),
      columnGap: GAP,
      margin: [0, 0, 0, 20],
    });
  }
  return rows;
}

function ideas(r: Report, indexes: number[]): Node[] {
  if (!indexes.length) return [];
  return [
    { ...(label(t("Suggestions"), ACCENT) as object), margin: [0, 4, 0, 10] },
    ...indexes.map((i, n) => {
      const s = r.suggestions![i]!;
      return {
        unbreakable: true,
        columns: [
          { text: pad2(n + 1), font: "GeistMono", fontSize: 7.5, color: MUTED, width: 22, margin: [0, 1.5, 0, 0] },
          {
            stack: [
              { text: [s.title, s.made != null ? { text: `   → #${s.made}`, font: "GeistMono", fontSize: 7.5, color: DONE } : ""], font: "GeistMedium", fontSize: 9.5, color: INK },
              { text: ideaLine(r, i), fontSize: 8.8, color: INK_2, lineHeight: 1.35, margin: [0, 2, 0, 0] },
            ],
          },
        ],
        margin: [0, 0, 0, 10],
      };
    }),
  ];
}

function cards(list: ReportCard[]): Node[] {
  if (!list.length) return [];
  return [
    { ...(label(t("Cards"), ACCENT) as object), margin: [0, 8, 0, 10] },
    ...list.map((c) => {
      const added = c.files.reduce((n, f) => n + f.added, 0);
      const removed = c.files.reduce((n, f) => n + f.removed, 0);
      const meta = [
        c.lane ? (c.target && c.target !== c.lane ? `${c.lane} → ${c.target}` : c.lane) : null,
        plural(c.runs, "{n} run", "{n} runs"),
        c.duration_ms ? clock(Math.round(c.duration_ms / 1000)) : null,
        money(c.cost_usd),
        c.files.length ? `${plural(c.files.length, "{n} file", "{n} files")} +${added} −${removed}` : null,
      ]
        .filter(Boolean)
        .join("  ·  ");
      return {
        unbreakable: true,
        stack: [
          rule(0, 8),
          {
            columns: [
              { text: `#${c.id}`, font: "GeistMono", fontSize: 8, color: MUTED, width: 34, margin: [0, 1, 0, 0] },
              { text: c.title, font: "GeistMedium", fontSize: 9.5, color: INK },
              { text: c.state.toUpperCase(), font: "GeistMono", fontSize: 7, characterSpacing: 0.6, color: stateColor(c.state), width: 64, alignment: "right", margin: [0, 2, 0, 0] },
            ],
            columnGap: 6,
          },
          { text: meta, font: "GeistMono", fontSize: 6.8, color: MUTED, margin: [40, 3, 0, 0] },
          c.summary ? { text: clip(c.summary, 520), fontSize: 8.4, color: INK_2, lineHeight: 1.38, margin: [40, 5, 0, 0] } : "",
        ],
        margin: [0, 0, 0, 10],
      };
    }),
  ];
}

// ---------------------------------------------------------------- the document

/** The report as a PDF: a `data:` URL and a file name. `groups` arranges it by application;
 *  null keeps it in one piece. `src` reads a screenshot. */
export async function reportPdf(r: Report, groups: AppGroup[] | null, src: (s: ReportShotItem) => Promise<string>): Promise<{ data: string; name: string }> {
  await loadFonts();
  const all = groups ? groups.flatMap((g) => g.shots) : shotsOf(r, r.cards);
  const imgs = new Map<string, { data: string; w: number; h: number } | null>();
  // A few at a time: decoding dozens of screenshots at once stalls the window.
  for (let i = 0; i < all.length; i += 4) {
    await Promise.all(all.slice(i, i + 4).map(async (s) => imgs.set(s.key, await asJpeg(await src(s)))));
  }

  const date = (secs: number, time = true) => new Date(secs * 1000).toLocaleString(locale(), time ? { dateStyle: "medium", timeStyle: "short" } : { dateStyle: "long" });
  const done = r.cards.filter((c) => c.state === "done").length;
  const secs = Math.max(0, r.ended_at - r.started_at);
  const figure = (value: string, name: string): Node => ({
    stack: [
      { text: value, font: "GeistLight", fontSize: 19, color: INK },
      { ...(label(name) as object), margin: [0, 4, 0, 0] },
    ],
  });

  const content: Node[] = [
    accentBar(12),
    label(t("Run all report"), ACCENT),
    { text: r.repo_name, font: "GeistLight", fontSize: 34, color: INK, margin: [0, 10, 0, 0], lineHeight: 1.05 },
    r.into ? { text: t("into {branch}", { branch: r.into }), font: "GeistMono", fontSize: 9.5, color: INK_2, margin: [0, 6, 0, 0] } : "",
    { text: t("{from} to {to}", { from: date(r.started_at), to: date(r.ended_at) }), fontSize: 9, color: MUTED, margin: [0, 8, 0, 0] },
    rule(22, 14),
    {
      columns: [
        figure(`${done}/${r.cards.length}`, t("Cards done")),
        figure(String(r.sessions), t("Agent sessions")),
        figure(clock(secs), t("Wall time")),
        figure(money(r.cost_usd), t("Cost")),
      ],
      columnGap: 16,
    },
    rule(14, 28),
  ];

  if (r.digest) {
    content.push(
      { ...(label(t("Summary"), ACCENT) as object), margin: [0, 0, 0, 10] },
      { text: r.digest.headline, font: "GeistLight", fontSize: 16, color: INK, lineHeight: 1.3, margin: [0, 0, 0, 14] },
      ...r.digest.points.map((p) => ({
        columns: [
          { text: "—", font: "GeistMono", fontSize: 9, color: ACCENT, width: 18 },
          { text: p, fontSize: 10, color: INK_2, lineHeight: 1.4 },
        ],
        margin: [0, 0, 0, 7],
      })),
    );
  }

  if (groups) {
    // A table of contents: the applications, numbered as their chapters are.
    content.push(
      { ...(label(t("Applications"), ACCENT) as object), margin: [0, 22, 0, 8] },
      ...groups.map((g, i) => ({
        stack: [
          rule(0, 6),
          {
            columns: [
              { text: pad2(i + 1), font: "GeistMono", fontSize: 8, color: ACCENT, width: 28, margin: [0, 1.5, 0, 0] },
              { text: g.name, font: "GeistMedium", fontSize: 10, color: INK },
              { text: [plural(g.cards.length, "{n} card", "{n} cards"), g.shots.length ? ` · ${plural(g.shots.length, "{n} screen", "{n} screens")}` : ""].join(""), font: "GeistMono", fontSize: 7.5, color: MUTED, width: 150, alignment: "right", margin: [0, 2, 0, 0] },
            ],
          },
        ],
        margin: [0, 0, 0, 6],
      })),
    );
    groups.forEach((g, i) => {
      content.push(
        { text: "", pageBreak: "before" },
        ...opener(i + 1, g.name, g.summary || null, [plural(g.cards.length, "{n} card", "{n} cards"), g.shots.length ? plural(g.shots.length, "{n} screen", "{n} screens") : null, money(g.cost)].filter(Boolean).join("  ·  ")),
        ...screens(g.shots, imgs),
        ...ideas(r, g.ideas),
        ...cards(g.cards),
      );
    });
  } else {
    if (all.length) content.push({ text: "", pageBreak: "before" }, ...opener(null, t("Screens"), null, plural(all.length, "{n} screen", "{n} screens")), ...screens(all, imgs));
    const every = (r.suggestions ?? []).map((_, i) => i);
    if (every.length || r.cards.length) {
      content.push({ text: "", pageBreak: "before" }, ...opener(null, t("Cards and suggestions"), null, [plural(r.cards.length, "{n} card", "{n} cards"), plural(every.length, "{n} suggestion", "{n} suggestions")].join("  ·  ")));
      content.push(...ideas(r, every), ...cards(r.cards));
    }
  }

  if (r.instructions || r.finish) {
    content.push({ stack: [rule(18, 16)], unbreakable: true });
    if (r.instructions) {
      content.push(
        { ...(label(t("What you asked for"), ACCENT) as object), margin: [0, 0, 0, 8] },
        { text: clip(r.instructions, 1600), fontSize: 9.2, color: INK_2, lineHeight: 1.4, margin: [0, 0, 0, 14] },
      );
    }
    if (r.finish) {
      content.push(
        { ...(label(t("When it was all done"), ACCENT) as object), margin: [0, 0, 0, 8] },
        { text: clip(r.finish.summary ?? (r.finish.ok ? t("Done.") : t("It did not finish.")), 1600), fontSize: 9.2, color: r.finish.ok ? INK_2 : FAIL, lineHeight: 1.4 },
      );
    }
  }

  // The only signature: once, at the very end.
  content.push({
    unbreakable: true,
    stack: [
      { canvas: [{ type: "rect", x: WIDTH / 2 - 11, y: 0, w: 22, h: 2.2, color: ACCENT }], margin: [0, 48, 0, 10] },
      { text: t("Report by Pitlane"), font: "GeistMono", fontSize: 7.5, characterSpacing: 0.6, color: MUTED, alignment: "center" },
    ],
  });

  const doc = {
    pageSize: "A4",
    pageMargins: [MARGIN_X, 60, MARGIN_X, 64],
    info: { title: `${t("Run all on {repo}", { repo: r.repo_name })} · ${date(r.ended_at, false)}`, creator: "Pitlane" },
    defaultStyle: { font: "Geist", fontSize: 9.5, color: INK, lineHeight: 1.3 },
    content,
    footer: (page: number, pages: number) => ({
      columns: [
        { text: `${r.repo_name}${r.into ? ` · ${r.into}` : ""} · ${date(r.ended_at, false)}`, font: "Geist", fontSize: 7.2, color: MUTED },
        { text: `${page} / ${pages}`, font: "GeistMono", fontSize: 7.2, color: MUTED, alignment: "right", width: 60 },
      ],
      margin: [MARGIN_X, 26, MARGIN_X, 0],
    }),
  };
  const data = await pdfMake.createPdf(doc).getBase64();
  const day = new Date(r.ended_at * 1000).toISOString().slice(0, 10);
  const slug = r.repo_name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "report";
  return { data: `data:application/pdf;base64,${data}`, name: `${slug}-run-all-${day}.pdf` };
}
