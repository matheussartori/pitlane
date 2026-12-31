# Pitlane

AI coding-agent orchestrator: tasks, branches and terminal in one local desktop app. One Rust daemon (`pitd`) owns boards, worktrees, runs, the merge queue and quotas; thin UIs (Tauri desktop, `pit` CLI, `pit mcp`) talk to it. Overview and commands: `README.md`.

## Read first
- `design/design.md`: the locked design system. Any UI work follows it; `design/index.html` is the live specimen.
- `CONTRIBUTING.md`: the contribution rules every change keeps.

## Hard rules
- Agents are launched through their official, unmodified CLIs (`claude -p` stream-json). Pitlane never reads, copies, stores or proxies login tokens, and never uses subscription OAuth through an SDK.
- No automatic switching between accounts of the same provider. Automatic fallback only across models, providers, or to an API key (which always asks first).
- Three agents, each through its own CLI: Claude Code directly, Codex (`codex app-server`) and Antigravity (`agy acp`) through `pit agent`, which speaks Claude Code's stream-json to `pitd` so everything after it is the same code. A card may pick its AI, model and effort (`Card::engine`), else the repository's `[run] agent/model/effort`. Analysis, judge and talks are Claude Code's. Don't add other agents unasked.
- Branch flow per repo comes from `.pitlane/flow.toml`; new branches start from a freshly fetched `origin/main`. Merges go through the queue by git plumbing, never touching checkouts. One exception, decided on purpose: Run all's "A lane per card" into a lane lands each card by a local merge in that lane's worktree, without a push (`land_local`).
- `[flow] integration` is a list of stages before production, in order; it can be empty, and a stage the repository does not have is ignored (`Flow::keep_existing`). Never assume there is a dev.
- A run may work several cards (`RunMeta::with`, picked by `pit_core::group`): ask `works(card)` and `status_of(card)`, never compare `meta.card` alone.
- Nothing Pitlane starts is invisible or unstoppable, and nothing runs after the app closes.
- Local-first: no login, telemetry opt-in. Pitlane writes nothing into a repo except `.pitlane/flow.toml`; boards, runs and worktrees live in `~/.pitlane/`.

## Layout
- `crates/pit-core`: all logic, no UI. Git via the `git` CLI, not libgit2/gix.
- `crates/pitd`: daemon (tokio), run supervisor, Run all (`supervisor/batch.rs`; the app, `pit run-all` and the bot only ask and show), Unix socket `~/.pitlane/pitd.sock` (on Windows a loopback port plus a secret, written into that file).
- `pit_core::sys`: everything that differs between macOS, Linux and Windows (signals, process groups, the process table, the socket). Platform code goes there or behind `cfg`, never a bare `libc` call.
- `crates/pit`: CLI and the stdio MCP server (`pit mcp`, no SDK).
- `apps/desktop`: Tauri 2 + Solid + Vite. `src/` one file per screen; `src-tauri/` backend; `src/dev/` browser fixtures.

## Commands
- `cargo test` / `cargo clippy --workspace` (keep clippy clean); narrow with `-p pit-core` etc.
- `cd apps/desktop && npm run build` type-checks the UI; `npm run dev` previews it in a browser with fixtures (`?state=loading|empty|error`).
- `cd apps/desktop && npx tauri dev` / `npx tauri build`. Installers for every platform from this Mac: `scripts/dist.sh mac|linux|win|all` (Linux and Windows in Docker, Windows through cargo-xwin) → `target/dist/`. After changing `pit`, `cargo install --path crates/pit` so Claude Code's MCP uses the new binary.
- Homebrew rustup is keg-only: `/opt/homebrew/opt/rustup/bin` must be on `PATH`.

## Conventions
- Never run `cargo fmt`: the repo isn't rustfmt-formatted and it rewrites dozens of files.
- Other sessions edit this same checkout: stage only your own files, never `git add -A`.
- Work on `main`; commit and push at the end of each delivery. Commit messages follow Conventional Commits (`type(scope): subject`, enforced by commitlint in the husky `commit-msg` hook; `npm install` at the root sets it up), with an optional prose body describing the user-visible change; no `Co-Authored-By` trailer. Never bypass the hook with `--no-verify`.
- On screen (app, Telegram, daemon messages) a card is a **task** ("tarefa") and a lane a **branch**; code, files, MCP tools and `pit` commands keep card and lane.
- UI copy is English, through `t()`; Portuguese lives in `apps/desktop/src/locales/pt`. Reply to the user in Portuguese.
- This repo's board is outside the repo: read and change cards only through the `pitlane` MCP tools.
