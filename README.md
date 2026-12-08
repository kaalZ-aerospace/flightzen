# FlightZen

[![CI](https://github.com/kaalZ-aerospace/flightzen/actions/workflows/ci.yml/badge.svg)](https://github.com/kaalZ-aerospace/flightzen/actions/workflows/ci.yml)

**FlightZen: spacecraft packet dictionaries as code.**

Calm before flight: catch dictionary errors on the ground, so nothing surprises you in orbit.

FlightZen treats your telemetry and telecommand definitions like source code. Keep them in a `.flightzen` file, lint them in CI, and decode CCSDS packets and frames against them.

> Status: pre-release (v0.1 in development). Interfaces may change before v0.1.

## What it does

| Command | What it does | Status |
| :--- | :--- | :--- |
| `flightzen lint` | Overlapping bit fields, APID collisions, impossible lengths, endianness mistakes, missing units, non-monotonic calibrations, out-of-range limits | ✅ |
| `flightzen decode` | Space packets or TM frames to JSONL/CSV; flags `CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH` | ✅ |
| `flightzen import` | Spreadsheet ICD (CSV / XLSX) to `.flightzen` | ✅ |
| `flightzen fmt` | Rewrite a dictionary in canonical form | ✅ |
| `flightzen diff` | Classify dictionary changes as PATCH / MINOR / BREAKING (CI gate) | v0.1 |
| `flightzen explain` | Paste hex, get a bit-by-bit breakdown; browser playground | v0.1 |
| `flightzen gen`, XTCE import | Code generation; XTCE 1.2 import | v0.2 |

## Quick start

```bash
cargo install --path crates/flightzen
flightzen lint fixtures/kz-sim-1.flightzen
flightzen decode --dict fixtures/kz-sim-1.flightzen fixtures/packets/nominal.hex
flightzen decode --dict fixtures/kz-sim-1.flightzen --frames fixtures/frames/nominal.hex --format csv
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

The full format is documented in [docs/dictionary-format.md](docs/dictionary-format.md). `fixtures/kz-sim-1.flightzen` is a complete synthetic reference mission (a 6U Earth-observation cubesat with about 200 parameters and 30 commands).

## Protocols

| Standard | Support |
| :--- | :--- |
| CCSDS 133.0-B Space Packet | Primary header, idle APID, sequence-gap detection |
| CCSDS 132.0-B TM Space Data Link | Frame header, VC demux, first-header-pointer packet extraction, OCF, FECF |
| CCSDS 131.0-B | Attached sync marker detection only |
| CCSDS 301.0-B time codes | CUC and CDS, decoded to TAI nanoseconds |
| ECSS-E-ST-70-41C PUS-C | TM and TC secondary headers (header only) |

## Crates

| Crate | What |
| :--- | :--- |
| [`flightzen-core`](crates/flightzen-core) | The library. `no_std` + `alloc`, **zero dependencies**, deterministic. Runs in WASM and on embedded targets. |
| [`flightzen`](crates/flightzen) | The CLI. Its only third-party dependency is `calamine` for XLSX import (default feature `xlsx`; build with `--no-default-features` for zero dependencies). |

## Design rules

- **Deterministic:** the same bytes and dictionary give the same output on any machine. FlightZen never reads the clock; onboard time comes from packet bytes.
- **TAI inside:** onboard time decodes to TAI nanoseconds since 1958-01-01.
- **Raw is kept:** every decoded value carries its raw value next to the engineering value.
- **Never panics on input:** parsers are property-tested and fuzzed (`fuzz/`).

## Contributing

FlightZen lives at [github.com/kaalZ-aerospace/flightzen](https://github.com/kaalZ-aerospace/flightzen). Issues and pull requests are welcome. FlightZen covers the *grammar* of spacecraft packets (parse, lint, diff, generate, explain). Replay, verdict and storage features are out of scope for this repository. Please do not attach real ICDs or captures that you are not allowed to share; use synthetic data.

## License

Copyright 2026 People of Product. Licensed under the [Apache License, Version 2.0](LICENSE).
