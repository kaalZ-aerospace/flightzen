# CLAUDE.md — Rules for AI agents in the FlightZen repo

FlightZen is an open-source (Apache-2.0) Rust toolkit for spacecraft packet dictionaries: lint, decode, diff and explain CCSDS packets. Agents (Claude Code, Cursor, Devin) and humans follow the same rules.

## Scope: FlightZen is grammar, not judgment

| In this repo (open) | Never in this repo |
| :--- | :--- |
| Dictionary model, `.flightzen` reader/writer | Replay engines or replay logic |
| Bit codec, CCSDS packet/frame parsers, CRC, time codes | Verdict / command-checking logic or rules |
| `lint`, `decode`, `diff`, `explain`, ICD import | Storage, segment logs, multi-user, auth, reports |
| Synthetic fixtures (KZ-SIM-1) | Real ICDs, real captures, customer data, secrets |

Pull requests that add replay or verdict logic are declined.

## Invariants (do not break)

1. **`flightzen-core` is `no_std` + `alloc` with zero dependencies.** No `[dependencies]` in `crates/flightzen-core/Cargo.toml`, ever. Dev-dependencies (proptest) are fine. CI checks both, plus a `thumbv7em-none-eabihf` build.
2. **Determinism.** Same bytes + same dictionary gives bit-identical output on any machine. Never read the wall clock, environment or randomness inside `flightzen-core`. Use Horner/linear maths only in calibrations (no `sin`, `exp`, `powf`), so results do not depend on the platform `libm`.
3. **Time is TAI.** Onboard time decodes to TAI nanoseconds since 1958-01-01 using the dictionary epoch; UTC only at a UI. Onboard time and ground receive time are separate values.
4. **The dictionary is the single source of truth.** Decoders and fixtures derive from the `.flightzen` file; nothing hand-copies field layouts.
5. **Raw is kept.** Decoded output always carries the raw value next to the engineering value.
6. **Parsers never panic** on any input. Return errors. Fuzz targets in `fuzz/` enforce this.
7. **Model v0 is frozen.** Types in `crates/flightzen-core/src/model.rs` change only additively; anything else bumps `MODEL_VERSION` and needs a written decision.

## Conventions

- Bits are numbered MSB-first (CCSDS). Field `offset_bits` is relative to the start of application data, after the secondary header.
- Lint codes are `FZ0xx`, stable once released; add new codes, never reuse old ones. List them in `lint::RULES`.
- Anomaly codes (`CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH`, ...) are stable strings.
- Product name in prose is **FlightZen** (capital F, capital Z). Crate, binary and repo are `flightzen`.
- GitHub home is `kaalZ-aerospace/flightzen`. Copyright holder stays "People of Product", which owns the IP.

## Before committing

```bash
cargo fmt --all
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo run -q -p flightzen -- lint fixtures/kz-sim-1.flightzen
```

If you change `fixtures/kz-sim-1.flightzen`, regenerate golden fixtures with `python3 fixtures/tools/gen_fixtures.py` and review the diff.

Small, logical commits. Do not add a git remote, publish crates or make the repo public; those are maintainer decisions.
