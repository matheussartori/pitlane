// Mirrors the serde shapes of pit-core and the Tauri commands in src-tauri/src/lib.rs.
import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** Tauri in the app; in a plain browser during development, the preview fixture. */
async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (inTauri) return tauriInvoke<T>(cmd, args);
  if (import.meta.env.DEV) return (await import("./dev/preview")).preview<T>(cmd, args);
  throw "Pitlane runs inside its desktop app.";
}

type Landed = "ancestor" | "patch-id" | "merge-tree" | "pull-request";
type Status =
  | "contaminated"
  | "can-delete"
  | "shipped-dirty"
  | "shipped"
  | "needs-production"
  | "in-progress"
  | "new"
  | "stale";

interface LaneWorktree {
  path: string;
  dirty: number;
  is_main: boolean;
  is_current: boolean;
}

type Sync =
  | { kind: "local-only" }
  | { kind: "gone" }
  | { kind: "synced" }
  | { kind: "ahead"; ahead: number }
  | { kind: "behind"; behind: number }
  | { kind: "diverged"; ahead: number; behind: number }
  | { kind: "remote-only" };

export interface Lane {
  number: number;
  branch: string;
  sha: string;
  subject: string;
  local: boolean;
  remote_sha: string | null;
  sync: Sync;
  last_push: number | null;
  upstream: string | null;
  upstream_gone: boolean;
  tracks_other: string | null;
  unpushed: number;
  ahead: number;
  worktree: LaneWorktree | null;
  /** In every stage before production. */
  in_integration: Landed | null;
  /** The stages before production it is in, and how. */
  in_stages: { name: string; landed: Landed }[];
  in_production: Landed | null;
  integration_commits: string[];
  idle_days: number;
  status: Status;
}

interface Commit {
  sha: string;
  short: string;
  subject: string;
  author: string;
  days_ago: number;
}

export interface Yard {
  repo: string;
  production: string;
  /** The first stage before production, if any. */
  integration: string | null;
  /** Every stage before production, in order (dev, pre-prod); none: work goes straight to production. */
  stages: string[];
  fetched: boolean;
  github: boolean;
  lanes: Lane[];
  /** The branch the repository's own checkout has out. */
  head?: string | null;
  only_in_integration: Commit[];
}

export interface ShipPlan {
  branch: string;
  sha: string;
  target: string;
  target_sha: string;
  already: Landed | null;
  tree: string | null;
  conflicts: string[];
  check: [string, string] | null;
  dirty: number;
  remote_behind: number;
  remote_ahead: number;
}

interface CleanItem {
  branch: string;
  sha: string;
  local: boolean;
  how: Landed | null;
  worktree: string | null;
  remote_sha: string | null;
  delete_remote: boolean;
}

export interface CleanPlan {
  items: CleanItem[];
  skipped: { branch: string; reason: string }[];
}

interface CleanOutcome {
  branch: string;
  error: string | null;
}

interface UndoReport {
  branch: string;
  sha: string;
  local_restored: boolean;
  remote_restored: boolean;
  worktree: string | null;
}

interface NewReport {
  branch: string;
  path: string;
  base: string;
  base_sha: string;
  copied: string[];
  missing: string[];
  cloned: string[];
  setup_ok: boolean | null;
}

export type CardState = "inbox" | "ready" | "queued" | "running" | "verifying" | "review" | "in-dev" | "done" | "blocked";
/** Where a person can move a card: the Backlog, Run all's queue, or held in the Backlog. */
export type MoveTo = "backlog" | "queue" | "hold";

interface Question {
  id: number;
  text: string;
  options?: string[];
  recommended?: number;
  /** What it is about and what each option changes, so it can be answered without the card. */
  context?: string;
  /** Images to look at to answer, by file name (`questionImage`). */
  images?: string[];
  answer?: string;
  answered_at?: string;
  decision?: string;
  /** The run that asked it while working (Presence: Here). */
  run?: string;
  /** When the run asked it. */
  asked_at?: string;
  /** Answered with the agent's recommendation because nobody was there (Presence: Away, or no answer in time). */
  auto?: boolean;
  /** What the answer also sets on the card: "rounds", the rounds of fixes each of its runs may take. */
  sets?: string;
  /** Talking it over with Claude; Claude's turns carry the options it offers from then on. */
  talk?: Turn[];
}

export interface Turn {
  at: string;
  /** "you" or "claude". */
  by: string;
  text: string;
  options?: string[];
  recommended?: number;
}

interface CardNote {
  at: string;
  /** "claude", "judge" or "you". */
  by: string;
  text: string;
  /** Images that came with it (`noteImage`); Claude gets them as context. */
  images?: string[];
}

/** Why a card is blocked: what would free it. */
export type BlockReason = "questions" | "check" | "stuck" | "failed" | "no-route" | "api-key" | "conflict" | "checks" | "other";
interface Block {
  reason: BlockReason;
  detail?: string;
  since: string;
  run?: string;
  /** Pitlane is reading the card again (your answers, or what stopped the agent). */
  checking?: string;
  /** When Pitlane tries it again by itself (Unix seconds). */
  retry_at?: number;
}

/** Who works a card: the AI, its model and how hard it thinks. What is left out is the CLI's default. */
export interface Engine {
  agent: "claude" | "codex" | "antigravity";
  model?: string | null;
  effort?: string | null;
}

export interface Card {
  id: number;
  title: string;
  state: CardState;
  lane?: string;
  tags?: string[];
  rank?: number;
  analyzed?: string;
  /** Where its work lands (Run all's Into); equal to lane when worked directly there. */
  target?: string;
  /** Cards that must land first (from the analysis). */
  after?: number[];
  /** Shared parts of the code it changes; cards sharing one run side by side, told about each other. */
  areas?: string[];
  /** The card whose lane it is worked in (both change the same code), after that card's run. */
  joins?: number;
  /** Its run must look at the screen: it gets Claude in Chrome (from the analysis). */
  chrome?: boolean;
  notes?: CardNote[];
  /** Attached screenshots, by file name; Claude gets them with the spec. */
  images?: string[];
  /** A few lines on what it is about, written by Claude (Sonnet) when it was made or its spec changed. */
  summary?: string;
  /** The run stopped mid-work: the next Run resumes its Claude Code session instead of starting over. */
  paused?: string;
  /** How much work it is, once analysed. */
  size?: "small" | "medium" | "large";
  /** Who works it, when you picked; absent: the repository's own. */
  engine?: Engine;
  /** Held by you in the Backlog, with why (maybe empty): Analyse and Start leave it out. */
  held?: string;
  /** Why it is blocked (only while it is). */
  blocked?: Block;
  created: string;
  updated: string;
  questions?: Question[];
  body: string;
  open_questions: number;
  file: string;
}

export interface Finish {
  run: string | null;
  ok: boolean;
  summary: string | null;
  cost_usd: number | null;
  /** The branches concluding merged into the target, in order. */
  merged?: string[];
  /** The ones that did not get in. */
  left?: string[];
  /** Where the delivery's branch went, in order (older reports: a single stage). */
  shipped?: string[] | string | null;
  /** What had to pass before it went anywhere. */
  before?: string | null;
}

/** A card's lane that concluding a delivery merges into its branch. */
export interface PendingMerge {
  branch: string;
  card?: number;
  title?: string;
}

/** What concluding a delivery into several branches does. */
export interface Conclusion {
  /** The delivery's own branch, where everything is put together. */
  branch: string;
  /** The cards' lanes that join it first. */
  lanes: PendingMerge[];
  /** The targets it then goes into, in order; the ones that have it all already are left out. */
  to: string[];
  /** Repository by repository, this one first. */
  repos?: RepoPlan[];
}

/** One repository's side of concluding a delivery. */
export interface RepoPlan {
  name: string;
  root: string;
  /** The delivery's branch exists here. */
  exists: boolean;
  lanes: PendingMerge[];
  /** The targets this repository's branch goes into. */
  to: string[];
}

/** A delivery went into a stage and stayed open. */
export interface Sent {
  to: string;
  at: number;
}

/** Where a delivery stands in one repository. */
export interface RepoTrack {
  name: string;
  root: string;
  exists: boolean;
  /** Commits not in production. */
  ahead: number;
  /** The cards' lanes here with work not in the branch yet. */
  lanes: number;
  /** Stage by stage, integration first: how many of its commits it lacks. */
  missing: [string, number][];
}

/** Where a delivery stands in every repository of the project. */
export interface DeliveryTrack {
  id: string;
  branch: string;
  stages: string[];
  repos: RepoTrack[];
  sent: Sent[];
}

/** One branch in one repository, for the graph. */
export interface GraphAt {
  ahead: number;
  in_integration: boolean;
  /** The stages before production it is in. */
  stages: string[];
  in_production: boolean;
  local: boolean;
  remote: boolean;
  unpushed: number;
  worktree: boolean;
  dirty: number;
  idle_days: number;
  status: Status;
}

/** A branch across the project: where it is in each repository (null: not there). */
export interface GraphNode {
  name: string;
  at: (GraphAt | null)[];
}

export interface GraphDelivery {
  id: string;
  open: boolean;
  created_at: number;
  closed_at: number | null;
  sent: Sent[];
  node: GraphNode;
  lanes: { card: number; title: string; node: GraphNode; joined: boolean[] }[];
}

/** The project's branches: every repository, each delivery, and the branches no delivery made. */
export interface ProjectGraph {
  production: string;
  /** Every stage before production, in order. */
  stages: string[];
  repos: string[];
  deliveries: GraphDelivery[];
  loose: GraphNode[];
  problems: string[];
}

export interface Report {
  id: string;
  repo: string;
  repo_name: string;
  started_at: number;
  ended_at: number;
  into: string | null;
  direct: boolean;
  instructions: string;
  cards: {
    id: number;
    title: string;
    state: string;
    lane: string | null;
    target: string | null;
    summary: string | null;
    verdict: string | null;
    runs: number;
    cost_usd: number;
    duration_ms: number;
    files: { path: string; added: number; removed: number }[];
    /** The last screenshots its runs took. */
    shots?: { run: string; file: string }[];
  }[];
  sessions: number;
  cost_usd: number;
  finish: Finish | null;
  /** What the runs noticed beyond their cards; `made` is the card made from it. */
  suggestions?: { card: number; title: string; body: string; made: number | null; dismissed?: boolean }[];
  /** Claude's short reading (Sonnet): a headline, a few points, one line per suggestion. */
  digest?: {
    headline: string;
    points: string[];
    /** The suggestions worth doing first, by title. */
    picks?: string[];
    /** Cards changed since it was written; a new one is written only when asked for. */
    stale?: boolean;
    /** A line per suggestion, by position (older reports). */
    suggestions?: string[];
  };
  /** Titles for the screenshots (older reports). */
  outline?: { shots: { run: string; file: string; title: string; summary: string }[] };
  /** The delivery this is the report of: the work aimed at one branch, across Run alls. */
  delivery?: Delivery | null;
}

/** The work aimed at one branch across as many Run alls as it takes, until it is concluded. */
export interface Delivery {
  report: string;
  branch: string;
  created_at: number;
  /** When it was concluded; open while null. */
  closed_at: number | null;
  /** Each Run all of it. */
  rounds: { started_at: number; ended_at: number | null; cards: number[] }[];
  /** The production branch it is already in, while open. */
  shipped?: string | null;
  /** Each time it went into a stage and stayed open. */
  sent?: Sent[];
}

interface CardList {
  cards: Card[];
  problems: string[];
}

export type RunState = "starting" | "running" | "verifying" | "done" | "failed" | "stopped" | "interrupted";

type Verdict = "approve" | "changes";

interface Proof {
  command: string;
  ok: boolean;
  code: number | null;
  duration_ms: number;
  tail: string;
}

export interface Finding {
  file?: string | null;
  line?: number | null;
  severity: "blocker" | "major" | "minor" | "nit" | string;
  text: string;
  /** fix: settled already, the next round fixes it. decide: a call for you, asked as Presence says. */
  kind?: "fix" | "decide";
  question?: string | null;
  options?: string[];
  recommended?: number | null;
  costly?: boolean;
}

/** How one of the judge's calls was settled: answered, taken for you (auto), or still open (null). */
export interface JudgeDecision {
  question: string;
  answer: string | null;
  auto?: boolean;
}

export interface Verification {
  run: string;
  proofs: Proof[];
  no_commands: boolean;
  max_rounds: number;
  judge: {
    model: string | null;
    judgement: { verdict: Verdict; summary: string; findings: Finding[] } | null;
    error: string | null;
    cost_usd: number | null;
    duration_ms: number | null;
    decisions?: JudgeDecision[];
  } | null;
  started_at: number;
  ended_at: number | null;
}

export interface LaneDiff {
  base: string;
  head: string;
  files: { path: string; added: number; removed: number }[];
  patch: string;
  truncated: boolean;
}

interface Tokens {
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
}

interface Handoff {
  status?: "done" | "partial" | "blocked";
  summary?: string;
  files_changed?: string[];
  commits?: string[];
  tests?: { command?: string; passed?: boolean; notes?: string };
  /** Only with status partial: what the card still needs. */
  left?: string[];
  /** Work noticed outside the card's spec; the report turns each into a card. */
  suggestions?: { title: string; body: string }[];
}

export interface RunMeta {
  id: string;
  repo: string;
  card: number;
  /** The other cards the same session works, in the same lane. */
  with?: number[];
  card_title: string;
  /** How far it is: `percent` was true at `at` (unix seconds), with `left` seconds to go. `held`: its clock is stopped since then. */
  progress?: { percent: number; left: number; at: number; held?: number; doing?: string; told: boolean };
  branch: string;
  worktree: string;
  agent: string;
  model: string | null;
  /** The effort level (`--effort`, `/effort`), when set. */
  effort?: string | null;
  session_id: string;
  pid: number | null;
  state: RunState;
  started_at: number;
  /** When an ended session was picked back up (the Board assistant): its clock counts from here. */
  resumed_at?: number;
  ended_at: number | null;
  cost_usd: number | null;
  duration_ms: number | null;
  turns: number | null;
  tokens: Tokens;
  handoff: Handoff | null;
  error: string | null;
  denied: string[];
  resumed_from: string | null;
  /** Failed, but Pitlane carries it on by itself (out of turns under Run all): not worth a notice. */
  goes_on?: boolean;
  waiting: Approval[];
  /** Card questions the agent asked while working and waits on (Presence: Here). */
  asking?: number[];
  /** The account the route chose (`default` is the normal Claude Code login). */
  account?: string;
  /** Why the route chose this account and model. */
  reason?: string | null;
  handoff_from?: string | null;
  exhausted?: string[];
  /** It hit a usage limit and the next option (an API key) waits for your yes. */
  next?: string | null;
  /** When the limit this run hit resets (unix seconds). */
  resets_at?: number | null;
  round?: number;
  verdict?: Verdict | null;
  proofs_ok?: boolean | null;
  /** The lane's commit when this run started: where this round's diff begins. */
  base_sha?: string | null;
  /** The map of where to look that the run's first message carried. */
  brief?: { files: number; chars: number; ms: number; indexed: number; paths: string[] } | null;
  /** A card's run, or a side session beside it (Run all's analysis, the judge). */
  kind?: SessionKind;
  /** The run a side session belongs to. */
  parent?: string | null;
  /** The delivery a conclusion concludes. */
  delivery?: string | null;
  /** Started by Run all: Pitlane takes the next step itself instead of waiting for a person. */
  autopilot?: boolean;
  /** How many times the card's work was continued after running out of turns. */
  extensions?: number;
  /** The judge is reading its work: it takes no agent's place meanwhile. */
  judging?: boolean;
  /** The same branch in the project's related repositories, where the agent works too. */
  related?: RelatedLane[];
}

/** One related repository's side of a run. */
interface RelatedLane {
  /** The repository's folder name. */
  name: string;
  /** Its main worktree. */
  root: string;
  branch: string;
  worktree: string;
}

type SessionKind = "run" | "analysis" | "judge" | "finish" | "assist" | "aside" | "conclude";

export interface Quota {
  /** The account the meters are about: this repository's. */
  account: string;
  events: Extract<RunEvent, { kind: "quota" }>[];
  five_hour_at: number;
  seven_day_at: number;
}

export type AccountKind = "subscription" | "team" | "api-key";

/** One meter of a plan. */
export interface PlanMeter {
  /** `5h`, `week`, or its length (`3h`, `30d`). */
  window: string;
  /** The models it counts, when not all. */
  group?: string | null;
  /** Percent used. */
  used: number;
  /** Unix seconds; 0 when not said. */
  resets_at: number;
}
/** One login of one AI, as its own CLI last said. */
export interface PlanUsage {
  provider: "claude" | "codex" | "antigravity";
  account: string;
  plan?: string | null;
  meters: PlanMeter[];
  extra?: boolean | null;
  /** Limit resets given to you and unused; absent when the provider does not say. */
  resets?: { left: number; each: { title?: string | null; about?: string | null; given_at: number; expires_at: number }[] } | null;
  /** When the meters were read (unix seconds); 0 when never. */
  at: number;
  standing: "ok" | "missing" | "signed_out" | "failed";
  error?: string | null;
  /** The models this login can work with, each with the efforts it takes. */
  models?: { id: string; name: string; efforts: string[] }[];
}
export interface AccountView {
  id: string;
  kind: AccountKind;
  status: {
    logged_in: boolean;
    method: string | null;
    email: string | null;
    /** The plan as Claude Code names it (`max_20x`, `pro`). */
    plan?: string | null;
    /** The plan as Claude Code shows it to people (`Ultra`, `Max`). */
    plan_name?: string | null;
    org?: string | null;
    login_expires_at?: string | null;
    problem: string | null;
  };
  usage: { five_hour: number | null; seven_day: number | null } | null;
  here: boolean;
  /** Every usage meter, percent used and when it resets (unix seconds, 0 unknown): what /usage
   * shows (`session`, `weekly_all`, `weekly_scoped` with its model), or what runs last reported
   * (`five_hour`, `seven_day…`) when Claude Code could not be asked. */
  windows?: { window: string; model?: string | null; used: number; resets_at: number }[];
  /** Whether `windows` is what /usage shows now. */
  live?: boolean;
  /** Extra usage past the plan, as the last report put it. */
  overage?: { status: string; reason: string | null; using: boolean; at: number } | null;
}

interface Accounts {
  accounts: AccountView[];
  route: string[];
  five_hour_at: number;
  seven_day_at: number;
  file: string;
}

/** A start the route refused because its next option is paid per token. */
export const NEEDS_API_KEY = "needs-api-key: ";

export interface Approval {
  id: string;
  tool: string;
  detail: string;
  input: unknown;
  /** What "the same command" means: `Bash(npm test:*)`, or the tool's name. */
  rule: string;
  asked_at: number;
}

export type Decision = "once" | "run" | "always" | "deny";

/** A shell or subagent the agent left running; `kind` is Claude Code's `task_type` (`local_bash`, `local_agent`). */
export interface BackgroundTask {
  id: string;
  kind: string;
  description: string;
}

export type RunEvent =
  | { kind: "started"; model: string; session: string }
  | { kind: "text"; text: string; parent?: string }
  | { kind: "tool"; id: string; name: string; detail: string; parent?: string; change?: { old: string; new: string; cut: number } }
  | { kind: "tool-done"; id: string; ok: boolean; detail: string; parent?: string; lines?: number }
  | { kind: "shot"; tool: string; file: string; parent?: string }
  | { kind: "said"; text: string }
  /** Asked on the side (`you`), and what the aside session answered (`agent`) or why not (`failed`). */
  | { kind: "aside"; session: string; by: "you" | "agent" | "failed"; text: string }
  | { kind: "tuned"; model?: string; effort?: string }
  | { kind: "quota"; window: string; used: number; resets_at: number }
  | { kind: "finished"; ok: boolean; cost_usd: number; duration_ms: number; turns: number; tokens: Tokens; handoff: Handoff | null; denied: string[] }
  | { kind: "note"; text: string }
  | { kind: "progress"; percent: number; minutes?: number; doing?: string }
  /** A step of a conclusion, carried out by Pitlane itself; `session` is the Claude Code session doing it. */
  | { kind: "step"; id: string; what: StepWhat; branch?: string; to?: string; session?: string }
  /** How a step went; a later one for the same step says how it went in the end. */
  | { kind: "step-done"; id: string; state: "ok" | "conflict" | "fail" | "stopped"; detail?: string }
  /** Everything the agent left running in the background, each time it changes (empty once done). */
  | { kind: "background"; tasks: BackgroundTask[] }
  | { kind: "approval"; approval: Approval }
  | { kind: "decided"; id: string; decision: Decision; message: string | null }
  | { kind: "limited"; window: string; resets_at: number }
  | { kind: "proof"; command: string; ok: boolean; duration_ms: number }
  | { kind: "judged"; verdict: Verdict; summary: string; findings: number }
  | { kind: "exited"; code: number | null; state: RunState };

export type StepWhat = "merge" | "check" | "gate" | "resolve" | "ship" | "lane" | "closing" | "clean" | "sync";

export const isLive = (s: RunState) => s === "starting" || s === "running" || s === "verifying";

// ---------------------------------------------------------------- the planner

interface Footprint {
  card: number;
  title: string;
  source: "predicted" | "lane";
  lane: string | null;
  files: string[];
}
interface Clash {
  card: number;
  with_card: number | null;
  with_lane: string | null;
  files: string[];
}
export interface Plan {
  footprints: Footprint[];
  clashes: Clash[];
  batches: number[][];
  waits: Clash[];
}

// ---------------------------------------------------------------- files (for paths in terminals)

export const files = {
  list: (root: string) => invoke<string[]>("files_list", { root }),
};

// ---------------------------------------------------------------- free terminals

export interface TermInfo {
  id: number;
  /** The Claude Code session this terminal resumed, if it is one. */
  session?: string;
  cwd: string;
  label: string;
  exited: number | null;
  /** When it opened (ms). */
  opened: number;
}

export const terms = {
  open: (cwd: string, label: string, cols: number, rows: number) => invoke<TermInfo>("term_open", { cwd, label, cols, rows }),
  /** Claude Code resumes an agent's ended session, in its folder and on its account. */
  resume: (run: string, cols: number, rows: number) => invoke<TermInfo>("term_resume", { run, cols, rows }),
  write: (id: number, data: string) => invoke<void>("term_write", { id, data }),
  resize: (id: number, cols: number, rows: number) => invoke<void>("term_resize", { id, cols, rows }),
  close: (id: number) => invoke<void>("term_close", { id }),
  list: () => invoke<TermInfo[]>("term_list"),
  /** The terminal's recent output, and the number of the last piece it holds (see onTerm). */
  buffer: (id: number) => invoke<{ text: string; seq: number }>("term_buffer", { id }),
  /** The image files `text` names, written since `since` (ms). */
  pictures: (text: string, cwd: string, since: number) => invoke<{ path: string; at: number }[]>("pictures", { text, cwd, since }),
  picture: (path: string) => invoke<string>("picture", { path }),
};

/** A web link in the person's browser (http and https only). */
export function openExternal(url: string): Promise<void> {
  if (!inTauri) {
    window.open(url, "_blank", "noopener");
    return Promise.resolve();
  }
  return invoke<void>("open_external", { url });
}

// ---------------------------------------------------------------- VS Code (code-server)

export const vscode = {
  /** Pitlane's colours for VS Code's dark and light themes, written into its settings. */
  theme: (t: { dark: Record<string, string>; light: Record<string, string>; mode: string }) => invoke<void>("vscode_theme", t),
  /** Loads VS Code on `folder` out of sight, so the Code tab opens at once. */
  prewarm: (folder: string, w: number, h: number, bg: string) => invoke<void>("vscode_prewarm", { folder, w, h, bg }),
  /** Puts VS Code on the tab; true when it is already drawn, else it comes in by itself (onVscodeReady). */
  show: (folder: string, r: { x: number; y: number; w: number; h: number }, bg: string) => invoke<boolean>("vscode_show", { folder, ...r, bg }),
  hide: () => invoke<void>("vscode_hide"),
  /** What the page draws over VS Code (window rects: x, y, w, h, corner radius), shown through it. */
  holes: (holes: [number, number, number, number, number, number][]) => invoke<void>("vscode_holes", { holes }),
  /** The folders VS Code's own picker offers. */
  places: (places: { root: string; label: string; kind: "repo" | "lane" }[]) => invoke<void>("vscode_places", { places }),
  open: (path: string, line?: number, col?: number) => invoke<void>("vscode_open", { path, line: line ?? null, col: col ?? null }),
};

/** The folder picker inside VS Code chose a folder. Nothing in the browser preview. */
export async function onVscodePlace(cb: (root: string) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  return listen<string>("vscode-place", (e) => cb(e.payload));
}

/** VS Code finished drawing on a folder. Nothing in the browser preview. */
export async function onVscodeReady(cb: (folder: string) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  return listen<{ folder: string }>("vscode-ready", (e) => cb(e.payload.folder));
}
/** VS Code did not draw the folder in the time it is given. */
export async function onVscodeStuck(cb: (folder: string) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  return listen<{ folder: string }>("vscode-stuck", (e) => cb(e.payload.folder));
}


/** Terminal output and exits. Nothing in the browser preview. */
export async function onTerm(onData: (id: number, data: string, seq: number) => void, onExit: (id: number, code: number) => void): Promise<() => void> {
  if (!inTauri) return () => {};
  const a = await listen<{ id: number; data: string; seq: number }>("term-data", (e) => onData(e.payload.id, e.payload.data, e.payload.seq));
  const b = await listen<{ id: number; code: number }>("term-exit", (e) => onExit(e.payload.id, e.payload.code));
  return () => {
    a();
    b();
  };
}

/** Live events from the daemon, pushed by the Tauri backend. Nothing in the browser preview. */
export async function onRun(
  onEvent: (run: string, i: number, event: RunEvent) => void,
  onEnd: (run: string, meta: RunMeta | null) => void,
): Promise<() => void> {
  if (!inTauri) return () => {};
  const a = await listen<{ run: string; i: number; event: RunEvent }>("run-event", (e) => onEvent(e.payload.run, e.payload.i, e.payload.event));
  const b = await listen<{ run: string; meta: RunMeta | null }>("run-end", (e) => onEnd(e.payload.run, e.payload.meta));
  return () => {
    a();
    b();
  };
}

type JobState = "queued" | "shipping" | "done" | "conflict" | "failed" | "removed";

export interface ShipJob {
  id: string;
  repo: string;
  branch: string;
  target: string;
  state: JobState;
  queued_at: number;
  finished_at: number | null;
  merge_sha: string | null;
  conflicts: string[];
  error: string | null;
  card: number | null;
  /** For a lane in a related repository: the repository whose board holds the card. */
  card_repo?: string | null;
}

export const isOpenJob = (j: ShipJob) => j.state === "queued" || j.state === "shipping";
/** A conflict or failure still standing: the newest try of that branch into that target in that
 *  repository. A later try that went in (or is in line) supersedes it, so it no longer waits on you. */
export function isStandingStop(j: ShipJob, all: ShipJob[]): boolean {
  if (j.state !== "conflict" && j.state !== "failed") return false;
  return !all.some((x) => x !== j && x.repo === j.repo && x.branch === j.branch && x.target === j.target && x.state !== "removed" && x.queued_at > j.queued_at);
}

export interface RepoEntry {
  path: string;
  name: string;
  /** When it was last opened (seconds since the epoch; 0: not since this was kept). */
  opened?: number;
  /** Kept at the top of the switcher. */
  pinned?: boolean;
}

/** The switcher's order: pinned first, then the latest opened, then by name. */
export function byRecent(repos: RepoEntry[]): RepoEntry[] {
  return [...repos].sort((a, b) => Number(!!b.pinned) - Number(!!a.pinned) || (b.opened ?? 0) - (a.opened ?? 0) || a.name.localeCompare(b.name));
}

export interface Settings {
  repos: RepoEntry[];
  last: string | null;
  prefs?: Prefs;
}

/** The app's own preferences (a repository's flow lives in its .pitlane/flow.toml). */
export interface Prefs {
  theme: "system" | "light" | "dark";
  notify_approvals: boolean;
  notify_runs: boolean;
  notify_terminals: boolean;
  code_prewarm: boolean;
  /** Pitlane's own words: "system", "en" or "pt-BR". */
  ui_language: string;
  /** What agents write in for you: "system" or a language tag. */
  agent_language: string;
  /** Run all: at most this many agents at once. */
  max_agents: number;
  /** Run all: fewer agents while this Mac is loaded, more again when it has room. */
  adaptive_agents: boolean;
}

export const DEFAULT_PREFS: Prefs = {
  theme: "system",
  notify_approvals: true,
  notify_runs: true,
  notify_terminals: true,
  code_prewarm: true,
  ui_language: "system",
  agent_language: "system",
  max_agents: 7,
  adaptive_agents: true,
};

/** Presence: Here, runs ask you the calls that are yours; Away, they take their recommendation. */
type PresenceMode = "here" | "away";
export interface PresenceConfig {
  mode: PresenceMode;
  /** Here while you use the Mac, Away after Performance's `away_minutes`. */
  auto: boolean;
  /** How long a run waits for your answer before it takes its recommendation. */
  wait_minutes: number;
  /** Questions one run may ask you. */
  per_run: number;
}
/** The Telegram bot, as the daemon sees it. */
export type TelegramStatus = {
  enabled: boolean;
  has_token: boolean;
  token_from_env: boolean;
  bot: string | null;
  paired: boolean;
  paired_as: string | null;
  online: boolean;
  error: string | null;
  pairing: string | null;
};

export type TelegramPairing = { code: string; bot: string; link: string; minutes: number };

export interface PresenceSnapshot {
  config: PresenceConfig;
  /** The mode in force now (with auto, it follows whether you use the Mac). */
  mode: PresenceMode;
  away_minutes: number;
}

/** Performance: Full takes the Mac while you are away, Light leaves room while you use it. */
export type PerfMode = "full" | "light";
interface PerfConfig {
  mode: PerfMode;
  /** Light while you use the Mac, Full after `away_minutes` away. */
  auto: boolean;
  away_minutes: number;
  light_agents: number;
  light_background: boolean;
}
type PerfAgentState = "working" | "background" | "paused" | "waiting" | "starting";
export interface PerfAgent {
  id: string;
  card: number;
  title: string;
  kind: string;
  repo: string;
  branch: string;
  model: string | null;
  started_at: number;
  pid: number | null;
  state: PerfAgentState;
  judging?: boolean;
  paused_by: "you" | "mode" | "memory" | "heat" | null;
  paused_since: number | null;
  /** Bytes, as Activity Monitor counts them, for the whole process tree. */
  mem: number;
  /** Percent of one core, summed over the tree (Activity Monitor's CPU column). */
  cpu: number;
  procs: number;
  top: { name: string; mem: number; cpu: number }[];
}
export interface PerfSample {
  t: number;
  cpu: number;
  mem_used: number;
  agents_mem: number;
  agents_cpu: number;
}
export interface PerfEvent {
  t: number;
  kind: "full" | "light" | "away" | "back" | "paused_mode" | "paused_memory" | "parked" | "paused_heat" | "resumed" | "paused_you" | "resumed_you";
  card?: number;
  title?: string;
  n?: number;
}
export interface PerfSnapshot {
  governed: boolean;
  mode: PerfMode;
  config: PerfConfig;
  allowed: number;
  at?: number;
  cap?: number;
  max?: number;
  adaptive?: boolean;
  idle_secs?: number;
  /** Memory is tight or critical: the governor runs fewer cards. */
  tight?: boolean;
  critical?: boolean;
  /** macOS's thermal pressure is serious (hot) or critical: fewer cards until it cools. */
  hot?: boolean;
  hot_critical?: boolean;
  background?: boolean;
  awake?: boolean;
  system?: {
    mem_total: number;
    mem_used: number;
    free_pct: number;
    pressure: "normal" | "warn" | "critical";
    swap_used: number;
    swap_total: number;
    cpu: number;
    cores: number;
    p_cores: number;
    load: number;
  };
  /** °C from the SMC's sensors (null when the Mac won't say) and macOS's thermal state. */
  temps?: { cpu: number | null; gpu: number | null; battery: number | null; thermal: "nominal" | "fair" | "serious" | "critical" | null };
  agents?: PerfAgent[];
  agents_mem?: number;
  agents_cpu?: number;
  others?: { name: string; mem: number; cpu: number }[];
  history: PerfSample[];
  events: PerfEvent[];
}

/** A Run all at work, as the daemon tells it (`pit_core::batch`). */
export interface BatchView {
  repo: string;
  name: string;
  since: number;
  into: string | null;
  direct: boolean;
  delivery: string | null;
  cards: number[];
  /** Queued cards Claude reads before the batch takes them. */
  joining: number[];
  share: number;
  total: number;
  needs_key: { cards: number[]; why: string } | null;
}
export type BatchTold = { seq: number; at: number; repo: string; name: string } & (
  | { kind: "stayed" | "unread" | "needs-key"; cards: number[]; why: string }
  | { kind: "no-delivery"; why: string }
  | { kind: "started"; cards: number[]; left: number }
  | { kind: "joined"; cards: number[]; asking: number }
  | { kind: "failed"; card: number; why: string }
  | { kind: "blocked"; cards: number[] }
  | { kind: "split"; parts: { name: string; share: number; over: boolean }[]; total: number }
  | { kind: "done"; cards: number; into: string | null; all: number; cost_usd: number; error: string | null }
  | { kind: "stopped" }
);
interface Batches {
  batches: BatchView[];
  told: BatchTold[];
  seq: number;
}
type BatchAct =
  | { do: "start"; cards: number[]; into: string | null; direct: boolean; instructions: string }
  | { do: "allow-key"; cards: number[] }
  | { do: "finish" | "stop" };

export interface FlowFile {
  flow: { base: string; integration: string[]; production: string; remote: string; naming: string[]; stale_days: number };
  run: { allow: string[]; max_turns: number; agent: Engine["agent"]; model: string | null; effort: string | null; branch_prefix: string; brief: boolean; browser: boolean; sandbox: boolean };
  verify: { commands: string[]; judge: boolean; judge_model: string | null; max_rounds: number };
  ship?: { check: string | null };
  delivery?: { clean: boolean; sync: boolean; drop_landed: boolean };
}

export const api = {
  settings: () => invoke<Settings>("settings"),
  prefsSet: (prefs: Prefs) => invoke<void>("prefs_set", { prefs }),
  removeRepo: (path: string) => invoke<Settings>("remove_repo", { path }),
  flowGet: (root: string) => invoke<{ exists: boolean; path: string; flow: FlowFile; branches: string[] }>("flow_get", { root }),
  flowSet: (root: string, table: string, key: string, value: unknown) => invoke<void>("flow_set", { root, table, key, value }),
  reveal: (path: string) => invoke<void>("reveal", { path }),
  pitlaneHome: () => invoke<string>("pitlane_home"),
  addRepo: (path: string) => invoke<RepoEntry>("add_repo", { path }),
  selectRepo: (path: string) => invoke<void>("select_repo", { path }),
  pinRepo: (path: string, pinned: boolean) => invoke<Settings>("pin_repo", { path, pinned }),
  yard: (path: string, fetch: boolean) => invoke<Yard>("yard", { path, fetch }),
  /** Every repository of the project, its deliveries and branches: Lanes' graph. */
  projectGraph: (path: string, fetch: boolean) => invoke<ProjectGraph>("project_graph", { path, fetch }),
  newLane: (path: string, branch: string) => invoke<NewReport>("new_lane", { path, branch }),
  shipPlan: (path: string, branch: string, to: string | null) =>
    invoke<ShipPlan>("ship_plan", { path, branch, to }),
  cleanPlan: (path: string) => invoke<CleanPlan>("clean_plan", { path }),
  clean: (path: string, branches: string[]) => invoke<CleanOutcome[]>("clean", { path, branches }),
  undoClean: (path: string, branch: string) => invoke<UndoReport>("undo_clean", { path, branch }),
  cards: (path: string) => invoke<CardList>("cards_list", { path }),
  runs: (path: string) => invoke<RunMeta[]>("runs_list", { path }),
  sessions: (path: string) => invoke<RunMeta[]>("sessions_list", { path }),
  perf: () => invoke<PerfSnapshot>("perf"),
  perfSet: (config: Partial<PerfConfig>) => invoke<{ config: PerfConfig }>("perf_set", { config }),
  presence: () => invoke<PresenceSnapshot>("presence"),
  presenceSet: (config: Partial<PresenceConfig>) => invoke<PresenceSnapshot>("presence_set", { config }),
  telegram: () => invoke<TelegramStatus>("telegram"),
  telegramSet: (config: { enabled?: boolean; token?: string; unpair?: boolean }) => invoke<TelegramStatus>("telegram_set", { config }),
  telegramPair: () => invoke<TelegramPairing>("telegram_pair"),
  perfHold: (run: string, hold: boolean) => invoke<{ changed: boolean }>("perf_hold", { run, hold }),
  /** Sibling repositories this project also works in (flow.toml's [project] repos). */
  projectRepos: (path: string) => invoke<string[]>("project_repos", { path }),
  projectRepoRemove: (path: string, rel: string) => invoke<string[]>("project_repo_remove", { path, rel }),
  projectContext: (path: string) => invoke<string>("project_context", { path }),
  projectContextSet: (path: string, text: string) => invoke<string>("project_context_set", { path, text }),
  /** `autopilot`: Run all's cards, which fix, continue and land on their own. */
  /** `fresh`: start over instead of resuming the card's stopped session. */
  runStart: (path: string, card: number, allowApiKey = false, into: string | null = null, direct = false, instructions: string | null = null, autopilot = false, fresh = false, beside: number[] = [], crowded = false) =>
    invoke<RunMeta>("run_start", { path, card, allowApiKey, into, direct, instructions, autopilot, fresh, beside, crowded }),
  runsStopAnalyses: () => invoke<number>("runs_stop_analyses"),
  /** Asks this repository's Run all to begin, end or stop, or says yes to the API key for it. */
  batch: (path: string, act: BatchAct) => invoke<Batches>("batch", { path, act }),
  /** The Run alls at work, in every repository, and what they did after number `from`. */
  batches: (from: number) => invoke<Batches>("batches", { from }),
  /** What concluding delivery `id` into `targets` takes. */
  deliveryPending: (path: string, id: string, targets: string[]) => invoke<Conclusion>("delivery_pending", { path, id, targets }),
  /** Concludes delivery `id` (waits): with `merge`, the pending lanes join its branch, Claude does `before` until it passes, the branch goes into each of `targets` in order, then Claude does `instructions`. */
  deliveryClose: (
    path: string,
    id: string,
    targets: string[],
    merge: boolean,
    before: string,
    instructions: string,
    /** It stays open once it got there (sent to dev); `clean` and `sync` once in production (undefined: as the flow says). */
    how: { keepOpen?: boolean; clean?: boolean; sync?: boolean } = {},
  ) => invoke<Report>("delivery_close", { path, id, targets, merge, before, instructions, keepOpen: how.keepOpen ?? false, clean: how.clean ?? null, sync: how.sync ?? null }),
  /** Where delivery `id` stands in every repository of the project. */
  deliveryTrack: (path: string, id: string) => invoke<DeliveryTrack>("delivery_track", { path, id }),
  deliveryReopen: (path: string, id: string) => invoke<Report>("delivery_reopen", { path, id }),
  reports: (path: string) => invoke<Report[]>("reports_list", { path }),
  reportDigest: (path: string, id: string) => invoke<Report>("report_digest", { path, id }),
  reportDismiss: (id: string, index: number, on: boolean) => invoke<void>("report_dismiss", { id, index, on }),
  reportDelete: (id: string) => invoke<void>("report_delete", { id }),
  reportSuggestCard: (path: string, id: string, index: number) => invoke<Card>("report_suggest_card", { path, id, index }),
  reportRestore: (id: string) => invoke<void>("report_restore", { id }),
  /** The image viewer's Download: the save panel, then the file. False when cancelled. */
  saveImage: (data: string, name: string) => invoke<boolean>("save_image", { data, name }),
  /** The image viewer's Copy when the webview's clipboard refuses an image (a PNG data URL). */
  copyImage: (png: string) => invoke<void>("copy_image", { png }),
  cardsForget: (path: string, ids: number[]) => invoke<{ notes: number; questions: number }>("cards_forget", { path, ids }),
  cardDelete: (path: string, id: number) => invoke<void>("card_delete", { path, id }),
  cardRestore: (path: string, id: number) => invoke<void>("card_restore", { path, id }),
  boardAssist: (path: string, text: string) => invoke<void>("board_assist", { path, text }),
  runContinue: (run: string, allowApiKey: boolean) => invoke<RunMeta>("run_continue", { run, allowApiKey }),
  accounts: (path: string) => invoke<Accounts>("accounts_list", { path }),
  runVerification: (run: string) => invoke<Verification | null>("run_verification", { run }),
  laneDiff: (path: string, branch: string, from?: string) => invoke<LaneDiff>("lane_diff", { path, branch, from: from ?? null }),
  plan: (path: string) => invoke<Plan>("plan", { path }),
  dropHunk: (path: string, branch: string, base: string, head: string, file: string, header: string) =>
    invoke<string>("lane_drop_hunk", { path, branch, base, head, file, header }),
  queue: (path: string) => invoke<ShipJob[]>("queue_list", { path }),
  queuePaused: () => invoke<number>("queue_paused"),
  /** Set when the running daemon comes from another build of Pitlane (what differs, for the toast). */
  daemonMismatch: () => invoke<string | null>("daemon_mismatch"),
  queueResume: () => invoke<void>("queue_resume"),
  enqueue: (path: string, branch: string, to?: string) => invoke<ShipJob>("queue_add", { path, branch, to: to ?? null }),
  dequeue: (id: string) => invoke<void>("queue_remove", { id }),
  cardReview: (path: string, card: number, action: "approve" | "changes" | "discard", message?: string) =>
    invoke<{ run?: RunMeta; shipped_to?: string; state?: string; done?: boolean; lane?: string }>("card_review", { path, card, action, message: message ?? null }),
  accountUse: (path: string, id: string) => invoke<void>("account_use", { path, id }),
  runResume: (run: string, message?: string) => invoke<RunMeta>("run_resume", { run, message: message ?? null }),
  runSay: (run: string, text: string) => invoke<void>("run_say", { run, text }),
  /** Asks a card's run on the side: a copy of its conversation answers; the run never reads it. */
  runAside: (run: string, text: string) => invoke<string>("run_aside", { run, text }),
  /** `/model` and `/effort` while the session lives. */
  runTune: (run: string, tune: { model?: string; effort?: string }) => invoke<void>("run_tune", { run, model: tune.model ?? null, effort: tune.effort ?? null }),
  runStop: (run: string) => invoke<void>("run_stop", { run }),
  runsStopAll: () => invoke<number>("runs_stop_all"),
  runDecide: (run: string, approval: string, decision: Decision, message?: string) =>
    invoke<void>("run_decide", { run, approval, decision, message: message ?? null }),
  runTimeline: (run: string) => invoke<[number, RunEvent][]>("run_timeline", { run }),
  runFollow: (run: string, from: number) => invoke<void>("run_follow", { run, from }),
  /** The last reading of every plan, at once; `refresh` reads again behind it. */
  usage: (refresh = false) => invoke<{ sources: PlanUsage[]; reading: boolean }>("usage", { refresh }),
  quota: (path: string) => invoke<Quota>("quota", { path }),
  /** Whether Claude Code has Pitlane's MCP server (asks `claude mcp get pitlane`). */
  mcpConnected: (path: string) => invoke<boolean>("mcp_connected", { path }),
  cardAdd: (path: string, title: string, body: string) => invoke<Card>("card_add", { path, title, body }),
  cardUpdate: (
    path: string,
    id: number,
    patch: { title?: string; body?: string; state?: CardState; lane?: string },
  ) => invoke<Card>("card_update", { path, id, ...patch }),
  /** Who works the card; null: the repository's own. */
  /** The seconds a medium card of this repository usually takes. */
  pace: (path: string) => invoke<number>("pace", { path }),
  cardEngine: (path: string, id: number, engine: Engine | null) => invoke<Card>("card_engine", { path, id, engine }),
  /** What you chose for a blocked card; the run it started, if any. */
  unblockCard: (path: string, id: number, action: "retry" | "review" | "backlog") => invoke<RunMeta | null>("card_unblock", { path, id, action }),
  /** A move by hand, under the Board's rules; a running card stops first. */
  cardMove: (path: string, id: number, to: MoveTo, reason?: string) => invoke<Card>("card_move", { path, id, to, reason: reason ?? null }),
  cardReorder: (path: string, ids: number[]) => invoke<void>("card_reorder", { path, ids }),
  /** A note of yours, with images (name and base64 data) that go to Claude as context. */
  cardNote: (path: string, id: number, text: string, images: { name: string; data: string }[] = []) => invoke<Card>("card_note", { path, id, text, images }),
  /** A data URL of an image of one of the card's notes. */
  noteImage: (path: string, id: number, file: string) => invoke<string>("note_image", { path, id, file }),
  cardsAnalyze: (path: string, ids: number[]) =>
    invoke<{ analyzed: { card: number; questions?: number; notes?: number; cost_usd?: number; error?: string }[] }>("cards_analyze", { path, ids }),
  cardAnswer: (path: string, id: number, question: number, answer: string) =>
    invoke<{ decision: string; card: Card }>("card_answer", { path, id, question, answer }),
  cardAttach: (path: string, id: number, name: string, data: string) => invoke<Card>("card_attach", { path, id, name, data }),
  cardDetach: (path: string, id: number, file: string) => invoke<Card>("card_detach", { path, id, file }),
  /** A data URL of one of the card's images. */
  cardImage: (path: string, id: number, file: string) => invoke<string>("card_image", { path, id, file }),
  /** A data URL of an image one of the card's questions shows. */
  questionImage: (path: string, id: number, file: string) => invoke<string>("question_image", { path, id, file }),
  runShot: (run: string, file: string) => invoke<string>("run_shot", { run, file }),
  /** The screenshots of the first of `runs` (newest first) that took any: [run, files]. */
  runShots: (runs: string[]) => invoke<[string, string[]] | null>("run_shots", { runs }),
  /** Choose again on an answered question; its decision is rewritten in place. */
  cardReanswer: (path: string, id: number, question: number, answer: string) =>
    invoke<{ decision: string; card: Card }>("card_reanswer", { path, id, question, answer }),
  /** Talks a question over with Claude; resolves with the card once Claude has answered. */
  cardTalk: (path: string, id: number, question: number, message: string | null) =>
    invoke<{ card: Card; cost_usd?: number }>("card_talk", { path, id, question, message }),
  cardTalkStop: (path: string, id: number) => invoke<number>("card_talk_stop", { path, id }),
};

export const landedLabel: Record<Landed, string> = {
  ancestor: "merged",
  "patch-id": "rebased",
  "merge-tree": "squashed",
  "pull-request": "PR",
};

export const landedProof: Record<Landed, string> = {
  ancestor: "Its tip is an ancestor of the target (normal merge).",
  "patch-id": "Every commit has a patch-equivalent in the target (rebase or cherry-pick).",
  "merge-tree": "Merging it would not change the target's tree (squash, or any other way).",
  "pull-request": "GitHub shows a merged PR from this exact tip.",
};

export const short = (sha: string) => sha.slice(0, 8);

let dictationRepo: string | null = null;

/** Dictation: the microphone, transcribed on this Mac by the bundled Whisper model. */
export const dictation = {
  available: inTauri,
  /** The repository open in the app: its names (repositories, branches) are spelt as written. */
  setRepo: (path: string | null) => {
    dictationRepo = path;
  },
  start: () => invoke<void>("dictate_start"),
  stop: () => invoke<string>("dictate_stop", { path: dictationRepo }),
  cancel: () => invoke<void>("dictate_cancel"),
  /** The microphone's loudness while listening, 0 to about 0.3, every 80ms. */
  onLevel: async (f: (level: number) => void): Promise<() => void> =>
    inTauri ? listen<number>("dictate-level", (e) => f(e.payload)) : () => {},
};
