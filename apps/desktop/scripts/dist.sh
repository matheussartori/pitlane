#!/usr/bin/env bash
# Builds Pitlane's installers on this machine, into target/dist/<platform>/ at the repository root.
#   scripts/dist.sh mac      this Mac: Pitlane.app and the .dmg (npx tauri build)
#   scripts/dist.sh linux    in Docker: .deb and .AppImage for x86_64
#   scripts/dist.sh win      in Docker, cross-compiled with cargo-xwin: the setup .exe for x86_64
#   scripts/dist.sh all      the three
# The Docker builds need Docker Desktop running. Cargo, npm, the build folder and the fetched
# code-server stay in Docker volumes (pitlane-dist-*), so a second build is incremental; the
# Whisper model is fetched once on this machine and shared with them.
set -euo pipefail
cd "$(dirname "$0")/.."
desktop=$(pwd)
root=$(cd ../.. && pwd)
out=$root/target/dist
# Only this version's installers are copied: the build folders keep those of earlier versions.
version=$(node -p 'require("./src-tauri/tauri.conf.json").version')
export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"

mac() {
  npx tauri build
  rm -rf "$out/mac" && mkdir -p "$out/mac"
  cp "$root"/target/release/bundle/dmg/*_"$version"_*.dmg "$out/mac/"
}

in_docker() {
  local target=$1 dockerfile=$2 build=$3 bundles=$4
  local image=pitlane-dist-$target
  docker build -q --platform linux/amd64 -t "$image" -f "docker/$dockerfile" docker >/dev/null
  node scripts/whisper-model.mjs
  rm -rf "$out/$target" && mkdir -p "$out/$target"
  docker run --rm --platform linux/amd64 \
    -v "$root":/src \
    -v "pitlane-dist-$target-target":/target \
    -v pitlane-dist-cargo-registry:/usr/local/cargo/registry \
    -v "pitlane-dist-$target-xwin":/root/.cache/cargo-xwin \
    -v "pitlane-dist-$target-node":/src/apps/desktop/node_modules \
    -v "pitlane-dist-$target-res":/src/apps/desktop/src-tauri/resources \
    -v "$desktop/src-tauri/resources/whisper":/src/apps/desktop/src-tauri/resources/whisper:ro \
    -e CARGO_TARGET_DIR=/target \
    -w /src/apps/desktop "$image" bash -c "
      set -e
      npm ci --no-audit --no-fund --loglevel=error
      $build
      cp $bundles /src/target/dist/$target/
    "
}

linux() {
  in_docker linux linux.Dockerfile "npx tauri build" "/target/release/bundle/deb/*_${version}_*.deb /target/release/bundle/appimage/*_${version}_*.AppImage"
}

win() {
  in_docker win windows.Dockerfile "npx tauri build --runner cargo-xwin --target x86_64-pc-windows-msvc" "/target/x86_64-pc-windows-msvc/release/bundle/nsis/*_${version}_*.exe"
}

case ${1:-} in
  mac) mac ;;
  linux) linux ;;
  win) win ;;
  all) mac && linux && win ;;
  *) echo "usage: scripts/dist.sh mac|linux|win|all" >&2; exit 2 ;;
esac
echo "✓ installers in $out"
