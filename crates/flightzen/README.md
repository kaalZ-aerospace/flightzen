# flightzen

Command-line tool for [FlightZen](https://github.com/kaalZ-aerospace/flightzen): spacecraft packet dictionaries as code. Keep telemetry and telecommand definitions in a `.flightzen` file, lint and diff them in CI, and decode or explain CCSDS packets against them.

| Command | What it does |
| :--- | :--- |
| `flightzen lint` | Catch overlapping fields, APID collisions, impossible lengths and similar dictionary errors |
| `flightzen decode` | Space packets or TM frames to JSONL/CSV, with link and decode anomalies flagged |
| `flightzen explain` | Paste hex, get a bit-by-bit breakdown |
| `flightzen diff` | Classify dictionary changes as PATCH / MINOR / BREAKING; non-zero exit on breaking changes |
| `flightzen import` | Spreadsheet ICD (CSV / XLSX), XTCE 1.2, cFS EDS, F Prime JSON or C headers to `.flightzen` |
| `flightzen gen` | Generate a C99 header, Python module or XTCE 1.2 document from a dictionary |
| `flightzen fmt` | Rewrite a dictionary in canonical form |
| `flightzen completions` | Print a completion script for bash, zsh, fish or powershell |
| `flightzen rules` | List every lint code |

The XLSX importer is the only third-party dependency; build with `--no-default-features` for a zero-dependency binary.

## Licence

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
