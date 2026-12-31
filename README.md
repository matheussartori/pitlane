<p align="center">
  <img src=".github/assets/logo.png" alt="" width="96" height="96">
</p>

<h1 align="center">Pitlane</h1>

<p align="center">
  <strong>Write the cards. Agents do the work. You decide what ships.</strong>
</p>

<p align="center">
  A local desktop app that runs Claude Code, Codex and Antigravity side by side:<br>board, terminal, editor and merge queue in one window.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <a href="https://github.com/matheussartori/pitlane/releases"><img alt="Latest version" src="https://img.shields.io/github/v/release/matheussartori/pitlane?include_prereleases&label=version&color=8fb800"></a>
  <img alt="Platform: macOS, Linux, Windows" src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey">
  <img alt="Agents: Claude Code, Codex, Antigravity" src="https://img.shields.io/badge/agents-Claude%20Code%20%7C%20Codex%20%7C%20Antigravity-lightgrey">
  <img alt="Built with Rust and Tauri" src="https://img.shields.io/badge/built%20with-Rust%20%2B%20Tauri-b7410e">
</p>

<p align="center">
  <a href="#getting-started">Getting started</a> ·
  <a href="#agents">Agents</a> ·
  <a href="#tour">Tour</a> ·
  <a href="#cli-reference">CLI</a> ·
  <a href="#contributing">Contributing</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/board-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/board-light.webp">
  <img alt="The Board: two deliveries on top, then the cards that need you, the Backlog, Queued, In progress and Landed" src=".github/assets/board-dark.webp">
</picture>

- **Questions first.** Everything the work needs from you is asked before it starts, in one place. Then you can leave.
- **A lane per card.** Each card gets its own branch and worktree, cut from a fresh `origin/main`. Your checkouts are never touched.
- **Any of three agents.** Pick the AI, the model and the effort on each card. The official CLIs, with your own logins.
- **Checked before you look.** Your commands and an independent judge read the work at the same time; what they find goes back to the agent on its own.
- **One click to deliver.** A delivery says what is ready, what comes next, and that it went out.
- **It fits your machine.** Agents start as memory allows, and step aside when it gets tight.

> [!NOTE]
> **Still a pre-release.** [Installers](https://github.com/matheussartori/pitlane/releases) for macOS (Apple Silicon), Linux and Windows (x86_64), not signed yet; or build it from source. It has rough edges, and Linux and Windows are the least tried.

## Contents

- [How it works](#how-it-works)
- [Agents](#agents)
- [Tour](#tour)
- [Features](#features)
- [Architecture](#architecture)
- [Requirements](#requirements)
- [Getting started](#getting-started)
- [Configuration](#configuration)
- [CLI reference](#cli-reference)
- [Where Pitlane keeps data](#where-pitlane-keeps-data)
- [Development](#development)
- [Project layout](#project-layout)
- [Design principles](#design-principles)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [Documentation](#documentation)
- [Acknowledgements](#acknowledgements)
- [License](#license)

## How it works

```mermaid
flowchart TB
  subgraph plan ["Ask everything first"]
    direction LR
    B["<b>Backlog</b><br/>your ideas"] -- Analyse --> I["<b>Inbox</b><br/>you answer the<br/>questions once"]
    I -- Start --> Q["<b>Queued</b><br/>Run all picks what<br/>can run in parallel"]
  end
  subgraph work ["Then run, check, ship"]
    direction LR
    P["<b>In progress</b><br/>one worktree<br/>per card"] --> R["<b>Verification</b><br/>checks + judge"]
    R -- Ask for changes --> P
    R -- Approve --> M["<b>Merge queue</b><br/>into dev,<br/>then main"]
  end
  plan --> work
  classDef you stroke:#8fb800,stroke-width:2px
  class I,R you
```

<sub>Green marks the two steps that wait for you.</sub>

1. **Cards.** Add work from the Board, the CLI (`pit card add`), the editor (select code and press ⌘L), your phone, or an agent through the `pitlane` MCP server. Paste a list in the *Ask Claude* bar and it writes the cards for you. A card takes images too, and every run gets them.
2. **Analyse.** One read-only session per card writes notes, sizes the card, finds what it depends on and sends its questions to the Inbox. Each answer becomes a project decision that every later run reads.
3. **Run all.** Pitlane starts every card that can run now and the rest as work lands. Small cards that touch the same code may share one session and one lane, up to four at a time. It works in the daemon, so the app, `pit run-all` and the phone all show and control the same queue.
4. **Work.** The agent starts at once, with the worktree's setup beside it, and gets a briefing of the files to look at. The card shows how far it is and about how long is left.
5. **Check.** Your commands run while a separate Claude session judges the diff. While rounds are left (`max_rounds`), findings go back to the same session, and the judge then reads only the fix. A card that passes finishes by itself. It comes back to you only with a question, or when something still fails after the last round. Conflicts are resolved by the agent.
6. **Deliver.** The cards of a round form a *delivery*, across every repository of the project (`[project] repos`). *Send to dev* takes what is ready through the merge queue and leaves the delivery open for more. *Deliver to main* can run a step that must pass first, such as your E2E tests, then ships, cleans the branches it proved are in main (with undo) and brings your stages level again.

## Agents

Pitlane has no agent of its own. It drives the official command lines you already have, signed in as you.

| | Claude Code | Codex | Antigravity |
| --- | --- | --- | --- |
| Works cards | Yes | Yes | Yes |
| Model and effort per card | Yes | Yes | Yes |
| Live session, messages, approvals, stop and resume | Yes | Yes | Yes |
| Plan left and resets in Usage | Yes | Yes | Yes |
| Analyses cards, judges the result, answers *Ask Claude* | Yes | No | No |
| Several accounts | Yes | No | No |
| CLI it needs | `claude` | `codex` | `agy` |

So Claude Code is required, and the other two are optional. Pick the agent on the card, or set the repository's own in `flow.toml`; a card that picks nothing uses that one.

When the agent you picked is at its limit, the card goes on with the repository's own and says so. Pitlane can also fall back to another model. An API key, which is paid per token, always asks you first.

## Tour

**Inbox.** One question at a time, from the analysis or an agent that needs a permission. Keys 1–9 answer, Enter takes the recommended option.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/inbox-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/inbox-light.webp">
  <img alt="The Inbox: an agent asks to run npm test, with Allow once, Allow for this run, Always allow and Deny" src=".github/assets/inbox-dark.webp">
</picture>

**A run.** Every session, live: tool calls and diffs on the left, what changed and how it was checked on the right. Write to it without stopping it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/run-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/run-light.webp">
  <img alt="A finished run: the session transcript on the left, files changed, checks and summary on the right" src=".github/assets/run-dark.webp">
</picture>

**Review.** One panel says what is recommended; the diff has Keep and Drop per hunk. Ask for changes continues the same session.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/review-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/review-light.webp">
  <img alt="Review of a card: a per-file diff with Keep and Drop per hunk, and Approve, Ask for changes and Discard" src=".github/assets/review-dark.webp">
</picture>

**Lanes.** Every branch in plain words: where it is, and the next thing to do with it. *Graph* draws the same across repositories.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/lanes-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/lanes-light.webp">
  <img alt="Lanes: branches grouped by Waiting on you, In progress, Shipped and Parked, each saying where it is and what comes next" src=".github/assets/lanes-dark.webp">
</picture>

**Terminal.** Agents on top with their progress, your shells below. Images show right in the terminal.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/terminal-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/terminal-light.webp">
  <img alt="The Terminal: agent sessions and shells in a sidebar, a shell running a failing test in a worktree" src=".github/assets/terminal-dark.webp">
</picture>

**Usage.** What is left of your three plans, when each limit resets, the resets you were given, and what each card spent.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/usage-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/usage-light.webp">
  <img alt="Usage: what is left of the Claude Code, Codex and Antigravity plans, then what the cards spent" src=".github/assets/usage-dark.webp">
</picture>

## Features

| Screen | Key | What it does |
| --- | --- | --- |
| **Inbox** | ⌥1 | Open questions and agents waiting for approval. Answer with 1–9, or Enter for the recommended option. |
| **Board** | ⌥2 | Needs you, Backlog, Queued, In progress, Landed. Drag to reorder, dictate specs, Run all, and an *Ask Claude* bar. |
| **Lanes** | ⌥3 | Every branch and worktree, its sync with the remote, and whether it has really landed in `dev`/`main` (by ancestry, patch-id or PR). Ship and clean in bulk, with undo. |
| **Terminal** | ⌥4 | Real PTY shells in split panes and tabs, plus every agent session shown live in Claude Code's style. Images show too: the ones a program draws in the text, and the files an agent says it saved. |
| **Code** | ⌥5 | VS Code (bundled code-server) opened on the repo or on a lane's worktree. |
| **Preview** | ⌥6 | A lane's dev server inside the app. The URL is detected from terminal output. |
| **Usage** | ⌥7 | What is left of your Claude Code, Codex and Antigravity plans and when each limit resets, as their own CLIs say it, then what each card spent. |
| **Reports** | ⌥8 | One report per delivery: what it came to in a sentence, what the agents suggest next (each a card in one click), and its cards, one line each. Exportable to PDF. |
| **Performance** | ⌥9 | What the agents take of this machine, and how it is shared: a session starts only when what it usually takes fits in the free memory; when memory gets tight the newest one leaves at the end of a step and goes on, in the same conversation, once there is room. Setups and checks take turns. *Full* gives the agents the machine; *Light* keeps it responsive while you use it, and Pitlane can switch between them by itself. |

The first five are always in the bar; the others are behind its menu. Also included:

- **⌘K for everything.** One field finds cards, lanes, agents, screens and actions, and shows each one's shortcut.
- **Here or away.** Here, a run asks you what is yours to decide and waits a while. Away, it takes its own recommendation and writes it on the card. A decision that is costly to undo is never taken for you.
- **Approvals in the app.** Agent permission prompts come to Pitlane. You can allow once, for the rest of the run, or always (saved to `flow.toml`), or deny with a reason.
- **How far, and how long.** A card shows about how long it should take before it starts, from what the project's cards took, and a percentage with the time left while it works, on the Board and on the Terminal. The agent says it at the end of each step; when it says nothing, the bar follows the usual time. Both are estimates.
- **Several Claude accounts.** Keep more than one profile and switch between them yourself, per repository. Pitlane never does it for you.
- **On-device dictation.** Whisper large-v3-turbo runs locally (with Metal on a Mac, on the CPU on Linux and Windows). Audio never leaves the machine.
- **Your phone, through Telegram (opt-in).** A bot you create with @BotFather brings what a run asks you and the permissions it waits on to your phone, one topic per repository, with a button per option. Each message turns into how it ended once it is answered, there or on the computer. From the chat you also add cards, start or queue them, approve or send back a review, message or stop a run, and switch Presence. The bot obeys one chat, paired with a code from the app, and stops when Pitlane closes. Set it up in Settings → Telegram or with `pit telegram`.
- **Nothing runs after you close the app.** Quitting stops every agent and shell and pauses the merge queue.

## Architecture

```mermaid
flowchart LR
  subgraph UIs
    D[Desktop app<br/>Tauri 2 + Solid]
    C[pit CLI]
    M[pit mcp<br/>MCP server]
  end
  D -- Unix socket --> P
  C -- Unix socket --> P
  M --> K
  M -- "Unix socket (approvals)" --> P
  P[pitd daemon<br/>tokio] --> K[pit-core<br/>cards, lanes, git, index,<br/>planner, queue, routing]
  P -- "claude -p stream-json" --> A[Claude Code CLI<br/>official, unmodified]
  P -- "pit agent" --> X[Codex and Antigravity CLIs<br/>official, unmodified]
  K --> G[(git)]
  K --> F[(~/.pitlane)]
```

- **`pitd`** owns everything that lives for a while: agent processes and their process groups, the merge queue, sessions and quotas. The CLI and the app start it when they need it, and it stops when the app closes.
- **`pit-core`** contains all the logic and has no UI. It runs git through the `git` CLI (not libgit2), so it behaves exactly like the git you use.
- **Agents** are launched through their official CLIs: Codex (`codex app-server`) and Antigravity (`agy acp`) through `pit agent`, and Claude Code directly (`claude -p --input-format stream-json --output-format stream-json`), with a session ID chosen by Pitlane, permission prompts routed to Pitlane, and a structured handoff schema.

### Account rules (non-negotiable)

- Pitlane never reads, copies, stores or proxies login tokens, and never uses a subscription login through an SDK. You sign in to each agent with its own CLI, and API keys stay behind your own `apiKeyHelper`.
- Pitlane never switches between two accounts of the same provider automatically. It only falls back automatically to another model, another provider, or an API key.

## Requirements

- macOS on Apple Silicon, Linux (x86_64, WebKitGTK 4.1) or Windows 10/11 (x86_64)
  - On Windows the Code tab needs `code-server` on your `PATH` (code-server publishes no Windows build to bundle), and the Performance governor cannot pause or deprioritize agents.
- `git` 2.38 or newer (needed for `merge-tree --write-tree`)
- [Claude Code](https://docs.claude.com/claude-code) installed and signed in (`claude auth login`)
- Optional: the Codex (`codex`) and Antigravity (`agy`) CLIs, on your `PATH` and signed in, to let them work cards
- Optional: `gh`, to detect merged PRs
- To build from source: [Rust](https://rustup.rs) 1.96 or newer (edition 2024), and Node.js 20.19 or newer with npm

> If rustup was installed with Homebrew, it is keg-only. Add `/opt/homebrew/opt/rustup/bin` to your `PATH`.

## Getting started

### From a release

Download your build from [Releases](https://github.com/matheussartori/pitlane/releases).

**macOS (Apple Silicon).** Open the `.dmg` and drag Pitlane to Applications. The build is not signed or notarized yet, so macOS blocks it as downloaded from the internet. Clear that flag once:

```bash
xattr -dr com.apple.quarantine /Applications/Pitlane.app
```

The app bundles the `pit` CLI. Put it on your `PATH`:

```bash
sudo mkdir -p /usr/local/bin && sudo ln -sf /Applications/Pitlane.app/Contents/MacOS/pit /usr/local/bin/pit
```

**Linux (x86_64).** Install the `.deb` (Debian, Ubuntu), which also puts `pit` at `/usr/bin/pit`, or run the `.AppImage`:

```bash
sudo apt install ./Pitlane_*_amd64.deb
# or
chmod +x Pitlane_*_amd64.AppImage && ./Pitlane_*_amd64.AppImage
```

With the AppImage, install the CLI with `cargo install --git https://github.com/matheussartori/pitlane pit`.

**Windows (x86_64).** Run `Pitlane_*_x64-setup.exe`. It is not signed yet, so SmartScreen asks first: More info, then Run anyway. It installs for your user in `%LOCALAPPDATA%\Pitlane`, with `pit.exe` beside the app; put that folder on your `PATH`:

```powershell
[Environment]::SetEnvironmentVariable("Path", "$env:LOCALAPPDATA\Pitlane;" + [Environment]::GetEnvironmentVariable("Path", "User"), "User")
```

### From source

```bash
git clone https://github.com/matheussartori/pitlane.git
cd pitlane

# CLI (the Claude Code MCP server uses this binary too)
cargo install --path crates/pit

# Desktop app, in development
cd apps/desktop
npm install
npx tauri dev
```

The first `tauri dev` downloads the pinned code-server and the Whisper model (about 550 MB) into `src-tauri/resources/`.

### Build a release from source

```bash
cd apps/desktop
npx tauri build
# → target/release/bundle/ at the repository root: macos/Pitlane.app and dmg/*.dmg
```

The bundle includes the `pit` sidecar, code-server and the Whisper model. It is not signed or notarized yet, so it runs without a Gatekeeper warning only on the machine that built it.

The Linux and Windows installers build on a Mac too, in Docker (Docker Desktop running), with `scripts/dist.sh`:

```bash
cd apps/desktop
scripts/dist.sh linux   # .deb and .AppImage for x86_64
scripts/dist.sh win     # the setup .exe for x86_64, cross-compiled with cargo-xwin
scripts/dist.sh mac     # the .dmg, on this Mac
scripts/dist.sh all
# → target/dist/<platform>/ at the repository root
```

The Windows build downloads the MSVC CRT and Windows SDK through xwin, which accepts Microsoft's licence for them. Cargo, npm and the build folders stay in Docker volumes (`pitlane-dist-*`), so later builds are incremental.

### Set up a repository

In each repository, write the branch flow and connect Claude Code:

```bash
cd ~/code/your-repo
pit init                              # writes .pitlane/flow.toml and turns on git rerere
claude mcp add pitlane -- pit mcp     # lets Claude Code create and update cards
```

Through that server an agent can list, read, add, change and delete cards, ask you questions, add notes, message a run and read a card's briefing.

## Configuration

| File | Scope | Purpose |
| --- | --- | --- |
| `.pitlane/flow.toml` | per repo, committed | Branch flow, worktree setup, checks, judge, agent tools and permission mode |
| `~/.pitlane/routing.toml` | per machine | Accounts, model preferences and fallback route |

A trimmed `flow.toml` (`pit init` writes the full template with comments):

```toml
[flow]
base        = "main"   # new branches always start from a freshly fetched origin/main
integration = ["dev"]  # stages before production, in order (["dev", "pre-prod"]); [] for none
production  = "main"
forbid      = [{ merge = "dev", into = "main" }]

[worktree]
copy       = [".env"]
clone_deps = ["node_modules"]   # copy-on-write clones; left out, each ignored node_modules is found by itself (node_modules = false turns that off)
setup      = "npm install --prefer-offline"

[verify]
commands   = ["npm test", "npm run lint"]
judge      = true
max_rounds = 3

[delivery]
clean       = true   # concluding into main deletes its branches and worktrees, in every repository
sync        = true   # then main is merged into each stage before it, so they match again
drop_landed = true   # a card's lane goes once it landed in the delivery's branch

[run]
agent           = "claude"   # claude, codex or antigravity, for cards that pick nobody
# model         = "opus"     # as that agent's CLI names it; its default when absent
# effort        = "high"
allow           = ["Bash(npm test:*)"]
permission_mode = "auto"
sandbox         = true
brief           = true
```

## CLI reference

`pit --help` lists everything. The main commands:

| Area | Commands |
| --- | --- |
| Setup | `pit init [--force]` |
| Lanes | `pit lanes`, `pit new <branch> [--card N]`, `pit ship [--to main]`, `pit clean [--dry-run \| --undo <branch>]` |
| Cards | `pit card add \| list \| show \| move \| done \| ask \| answer \| link` |
| Runs | `pit run <card>`, `pit run-all`, `pit runs`, `pit log <run> -f`, `pit say`, `pit stop`, `pit resume`, `pit continue` |
| Approvals | `pit approvals`, `pit allow <run> [--run-wide \| --always]`, `pit deny <run> -m "…"` |
| Review | `pit review \| approve \| changes -m "…" \| discard <card>` |
| Merge queue | `pit queue`, `pit enqueue <branch> [--to main]`, `pit dequeue <id>` |
| Planning | `pit index`, `pit brief <card>`, `pit plan` |
| Accounts | `pit accounts`, `pit account add \| login \| use` |
| Telegram | `pit telegram`, `pit telegram token \| pair \| on \| off \| unpair` |
| Plumbing | `pit daemon`, `pit mcp` |

## Where Pitlane keeps data

Pitlane does not write anything into your repository except `.pitlane/flow.toml`.

```
~/.pitlane/
├── boards/<repo-key>/   cards (*.md, TOML front matter), decisions.md, deleted/
├── runs/<id>/           meta, raw events, timeline, briefing, handoff, verify.json
├── wt/<repo>/<branch>/  worktrees
├── index/               tree-sitter symbol index
├── reports/             delivery reports
├── deliveries/          each delivery: its branch, rounds, open or concluded
├── queue.json           merge queue (survives restarts)
├── routing.toml         accounts and model route
├── profiles/            sign-ins of the extra Claude accounts, written by Claude Code itself
├── performance.json     how the machine is shared
├── presence.json        here or away
├── pitd.log             the daemon's log
├── trash.jsonl          what `pit clean` removed (undo for 30 days)
├── telegram.json        the Telegram bot's token and paired chat (only you can read it)
└── pitd.sock            daemon socket
```

The board key is the normalized remote URL. Moving the folder or cloning the repo again keeps the same board.

## Development

```bash
npm install                        # once, at the repository root: installs the commit-msg hook
cargo test                         # workspace tests (temporary git repos)
cargo clippy --workspace           # keep it clean
cd apps/desktop && npm run build   # type-check and bundle the UI

# UI only, in a browser, with fixture data
cd apps/desktop && npm run dev     # add ?state=loading|empty|error
```

Conventions:

- Don't run `cargo fmt`. The repository is not rustfmt-formatted, and running it rewrites dozens of files.
- UI text is in English. Every string goes through `t()`, and translations live in `apps/desktop/src/locales/`.
- UI work follows the locked design system in [`design/design.md`](design/design.md).
- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org) (`type(scope): subject`, then an optional prose body). commitlint checks every message in the `commit-msg` hook and rejects the commit when it doesn't match.

## Project layout

```
crates/
  pit-core/        all logic: cards, lanes, git, flow, index, brief, plan, queue, deliveries, accounts, verify
  pitd/            daemon: run supervisor, Run all, presence, performance, Telegram bot
  pit/             CLI, the MCP server, and the bridge to Codex and Antigravity
apps/desktop/
  src/             Solid UI (one file per screen)
  src-tauri/       Tauri backend: PTY, dictation, code-server, preview, daemon client
  scripts/         fetch code-server and Whisper, build the pit sidecar
  vscode-bridge/   bundled VS Code extension (⌘L "Ask Claude about this")
design/            design system: tokens, base and component CSS, specimen
tools/bench/       replay benchmark for the briefing
tools/screenshots.sh  retakes the README screenshots in .github/assets
```

## Design principles

- **A pit wall.** Every lane is visible, and only the ones that need you light up. Green means "your turn" and nothing else.
- **Local first.** No Pitlane account, no server, telemetry only if you opt in.
- **Official CLIs only.** Agents are the unmodified Claude Code, Codex and Antigravity CLIs, using your own logins.
- **Visible and stoppable.** Every session Pitlane starts can be watched and stopped, and nothing runs after the app closes.
- **Ask once.** All questions come before the work starts, and then Run all does not stop to ask again.

## Roadmap

- Stable macOS, Linux and Windows versions. They still have known issues, and they come first.
- Signed builds: notarized on macOS, signed on Windows.
- Apple Silicon Linux and ARM Windows builds.
- More agents, and the analysis and the judge by any of them.

## Contributing

Contributions are welcome. In short:

1. For anything bigger than a small fix, [open an issue](../../issues/new/choose) first so we can agree on the approach.
2. Fork, branch, run `npm install` at the root once, and keep `cargo test`, `cargo clippy --workspace` and `npm run build` passing. Don't run `cargo fmt`.
3. Write [Conventional Commits](https://www.conventionalcommits.org) messages; the `commit-msg` hook checks them.
4. Open a pull request that says what changes for the user.

[CONTRIBUTING.md](CONTRIBUTING.md) has the details. Please follow the [code of conduct](CODE_OF_CONDUCT.md), and report security issues privately as described in [SECURITY.md](SECURITY.md).

## Documentation

- [`design/design.md`](design/design.md) and [`design/index.html`](design/index.html): design system and live specimen.
- [`CONTRIBUTING.md`](CONTRIBUTING.md): how to contribute and the rules every change keeps.

## Acknowledgements

Pitlane stands on [Claude Code](https://github.com/anthropics/claude-code), [Codex](https://github.com/openai/codex), Antigravity, [Tauri](https://tauri.app), [Solid](https://www.solidjs.com), [code-server](https://github.com/coder/code-server), [xterm.js](https://xtermjs.org), [whisper.cpp](https://github.com/ggml-org/whisper.cpp) and [tree-sitter](https://tree-sitter.github.io).

## License

[MIT](LICENSE) © Matheus Sartori

Pitlane is an independent project, not affiliated with or endorsed by Anthropic, OpenAI or Google. Claude and Claude Code are trademarks of Anthropic; Codex and Antigravity belong to OpenAI and Google.
