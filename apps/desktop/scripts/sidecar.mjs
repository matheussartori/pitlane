#!/usr/bin/env node
// Builds the `pit` CLI (which also runs Pitlane's daemon) and puts it where Tauri bundles external
// binaries: src-tauri/binaries/pit-<target>. The app runs the copy beside its own binary, so an
// installed Pitlane needs nothing on the PATH. `--release` for `tauri build`, debug for `tauri dev`.
// It builds for the triple Tauri builds for (TAURI_ENV_TARGET_TRIPLE): a Windows build made on
// Linux (scripts/dist.sh win) goes through cargo-xwin, like the app.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, chmodSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const release = process.argv.includes("--release");
const env = { ...process.env, PATH: `/opt/homebrew/opt/rustup/bin:${process.env.HOME}/.cargo/bin:${process.env.PATH}` };
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8", env }).match(/host: (\S+)/)[1];
const triple = process.env.TAURI_ENV_TARGET_TRIPLE || host;
const cross = triple !== host;
const windows = triple.includes("windows");
const build = windows && process.platform !== "win32" ? ["xwin", "build"] : ["build"];
execFileSync("cargo", [...build, "-q", "-p", "pit", ...(cross ? ["--target", triple] : []), ...(release ? ["--release"] : [])], { cwd: root, stdio: "inherit", env });
const out = join(here, "..", "src-tauri", "binaries");
mkdirSync(out, { recursive: true });
const exe = windows ? ".exe" : "";
const dest = join(out, `pit-${triple}${exe}`);
const targetDir = process.env.CARGO_TARGET_DIR || join(root, "target");
copyFileSync(join(targetDir, ...(cross ? [triple] : []), release ? "release" : "debug", `pit${exe}`), dest);
chmodSync(dest, 0o755);
console.log(`sidecar: pit (${release ? "release" : "debug"}) -> ${dest}`);
