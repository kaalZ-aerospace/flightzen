#!/usr/bin/env bash
# Builds the npm package's WASM artifact and packs the tarball.
# Needs the wasm32-unknown-unknown target: rustup target add wasm32-unknown-unknown
# Usage: scripts/build-npm.sh            — build wasm, run smoke test, npm pack
#        scripts/build-npm.sh --no-test  — skip the smoke test
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build -p flightzen-wasm --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/flightzen_wasm.wasm npm/flightzen.wasm

if [ "${1:-}" != "--no-test" ]; then
  node npm/smoke.mjs
  node npm/mcp-smoke.mjs
fi

mkdir -p target/npm
(cd npm && npm pack --pack-destination ../target/npm >/dev/null)
echo "npm package: $(ls target/npm/flightzen-*.tgz | head -1)"
