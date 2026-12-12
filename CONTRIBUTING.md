# Contributing to FlightZen

Thanks for helping. FlightZen covers the *grammar* of spacecraft packets: parse, lint, diff, explain and (later) generate. This page says how to build it, how to add a lint rule, what data you may use and the terms your contribution comes under.

## Build and test

You need stable Rust 1.89 or newer.

```bash
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all --check
```

CI runs all three on Linux, macOS and Windows. It also builds `flightzen-core` for a `no_std` target (`thumbv7em-none-eabihf`), checks that it has zero dependencies, builds the WASM playground and runs the fuzz targets briefly.

| Area | Command |
| :--- | :--- |
| Fuzzing (needs nightly) | `cargo install cargo-fuzz` then `cargo +nightly fuzz run decode_packets` (see [fuzz/README.md](fuzz/README.md)) |
| Playground | `rustup target add wasm32-unknown-unknown`, then `scripts/build-playground.sh` |
| Golden fixtures | After changing `fixtures/kz-sim-1.flightzen`, run `python3 fixtures/tools/gen_fixtures.py` and review the diff |

## Rules the code keeps

- **`flightzen-core` stays `no_std` + `alloc` with zero dependencies.**
- **Deterministic:** the same bytes and dictionary give the same output everywhere. Never read the clock.
- **Time is TAI inside.** Onboard time decodes to TAI nanoseconds since the dictionary epoch; UTC only at the UI.
- **The dictionary is the single source of truth.** Decoders and fixtures derive from the `.flightzen` file; never hand-copy field layouts.
- **Model v0 is additive-only.** Types in `crates/flightzen-core/src/model.rs` may gain fields but never change meaning; anything else bumps `MODEL_VERSION`.
- **Never panic on input.** Parsers return errors. New parsing code needs a property test or a fuzz target.
- **No `unsafe`** (the WASM crate's exports are the only exception, and they contain no `unsafe` blocks).

## Adding a lint rule

Lint codes `FZ001` to `FZ016` are stable: never renumber or reuse a code.

1. Take the next free code (`FZ016`, …).
2. Add it to `RULES` in [crates/flightzen-core/src/lint.rs](crates/flightzen-core/src/lint.rs) with a one-line description. `flightzen rules` prints this list.
3. Implement the check in `lint.rs`, with a clear message and the path of the offending item (for example `packet[EPS_HK].field[batt_temp]`).
4. Add unit tests in `lint.rs`: one dictionary that triggers it and one that does not.
5. Keep `fixtures/kz-sim-1.flightzen` lint-clean.
6. Add the code to the table in [docs/dictionary-format.md](docs/dictionary-format.md) and a line to [CHANGELOG.md](CHANGELOG.md).

## Data: synthetic only

- Use synthetic dictionaries and packets only, like the `KZ-SIM-1` reference mission in `fixtures/`.
- **Never** add or attach real ICDs, real telemetry or command captures, or anything that is export-controlled (ITAR/EAR) or covered by an NDA. This applies to issues and pull requests too.
- Before pasting hex or a dictionary into an issue, sanitise it: rename the mission and parameters and change the values.

## Out of scope

Replay, verdict and storage features (segment logs, multi-user servers, auth, reports) do not belong in this repository. Pull requests that add them will be closed.

## Scope & Export Compliance Notice

This project is a ground-side developer utility implementing publicly available, international CCSDS data-exchange standards. It contains no cryptographic functionality, flight software, or proprietary mission data.

By contributing to this repository, you confirm that your contributions are original or properly licensed under Apache-2.0 and do not contain proprietary, confidential, or export-controlled technical data (including ITAR, EAR, or SCOMET-controlled specifications).

## Contribution terms

FlightZen is licensed under the [Apache License 2.0](LICENSE). We use *inbound = outbound*: as Section 5 of the license says, any contribution you intentionally submit is licensed under the same Apache-2.0 terms, with no extra conditions. You must have the right to submit it. No CLA is needed.

## Pull requests

- Keep them small and focused; one logical change per commit.
- Fill in the checklist in the pull request template.
- Add a line under `Unreleased` (or the upcoming version) in [CHANGELOG.md](CHANGELOG.md) for anything users will notice.

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security issues privately, as described in [SECURITY.md](SECURITY.md).
