// Settings: the app's own preferences, the repositories it knows, and the current repository's
// flow (its .pitlane/flow.toml, versioned with it). One section at a time, a list of sections at
// the side, as in Linear and Raycast. Every change saves as it is made.
import { EnginePicker } from "./engine";
import type { Engine } from "./api";
import { For, Match, Show, Switch, createResource, createSignal, onCleanup, type JSX } from "solid-js";
import { getVersion } from "@tauri-apps/api/app";
import { api, openExternal, vscode, type FlowFile, type RepoEntry, type TelegramPairing, type TelegramStatus } from "./api";
import { Icon } from "./icons";
import { prefs, setPrefs } from "./prefs";
import { TERMINAL_FACES, setTerminalFace, setTerminalFont, setTerminalRender, setTerminalSide, terminalPrefs } from "./terminals/model";
import { t } from "./i18n";
import { Seg, toast, ok } from "./ui";
import { resetLayout } from "./layout";
import { msg, tilde } from "./format";
import { keyLabel, termKeyLabel } from "./platform";


type Section = "general" | "repositories" | "agents" | "accounts" | "telegram" | "terminal" | "code" | "shortcuts" | "about";
const SECTIONS: { id: Section; label: string; icon: string }[] = [
  { id: "general", label: "General", icon: "mark" },
  { id: "repositories", label: "Repositories", icon: "folder" },
  { id: "agents", label: "Agents", icon: "run" },
  { id: "accounts", label: "Accounts", icon: "person" },
  { id: "telegram", label: "Telegram", icon: "inbox" },
  { id: "terminal", label: "Terminal", icon: "term" },
  { id: "code", label: "Code", icon: "code" },
  { id: "shortcuts", label: "Shortcuts", icon: "search" },
  { id: "about", label: "About", icon: "verify" },
];

const [section, setSection] = createSignal<Section>("general");

// ---------------------------------------------------------------- building blocks

function Row(props: { label: string; help?: JSX.Element; children: JSX.Element; for?: string }) {
  return (
    <div class="set-row">
      <div class="set-text">
        <label class="set-label" for={props.for}>
          {t(props.label)}
        </label>
        <Show when={props.help}>
          <div class="set-help">{typeof props.help === "string" ? keyLabel(t(props.help)) : props.help}</div>
        </Show>
      </div>
      <div class="set-control">{props.children}</div>
    </div>
  );
}

function Group(props: { title?: string; note?: JSX.Element; children: JSX.Element }) {
  return (
    <section class="set-group">
      <Show when={props.title}>
        <h3 class="set-group-title">{t(props.title!)}</h3>
      </Show>
      <Show when={props.note}>
        <p class="set-note">{typeof props.note === "string" ? t(props.note) : props.note}</p>
      </Show>
      <div class="set-rows">{props.children}</div>
    </section>
  );
}

function Toggle(props: { id: string; on: boolean; onChange: (v: boolean) => void; label: string }) {
  return <input id={props.id} type="checkbox" class="switch" role="switch" aria-label={t(props.label)} checked={props.on} onChange={(e) => props.onChange(e.currentTarget.checked)} />;
}

// ---------------------------------------------------------------- the screen

export function SettingsScreen(props: {
  repo: string | null;
  repoName: string;
  repos: RepoEntry[];
  onAddRepo: () => void;
  onReposChanged: () => void;
  onAccounts: () => void;
}) {
  return (
    <div class="settings">
      <nav class="settings-nav" aria-label={t("Settings")}>
        <div class="settings-nav-title">{t("Settings")}</div>
        <For each={SECTIONS}>
          {(s) => (
            <button type="button" class="settings-nav-item" aria-current={section() === s.id ? "page" : undefined} onClick={() => setSection(s.id)}>
              <Icon name={s.icon} small />
              {t(s.label)}
            </button>
          )}
        </For>
      </nav>
      <div class="settings-page">
        <Switch>
          <Match when={section() === "general"}>
            <General />
          </Match>
          <Match when={section() === "repositories"}>
            <Repositories {...props} />
          </Match>
          <Match when={section() === "agents"}>
            <Agents repo={props.repo} repoName={props.repoName} />
          </Match>
          <Match when={section() === "accounts"}>
            <h2 class="set-title">{t("Accounts")}</h2>
            <Group note="Your Claude accounts, the route between them, and what each has used. Pitlane launches the official Claude Code CLI with an account's own login; it never reads or stores a token.">
              <Row label="Accounts and route" help="Add an account, set the order runs use them in, see each one's usage.">
                <button type="button" class="btn" onClick={props.onAccounts} disabled={!props.repo}>
                  {t("Open accounts")}
                </button>
              </Row>
            </Group>
          </Match>
          <Match when={section() === "telegram"}>
            <Telegram />
          </Match>
          <Match when={section() === "terminal"}>
            <Terminal />
          </Match>
          <Match when={section() === "code"}>
            <Code />
          </Match>
          <Match when={section() === "shortcuts"}>
            <Shortcuts />
          </Match>
          <Match when={section() === "about"}>
            <About />
          </Match>
        </Switch>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- Telegram

/** The bot that brings your calls to the phone: its token, on or off, and the chat it obeys. */
function Telegram() {
  const [st, { mutate, refetch }] = createResource(() => api.telegram().catch(() => null as TelegramStatus | null));
  const [token, setToken] = createSignal("");
  const [pairing, setPairing] = createSignal<TelegramPairing | null>(null);
  // While a code waits to be sent, look every few seconds for the chat that sent it.
  const timer = setInterval(() => {
    if (!pairing()) return;
    void api.telegram().then((s) => {
      mutate(s);
      if (s.paired && !s.pairing) {
        setPairing(null);
        toast({ tone: "done", title: t("Paired with your phone") });
      }
    }).catch(() => {});
  }, 3000);
  onCleanup(() => clearInterval(timer));
  const fail = (title: string) => (e: unknown) => toast({ tone: "fail", title: t(title), body: msg(e) });
  const set = (patch: Parameters<typeof api.telegramSet>[0]) => api.telegramSet(patch).then(mutate).catch(fail("Not saved"));
  const saveToken = () => {
    const v = token().trim();
    if (!v) return;
    void set({ token: v }).then(() => setToken(""));
  };
  const pair = () => void api.telegramPair().then((p) => { setPairing(p); void refetch(); }).catch(fail("Could not pair"));
  const state = () => {
    const s = st();
    if (!s) return t("The daemon is not answering.");
    if (!s.has_token) return t("No bot yet.");
    if (!s.enabled) return t("Off: nothing reaches Telegram.");
    if (s.online) return t("Connected as @{bot}.", { bot: s.bot ?? "?" });
    return s.error ?? t("Connecting…");
  };
  return (
    <>
      <h2 class="set-title">Telegram</h2>
      <Group note="A bot on your phone: what a run asks you, the permissions it waits on and how each one ends arrive there, and you answer, approve, start and stop from it. One topic per repository. Messages go through Telegram’s servers; nothing is sent while the bot is off, and it stops when Pitlane closes.">
        <Row label="Bot" help={<span>{state()}</span>} for="tg-on">
          <Toggle id="tg-on" label="Bot" on={!!st()?.enabled} onChange={(v) => void set({ enabled: v })} />
        </Row>
        <Row
          label="Token"
          for="tg-token"
          help={
            <Show
              when={!st()?.token_from_env}
              fallback={<span>{t("From PITLANE_TELEGRAM_TOKEN in the daemon’s environment.")}</span>}
            >
              <span>
                {t("Make a bot with")}{" "}
                <a href="#" onClick={(e) => { e.preventDefault(); void openExternal("https://t.me/BotFather"); }}>@BotFather</a>{" "}
                {t("and paste its token. Kept in ~/.pitlane/telegram.json, which only you can read.")}
              </span>
            </Show>
          }
        >
          <input
            id="tg-token"
            class="input input-mono set-input"
            type="password"
            autocomplete="off"
            placeholder={st()?.has_token ? t("Token saved") : "123456789:AA…"}
            value={token()}
            onInput={(e) => setToken(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Enter" && saveToken()}
            disabled={st()?.token_from_env}
          />
          <button type="button" class="btn" disabled={!token().trim()} onClick={saveToken}>
            {t("Save")}
          </button>
        </Row>
        <Row
          label="Your phone"
          help={
            <Show when={st()?.paired} fallback={<span>{t("The bot obeys one chat: yours, paired with a code. Anyone else gets no answer.")}</span>}>
              <span>{t("Paired with {who}.", { who: st()?.paired_as ?? t("a chat") })}</span>
            </Show>
          }
        >
          <Show
            when={st()?.paired}
            fallback={
              <button type="button" class="btn" disabled={!st()?.has_token} onClick={pair}>
                {t("Pair")}
              </button>
            }
          >
            <button type="button" class="btn" onClick={pair}>
              {t("Pair another")}
            </button>
            <button type="button" class="btn" onClick={() => void set({ unpair: true })}>
              {t("Unpair")}
            </button>
          </Show>
        </Row>
        <Show when={pairing()}>
          {(p) => (
            <Row
              label="Pairing code"
              help={
                <span>
                  {t("Open the link on your phone and press Start, or send @{bot} this message. It works for {n} minutes.", { bot: p().bot, n: p().minutes })}
                </span>
              }
            >
              <code class="set-code">/start {p().code}</code>
              <button type="button" class="btn" onClick={() => void openExternal(p().link)}>
                <Icon name="external" small /> {t("Open in Telegram")}
              </button>
            </Row>
          )}
        </Show>
      </Group>
    </>
  );
}

/** Languages Claude writes well, by their own names. */
const AGENT_LANGUAGES: [string, string][] = [
  ["en", "English"],
  ["pt-BR", "Português (Brasil)"],
  ["pt-PT", "Português (Portugal)"],
  ["es", "Español"],
  ["fr", "Français"],
  ["de", "Deutsch"],
  ["it", "Italiano"],
  ["nl", "Nederlands"],
  ["pl", "Polski"],
  ["tr", "Türkçe"],
  ["ru", "Русский"],
  ["uk", "Українська"],
  ["ja", "日本語"],
  ["ko", "한국어"],
  ["zh-Hans", "简体中文"],
  ["zh-Hant", "繁體中文"],
  ["hi", "हिन्दी"],
];

function General() {
  const save = (patch: Parameters<typeof setPrefs>[0]) => void setPrefs(patch).catch((e) => toast({ tone: "fail", title: t("Not saved"), body: msg(e) }));
  return (
    <>
      <h2 class="set-title">{t("General")}</h2>
      <Group>
        <Row label="Appearance" help="Light, dark, or as the system is. VS Code and the terminals follow.">
          <Seg
            label="Appearance"
            value={prefs().theme}
            options={[
              { v: "system", label: "System" },
              { v: "light", label: "Light" },
              { v: "dark", label: "Dark" },
            ]}
            onChange={(v) => save({ theme: v })}
          />
        </Row>
      </Group>
      <Group title="Run all">
        <Row label="Agents at once" help="The most cards worked at the same time. Fewer work when the memory does not fit them all." for="r-agents">
          <input
            id="r-agents"
            class="input"
            type="number"
            min="1"
            max="16"
            style={{ width: "6ch" }}
            value={prefs().max_agents}
            onChange={(e) => {
              const n = Math.round(Number(e.currentTarget.value));
              if (n >= 1 && n <= 16) save({ max_agents: n });
              else e.currentTarget.value = String(prefs().max_agents);
            }}
          />
        </Row>
        <Row label="Fit to this Mac" help="An agent starts only when it fits in the free memory. When memory gets tight, the newest one leaves at the end of a step and comes back by itself." for="r-adaptive">
          <Toggle id="r-adaptive" label="Fit to this Mac" on={prefs().adaptive_agents} onChange={(v) => save({ adaptive_agents: v })} />
        </Row>
      </Group>
      <Group title="Language">
        <Row label={t("Pitlane’s language")} help={t("Menus, buttons and messages. System follows this Mac.")} for="l-ui">
          <select id="l-ui" class="select" value={prefs().ui_language} onChange={(e) => save({ ui_language: e.currentTarget.value })}>
            <option value="system">{t("System default")}</option>
            <option value="en">English</option>
            <option value="pt-BR">Português (Brasil)</option>
          </select>
        </Row>
        <Row
          label={t("Agents’ language")}
          help={t("What Claude writes for you: questions, notes, replies, summaries. Code and commits keep the repository’s style. From the next session on.")}
          for="l-agent"
        >
          <select id="l-agent" class="select" value={prefs().agent_language} onChange={(e) => save({ agent_language: e.currentTarget.value })}>
            <option value="system">{t("System default")}</option>
            <For each={AGENT_LANGUAGES}>{([v, label]) => <option value={v}>{label}</option>}</For>
          </select>
        </Row>
      </Group>
      <Group title={t("Layout")}>
        <Row label={t("Panel sizes")} help={t("Sidebars, side columns and the agents’ share above the terminals keep the size you drag them to. This puts every divider back.")}>
          <button
            type="button"
            class="btn"
            onClick={() => {
              resetLayout();
              toast({ tone: "done", title: t("Panel sizes back to their defaults") });
            }}
          >
            <Icon name="undo" small /> {t("Reset sizes")}
          </button>
        </Row>
      </Group>
      <Group title="Notifications" note="Sent by macOS, only while Pitlane is not in front. The marks inside Pitlane stay either way.">
        <Row label="An agent asks for your approval" for="n-approvals">
          <Toggle id="n-approvals" label="An agent asks for your approval" on={prefs().notify_approvals} onChange={(v) => save({ notify_approvals: v })} />
        </Row>
        <Row label="A lane’s run ends" help="Ready for review, or stopped." for="n-runs">
          <Toggle id="n-runs" label="A lane’s run ends" on={prefs().notify_runs} onChange={(v) => save({ notify_runs: v })} />
        </Row>
        <Row label="A terminal needs you" help="A bell or a notification from the program, or a long run that went quiet." for="n-terms">
          <Toggle id="n-terms" label="A terminal needs you" on={prefs().notify_terminals} onChange={(v) => save({ notify_terminals: v })} />
        </Row>
      </Group>
    </>
  );
}

function Repositories(props: { repo: string | null; repos: RepoEntry[]; onAddRepo: () => void; onReposChanged: () => void }) {
  const remove = async (r: RepoEntry) => {
    if (!window.confirm(t("Take {name} off Pitlane’s list? Nothing on disk changes, and you can add it again.", { name: r.name }))) return;
    try {
      await api.removeRepo(r.path);
      props.onReposChanged();
    } catch (e) {
      toast({ tone: "fail", title: t("Not removed"), body: msg(e) });
    }
  };
  return (
    <>
      <h2 class="set-title">{t("Repositories")}</h2>
      <Group note="The repositories Pitlane knows. Removing one only takes it off this list.">
        <For each={props.repos} fallback={<p class="set-empty">{t("No repository yet.")}</p>}>
          {(r) => (
            <div class="set-row">
              <div class="set-text">
                <div class="set-label">
                  {r.name}
                  <Show when={r.path === props.repo}>
                    <span class="set-tag">{t("Current")}</span>
                  </Show>
                </div>
                <div class="set-help set-mono">{tilde(r.path)}</div>
              </div>
              <div class="set-control">
                <button type="button" class="btn btn-ghost" onClick={() => void api.reveal(r.path)}>
                  {t("Show in Finder")}
                </button>
                <button type="button" class="btn btn-ghost btn-danger" onClick={() => void remove(r)}>
                  {t("Remove")}
                </button>
              </div>
            </div>
          )}
        </For>
      </Group>
      <button type="button" class="btn" onClick={props.onAddRepo}>
        <Icon name="plus" small />
        {t("Add repository")}
      </button>
    </>
  );
}

function Agents(props: { repo: string | null; repoName: string }) {
  const [flow, { refetch }] = createResource(
    () => props.repo,
    (r) => api.flowGet(r),
  );
  const set = async (table: string, key: string, value: unknown) => {
    if (!props.repo) return;
    try {
      await api.flowSet(props.repo, table, key, value);
      void refetch();
    } catch (e) {
      toast({ tone: "fail", title: t("flow.toml not changed"), body: msg(e) });
      void refetch();
    }
  };
  /** The model first: a name of one AI never stays under another. */
  const setEngine = async (was: FlowFile["run"], e: Engine) => {
    if ((e.model ?? "") !== (was.model ?? "")) await set("run", "model", e.model ?? "");
    if ((e.effort ?? "") !== (was.effort ?? "")) await set("run", "effort", e.effort ?? "");
    if (e.agent !== was.agent) await set("run", "agent", e.agent);
  };
  const f = (): FlowFile | undefined => ok(flow)?.flow;
  const num = (v: string, fallback: number) => (Number.isFinite(Number(v)) && Number(v) > 0 ? Math.round(Number(v)) : fallback);
  return (
    <>
      <h2 class="set-title">{t("Agents")}</h2>
      <Show when={props.repo} fallback={<p class="set-empty">{t("Open a repository to see how its agents run.")}</p>}>
        <p class="set-lead">
          {t("How agents run on {name}.", { name: props.repoName })} {t("These live in")} <code class="set-code">.pitlane/flow.toml</code>{t(", versioned with the repository, so the whole team shares them.")}
          <Show when={ok(flow)}>
            {" "}
            <button type="button" class="link-btn" onClick={() => void api.reveal(ok(flow)!.path)}>
              {t("Show the file")}
            </button>
          </Show>
        </p>
        <Show when={f()}>
          {(fl) => (
            <>
              <Group title="Runs">
                <Row label="Who works the cards" help="For every card that picks nobody, and where a card goes on when the AI it picked hits its limit." for="f-engine">
                  <EnginePicker id="f-engine" value={{ agent: fl().run.agent, model: fl().run.model || null, effort: fl().run.effort || null }} onChange={(e) => e && void setEngine(fl().run, e)} />
                </Row>
                <Row label="Turns at most" help="A run that reaches it stops and hands back." for="f-turns">
                  <input id="f-turns" class="input input-mono set-input set-num" inputmode="numeric" value={fl().run.max_turns} onChange={(e) => void set("run", "max_turns", num(e.currentTarget.value, fl().run.max_turns))} />
                </Row>
                <Row label="Map of where to look" help="Each run’s first message lists the files and symbols most likely involved, from the repository’s index." for="f-brief">
                  <Toggle id="f-brief" label="Map of where to look" on={fl().run.brief} onChange={(v) => void set("run", "brief", v)} />
                </Row>
                <Row label="Browser and screenshots" help="Agents get a headless browser: they open what they change and take screenshots, shown in the run. Starts Chrome and fetches Playwright’s server with npx." for="f-browser">
                  <Toggle id="f-browser" label="Browser and screenshots" on={fl().run.browser} onChange={(v) => void set("run", "browser", v)} />
                </Row>
                <Row label="Sandbox" help="Agents’ commands write only to the worktree, the repository and package caches, and cannot reach Pitlane or other local services. A command that needs more asks you first. Not under Run all." for="f-sandbox">
                  <Toggle id="f-sandbox" label="Sandbox" on={fl().run.sandbox} onChange={(v) => void set("run", "sandbox", v)} />
                </Row>
                <Row label="Branch prefix" help="For the branch a card gets when it has none: feat/ gives feat/41-avatar-limit." for="f-prefix">
                  <input id="f-prefix" class="input input-mono set-input" value={fl().run.branch_prefix} onChange={(e) => void set("run", "branch_prefix", e.currentTarget.value.trim())} />
                </Row>
              </Group>
              <Group title="Checks after a run">
                <Row label="Commands" help="Run in the lane’s worktree, one after another, before review. One per line." for="f-cmds">
                  <textarea
                    id="f-cmds"
                    class="input input-mono set-area"
                    rows={3}
                    placeholder={"npm test\nnpm run lint"}
                    value={fl().verify.commands.join("\n")}
                    onChange={(e) =>
                      void set(
                        "verify",
                        "commands",
                        e.currentTarget.value
                          .split("\n")
                          .map((x) => x.trim())
                          .filter(Boolean),
                      )
                    }
                  />
                </Row>
                <Row label="A second opinion" help="A separate Claude Code session reads the spec and the diff, and approves or asks for changes. It changes nothing." for="f-judge">
                  <Toggle id="f-judge" label="A second opinion" on={fl().verify.judge} onChange={(v) => void set("verify", "judge", v)} />
                </Row>
                <Row label="Its model" for="f-jmodel">
                  <input id="f-jmodel" class="input input-mono set-input" placeholder={t("your Claude Code model")} value={fl().verify.judge_model ?? ""} disabled={!fl().verify.judge} onChange={(e) => void set("verify", "judge_model", e.currentTarget.value.trim())} />
                </Row>
                <Row label="Rounds of changes at most" help="After that, the card comes back to you." for="f-rounds">
                  <input id="f-rounds" class="input input-mono set-input set-num" inputmode="numeric" value={fl().verify.max_rounds} onChange={(e) => void set("verify", "max_rounds", num(e.currentTarget.value, fl().verify.max_rounds))} />
                </Row>
              </Group>
              <Group title="Branches" note="Where new branches start and where work goes. Production always exists; the stages before it are up to each repository.">
                <Row label="New branches start from">
                  <span class="set-value">
                    {fl().flow.remote}/{fl().flow.base}
                  </span>
                </Row>
                <Row label="Stages before production" help="Branches that also receive the work, in this order (dev, pre-prod). None: it goes straight to production. One that is not in this repository is ignored." for="f-stage">
                  <Stages value={fl().flow.integration} production={fl().flow.production} branches={ok(flow)?.branches ?? []} onChange={(v) => void set("flow", "integration", v)} />
                </Row>
                <Row label="Production">
                  <span class="set-value">{fl().flow.production}</span>
                </Row>
              </Group>
            </>
          )}
        </Show>
      </Show>
    </>
  );
}

/** The branches work goes through before production, in order: each removed or moved up, others added from the repository's own. */
function Stages(props: { value: string[]; production: string; branches: string[]; onChange: (v: string[]) => void }) {
  const others = () => props.branches.filter((b) => b !== props.production && !props.value.includes(b));
  const up = (i: number) => {
    const v = [...props.value];
    [v[i - 1], v[i]] = [v[i]!, v[i - 1]!];
    props.onChange(v);
  };
  return (
    <div class="set-stages">
      <For each={props.value}>
        {(b, i) => (
          <span class="set-stage" data-missing={props.branches.includes(b) ? undefined : ""}>
            <span class="set-value">{b}</span>
            <Show when={!props.branches.includes(b)}>
              <span class="set-stage-note">{t("not in this repository")}</span>
            </Show>
            <Show when={i() > 0}>
              <button type="button" class="link-btn" aria-label={t("Move {branch} earlier", { branch: b })} onClick={() => up(i())}>
                {t("Move up")}
              </button>
            </Show>
            <button type="button" class="link-btn" aria-label={t("Remove {branch}", { branch: b })} onClick={() => props.onChange(props.value.filter((x) => x !== b))}>
              {t("Remove")}
            </button>
          </span>
        )}
      </For>
      <Show when={others().length > 0} fallback={<Show when={props.value.length === 0}><span class="set-value">{t("None: straight to production")}</span></Show>}>
        <select
          id="f-stage"
          class="select input-mono set-input"
          value=""
          onChange={(e) => {
            const b = e.currentTarget.value;
            e.currentTarget.value = "";
            if (b) props.onChange([...props.value, b]);
          }}
        >
          <option value="">{props.value.length ? t("Add a branch…") : t("None: straight to production. Add a branch…")}</option>
          <For each={others()}>{(b) => <option value={b}>{b}</option>}</For>
        </select>
      </Show>
    </div>
  );
}

function Terminal() {
  const [p, setP] = createSignal(terminalPrefs());
  const side = (s: "left" | "top") => (setTerminalSide(s), setP(terminalPrefs()));
  const font = (n: number) => (setTerminalFont(n), setP(terminalPrefs()));
  return (
    <>
      <h2 class="set-title">{t("Terminal")}</h2>
      <Group>
        <Row label="Tabs" help="A list at the side, with each tab’s place and state, or a strip on top.">
          <Seg
            label="Tabs"
            value={p().side}
            options={[
              { v: "left", label: "At the side" },
              { v: "top", label: "On top" },
            ]}
            onChange={side}
          />
        </Row>
        <Row label="Font" help="Hack is Warp's face; SF Mono reads as Apple's Terminal.">
          <Seg label="Font" value={p().face} options={TERMINAL_FACES.map((f) => ({ v: f.v, label: f.label }))} onChange={(v) => (setTerminalFace(v), setP(terminalPrefs()))} />
        </Row>
        <Row label="Text" help="Smooth draws thin, soft strokes, as Warp does. Sharp draws on the GPU, for very heavy output.">
          <Seg
            label="Text"
            value={p().render}
            options={[
              { v: "smooth", label: "Smooth" },
              { v: "gpu", label: "Sharp (GPU)" },
            ]}
            onChange={(v) => (setTerminalRender(v), setP(terminalPrefs()))}
          />
        </Row>
        <Row label="Font size" help="⌘= and ⌘- change it in the terminal too.">
          <div class="stepper">
            <button type="button" class="btn btn-ghost btn-icon" aria-label={t("Smaller")} onClick={() => font(p().font - 1)}>
              −
            </button>
            <span class="stepper-value">{p().font}</span>
            <button type="button" class="btn btn-ghost btn-icon" aria-label={t("Larger")} onClick={() => font(p().font + 1)}>
              +
            </button>
          </div>
        </Row>
      </Group>
    </>
  );
}

function Code() {
  const [home] = createResource(() => api.pitlaneHome().catch(() => ""));
  const save = (patch: Parameters<typeof setPrefs>[0]) => void setPrefs(patch).catch((e) => toast({ tone: "fail", title: t("Not saved"), body: msg(e) }));
  const openSettings = () => {
    const h = home();
    if (!h) return;
    void vscode.open(`${h}/code-server/data/User/settings.json`).catch((e) => toast({ tone: "fail", title: t("Could not open it"), body: msg(e) }));
    window.dispatchEvent(new CustomEvent("pitlane-show-code"));
  };
  return (
    <>
      <h2 class="set-title">{t("Code")}</h2>
      <Group note="The Code tab is VS Code (code-server, open source), bundled with Pitlane. Its own settings and extensions are VS Code’s.">
        <Row label="Load it in the background" help="When a repository opens, so the tab opens at once. Off: it loads when you open the tab." for="c-prewarm">
          <Toggle id="c-prewarm" label="Load it in the background" on={prefs().code_prewarm} onChange={(v) => save({ code_prewarm: v })} />
        </Row>
        <Row label="VS Code’s settings" help="Its settings.json, opened in the Code tab.">
          <button type="button" class="btn" onClick={openSettings} disabled={!home()}>
            {t("Open settings.json")}
          </button>
        </Row>
        <Row label="Extensions" help="From Open VSX, installed from VS Code’s Extensions view.">
          <button type="button" class="btn btn-ghost" disabled={!home()} onClick={() => void api.reveal(`${home()}/code-server/extensions`)}>
            {t("Show in Finder")}
          </button>
        </Row>
      </Group>
    </>
  );
}

const KEYS: { area: string; keys: [string, string][] }[] = [
  {
    area: "Everywhere",
    keys: [
      ["⌘,", "Settings"],
      ["⌘T", "A terminal where you are"],
      ["⌘R", "Read the repository again"],
      ["⌥1 … ⌥4", "Inbox, Board, Lanes, Ledger"],
    ],
  },
  { area: "Board and Lanes", keys: [["C", "New card"], ["N", "New lane"]] },
  {
    area: "Terminal",
    keys: [
      ["⌘D / ⇧⌘D", "Split right / down"],
      ["⌘W", "Close the pane"],
      ["⌥⌘ arrows", "Move between panes"],
      ["⌃⌘ arrows", "Resize the pane"],
      ["⌃⌘=", "Share the room equally"],
      ["⇧⌘↩", "Zoom the pane"],
      ["⌘1 … ⌘9", "Go to a tab"],
      ["⇧⌘U", "The tab that wants you"],
      ["⌘F / ⌘K", "Find / clear"],
      ["⌘-click a path", "Open it in Code at its line"],
    ],
  },
];

function Shortcuts() {
  return (
    <>
      <h2 class="set-title">{t("Shortcuts")}</h2>
      <For each={KEYS}>
        {(g) => (
          <Group title={g.area}>
            <For each={g.keys}>
              {([k, what]) => (
                <div class="set-row set-row-tight">
                  <span class="set-label">{t(what)}</span>
                  <span class="kbd set-kbd">{g.area === "Terminal" ? termKeyLabel(k) : keyLabel(k)}</span>
                </div>
              )}
            </For>
          </Group>
        )}
      </For>
    </>
  );
}

function About() {
  const [version] = createResource(() => getVersion().catch(() => "dev"));
  const [home] = createResource(() => api.pitlaneHome().catch(() => ""));
  return (
    <>
      <h2 class="set-title">{t("About")}</h2>
      <Group>
        <Row label="Pitlane">
          <span class="set-value">{version()}</span>
        </Row>
        <Row label="Pitlane’s files" help="Settings, cards, runs, worktrees and VS Code’s data.">
          <span class="set-value set-mono">{tilde(home() ?? "")}</span>
          <button type="button" class="btn btn-ghost" disabled={!home()} onClick={() => void api.reveal(home()!)}>
            {t("Show in Finder")}
          </button>
        </Row>
        <Row label="Privacy" help="No account, no telemetry. Pitlane sends nothing anywhere; agents run through Claude Code’s own CLI and your own login.">
          <span class="set-value">{t("Local only")}</span>
        </Row>
      </Group>
    </>
  );
}
