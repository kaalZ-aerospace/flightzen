#!/usr/bin/env bash
# pre-commit entry point (.pre-commit-hooks.yaml, language: script). Builds
# flightzen once inside pre-commit's clone of this repository, then runs it.
# (pre-commit's `language: rust` cannot build from a workspace root.)
set -e
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$here/target/pre-commit"
if [ ! -x "$root/bin/flightzen" ] && [ ! -x "$root/bin/flightzen.exe" ]; then
  if ! command -v cargo >/dev/null; then
    echo "flightzen pre-commit hook: cargo not found (install Rust from https://rustup.rs)" >&2
    exit 1
  fi
  echo "flightzen pre-commit hook: building flightzen (first run only)..." >&2
  cargo install --locked --quiet --path "$here/crates/flightzen" --root "$root"
fi
exec "$root/bin/flightzen" "$@"
