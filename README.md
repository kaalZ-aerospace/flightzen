<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/flightzen-readme-banner-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/flightzen-readme-banner-light.svg">
    <img alt="FlightZen: spacecraft packet dictionaries as code" src="assets/brand/flightzen-readme-banner-light.svg" width="100%">
  </picture>
</h1>

[![CI](https://github.com/kaalZ-aerospace/flightzen/actions/workflows/ci.yml/badge.svg)](https://github.com/kaalZ-aerospace/flightzen/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/flightzen.svg)](https://crates.io/crates/flightzen)
[![docs.rs](https://img.shields.io/docsrs/flightzen-core.svg)](https://docs.rs/flightzen-core)
[![release](https://img.shields.io/github/v/release/kaalZ-aerospace/flightzen.svg)](https://github.com/kaalZ-aerospace/flightzen/releases)
[![license](https://img.shields.io/crates/l/flightzen.svg)](LICENSE)

**FlightZen: spacecraft packet dictionaries as code.**

Calm before flight: catch dictionary errors on the ground, so nothing surprises you in orbit.

FlightZen treats your telemetry and telecommand definitions like source code. Keep them in a `.flightzen` file, lint them in CI, and decode CCSDS packets and frames against them. [Why FlightZen](docs/why-flightzen.md) makes the case from the pains it removes.

> Status: v0.4.0. Interfaces may change before 1.0; breaking changes are listed in the [changelog](CHANGELOG.md).

## What it does

| Command | What it does | Status |
| :--- | :--- | :--- |
| `flightzen init` | Scaffold a starter dictionary — `[mission]` block plus `--packet`/`--command` stubs — lint-clean out of the box | ✅ |
| `flightzen lint` | Overlapping bit fields, APID collisions, impossible lengths, endianness mistakes, missing units, non-monotonic calibrations, out-of-range limits | ✅ |
| `flightzen decode` | Space packets or TM/AOS frames to JSONL/CSV; flags `CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH` | ✅ |
| `flightzen import` | Spreadsheet ICD (CSV / XLSX), XTCE 1.2/1.3 or cFS EDS (`.xml`), an F Prime JSON dictionary (`.json`), or C header structs (`.h`) to `.flightzen`; anything the source can say that the model cannot is reported, never guessed | ✅ |
| `flightzen fmt` | Rewrite a dictionary in canonical form | ✅ |
| `flightzen diff` | Classify dictionary changes as PATCH / MINOR / BREAKING; exits non-zero on breaking changes (CI gate) | ✅ |
| `flightzen verify` | Decode a recorded capture and compare it with a committed golden file; exits non-zero when a decoded value moved — the data half of the CI gate ([docs](docs/ci.md#verify-golden-decode)) | ✅ |
| `flightzen sim` | Generate valid synthetic packets (and commands) from the dictionary — seeded, honouring enums, ids, defaults and limit bands; pipes straight into `decode`/`verify` — a whole capture pipeline with no hardware | ✅ |
| `flightzen explain` | Paste hex, get a bit-by-bit breakdown; also runs in the browser [playground](playground/) | ✅ |
| CI integration | GitHub Action, GitLab CI template and pre-commit hooks; `--format github` / `gitlab` annotate the exact dictionary line ([docs](docs/ci.md)) | ✅ |
| `flightzen gen` | A C99 header, a Python module or an XTCE 1.2/1.3 document from the dictionary; generated decoders match `flightzen decode` bit for bit ([docs](docs/codegen.md)) | ✅ |
| `flightzen book` | The data book: a Markdown ICD — mission block, calibrations, field/argument tables with bit offsets, units, limits and enum states; deterministic, commits cleanly | ✅ |
| `flightzen sign` / `keygen` | Ed25519-sign a dictionary (canonical form — `fmt`-safe); every command refuses a signed file that fails verification ([docs](docs/dictionary-format.md#signature-provenance)) | ✅ |
| `flightzen completions` | Print a completion script for bash, zsh, fish or powershell | ✅ |
| VS Code extension | Syntax highlighting, lint diagnostics at the flagged line, `fmt` formatting and the data-book preview — the CLI is the language server ([editors/vscode](editors/vscode)) | ✅ |

## 10-second demo

Paste 11 bytes of hex, get every bit explained:

![flightzen explain turning 11 bytes of hex into a bit-by-bit breakdown](assets/demo/flightzen-explain.gif)

```console
$ flightzen explain --dict fixtures/kz-sim-1.flightzen 18c8c00000042f11010001
packet 0 @ octet 0: PING — primary header
          0-2  000                   version                       0
            3  1                     type                          TC (telecommand)
            4  1                     secondary header flag         present
         5-15  000 1100 1000         APID                          0x0C8 = 200 PING
        16-17  11                    sequence flags                unsegmented
        18-31  00 0000 0000 0000     packet name / sequence count  0
        32-47  0000 0000 0000 0100   packet data length            4 → data field is 5 octets (packet 11 octets)

PUS-C TC secondary header
        48-51  0010                  PUS version                   2
        52-55  1111                  acknowledgement flags         1111
        56-63  0001 0001             service type                  17
        64-71  0000 0001             message subtype               1
        72-87  0000 0000 0000 0001   source id                     1
```

Catch a silently moved field before it reaches orbit. Lint passes, `diff` fails the build:

```console
$ flightzen diff fixtures/kz-sim-1.flightzen fixtures/diff/kz-sim-1-moved-field.flightzen
BREAKING packet[EPS_HK].field[batt_soc]: offset_bits 48 -> 32
BREAKING packet[EPS_HK].field[batt_temp]: offset_bits 32 -> 40

FAIL: KZ-SIM-1 1.0.0 -> 1.0.0: BREAKING (2 breaking, 0 minor, 0 patch)
version: declares no bump, changes need a major bump (FAIL)
breaking changes are not allowed (pass --allow-breaking with a major version bump)
$ echo $?
1
```

The same break, caught on film — watch the full demo:

[![FlightZen demo video: don't let a moved field reach orbit](assets/demo/flightzen-demo-thumbnail.jpg)](https://lnkd.in/p/dvV_SyAA)

## Install

Prebuilt binaries are attached to each [release](https://github.com/kaalZ-aerospace/flightzen/releases) — no Rust toolchain needed:

```bash
# linux x86_64 (static musl build); see the release page for macOS and Windows
curl -LO https://github.com/kaalZ-aerospace/flightzen/releases/latest/download/flightzen-x86_64-unknown-linux-musl.tar.gz
curl -LO https://github.com/kaalZ-aerospace/flightzen/releases/latest/download/flightzen-x86_64-unknown-linux-musl.tar.gz.sha256
sha256sum -c flightzen-x86_64-unknown-linux-musl.tar.gz.sha256   # verify checksum
tar -xzf flightzen-x86_64-unknown-linux-musl.tar.gz
sudo mv flightzen /usr/local/bin/
```

Each archive also ships the shell completions and a man page (`docs/flightzen.1`); or generate completions on the fly:

```bash
flightzen completions bash > ~/.local/share/bash-completion/completions/flightzen
flightzen completions zsh  > "${fpath[1]}/_flightzen"
flightzen completions fish > ~/.config/fish/completions/flightzen.fish
flightzen completions powershell   # paste into $PROFILE
```

Or via package managers:

```bash
brew tap kaalz-aerospace/tap                      # macOS / Linux (Homebrew)
brew trust kaalz-aerospace/tap && brew install flightzen
scoop bucket add kaalz https://github.com/kaalZ-aerospace/scoop-bucket
scoop install flightzen                           # Windows (Scoop)
cargo install flightzen                           # crates.io (Rust 1.89+)
cargo install --path crates/flightzen             # from a clone
pip install flightzen                             # PyPI — Python API
npm install flightzen                             # npm — JS API + CLI shim (WASM, no native code)
```

The `pip` package gives Python `lint`/`decode`/`diff`/`explain`/`gen`/`fmt` returning plain dicts; the `npm` package gives the same calls in Node ≥ 18 or a browser (the core compiled to WASM — no addon, no download) plus an `npx flightzen` shim.

Each release also ships an **offline bundle** per platform (`flightzen-<platform>-offline.tar.gz` / `.zip`): binary, man page, completions, every doc and the KZ-SIM-1 fixtures — for air-gapped ground networks. And flightzen makes **no network calls**: it does file parsing and bit math only — the CI `zero-deps` job runs `ci/check-no-network.sh`, which proves the binary has no socket/HTTP/TLS code and no networking crates in its dependency tree.

## Quick start

New here? [docs/getting-started.md](docs/getting-started.md) walks through install to CI in about five minutes, and [docs/faq.md](docs/faq.md) answers by role — flight software, ground segment, systems, test, managers and contributors.

```bash
flightzen lint fixtures/kz-sim-1.flightzen
flightzen decode --dict fixtures/kz-sim-1.flightzen fixtures/packets/nominal.hex
flightzen decode --dict fixtures/kz-sim-1.flightzen --frames fixtures/frames/nominal.hex --format csv
flightzen explain --dict fixtures/kz-sim-1.flightzen --input fixtures/packets/faults.hex
flightzen diff fixtures/kz-sim-1.flightzen fixtures/diff/kz-sim-1-v1.1.0.flightzen
```

### Playground

The same core compiles to WebAssembly (`wasm/`, no wasm-bindgen, no JS dependencies). [`playground/`](playground/) is a static page: paste hex, pick a dictionary, see every bit. Nothing leaves the browser.

```bash
rustup target add wasm32-unknown-unknown
scripts/build-playground.sh            # writes target/playground/
python3 -m http.server -d target/playground 8000
```

## A `.flightzen` dictionary

```toml
[mission]
name = "KZ-SIM-1"
version = "1.4.0"
endianness = "big"
time_code = { kind = "CUC", coarse_octets = 4, fine_octets = 2, epoch = "2000-01-01T00:00:00 TAI" }

[[packet]]
name = "EPS_HK"
apid = 0x064
secondary_header = "pus_tm_v2"
service = 3
subservice = 25
rate_hz = 1

  [[packet.field]]
  name = "batt_voltage"
  offset_bits = 0
  type = "u16"
  calibration = { kind = "poly", coeffs = [0.0, 0.001] }
  unit = "V"
  limits = { warn = [6.8, 8.4], alarm = [6.4, 8.6] }

  [[packet.field]]
  name = "heater_state"
  offset_bits = 16
  type = "u1"
  enum = { 0 = "OFF", 1 = "ON" }
```

The full format is documented in [docs/dictionary-format.md](docs/dictionary-format.md). Importing from spreadsheets, XTCE, cFS EDS, F Prime or C headers is covered in [docs/importing.md](docs/importing.md), generating C, Python and XTCE in [docs/codegen.md](docs/codegen.md), and CI gates in [docs/ci.md](docs/ci.md). What FlightZen claims — and what it does not — is written down in [docs/claims.md](docs/claims.md), and [docs/landscape.md](docs/landscape.md) analyses where it stands against the surveyed tools (ground systems, decode libraries, dictionary formats). `fixtures/kz-sim-1.flightzen` is a complete synthetic reference mission (a 6U Earth-observation cubesat with about 200 parameters and 30 commands). [`dictionaries/`](dictionaries/) holds curated dictionaries from licensed public sources — NASA cFE EDS, the FPP reference deployment, a PUS-C services skeleton — to adapt rather than start from blank; [docs/heritage.md](docs/heritage.md) records the flown-mission lineage behind those formats. Agent hosts can use the tools directly through the bundled [MCP server](docs/mcp.md) (`npx -y -p flightzen flightzen-mcp`).

## Protocols

| Standard | Support |
| :--- | :--- |
| CCSDS 133.0-B Space Packet | Primary header, idle APID, sequence-gap detection |
| CCSDS 132.0-B TM Space Data Link | Frame header, VC demux, first-header-pointer packet extraction, OCF, FECF |
| CCSDS 732.0-B AOS Space Data Link | 10-bit SCID, 24-bit VC count, M_PDU packet zone, insert zone, OCF, FECF; `fhec` carried not corrected |
| CCSDS 232.0-B TC Telecommand | Self-delimiting frames, segment-header sequence flags (packet spanning), BC control frames skipped, FECF |
| CCSDS 732.1-B USLP | Variable primary header (4–14 octets), 16-bit SCID, 0–7-octet VC counts, TFDZ rules 000/111, truncated frames, CRC-16 or Proximity-1 CRC-32 |
| CCSDS 131.0-B | Attached sync marker detection only |
| CCSDS 301.0-B time codes | CUC and CDS, decoded to TAI nanoseconds |
| ECSS-E-ST-70-41C PUS-C | TM and TC secondary headers (header only) |

## Crates

| Crate | What |
| :--- | :--- |
| [`flightzen-core`](crates/flightzen-core) | The library. `no_std` + `alloc`, **zero dependencies**, deterministic. Runs in WASM and on embedded targets. |
| [`flightzen-wasm`](wasm) | WebAssembly exports of `explain` and `lint` for the playground. Not published. |
| [`flightzen`](crates/flightzen) | The CLI. Its only third-party dependency is `calamine` for XLSX import (default feature `xlsx`; build with `--no-default-features` for zero dependencies). |

## Design rules

- **Deterministic:** the same bytes and dictionary give the same output on any machine. FlightZen never reads the clock; onboard time comes from packet bytes.
- **TAI inside:** onboard time decodes to TAI nanoseconds since 1958-01-01.
- **Raw is kept:** every decoded value carries its raw value next to the engineering value.
- **Never panics on input:** parsers are property-tested and fuzzed (`fuzz/`).

## Contributing

Issues and pull requests are welcome at [github.com/kaalZ-aerospace/flightzen](https://github.com/kaalZ-aerospace/flightzen).

- [CONTRIBUTING.md](CONTRIBUTING.md): build and test, adding a lint rule, data rules and contribution terms (Apache-2.0, inbound = outbound).
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md): Contributor Covenant 2.1.
- [SECURITY.md](SECURITY.md): report vulnerabilities privately.

FlightZen covers the *grammar* of spacecraft packets (parse, lint, diff, generate, explain). Replay, verdict and storage features are out of scope for this repository. Use synthetic data only: never attach real ICDs, captures or export-controlled material.

## Name and logo

The FlightZen name and trident logo are in [assets/brand](assets/brand/), with usage notes. The Apache-2.0 licence covers the code, not the name or logo.

## Scope & Export Compliance Notice

This project is a ground-side developer utility implementing publicly available, international CCSDS data-exchange standards. It contains no cryptographic functionality, flight software, or proprietary mission data.

By contributing to this repository, you confirm that your contributions are original or properly licensed under Apache-2.0 and do not contain proprietary, confidential, or export-controlled technical data (including ITAR, EAR, or SCOMET-controlled specifications).

## License

FlightZen is a [kaalZ aerospace](https://github.com/kaalZ-aerospace) product. Copyright 2026 People of Product. Licensed under the [Apache License, Version 2.0](LICENSE) — the license covers the code and documentation, not the FlightZen or kaalZ aerospace names and logos (see [NOTICE](NOTICE)).
