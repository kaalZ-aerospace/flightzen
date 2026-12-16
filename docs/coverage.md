# Importer coverage — the fixture corpus

What `flightzen import` does with the files in `fixtures/` — run, not
asserted. Each row is the actual result of the command shown; `note:`
lines are what the importer printed. Per-format semantics live in
[importing.md](importing.md); the XTCE consequence boundary — the strictest
of the five — is pinned construct-by-construct in
[xtce-coverage.md](xtce-coverage.md). The other four formats are covered
by their importer test suites (`tests/icd` cases in `flightzen-core`,
`tests/eds.rs`, `tests/fprime.rs`, `tests/cheader.rs`,
`crates/flightzen/tests/cli.rs`) rather than a boundary document.

## Corpus results

| Source | Fixture | Command | Result |
| :--- | :--- | :--- | :--- |
| Spreadsheet ICD | `fixtures/icd/sample-icd.csv` | `import … --mission SAMPLE --cuc 4,2 --epoch "2000-01-01T00:00:00 TAI"` | 1 packet (5 parameters), 1 command; lint clean |
| Spreadsheet ICD | `fixtures/icd/sample-icd.xlsx` | same | identical output to the CSV |
| XTCE 1.2 | `fixtures/xtce/kz-sim-1-eps.xml` | `import …` | 2 packets (19 parameters), 1 command; lint clean; 2 notes |
| cFS EDS | `fixtures/eds/kz-mini.xml` | `import …` | 1 packet (3 parameters); lint clean |
| cFS EDS | `fixtures/eds/cfe/*.xml` (6 files) | `import cfe_es.xml cfe_time.xml base_types.xml cfe_resourceid.xml cfe-topicids.xml config.xml` | 5 packets (15 parameters), 0 commands; lint clean, 2 warnings |
| cFS EDS | same, minus `cfe-topicids.xml` | `import … --define CFE_MISSION/ES_HK_TLM_TOPICID=0x20` | 1 packet (3 parameters); lint clean |
| F Prime | `fixtures/fprime/kz-mini.json` | `import …` | 4 packets (36 parameters), 2 commands; lint clean, 1 warning; 5 notes |
| F Prime | `fixtures/fprime/fpp/FirstTopTopologyDictionary.json` | `import …` | 8 packets (57 parameters), 17 commands; lint clean, 1 warning; 10 notes |
| C header | `fixtures/c/kz-mini.h` | `import … --mission C-MINI --endianness big` | 1 packet (12 parameters); lint clean |
| C header | `fixtures/c/kz-sim-1-eps.h` | `import … --mission C-EPS --endianness big --cuc 4,2 --epoch …` | 1 packet (33 parameters), 1 command; lint clean |

`--flatten` (EDS, F Prime, C headers) produces wire-identical output with
the v0.3 `_`-joined member names and `# flattened:` markers;
`fmt --migrate` folds them back — covered by `tests/migrate.rs`.

## What the corpus exercises — and what it does not

**Spreadsheet ICD.** Column-driven: name, APID, offset, type, unit,
calibration, limits, enum, description. Both CSV and XLSX (and the other
sheet formats `read_sheet` accepts) produce identical dictionaries from
the same rows. The sample declares PUS service/subservice fields, so the
import needs `--cuc`/`--epoch` to resolve the secondary header — without
them lint reports FZ012 rather than the import guessing a time code.
*Not exercised:* multi-sheet selection beyond `--sheet`, non-PUS
secondary headers.

**XTCE.** See [xtce-coverage.md](xtce-coverage.md) — the only format with
a construct-level boundary document. The corpus file additionally shows
the two note classes in the wild: a PUS-looking header without a time
code stays ordinary fields (note), and a `pus_subservice` restriction is
dropped with a note because nothing consumes it.

**cFS EDS.** Container hierarchies become `[[type]]` records with
`baseType` inlined; `ArrayDataType` of containers becomes `Name[N]`.
Telecommands are skipped entirely — cFE distinguishes them by header
function code, which the model does not key on. The full cFE set imports
5 packets; two `[[type]]`s (`MemHandle`, `TaskId`) come out empty because
their EDS entries resolve to no members — lint warns FZ013 rather than
the import silently dropping them. Missing `DesignParameters` defines
are named in notes; `--define` supplies them.
*Not exercised:* EDS `BinaryDataType` blocks beyond the fixture set,
sequence containers.

**F Prime.** TopologyDictionary JSON: packetized telemetry channels →
packets keyed by `id = packet_id`, events and commands imported,
serializable structs → `[[type]]` records. The corpus shows every note
class: F Prime default APIDs used when `ComCfg.Apid.*` keys are absent,
orange/one-sided limits dropped (FlightZen has warn/alarm and two-sided
limits only), channels outside packet sets skipped, members after a
string skipped (a string's wire size is its character count), parameters
and data-product records/containers not imported. *Not exercised:*
non-CCSDS stacks (the import is for the F Prime v4 CCSDS deployment),
FPP source files (only the JSON dictionary is read).

**C headers.** Structs annotated with `@flightzen` or named via
`--packet`/`--command`; layout is fixed-rule (natural alignment unless
`packed`/`#pragma pack`, GCC/Clang bit-field order, `<stdint.h>` types).
The corpus exercises bit-fields, a `union` (space kept undecoded),
`enum` types, `#pragma pack`, typedef aliases, and — since the record
work — nested structs as `[[type]]` records with `Name[N]` arrays.
*Not exercised:* `#include` resolution (the preprocessor is not run —
both `#if` branches are read), MSVC bit-field order, VLAs.

## Honest gaps

- The ICD fixtures are small and synthetic — one packet each. Real ICDs
  vary wildly in column naming; `icd.rs` accepts the documented column
  set and refuses the rest rather than guessing.
- EDS and F Prime fixtures are both small public samples (kz-mini,
  cFE core services, the FPP reference topology). Larger real-world
  dictionaries will surface constructs the fixtures do not — that is
  what the note/error boundary is for.
- Nothing here claims round-trip fidelity for foreign formats beyond
  what each test suite pins. When in doubt, `import` output is a
  starting dictionary: review it, then `lint`, `sim | decode`, and
  `verify` before trusting it.
