// A Run all report for the browser preview: three applications, titled screenshots drawn on a
// canvas, a digest and suggestions, so the Reports screen and its PDF can be designed here.
// `?state=…` aside, `?outline=none` shows it before Claude has sorted it.

const now = () => Math.floor(Date.now() / 1000);
const shots = (run: string, n: number) => Array.from({ length: n }, (_, i) => ({ run, file: `${String(i + 1).padStart(4, "0")}.${i % 2 ? "webp" : "png"}` }));
const card = (id: number, title: string, state: string, lane: string | null, n: number, summary: string) => ({
  id, title, state, lane, target: lane ? "main" : null, summary, verdict: state === "done" ? "pass" : null, runs: 1 + (id % 3),
  cost_usd: 1.2 + id / 7, duration_ms: 600_000 + id * 41_000, files: [{ path: `apps/${lane?.split("/")[1] ?? "x"}/src/index.ts`, added: 40 + id, removed: id }], shots: shots(`${id}-run`, n),
});

const cards = [
  card(12, "Lobby: one screen to pick the mode and the map", "done", "feat/12-lobby", 3, "The lobby is one screen now: mode on the left, the maps as cards, Start at the bottom right."),
  card(14, "Kart camera follows the drift", "done", "feat/14-camera", 2, "The camera leans into a drift and comes back over 300 ms."),
  card(15, "Track props and the invisible wall at the hairpin", "in-dev", "feat/15-track", 2, "Cones, banners and two stands along the track; the hairpin's wall is gone."),
  card(21, "Landing page hero with the new trailer", "done", "feat/21-hero", 2, "The hero plays the trailer muted in a loop, with a poster frame while it loads."),
  card(22, "Pricing table reads on a phone", "done", "feat/22-pricing", 1, "Plans stack on narrow screens; the featured plan stays first."),
  card(30, "Settings: audio input defaults to input 1", "blocked", null, 0, "Blocked: the driver reports no inputs on this Mac."),
];

/** The fixture's delivery: open until Conclude, in the preview. */
let concluded: number | null = null;
export const concludeFixture = (on: boolean) => (concluded = on ? now() : null);

export const reportFixture = () => {
  const ended = now() - 3 * 3600;
  const started = ended - 5 * 3600 - 1200;
  return [{
    id: String(ended), repo: "/Users/you/Projects/demo", repo_name: "demo", started_at: started, ended_at: concluded ?? ended, into: "feat/sprint-24", direct: false,
    instructions: "Run the full test suite, then merge what passed into main.",
    cards, sessions: 19, cost_usd: 23.84,
    delivery: {
      report: String(ended), branch: "feat/sprint-24", created_at: started, closed_at: concluded,
      rounds: [{ started_at: started, ended_at: started + 3 * 3600, cards: [] }, { started_at: ended - 3600, ended_at: ended, cards: [] }],
      shipped: concluded ? null : "main",
    },
    finish: concluded ? { run: null, ok: true, summary: "Ran the full suite (412 tests, all green) and merged five lanes into main.", cost_usd: 0.9, before: "Run the E2E tests until they all pass.", shipped: ["dev", "main"] } : null,
    suggestions: [
      { card: 12, title: "Remember the last mode picked", body: "Players pick the same mode every time; keep it.", made: null },
      { card: 14, title: "A camera shake setting", body: "Some players get sick with the lean. Add a slider.", made: 31 },
      { card: 21, title: "Compress the trailer", body: "The trailer is 38 MB; a 2-pass encode gets it under 9.", made: null },
      { card: 15, title: "A lint for overlapping props", body: "Nothing caught a cone inside a stand.", made: null },
    ],
    digest: {
      headline: "Five of six cards landed: a simpler lobby, a camera that follows the drift, and a landing page that sells the trailer.",
      points: [
        "The lobby is one screen: pick the mode and the map, press Start.",
        "The kart camera leans into drifts and the hairpin's invisible wall is gone.",
        "The landing page opens on the trailer, and pricing reads on a phone.",
        "Audio input stayed blocked: the driver reports no inputs on this Mac.",
      ],
      suggestions: ["Start players where they left off.", "Let people who get motion sick turn the lean down.", "Cut the trailer from 38 MB to under 9.", "Catch props placed inside each other before review."],
    },
    outline: new URLSearchParams(location.search).get("outline") === "none" ? undefined : {
      groups: [
        { name: "Nitro Kart", summary: "A one-screen lobby, a camera that follows the drift and a cleaner track.", cards: [12, 14, 15] },
        { name: "Landing page", summary: "The trailer leads the page and pricing works on phones.", cards: [21, 22] },
      ],
      shots: [
        { run: "12-run", file: "0001.png", title: "Lobby before", summary: "Three screens deep to start a race: mode, then map, then a separate ready room." },
        { run: "12-run", file: "0002.webp", title: "Lobby after", summary: "Mode and map on one screen, Start always in the same place." },
        { run: "12-run", file: "0003.png", title: "Map cards on a small window", summary: "At 1280 wide the map cards wrap to two rows and keep their names." },
        { run: "14-run", file: "0001.png", title: "Drift at full lean", summary: "The camera leans 8° into the turn and holds the kart in the lower third." },
        { run: "21-run", file: "0001.png", title: "Hero with the trailer", summary: "The poster frame shows while the video loads, then plays muted." },
      ],
    },
  }];
};

const palette = ["#1f6feb", "#d9692b", "#2f7d52", "#8250df", "#bf3989"];
/** A made-up screenshot: a window with a title bar, a sidebar and a few blocks. */
export function fakeShot(run: string, file: string): string {
  const seed = [...`${run}${file}`].reduce((n, c) => n + c.charCodeAt(0), 0);
  const c = document.createElement("canvas");
  c.width = 1280;
  c.height = seed % 3 === 0 ? 800 : 720;
  const g = c.getContext("2d")!;
  const tone = palette[seed % palette.length]!;
  g.fillStyle = "#0f1115";
  g.fillRect(0, 0, c.width, c.height);
  g.fillStyle = "#1b1e24";
  g.fillRect(0, 0, c.width, 44);
  g.fillRect(0, 44, 240, c.height);
  g.fillStyle = tone;
  for (let i = 0; i < 6; i++) g.fillRect(24, 80 + i * 44, 140 - (i * 17) % 60, 14);
  const grad = g.createLinearGradient(280, 80, 1240, 600);
  grad.addColorStop(0, tone);
  grad.addColorStop(1, "#14161b");
  g.fillStyle = grad;
  g.fillRect(280, 84, 960, 360);
  g.fillStyle = "#2a2e36";
  for (let i = 0; i < 3; i++) g.fillRect(280 + i * 330, 470, 300, 180);
  g.fillStyle = "#ffffff";
  g.font = "600 40px sans-serif";
  g.fillText(`${run} · ${file}`, 320, 160);
  return c.toDataURL(file.endsWith("webp") ? "image/webp" : "image/png");
}
