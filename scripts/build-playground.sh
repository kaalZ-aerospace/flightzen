#!/usr/bin/env bash
# Builds the static playground into target/playground/ (or $1).
# Needs the wasm32-unknown-unknown target: rustup target add wasm32-unknown-unknown
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:-target/playground}"

cargo build -p flightzen-wasm --release --target wasm32-unknown-unknown

rm -rf "$out"
mkdir -p "$out/examples"
cp playground/index.html playground/app.js playground/style.css playground/flightzen.js "$out/"
cp assets/brand/flightzen-favicon.svg "$out/favicon.svg"
cp assets/brand/png/flightzen-favicon-32.png "$out/favicon-32.png"
cp assets/brand/flightzen-wordmark-dark.svg "$out/logo-dark.svg"
cp assets/brand/flightzen-wordmark-light.svg "$out/logo-light.svg"
cp target/wasm32-unknown-unknown/release/flightzen_wasm.wasm "$out/flightzen.wasm"
cp fixtures/kz-sim-1.flightzen "$out/kz-sim-1.flightzen"

# First record of a fixture: from its first '#' header up to the next one.
first() { awk '/^#/{n++} n==1' "$1"; }
nth() { awk -v k="$2" '/^#/{n++} n==k' "$1"; }
first fixtures/packets/nominal.hex   > "$out/examples/eps-hk.hex"
nth   fixtures/packets/faults.hex 2  > "$out/examples/crc-fail.hex"
first fixtures/frames/nominal.hex    > "$out/examples/frame.hex"
first fixtures/packets/commands.hex  > "$out/examples/command.hex"

echo "playground: $out ($(wc -c < "$out/flightzen.wasm" | tr -d ' ') byte wasm)"
