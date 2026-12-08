# flightzen-core

Core library of [FlightZen](https://github.com/kaalZ-aerospace/flightzen): spacecraft packet dictionaries as code.

- `.flightzen` dictionary model (a strict TOML subset): packets, fields, calibrations, enums, limits, commands.
- CCSDS parsers: space packets, TM transfer frames (ASM, VC demux, first header pointer, OCF, FECF), PUS-C secondary headers.
- Bit-level codec, lint (codes FZ001–FZ016) and dictionary diff (PATCH / MINOR / BREAKING).
- Importers (spreadsheet ICD, XTCE 1.2, cFS EDS, F Prime JSON, C headers) and code generators (C99, Python, XTCE 1.2).
- `no_std` + `alloc`, zero runtime dependencies, `unsafe` forbidden.

For the command-line tool, install the [`flightzen`](https://crates.io/crates/flightzen) crate. Dictionary format: [docs/dictionary-format.md](https://github.com/kaalZ-aerospace/flightzen/blob/main/docs/dictionary-format.md).

## Licence

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
