// A Run all report for the browser preview: a summary, suggestions, and cards with screenshots
// drawn on a canvas, so the Reports screen and its PDF can be designed here. `?report=big` is a
// batch of 60 cards and 80 suggestions, `?report=stale` one whose cards moved after its summary.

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

const shape = new URLSearchParams(location.search).get("report");
if (shape === "big") for (let i = 0; i < 54; i++) cards.push(card(40 + i, `Part ${i + 1} of the track editor, with its own tests`, i % 9 ? "done" : "review", `feat/${40 + i}-part`, i % 4, "Done as asked."));

const idea = (card: number, title: string, body: string, made: number | null = null) => ({ card, title, body, made, dismissed: false });
const ideas = [
  idea(12, "Remember the last mode picked", "Players pick the same mode every time; keep it.\n\nSave it beside the sound settings and read it when the lobby opens."),
  idea(14, "A camera shake setting", "Some players get sick with the lean. Add a slider.", 31),
  idea(21, "Compress the trailer", "The trailer is 38 MB; a 2-pass encode gets it under 9. The landing page takes 6 s to start on 4G because of it."),
  idea(15, "A lint for overlapping props", "Nothing caught a cone inside a stand."),
];
if (shape === "big") for (let i = 0; i < 76; i++) ideas.push(idea(40 + (i % 54), `Tidy module ${i + 1} of the track editor`, "It repeats what the module beside it does. One helper would serve both."));
/** What the preview's suggestion buttons change. */
export const settleIdea = (index: number, change: { made?: number; dismissed?: boolean }) => (ideas[index] = { ...ideas[index]!, ...change });

/** The fixture's delivery: open until Conclude, in the preview. */
let concluded: number | null = null;
export const concludeFixture = (on: boolean) => (concluded = on ? now() : null);

/** The same report at each reading, as a real one keeps its id. */
const ended = now() - 3 * 3600;

export const reportFixture = () => {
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
    suggestions: ideas,
    digest: {
      headline: "Five of six cards landed: a simpler lobby, a camera that follows the drift, and a landing page that sells the trailer.",
      points: [
        "The lobby is one screen: pick the mode and the map, press Start.",
        "The kart camera leans into drifts and the hairpin's invisible wall is gone.",
        "The landing page opens on the trailer, and pricing reads on a phone.",
        "Audio input stayed blocked: the driver reports no inputs on this Mac.",
      ],
      picks: ["Compress the trailer", "Remember the last mode picked"],
      stale: shape === "stale",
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
