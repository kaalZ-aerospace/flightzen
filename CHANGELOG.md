# Changelog

All notable changes to FlightZen. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow [Semantic Versioning](https://semver.org/).

## Unreleased

### Added

- `docs/claims.md`: the public claims policy — every statement FlightZen makes about itself, the evidence behind it and where it stops.
- `docs/dictionary-format.md`: formal stability commitment (model v0 additive-only, stable lint/diff/anomaly codes, migration promise via `fmt --migrate`).
- `docs/faq.md`: a plain-language "what do lint it, diff it mean" entry for first-time readers; an upstream/downstream answer for ground-segment and mission-control systems (TTCP/ACSS-class, COSMOS, Yamcs) — FlightZen compiles and verifies the interface contract; those systems execute it. Also the XTCE 1.2 export workflow: `gen --target xtce`, parity boundaries, and a release-tag CI snippet that attaches `mission-xtce.xml` to tagged releases.
- `tests/agreement.rs` (flightzen-core): the five-surface agreement harness. Random lint-clean dictionaries are driven through text round-trip, lint, semantic diff, encode/decode against the Rust decoder, and XTCE 1.2 export + re-import; every surface must agree bit for bit. It caught — and now guards — the round-trip fixes below.
- `flightzen verify --dict <DICT> <INPUT> [--golden <FILE>] [--bless]`: the data half of the CI gate. Decodes a recorded capture (packets or `--frames`) and compares every value with a committed golden JSONL file, defaulting to `<INPUT>.golden.jsonl`; `--bless` records it. Exits 1 with per-value paths (`event[0].values.batt_temp.eng: 26.71 -> -2504.29…`) when a decoded value moved; `dictionary_version` is the only ignored key. `flightzen_core::verify::compare` is the reusable comparison — documented in `docs/ci.md` with the review-event guidance for re-blessing.
- `flightzen sim --dict <DICT> [NAME]... [--count N] [--seed S] [--frames]`: hardware-free synthetic traffic. Emits every telemetry packet once when unnamed (or the named packets/commands, `--count` times each), as hex text (or `--binary`). Values honour enums, `id` matches, command defaults and limit/range bands — engineering values are drawn inside the band and inverted through the calibration — so output decodes anomaly-free and mostly NOMINAL. `--seed` (SplitMix64, in `flightzen_core::sim`) makes runs bit-reproducible on any machine; onboard time advances at each packet's `rate_hz`. `--frames` packs the telemetry into TM frames per `[mission].tm_frame` with first-header-pointer tracking and idle-packet fill. `sim | decode` and `sim | verify --bless` close the lint→sim→decode→verify loop with zero hardware. `Calibration::invert` is new: linear polynomials and monotonic tables only.
- `flightzen book <DICT> [-o <OUT>]`: the generated data book — a deterministic Markdown ICD (mission block, calibrations, a field table per packet and an argument table per command: bit offsets in `octet.bit+width` notation, types with endianness overrides, units, calibrations, limits/ranges, enum states, `id` discriminators). Refuses a dictionary with lint errors; output has no timestamp so it diffs cleanly in git next to the dictionary.
- `editors/vscode/`: the VS Code extension — syntax highlighting, `lint` diagnostics as squiggles at the resolved line (the new `"line"` key in `lint --format json`), Format Document via `fmt`, and a `FlightZen: Open Data Book` command previewing `book` output. Plain JavaScript over the CLI — no language server; the binary is the single source of truth. `locate::line` (new in flightzen-core, moved out of the CI module) resolves diagnostic paths to source lines, now ignoring whitespace around `=`.
- `fixtures/parity/` + `tests/parity.rs` (flightzen-core): the interop parity corpus. Committed `(dictionary, capture, golden)` cases — KZ-SIM-1; a little-endian mission with CDS time, a `custom` secondary header, an enumerated+calibrated field and argument defaults; two packets sharing an APID via `id` match; and fixed arrays/strings — are held to the same values on every decoder surface: the Rust decoder against the full `verify` golden; the generated C header (compiled with the host `cc`, `-ffp-contract=off`) and Python module against a `{name, values:{raw,eng}}` projection of it; and an XTCE export re-import against the full golden. "Generated decoders agree" is now a checkable claim, not an assertion.
- **Fixed arrays and fixed strings** in `type`: `scalar[N]` (`u8[16]`, `f32[4]`, `i2[8]`…) holds `N` contiguous scalar elements; `string[N]` is `N` octets of text, octet-aligned, decoded up to the first NUL. Decode emits one value per array element keyed `name[i]` (calibration, unit, limits and enum apply elementwise); a string's `raw` is its text. Sim writes arrays elementwise and generates printable strings; `gen` emits real arrays (`float quat[4]`, Python `list`) and NUL-terminated strings; XTCE rides `ArrayParameterType`/`ArrayArgumentType` (1-D, fixed indices, elementwise byte order) and `StringParameterType`/`StringArgumentType`, both directions. New lint code FZ017 flags calibration/enum/limits/range/default/endianness misused on a non-scalar member.
- **Sub-dictionary composition**: `import = ["shared/bus.flightzen"]` at the top of a dictionary merges other `.flightzen` files into it — shared platform packets and calibration libraries live once. Paths resolve relative to the importing file; composition is depth-first in import order, a file reached twice merges once, and cycles are load errors naming the cycle. Imported members keep their own file's endianness (materialized as explicit member overrides at merge), so a little-endian fragment is safe inside a big-endian mission. `lint` checks the merged dictionary as one document — a host field can use an imported calibration, and cross-file duplicate names are ordinary findings. Every dictionary-reading command composes (`decode`, `sim`, `verify`, `book`, `gen`, `diff` — the latter comparing composed dictionaries, so reorganizing files alone is not a diff); `fmt` stays text-level. The WASM and Python bindings take text rather than paths, so they handle single files without resolving imports.
- **XTCE 1.3 export** (`gen --target xtce13`, alongside `--target xtce` = 1.2): emits the `20250214` namespace, `TerminationChar` as an element, and — where the wire semantics coincide — native dynamic sizes: a member-sourced variable member that is last on the wire becomes an `EndingIndex` `DynamicValue` (`count - 1` of a `ParameterInstanceRef`/`ArgumentInstanceRef`) for arrays, or a `Variable` encoding (`maxSizeInBits` cap, `8 * count` bit buffer, `TerminationChar 00`) for strings. Interior variable members still occupy their cap — `Fixed` states that truthfully — and `length = "packet"` has no XTCE form; both keep `FlightZen:length` ancillary data. An array's cap rides the new `FlightZen:cap` ancillary (a string's cap is `maxSizeInBits`). Import reads 1.2 and 1.3 alike and restores `length` from the native forms as well as the ancillaries; dynamic bounds that aren't plain member counts, entries after a dynamically-sized member and leading-size strings report a `note:`.
- **Variable-length members behind byte-bounds caps**: `length = "n"` on a `u8[N]`/`string[N]` member reads the runtime element/octet count from an earlier unsigned-integer member (length-prefixed payloads); `length = "packet"` takes the rest of application data and must be the last member on the wire. The cap `N` keeps generated decoders static-allocatable; a non-last variable member reserves its full cap span so `offset_bits` stays absolute, and only a last member's span shrinks to the runtime count. The count clamps to the cap and to the octets actually present; an empty member is legitimate, not `FIELD_OUT_OF_BOUNDS`. Sim draws consistent counts; `gen` emits runtime-count decode loops (`min(source, cap, octets present)`), `_DATA_MIN_BYTES`, a `<f>_len` struct field/dataclass attribute for packet-rest members, and count-driven encode (`encode` returns the actual octet count). XTCE keeps entries at their cap and carries the source in a `FlightZen:length` ancillary element, restored on import. New lint code FZ018 flags `length` on a non-octet type, off an octet boundary, `"packet"` not last, or an invalid/ambiguous source member.

### Fixed

- `gen --target xtce`: a field with **both** an enumeration and a calibration exported as a calibrated float type and silently lost its labels — import reported the enum values removed (breaking). Labels on calibrated or float types now ride as `FlightZen:enum` ancillary data and are restored on import.
- `gen --target xtce` / `import`: the primary-header flag was never expressed, so `secondary_header = "custom"` came back as `"none"` on packets and commands. Export now restricts/assigns `ccsds_sec_hdr_flag` (0 or 1); import reads it (position-based, name-independent) and no longer warns about it.
- `gen --target xtce` / `import`: a command's `id` was dropped on export and hard-coded `None` on import. Export now emits the `id` argument as an `ArgumentAssignment`; the first assignment on command data becomes `id` (the argument keeps its declared `default`, not the fixed value).
- `gen --target xtce`: `byteOrder` was only written for little-endian fields, so an explicit `big` field on a `little` mission — or any importer that defaults to little — came back with the wrong endianness. It is now written explicitly on every encoding, and import honours `mostSignificantByteFirst`.
- `import` (XTCE): integer-valued attributes (enum `value`, `==` restrictions, argument assignments) went through `f64`, silently rounding values past `2^53`. They are now parsed exactly (`int_value`), so 54+-bit enum raws and `id` values round-trip.
- `diff`: a calibration of `-0.0` vs `0.0` (or trailing-zero polynomial terms, which XTCE export elides) was reported as breaking although `apply` cannot tell them apart. `cal_text` now folds `-0.0` to `0.0` and trims trailing zero coefficients before comparing.

## [0.3.0] - 2026-12-14

### Added

- **`flightzen` Python package** (`pip install flightzen`): the same `no_std` core behind a Python API — `load`, `lint`, `decode`, `diff`, `explain`, `fmt`, `gen`, `rules` — returning plain dicts that match the CLI's `--format json` output bit for bit (checked by pytest against the KZ-SIM-1 fixtures in CI). abi3 wheels for Linux x86_64/aarch64, macOS x86_64/arm64 and Windows x86_64, Python ≥3.9.
- **Docker image**: `ghcr.io/kaalz-aerospace/flightzen` — `FROM scratch` plus the static musl binary (no shell, no libc), multi-arch amd64/arm64.
- **Offline bundles**: `flightzen-<platform>-offline.*` assets on each release carry the binary, man page, completions, every doc and the KZ-SIM-1 fixtures, for air-gapped ground networks.
- `ci/check-no-network.sh`: proves the binary contains no socket/HTTP/TLS code and no networking crates — runs in the CI `zero-deps` job. Backs the README's "no network calls" statement.
- `flightzen_core::report`: the lint/diff/decode report renderers moved from the CLI into core so every front end (CLI, WASM, Python) emits byte-identical output. `core::json` gained the small writer (`Obj`, `string`, `float`).

### Changed

- The CLI now renders `--format json`/`jsonl`/`csv` through `flightzen_core::report`; output is unchanged.

## [0.2.1] - 2026-12-13

### Added

- `docs/flightzen.1`: a man page for the CLI, shipped inside every release archive and installed by the Homebrew formula.
- aarch64-linux release asset (`flightzen-aarch64-unknown-linux-musl.tar.gz`) added to the v0.2.0 release; the release matrix now builds it for future tags.
- Distribution taps: `brew install flightzen` via [kaalZ-aerospace/homebrew-tap](https://github.com/kaalZ-aerospace/homebrew-tap) (macOS and Linux) and `scoop install flightzen` via [kaalZ-aerospace/scoop-bucket](https://github.com/kaalZ-aerospace/scoop-bucket) (Windows).

## [0.2.0] - 2026-12-12

### Added

- **XTCE 1.2 import**: `flightzen import mission.xml` reads an XTCE `SpaceSystem` (nested systems, sequence-container inheritance with APID restrictions, meta-commands with argument assignments, integer/float/enumerated/boolean types, polynomial and linear-spline calibrators, units, static alarm ranges, valid ranges, little-endian encodings). Everything outside the v0 model (strings, arrays, aggregates, dynamic sizes, include conditions, context alarms) is reported as a note, never guessed. A PUS-C TC header in the base meta-commands becomes `pus_tc_v2` with the assigned service and subservice; a PUS-C TM header in the base containers becomes `pus_tm_v2` with the restricted service and subservice when the onboard time code is given (`--cuc`, `--epoch`); a restriction on one data field becomes `id`. `--mission` and `--version` are optional for XTCE.
- **cFS EDS import**: `flightzen import cfe_es.xml base_types.xml config.xml ...` reads CCSDS SOIS Electronic Data Sheets as used by NASA cFS (`PackageFile`, `DataSheet` and `DesignParameters` roots across several files, `${PKG/NAME}` defines with integer arithmetic, container inheritance, integer/enumerated/boolean/float types, aliases, fixed arrays up to 64 cells, little-endian encodings, padding). Telemetry interfaces become packets with the topic ID as the APID and the cFE telemetry header (`Seconds`, `Subseconds`) as fields; telecommands are skipped with a note. `--define PKG/NAME=VALUE` (repeatable) supplies or overrides mission defines. Tested against NASA cFE's own data sheets (Apache-2.0, see `fixtures/eds/README.md`).
- `secondary_header = "custom"`: an additive model value for mission-specific secondary headers. The header flag is expected, and the header octets are described by the packet's own fields. EDS imports always use it; XTCE imports use it when the base containers reach past the primary header, so imported KZ-SIM-1 and cFE packets decode with no `BAD_SECONDARY_HEADER` anomaly.
- **F Prime JSON dictionary import**: `flightzen import MyDeploymentTopologyDictionary.json` reads the dictionary `fpp-to-dict` generates (spec 1.x). TlmPacketizer packets, events and commands become packets and commands with their F Prime header (packet descriptor, packet/event ID or opcode, time tag) as fields, sized from the dictionary's own framework aliases; structs, member arrays, arrays up to 64 elements, enums, bools and aliases are flattened; yellow/red limits become warn/alarm. APIDs follow the F Prime v4 CCSDS stack (`ComCfg.Apid`). Channels outside packet sets, parameters, data products, strings in commands and events, and orange or one-sided limits are reported as notes. Tested against a reference dictionary from NASA's FPP test suite (Apache-2.0, see `fixtures/fprime/README.md`).
- `id = { field = "...", value = N }` on packets and commands (additive): tells definitions sharing an APID apart by the value of one of their own unsigned integer fields or arguments. New lint code FZ016 checks it; `diff` reports `id` changes as breaking.
- **C header import**: `flightzen import eps.h --mission NAME --endianness big` reads packet layouts from the C structs flight software already compiles. A struct becomes a packet or command through a `@flightzen packet apid=0x064 …` line in its doc comment, or `--packet STRUCT=APID` / `--command STRUCT=APID` for headers you cannot edit. Reads typedefs, nested structs, fixed arrays, enums (including GCC packed and C23 fixed-type enums), bit-fields (GCC/Clang System V rules, big- and little-endian), `#define` constants, `#pragma pack` and `packed` attributes, and `[unit]` member comments. Natural alignment unless packed; plain `long` and pointers are rejected rather than guessed. Layouts checked against clang's own `offsetof` and bit-field placement; the KZ-SIM-1 EPS packet written as C decodes the nominal fixtures to the reference raw values.
- **`flightzen gen`**: `flightzen gen DICT --target c|python|xtce [-o OUT]` generates code from a dictionary. `c`: one C99 header with a raw-value struct, `decode`/`encode`, engineering-value functions per calibrated field, `init` for command defaults, and APID/service/enumeration constants; shifts and masks only, so it is independent of compiler and host byte order. `python`: one standard-library module with a dataclass per packet and command (`decode`, `encode`, `eng`, `states`, units and limits). `xtce`: an XTCE 1.2 `SpaceSystem` with CCSDS and PUS base containers and meta-commands, APID/service/`id` restrictions, calibrators, alarms and valid ranges. Dictionaries with lint errors are refused. Tests compile and run the generated C and Python against the KZ-SIM-1 fixtures and require bit-identical raw and engineering values; the XTCE output reads back through the XTCE importer with the same layout. See `docs/codegen.md`.
- **CI integration**: a GitHub Action (`uses: kaalZ-aerospace/flightzen@<tag>`) that lints dictionaries and diffs them against the pull request base, failing on breaking or under-versioned changes, with annotations on the dictionary lines and a job summary; a GitLab CI template (`ci/gitlab-ci.yml`) that does the same and feeds the merge request's Code Quality widget; and pre-commit hooks (`flightzen-lint`, `flightzen-fmt`, `flightzen-fmt-fix`). See `docs/ci.md`.
- `lint` and `diff` take `--format github` (GitHub Actions annotations) and `--format gitlab` (GitLab Code Quality report); findings point at the line of the packet, field, command or argument they concern.
- `lint` and `fmt --check` / `fmt --write` take several files.
- `flightzen_core::json`: a small strict JSON reader (depth-limited, exact 64-bit integers).
- `flightzen_core::xml`: a small strict XML reader (no DTD or entity expansion, depth-limited), and fuzz targets for both importers.
- `flightzen completions bash|zsh|fish|powershell`: prints a completion script. Release archives ship pre-generated copies next to the binary.
- `lint` and `diff` emit one finding in `--format github`/`gitlab`/`json` when a dictionary fails to parse, pointing at the offending line.
- [docs/getting-started.md](docs/getting-started.md): install to CI in about five minutes. [docs/faq.md](docs/faq.md): answers by role — flight software, ground segment, systems, test, managers, contributors.
- A `Feedback` issue template for "how it went" notes.
- Release workflow (`release.yml`): tag pushes build CLI binaries for linux/musl, macOS (x86_64, arm64) and Windows, with `.sha256` checksums, published on the GitHub release.

### Changed

- `fmt` preserves comments: `dict::reformat` splices the canonical layout into the original text, keeping comments attached to their section or field; it falls back to plain canonical output when the parsed structure differs.
- The GitHub Action downloads a checksum-verified prebuilt binary when one exists for the runner (`version` input, default `latest`), falling back to building from source.

## [0.1.0] — never released; folded into 0.2.0

0.1.0 was developed but never tagged or published on its own; its work shipped as part of [0.2.0]. The notes below are kept for the record.

First public release: **spacecraft packet dictionaries as code.** Keep your telemetry and telecommand definitions in a `.flightzen` file, lint and diff them in CI, and decode or explain CCSDS packets against them.

### Highlights

- **`flightzen explain`**: paste hex, get a bit-by-bit breakdown of every header and field (space packets or TM frames with ASM), with problems flagged in place.
- **`flightzen diff`**: classifies dictionary changes as PATCH / MINOR / BREAKING and exits non-zero on breaking changes or a missing version bump. Catches the silently moved field that lint cannot see.
- **Playground**: the same core compiled to WebAssembly in a static page. Paste hex, see every bit; nothing leaves the browser.

### Added

- Brand kit in `assets/brand/`: the FlightZen trident logo, README banner, crate logo, avatar, favicons and social preview, with usage notes. The README, playground (favicon, logo, kaalZ colours) and docs.rs logo use it.
- Dictionary model v0 (`.flightzen`, a strict TOML subset) with packets, fields, named calibrations, enums, limits, commands and arguments. See [docs/dictionary-format.md](docs/dictionary-format.md).
- `flightzen lint` with stable codes FZ001 to FZ015.
- `flightzen decode`: space packets and TM transfer frames (VC demux, first header pointer, OCF, FECF, ASM) to JSONL or CSV. Flags `CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH`, `UNKNOWN_PACKET`, `BAD_SECONDARY_HEADER`, `FIELD_OUT_OF_BOUNDS`, `MALFORMED`, `VC_FRAME_GAP`, `VC_DISCARDED`.
- PUS-C TM/TC secondary headers; CUC and CDS time codes decoded to TAI nanoseconds since 1958.
- `flightzen import`: CSV and XLSX spreadsheet ICDs to `.flightzen`.
- `flightzen fmt` (canonical form) and `flightzen rules` (lint code list).
- `flightzen-core`: `no_std` + `alloc`, zero dependencies, deterministic (never reads the clock), never panics on input (property tests and cargo-fuzz targets).
- Community files: CONTRIBUTING, Code of Conduct (Contributor Covenant 2.1), SECURITY policy, issue forms and a pull request template.
- `KZ-SIM-1`, a complete synthetic reference mission (8 packets, 201 parameters, 30 commands) with golden fixtures generated by an independent encoder.

### Not in 0.1

- XTCE 1.2 import and `flightzen gen` (code generation) are planned for 0.2.
