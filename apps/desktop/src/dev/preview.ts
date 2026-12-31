// Browser preview (vite dev without Tauri): answers the commands from a fixture made by
// `pit lanes --json` on a throwaway demo repo, so the UI can be designed and linted in a browser.
// Never part of a production build: api.ts only imports it under import.meta.env.DEV.
import cards from "./cards.json";
import runMeta from "./run-meta.json";
import runTimeline from "./run-timeline.json";
import yard from "./yard.json";
import { fakeShot, reportFixture, concludeFixture, settleIdea } from "./report";

/** Run all, as the daemon would tell it. */
let batch: { cards: number[]; into: string | null; [k: string]: unknown } | null = null;
const told: { seq: number; [k: string]: unknown }[] = [];

const repo = { path: "/Users/you/Projects/demo", name: "demo" };
// ?repos=many fills the switcher, to see it scroll and filter.
const fixtureRepos: { path: string; name: string; opened?: number; pinned?: boolean }[] = [
  { ...repo, opened: 100 },
  ...(new URLSearchParams(location.search).get("repos") === "many"
    ? ["amity", "plugin-workbench", "sartori-audio", "pitlane-site", "games-server", "audio-dsp", "notes", "dotfiles", "infra", "billing-service", "mobile-app", "design-tokens", "a-very-long-repository-name-that-goes-on"].map((name, i) => ({
        path: `/Users/you/Projects/group-${i % 3}/${name}`,
        name,
        opened: 90 - i,
      }))
    : []),
];

type Ev = Record<string, unknown>;
const pairs = (evs: unknown[]) => evs.map((e, i) => [i, e]);
const now = () => Math.floor(Date.now() / 1000);
const zero = { input: 0, output: 0, cache_read: 0, cache_write: 0 };
/** The real run's events, moved to another card's lane. */
const moved = (branch: string, dir: string) =>
  JSON.parse(JSON.stringify(runTimeline).replaceAll("feat/9-describe-the-demo-in-the-readme", branch).replaceAll("feat-9-describe-the-demo-in-the-readme", dir)) as Ev[];

// A live run made from the first steps of the real one, on card #3's lane.
const liveRun = () => ({ ...runMeta, id: "3-live", card: 3, card_title: "Strip scripts from SVG avatars", branch: "fix/avatar-svg",
  worktree: "/Users/you/.pitlane/wt/demo/fix-avatar-svg", state: "running", started_at: now() - 95, ended_at: null,
  effort: "high", cost_usd: null, duration_ms: null, turns: null, handoff: null, tokens: zero, denied: [], error: null,
  waiting: [{ id: "toolu_demo", tool: "Bash", detail: "npm test -- avatar", input: { command: "npm test -- avatar" },
    rule: "Bash(npm test:*)", asked_at: now() - 12 }] });
const liveTimeline = () =>
  pairs([...moved("fix/avatar-svg", "fix-avatar-svg").slice(0, 5),
    { kind: "approval", approval: liveRun().waiting[0] }]);

// A failed run: the agent was refused a command and stopped with an error.
const failedRun = () => ({ ...runMeta, id: "5-failed", card: 5, card_title: "Kart drift tier 3", branch: "feat/kart-drift",
  worktree: "/Users/you/.pitlane/wt/demo/feat-kart-drift", state: "failed", started_at: now() - 3600, ended_at: now() - 3540,
  cost_usd: 0.41, duration_ms: 60000, turns: 9, handoff: null, denied: ["Bash: npm test -- drift"],
  error: "The agent stopped with an error: tests could not run without npm test." });
const failedTimeline = () => {
  const evs = moved("feat/kart-drift", "feat-kart-drift").slice(0, 5);
  evs.push({ kind: "tool", id: "x1", name: "Bash", detail: "npm test -- drift" });
  evs.push({ kind: "tool-done", id: "x1", ok: false, detail: "This command requires approval" });
  evs.push({ kind: "finished", ok: false, cost_usd: 0.41, duration_ms: 60000, turns: 9, tokens: zero, handoff: null, denied: ["Bash: npm test -- drift"] });
  evs.push({ kind: "exited", code: 1, state: "failed" });
  return pairs(evs);
};

let nextTerm = 3;

// Performance: a 32 GB Mac with two cards working and one paused for the mode.
const GB = 1024 ** 3;
const perfCfg = { mode: "light", auto: true, away_minutes: 10, light_agents: 2, light_background: true };
// Presence: here, so card 3's agent waits on a question mid-run.
const presenceCfg = { mode: "here", auto: false, wait_minutes: 10, per_run: 3 };
const telegramState = { enabled: true, has_token: true, token_from_env: false, bot: "pitlane_demo_bot", paired: true, paired_as: "@you", online: true, error: null as string | null, pairing: null as string | null };
for (const q of (cards as { id: number; questions?: { run?: string; asked_at?: string }[] }[]).find((c) => c.id === 3)?.questions ?? []) {
  if (q.run) q.asked_at = new Date(Date.now() - 252_000).toISOString();
}
const perfHistory = () =>
  Array.from({ length: 180 }, (_, i) => {
    const w = Math.sin(i / 14) * 0.5 + 0.5;
    return { t: now() - (179 - i) * 2, cpu: 30 + w * 35 + (i % 7), mem_used: (19 + w * 4) * GB, agents_mem: (4 + w * 3) * GB, agents_cpu: 120 + w * 260 };
  });
const perfSnap = () => ({
  governed: true, mode: perfCfg.mode, config: perfCfg, allowed: perfCfg.mode === "full" ? 3 : perfCfg.light_agents, at: now(), cap: 2, max: 3, adaptive: true,
  idle_secs: 42, tight: false, critical: false, background: perfCfg.mode === "light", awake: perfCfg.mode === "full",
  system: { mem_total: 32 * GB, mem_used: 22.4 * GB, free_pct: 30, pressure: "normal", swap_used: 0.6 * GB, swap_total: 2 * GB, cpu: 46, cores: 12, p_cores: 8, load: 7.4 },
  temps: { cpu: 61.4, gpu: 48.2, battery: 31.5, thermal: "nominal" },
  agents: [
    { id: "3-live", card: 3, title: "Strip scripts from SVG avatars", kind: "run", repo: repo.path, branch: "fix/avatar-svg", model: "opus", started_at: now() - 900, pid: 4242,
      state: "background", paused_by: null, paused_since: null, mem: 3.1 * GB, cpu: 212, procs: 9,
      top: [{ name: "cargo", mem: 1.6 * GB, cpu: 180 }, { name: "claude", mem: 0.38 * GB, cpu: 3 }, { name: "node", mem: 0.31 * GB, cpu: 21 }, { name: "rustc", mem: 0.6 * GB, cpu: 8 }] },
    { id: "4-live", card: 4, title: "Invite limits per workspace", kind: "run", repo: repo.path, branch: "feat/invite-limits", model: "opus", started_at: now() - 600, pid: 4300,
      state: "background", paused_by: null, paused_since: null, mem: 1.2 * GB, cpu: 64, procs: 4,
      top: [{ name: "node", mem: 0.7 * GB, cpu: 60 }, { name: "claude", mem: 0.41 * GB, cpu: 4 }] },
    { id: "6-live", card: 6, title: "Kart drift tier 3", kind: "run", repo: repo.path, branch: "feat/kart-drift", model: "sonnet", started_at: now() - 300, pid: 4400,
      state: "paused", paused_by: "mode", paused_since: now() - 140, mem: 0.9 * GB, cpu: 0, procs: 3,
      top: [{ name: "claude", mem: 0.36 * GB, cpu: 0 }, { name: "npm", mem: 0.5 * GB, cpu: 0 }] },
    { id: "j-1", card: 2, title: "Cookie banner copy", kind: "judge", repo: repo.path, branch: "feat/cookie-copy", model: "sonnet", started_at: now() - 60, pid: 4500,
      state: "background", paused_by: null, paused_since: null, mem: 0.3 * GB, cpu: 2, procs: 1, top: [{ name: "claude", mem: 0.3 * GB, cpu: 2 }] },
  ],
  agents_mem: 5.5 * GB, agents_cpu: 278,
  others: [{ name: "Google Chrome", mem: 6.2 * GB, cpu: 38 }, { name: "Pitlane", mem: 1.4 * GB, cpu: 6 }, { name: "Figma", mem: 1.1 * GB, cpu: 4 },
    { name: "Slack", mem: 0.8 * GB, cpu: 1 }, { name: "WindowServer", mem: 0.6 * GB, cpu: 12 }, { name: "Finder", mem: 0.2 * GB, cpu: 0 }],
  history: perfHistory(),
  events: [
    { t: now() - 140, kind: "paused_mode", card: 6, title: "Kart drift tier 3", n: 2 },
    { t: now() - 700, kind: "back" },
    { t: now() - 3600, kind: "resumed", card: 4, title: "Invite limits per workspace", n: 95 },
    { t: now() - 3700, kind: "paused_memory", card: 4, title: "Invite limits per workspace", n: 9 },
    { t: now() - 7200, kind: "away", n: 10 },
  ],
});

/** A run at work that says how far it is. */
const kartRun = () => ({
  ...liveRun(), id: "5-live-1", card: 5, card_title: "Kart drift tier 3", branch: "feat/kart-drift", agent: "codex", model: "gpt-6.3-astra", waiting: [], started_at: now() - 610,
  progress: { percent: 38, left: 560, at: now() - 60, doing: "Writing the tests", told: true },
});

/** A picture for the fixtures, drawn here. */
function drawn(name: string): string {
  const c = Object.assign(document.createElement("canvas"), { width: 320, height: 200 });
  const g = c.getContext("2d")!;
  g.fillStyle = "#20242b";
  g.fillRect(0, 0, 320, 200);
  g.fillStyle = "#c6ff00";
  g.fillRect(24, 24, name.includes("before") ? 120 : 272, 60);
  g.fillStyle = "#e8e8e8";
  g.font = "20px sans-serif";
  g.fillText(name, 24, 150);
  return c.toDataURL("image/png");
}
/** The same in the text, as iTerm2's protocol sends it. */
const inline = (url: string) => {
  const data = url.split(",")[1]!;
  return `\x1b]1337;File=inline=1;size=${atob(data).length};width=24:${data}\x07`;
};

export async function preview<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  await new Promise((r) => setTimeout(r, 250));
  switch (cmd) {
    case "perf":
      return perfSnap() as T;
    case "perf_set":
      Object.assign(perfCfg, (args?.config ?? {}) as object);
      if (args?.config && "mode" in (args.config as object) && !("auto" in (args.config as object))) perfCfg.auto = false;
      return { config: perfCfg } as T;
    case "perf_hold":
      return { changed: true } as T;
    case "telegram":
      return { ...telegramState } as T;
    case "telegram_set": {
      const c = (args?.config ?? {}) as { enabled?: boolean; token?: string; unpair?: boolean };
      if (c.enabled !== undefined) telegramState.enabled = c.enabled;
      if (c.token !== undefined) Object.assign(telegramState, { has_token: !!c.token, paired: false, paired_as: null });
      if (c.unpair) Object.assign(telegramState, { paired: false, paired_as: null });
      return { ...telegramState } as T;
    }
    case "telegram_pair":
      telegramState.enabled = true;
      return { code: "482913", bot: "pitlane_demo_bot", link: "https://t.me/pitlane_demo_bot?start=482913", minutes: 10 } as T;
    case "presence":
      return { config: presenceCfg, mode: presenceCfg.mode, away_minutes: perfCfg.away_minutes } as T;
    case "presence_set":
      Object.assign(presenceCfg, (args?.config ?? {}) as object);
      if (args?.config && "mode" in (args.config as object) && !("auto" in (args.config as object))) presenceCfg.auto = false;
      return { config: presenceCfg, mode: presenceCfg.mode, away_minutes: perfCfg.away_minutes } as T;
    case "settings":
      return { repos: fixtureRepos, last: repo.path } as T;
    case "pin_repo": {
      const r = fixtureRepos.find((x) => x.path === args?.path);
      if (r) r.pinned = !!args?.pinned;
      return { repos: [...fixtureRepos], last: repo.path } as T;
    }
    case "select_repo":
      return undefined as T;
    case "yard": {
      // ?state=loading|empty|error previews the other three states of the screen.
      const state = new URLSearchParams(location.search).get("state");
      if (state === "loading") return new Promise<T>(() => {});
      if (state === "error") throw "Could not fetch origin: ssh: connect to host github.com port 22: Network is unreachable";
      if (state === "empty") return { ...yard, fetched: true, lanes: [], only_in_integration: [] } as T;
      return { ...yard, fetched: true } as T;
    }
    case "runs_list": {
      if (new URLSearchParams(location.search).get("state") === "empty") return [] as T;
      return [liveRun(), kartRun(), failedRun(), { ...runMeta, round: 0, verdict: "changes", proofs_ok: false }] as T;
    }
    case "sessions_list": {
      if (new URLSearchParams(location.search).get("state") === "empty") return [] as T;
      const now = Math.floor(Date.now() / 1000);
      const live = liveRun();
      return [
        { ...live, id: "7-analysis-1", kind: "analysis", card: 7, card_title: "Rate-limit the invite endpoint", state: "running", started_at: now - 40, model: "sonnet", cost_usd: 0.03 },
        { ...live, id: "8-analysis-1", kind: "analysis", card: 8, card_title: "Avatar upload refuses SVG", state: "running", started_at: now - 35, model: "sonnet", waiting: [] },
        { ...live, started_at: now - 90 },
        kartRun(),
        // A delivery being concluded: Pitlane's steps, with the gate's Claude Code session under it.
        { ...live, id: "0-conclude-1", kind: "conclude", card: 0, card_title: "feat/29-11 → dev, main", agent: "pitlane", state: "running", started_at: now - 1500, pid: null, model: null, cost_usd: null, account: "", delivery: "d-1", waiting: [] },
        { ...live, id: "0-finish-1", kind: "finish", card: 0, card_title: "Before concluding", parent: "0-conclude-1", state: "running", started_at: now - 1490, model: "opus", waiting: [] },
      ] as T;
    }
    case "run_timeline":
      if (String(args?.run ?? "").includes("conclude"))
        return pairs([
          { kind: "step", id: "s0", what: "merge", branch: "feat/46-siege", to: "feat/29-11" },
          { kind: "step-done", id: "s0", state: "ok" },
          { kind: "step", id: "s1", what: "merge", branch: "feat/47-bots", to: "feat/29-11" },
          { kind: "step-done", id: "s1", state: "conflict", detail: "src/bots/tier.ts" },
          { kind: "step", id: "s2", what: "check", branch: "feat/29-11", to: "dev" },
          { kind: "step-done", id: "s2", state: "ok" },
          { kind: "step", id: "s3", what: "gate", branch: "feat/29-11", session: "0-finish-1" },
        ]) as T;
      if (String(args?.run ?? "").includes("analysis"))
        return pairs([
          { kind: "started", model: "sonnet", session: "s" },
          { kind: "text", text: "Reading the card and the invite routes. The limit lives in `src/invites/limit.ts`; **two** callers skip it:\n\n- `sendInvite` in the API\n- the resend job" },
          { kind: "tool", id: "a1", name: "Grep", detail: "rateLimit" },
          { kind: "tool-done", id: "a1", ok: true, detail: "src/invites/limit.ts", lines: 3 },
          { kind: "tool", id: "r1", name: "Read", detail: "src/invites/limit.ts" },
          { kind: "tool-done", id: "r1", ok: true, detail: "export const LIMIT = 10;", lines: 48 },
          { kind: "tool", id: "e1", name: "Edit", detail: "src/invites/limit.ts", change: { old: "export const LIMIT = 10;", new: "export const LIMIT = 10;\nexport const WINDOW_MS = 60_000;", cut: 0 } },
          { kind: "tool-done", id: "e1", ok: true, detail: "The file src/invites/limit.ts has been updated." },
          { kind: "tool", id: "b1", name: "Bash", detail: "npm test -- invites" },
          { kind: "tool-done", id: "b1", ok: false, detail: "FAIL src/invites/limit.test.ts", lines: 12 },
          { kind: "tool", id: "task1", name: "Task", detail: "Find every caller of sendInvite" },
          { kind: "tool", id: "s1", name: "Grep", detail: "sendInvite(", parent: "task1" },
          { kind: "text", text: "Found two callers.", parent: "task1" },
          { kind: "said", text: "Make sure it also covers resend." },
        ]) as T;
      return (location.hash.includes("3-live") ? liveTimeline() : location.hash.includes("5-failed") ? failedTimeline() : pairs(runTimeline)) as T;
    case "mcp_connected":
      return (location.search.includes("mcp=no") ? false : true) as T;
    case "run_follow":
      return undefined as T;
    case "accounts_list":
      return {
        accounts: [
          { id: "default", kind: "subscription", status: { logged_in: true, method: "claude.ai", email: "you@example.com", plan: "max_20x", plan_name: "Ultra", org: "Your organization", login_expires_at: new Date(Date.now() + 26 * 864e5).toISOString(), problem: null },
            usage: { five_hour: null, seven_day: 27 }, here: true, live: true,
            windows: [
              { window: "weekly_all", used: 27, resets_at: now() + 3 * 86400 + 5000 },
              { window: "weekly_scoped", model: "Fable", used: 41, resets_at: now() + 3 * 86400 + 5000 },
            ],
            overage: { status: "rejected", reason: "org_level_disabled", using: false, at: now() - 300 } },
          { id: "work", kind: "team", status: { logged_in: false, method: null, email: null, problem: null }, usage: null, here: false },
          { id: "anthropic-api", kind: "api-key", status: { logged_in: true, method: "api key helper", email: null, problem: null }, usage: null, here: false },
        ],
        route: ["opus@repo", "sonnet@repo", "opus@anthropic-api"],
        five_hour_at: 90,
        seven_day_at: 95,
        file: "/Users/you/.pitlane/routing.toml",
      } as T;
    case "run_verification":
      return {
        run: runMeta.id,
        no_commands: false,
        max_rounds: 3,
        started_at: now() - 600,
        ended_at: now() - 560,
        proofs: [
          { command: "test -f README.md", ok: true, code: 0, duration_ms: 12, tail: "" },
          { command: "npm run lint", ok: false, code: 1, duration_ms: 2140,
            tail: "README.md:1:1  MD041  First line in a file should be a top-level heading\n✖ 1 problem (1 error, 0 warnings)" },
        ],
        judge: {
          model: "sonnet", cost_usd: 0.04, duration_ms: 18000, error: null,
          judgement: {
            verdict: "changes",
            summary: "The sentence is right, but the README lost its heading, which the lint rule in this repo requires.",
            findings: [
              { file: "README.md", line: 1, severity: "major", text: "The first line is no longer a top-level heading; keep `# demo` and put the sentence under it." },
              { file: "README.md", line: 1, severity: "nit", text: "End the sentence without the trailing space." },
              { file: "src/kart/drift.ts", line: 15, severity: "minor", text: "Tier 3 drifts 20% further, but the spec does not say whether tier 4 should too.", kind: "decide",
                question: "Should tier 4 drift further than tier 3?", options: ["Same as tier 3", "10% more than tier 3"], recommended: 0 },
            ],
          },
          decisions: [{ question: "Should tier 4 drift further than tier 3?", answer: "Same as tier 3", auto: true }],
        },
      } as T;
    case "lane_diff":
      return {
        base: "8e924ea0", head: "951104d0",
        files: [
          { path: "README.md", added: 1, removed: 1 },
          { path: "src/kart/drift.ts", added: 6, removed: 3 },
          { path: "src/kart/drift.test.ts", added: 4, removed: 0 },
          { path: "src/lobby/old-timer.ts", added: 0, removed: 3 },
        ],
        patch: [
          "diff --git a/README.md b/README.md\nindex 1b5a4e9..3c1f0a2 100644\n--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-demo\n+This is a demo repository for Pitlane.",
          "diff --git a/src/kart/drift.ts b/src/kart/drift.ts\nindex 1..2 100644\n--- a/src/kart/drift.ts\n+++ b/src/kart/drift.ts\n@@ -10,8 +10,11 @@ export function drift(k: Kart) {\n   const speed = k.speed;\n-  const grip = 0.8;\n-  const angle = k.angle * grip;\n-  return angle;\n+  const grip = surfaceGrip(k.surface);\n+  const angle = k.angle * grip;\n+  if (k.tier >= 3) {\n+    return angle * 1.2;\n+  }\n+  return angle;\n }\n \n export const DRIFT_TIERS = 3;",
          "diff --git a/src/kart/drift.test.ts b/src/kart/drift.test.ts\nnew file mode 100644\nindex 0000000..3\n--- /dev/null\n+++ b/src/kart/drift.test.ts\n@@ -0,0 +1,4 @@\n+import { drift } from './drift';\n+test('tier 3 drifts further', () => {\n+  expect(drift(kart(3))).toBeGreaterThan(drift(kart(2)));\n+});",
          "diff --git a/src/lobby/old-timer.ts b/src/lobby/old-timer.ts\ndeleted file mode 100644\nindex 4..0000000\n--- a/src/lobby/old-timer.ts\n+++ /dev/null\n@@ -1,3 +0,0 @@\n-export function timer() {\n-  return 0;\n-}",
        ].join("\n") + "\n",
        truncated: false,
      } as T;
    case "plan":
      return {
        footprints: [],
        clashes: [{ card: 6, with_card: 7, with_lane: null, files: ["src/invites/index.ts"] }],
        batches: [[6], [7]],
        waits: [],
      } as T;
    case "lane_drop_hunk":
      return "a1b2c3d4" as T;
    case "files_list":
      return ["README.md", "package.json", "src/app.ts", "src/kart/drift.ts", "src/kart/drift.test.ts", "src/kart/physics.ts", "src/lobby/timer.ts", "src/ui/avatar.tsx"] as T;
    case "prefs_set":
    case "reveal":
    case "flow_set":
      return null as T;
    case "pitlane_home":
      return "/Users/you/.pitlane" as T;
    case "remove_repo": {
      const i = fixtureRepos.findIndex((x) => x.path === args?.path);
      if (i >= 0) fixtureRepos.splice(i, 1);
      return { repos: [...fixtureRepos], last: fixtureRepos[0]?.path ?? null } as T;
    }
    case "flow_get":
      return {
        exists: true,
        path: "/Users/you/Projects/demo/.pitlane/flow.toml",
        branches: ["main", "dev", "pre-prod"],
        flow: {
          flow: { base: "main", integration: ["dev"], production: "main", remote: "origin", naming: ["feat/*", "fix/*", "chore/*"], stale_days: 14 },
          run: { allow: [], max_turns: 40, agent: "claude", model: "opus", effort: null, branch_prefix: "feat/", brief: true, browser: false, sandbox: true },
          verify: { commands: ["npm test", "npm run lint"], judge: true, judge_model: "sonnet", max_rounds: 3 },
        },
      } as T;
    case "vscode_show":
      return true as T;
    case "vscode_theme":
    case "vscode_prewarm":
    case "vscode_places":
    case "vscode_hide":
    case "vscode_open":
      return null as T;
    case "pictures":
      return ["/tmp/before.png", "/tmp/after.png"].filter((p) => (args as { text: string }).text.includes(p)).map((path) => ({ path, at: Date.now() })) as T;
    case "picture":
      return drawn((args as { path: string }).path) as T;
    case "term_list":
      return [
        { id: 1, cwd: "/Users/you/demo", label: "demo", exited: null, opened: Date.now() - 6e5 },
        { id: 2, cwd: "/Users/you/.pitlane/wt/demo/fix-avatar-svg", label: "fix/avatar-svg", exited: null, opened: Date.now() - 6e5 },
      ] as T;
    case "term_buffer":
      // The lane's terminal: one command marked as a block (OSC 133) that failed.
      if ((args as { id?: number }).id === 2)
        return { seq: 0, text: "  \x1b[32mVITE\x1b[0m v7.3.8  ready in 412 ms\r\n  ➜  Local:   \x1b[36mhttp://localhost:5173/\x1b[0m\r\n\r\n\x1b]133;A\x07\x1b[38;5;244m~/…/fix-avatar-svg\x1b[0m fix/avatar-svg \x1b[38;5;214m❯\x1b[0m \x1b]133;B\x07npm test -- avatar\r\n\x1b]633;E;npm test -- avatar\x07\x1b]133;C\x07\r\n > demo@0.1.0 test\r\n > vitest run avatar\r\n\r\n \x1b[31m×\x1b[0m src/avatar/svg.test.ts > strips <script> from an SVG\r\n   AssertionError: expected '<svg><script>' not to contain '<script>'\r\n\r\n Test Files  \x1b[31m1 failed\x1b[0m (1)\r\n Screenshots: /tmp/before.png and /tmp/after.png\r\n\x1b]133;D;1\x07\x1b]133;A\x07\x1b[38;5;244m~/…/fix-avatar-svg\x1b[0m fix/avatar-svg \x1b[38;5;214m❯\x1b[0m \x1b]133;B\x07" } as T;
      return { seq: 0, text: "\x1b[38;5;244m~/demo\x1b[0m main \x1b[38;5;214m❯\x1b[0m git status --short\r\n M src/kart/drift.ts\r\n?? notes.md\r\n\x1b[38;5;244m~/demo\x1b[0m main \x1b[38;5;214m❯\x1b[0m imgcat kart.png\r\n" + inline(drawn("kart.png")) + "\r\n\x1b[38;5;244m~/demo\x1b[0m main \x1b[38;5;214m❯\x1b[0m npm test\r\n\r\n> demo@0.1.0 test\r\n> vitest run\r\n\r\n \x1b[32m✓\x1b[0m src/kart/drift.test.ts (4 tests) 12ms\r\n\r\n Test Files  \x1b[32m1 passed\x1b[0m (1)\r\n      Tests  \x1b[32m4 passed\x1b[0m (4)\r\n\r\n\x1b[38;5;244m~/demo\x1b[0m main \x1b[38;5;214m❯\x1b[0m " } as T;
    case "card_add":
      return { ...structuredClone(cards[0]), id: 10, title: (args as { title: string }).title, state: "inbox", questions: [], lane: undefined } as T;
    case "term_open":
      return { id: nextTerm++, cwd: (args as { cwd: string }).cwd, label: (args as { label: string }).label, exited: null, opened: Date.now() } as T;
    case "term_write":
    case "term_resize":
    case "term_close":
      return null as T;
    case "queue_list":
      return [
        { id: "q1", repo: "/demo", branch: "feat/billing-retry", target: "main", state: "shipping", queued_at: now() - 40, finished_at: null, merge_sha: null, conflicts: [], error: null, card: null },
        { id: "q2", repo: "/demo", branch: "fix/avatar-svg", target: "dev", state: "queued", queued_at: now() - 20, finished_at: null, merge_sha: null, conflicts: [], error: null, card: null },
        { id: "q3", repo: "/demo", branch: "feat/kart-drift", target: "dev", state: "conflict", queued_at: now() - 900, finished_at: now() - 860, merge_sha: null, conflicts: ["src/kart/physics.ts"], error: null, card: null },
      ] as T;
    case "queue_add":
    case "queue_remove":
      return null as T;
    case "usage":
      return {
        reading: false,
        sources: [
          { provider: "claude", account: "default", plan: "Ultra", models: ["Opus", "Sonnet", "Haiku", "Fable"].map((name) => ({ id: name.toLowerCase(), name, efforts: ["low", "medium", "high", "xhigh", "max"] })), at: now() - 70, standing: "ok", extra: false, meters: [
            { window: "5h", used: 38, resets_at: now() + 2 * 3600 + 900 }, { window: "week", used: 27, resets_at: now() + 3 * 86400 }, { window: "week", group: "Fable", used: 84, resets_at: now() + 3 * 86400 }] },
          { provider: "codex", account: "default", plan: "pro", models: [{ id: "gpt-6.3-astra", name: "GPT-6.3 Astra", efforts: ["low", "medium", "high", "xhigh"] }, { id: "gpt-6.3-mini", name: "GPT-6.3 Mini", efforts: ["low", "medium"] }], at: now() - 70, standing: "ok", meters: [{ window: "5h", used: 12, resets_at: now() + 4 * 3600 }, { window: "week", used: 14, resets_at: now() + 5 * 86400 }], resets: { left: 2, each: [{ title: "Weekly limit reset", about: "Fills your weekly limit again.", given_at: now() - 4 * 86400, expires_at: now() + 9 * 86400 }] } },
          { provider: "antigravity", account: "default", models: [{ id: "gemini-4-hydrogen", name: "Gemini Hydrogen", efforts: ["low", "medium", "high"] }, { id: "gemini-pro-orchestrator", name: "Orchestrator", efforts: [] }], at: now() - 68, standing: "ok", meters: [
            { window: "5h", group: "Gemini Models", used: 0, resets_at: now() + 4 * 3600 }, { window: "week", group: "Gemini Models", used: 1, resets_at: now() + 5 * 86400 },
            { window: "5h", group: "Claude and GPT models", used: 0, resets_at: 0 }, { window: "week", group: "Claude and GPT models", used: 0, resets_at: 0 }] },
        ],
      } as T;
    case "quota":
      return {
        account: "default",
        five_hour_at: 90,
        seven_day_at: 95,
        events: [
          { kind: "quota", window: "five_hour", used: 0.14, resets_at: Math.floor(Date.now() / 1000) + 3 * 3600 },
          { kind: "quota", window: "seven_day", used: 0.27, resets_at: Math.floor(Date.now() / 1000) + 4 * 86400 },
        ],
      } as T;
    case "cards_list":
      return { cards: new URLSearchParams(location.search).get("state") === "empty" ? [] : structuredClone(cards).sort((a, b) => ((a as { rank?: number }).rank ?? a.id) - ((b as { rank?: number }).rank ?? b.id)), problems: [] } as T;
    case "pace":
      return 1500 as T;
    case "card_engine": {
      const { id, engine } = args as { id: number; engine: unknown };
      const c = cards.find((x) => x.id === id) as { engine?: unknown } | undefined;
      if (c) c.engine = engine ?? undefined;
      return structuredClone(c) as T;
    }
    case "card_reorder": {
      const ids = (args as { ids: number[] }).ids;
      ids.forEach((id, i) => {
        const c = cards.find((x) => x.id === id) as { rank?: number } | undefined;
        if (c) c.rank = i + 1;
      });
      return null as T;
    }
    case "card_move": {
      // The daemon's rules, roughly: enough to drag and Move to… in the preview.
      const a = args as { id: number; to: "backlog" | "queue" | "hold"; reason: string | null };
      const c = cards.find((x) => x.id === a.id) as unknown as { state: string; held?: string; lane?: string };
      if (c.state === "verifying") throw new Error(`card #${a.id} is being checked; wait for its checks to end`);
      if (a.to === "queue" && (c.state === "review" || c.state === "done" || c.state === "in-dev")) throw new Error(`card #${a.id} cannot go to the queue from ${c.state}`);
      if (a.to === "hold") (c.state = c.state === "queued" ? "ready" : c.state), (c.held = a.reason ?? "");
      else {
        delete c.held;
        c.state = a.to === "queue" ? "queued" : c.state === "inbox" ? "inbox" : "ready";
      }
      return c as T;
    }
    case "card_note": {
      const a = args as { id: number; text: string };
      const c = cards.find((x) => x.id === a.id) as unknown as { notes?: { at: string; by: string; text: string }[] };
      (c.notes ??= []).push({ at: new Date().toISOString(), by: "you", text: a.text });
      return c as T;
    }
    case "card_answer":
    case "card_reanswer": {
      const a = args as { id: number; question: number; answer: string };
      const c = cards.find((x) => x.id === a.id) as unknown as { questions: { id: number; options?: string[]; answer?: string; decision?: string }[] };
      const q = c.questions.find((x) => x.id === a.question)!;
      const n = Number(a.answer);
      q.answer = q.options?.[n - 1] && String(n) === a.answer ? q.options[n - 1] : a.answer;
      q.decision ??= `D-${String(20 + a.question).padStart(2, "0")}`;
      return { decision: q.decision, card: c } as T;
    }
    // Claude answers a question's conversation after a while, with a third way among the options.
    case "card_talk": {
      const a = args as { id: number; question: number; message: string | null };
      const c = cards.find((x) => x.id === a.id) as unknown as {
        questions: { id: number; options?: string[]; recommended?: number; talk?: { at: string; by: string; text: string; options?: string[]; recommended?: number }[] }[];
      };
      const q = c.questions.find((x) => x.id === a.question)!;
      if (a.message) (q.talk ??= []).push({ at: new Date().toISOString(), by: "you", text: a.message });
      await new Promise((r) => setTimeout(r, 2500));
      const options = [...(q.options ?? []).slice(0, 2), "Per account, with a higher limit for workspace admins"];
      q.options = options;
      q.recommended = options.length - 1;
      (q.talk ??= []).push({
        at: new Date().toISOString(),
        by: "claude",
        text: "Good point. `src/invites/limit.ts` already knows the inviter's role, so a separate admin limit is one branch in `allowed()`, no schema change. I would go that way now: admins invite in bursts at onboarding, and a flat limit would block exactly them.",
        options,
        recommended: options.length - 1,
      });
      return { card: c } as T;
    }
    case "card_talk_stop":
      return 1 as T;
    case "cards_analyze":
      await new Promise((r) => setTimeout(r, 1200));
      return { analyzed: (args as { ids: number[] }).ids.map((card) => ({ card, questions: 0, notes: 1 })) } as T;
    case "reports_list":
      return [...reportFixture(), ...reportFixture().map((r) => ({
        ...r, id: "sent-1", into: "feat/invites", cards: r.cards.slice(0, 3), suggestions: [], ended_at: now() - 7200,
        delivery: { ...r.delivery, report: "sent-1", branch: "feat/invites", closed_at: now() - 7200, shipped: null },
        finish: { run: null, ok: true, summary: "Merged three lanes into main.", cost_usd: 0.2, before: "", shipped: ["dev", "main"] },
      }))] as T;
    case "delivery_pending":
      await new Promise((r) => setTimeout(r, 400));
      return {
        branch: "feat/sprint-24",
        lanes: [
          { branch: "pit/12-quota-bar", card: 12, title: "Quota bar in the title bar" },
          { branch: "pit/15-lane-colors", card: 15, title: "Lane colors follow the stage" },
        ],
        to: (args as { targets: string[] }).targets,
        repos: [
          { name: "demo", root: "/Users/you/Projects/demo", exists: true, lanes: [{ branch: "pit/12-quota-bar", card: 12 }], to: (args as { targets: string[] }).targets },
          { name: "demo-games", root: "/Users/you/Projects/demo-games", exists: true, lanes: [], to: (args as { targets: string[] }).targets },
          { name: "demo-art", root: "/Users/you/Projects/demo-art", exists: true, lanes: [], to: [] },
        ],
      } as T;
    case "delivery_track":
      await new Promise((r) => setTimeout(r, 200));
      return {
        id: (args as { id: string }).id,
        branch: "feat/sprint-24",
        stages: ["dev", "main"],
        sent: [{ to: "dev", at: Math.floor(Date.now() / 1000) - 5400 }],
        repos: [
          { name: "demo", root: "/Users/you/Projects/demo", exists: true, ahead: 0, lanes: 0, missing: [["dev", 0], ["main", 0]] },
          { name: "demo-games", root: "/Users/you/Projects/demo-games", exists: true, ahead: 9, lanes: 1, missing: [["dev", 2], ["main", 9]] },
          { name: "demo-art", root: "/Users/you/Projects/demo-art", exists: true, ahead: 0, lanes: 0, missing: [["dev", 0], ["main", 0]] },
        ],
      } as T;
    case "project_graph": {
      await new Promise((r) => setTimeout(r, 300));
      const at = (o: Partial<Record<string, unknown>>) => ({ ahead: 0, in_integration: false, stages: [], in_production: false, local: true, remote: true, unpushed: 0, worktree: true, dirty: 0, idle_days: 1, status: "in-progress", ...o });
      const now = Math.floor(Date.now() / 1000);
      return {
        production: "main",
        stages: ["dev"],
        repos: ["demo", "demo-games", "demo-art"],
        deliveries: [
          {
            id: "1",
            open: true,
            created_at: now - 86400,
            closed_at: null,
            sent: [{ to: "dev", at: now - 5400 }],
            node: { name: "feat/sprint-24", at: [at({ ahead: 0, status: "new" }), at({ ahead: 9, in_integration: false }), at({ ahead: 0, status: "new" })] },
            lanes: [
              { card: 46, title: "Breach Strike: Elo training with 5E demos", node: { name: "feat/46-breach-strike", at: [null, at({ ahead: 8 }), null] }, joined: [false, true, false] },
              { card: 47, title: "Siege Protocol: bots by tier", node: { name: "feat/47-siege-protocol", at: [at({ status: "new" }), at({ ahead: 4 }), null] }, joined: [true, false, false] },
            ],
          },
          {
            id: "0",
            open: false,
            created_at: now - 9 * 86400,
            closed_at: now - 3 * 86400,
            sent: [],
            node: { name: "feat/21-11-2026", at: [null, null, null] },
            lanes: [],
          },
        ],
        loose: [
          { name: "fix/lobby-crash", at: [at({ ahead: 2, idle_days: 3 }), null, null] },
          { name: "chore/old-assets", at: [null, null, at({ ahead: 0, in_production: true, status: "can-delete", idle_days: 20 })] },
        ],
        problems: [],
      } as T;
    }
    case "delivery_close": {
      const a = args as { merge: boolean; before: string; instructions: string };
      await new Promise((r) => setTimeout(r, a.merge || a.before.trim() || a.instructions.trim() ? 2500 : 300));
      concludeFixture(true);
      return reportFixture()[0] as T;
    }
    case "delivery_reopen":
      concludeFixture(false);
      return reportFixture()[0] as T;
    case "batches":
      return { batches: batch ? [batch] : [], told: told.filter((x) => x.seq > (args as { from: number }).from), seq: told.length } as T;
    case "batch": {
      const a = (args as { act: { do: string; cards?: number[]; into?: string | null } }).act;
      const say = (x: object) => told.push({ seq: told.length + 1, at: now(), repo: "/Users/you/Projects/demo", name: "demo", ...x });
      if (a.do === "start") {
        batch = { repo: "/Users/you/Projects/demo", name: "demo", since: now(), into: a.into ?? null, direct: false, delivery: null, cards: a.cards ?? [], joining: [], share: 7, total: 7, needs_key: null };
        say({ kind: "started", cards: (a.cards ?? []).slice(0, 2), left: Math.max(0, (a.cards ?? []).length - 2) });
      } else if (batch) {
        if (a.do === "finish") say({ kind: "done", cards: batch.cards.length, into: batch.into, all: 6, cost_usd: 23.84, error: null });
        batch = null;
      }
      return { batches: batch ? [batch] : [], told: [], seq: told.length } as T;
    }
    case "run_shots":
      return [((args as { runs: string[] }).runs[0] ?? "run"), ["01-home.png", "02-settings.png", "03-detail.png"]] as T;
    case "run_shot": {
      const { run, file } = args as { run: string; file: string };
      return fakeShot(run, file) as T;
    }
    case "report_suggest_card": {
      const { index } = args as { index: number };
      await new Promise((r) => setTimeout(r, 400));
      settleIdea(index, { made: 31 + index });
      return { id: 31 + index } as T;
    }
    case "report_dismiss": {
      const { index, on } = args as { index: number; on: boolean };
      settleIdea(index, { dismissed: on });
      return undefined as T;
    }
    case "report_digest":
      await new Promise((r) => setTimeout(r, 1500));
      return reportFixture()[0] as T;
    case "save_image": {
      // The PDF opens in a tab instead of the save panel.
      const { data } = args as { data: string };
      const w = window.open();
      w?.document.write(`<iframe src="${data}" style="border:0;position:fixed;inset:0;width:100%;height:100%"></iframe>`);
      (window as unknown as { __lastPdf?: string }).__lastPdf = data;
      return true as T;
    }
    default:
      throw `Preview mode: "${cmd}" runs only in the desktop app.`;
  }
}
