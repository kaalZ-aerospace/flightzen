# Roadmap

Phases ship in order; each keeps the full gate green (`cargo test --workspace --all-features`,
`cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`).

## Phase 0 — trust infrastructure (shipped)

Everything risky lands on machinery that catches semantic drift.

- `docs/claims.md`: the public claims policy — every claim has stated evidence.
- `tests/agreement.rs`: the agreement harness — random lint-clean dictionaries driven
  through lint → round-trip → diff → encode/decode → XTCE reimport → sim → book;
  all surfaces must agree.
- `flightzen verify` / `flightzen sim`: golden-decode CI gate + deterministic
  synthetic traffic; the lint → sim → decode → verify loop needs no hardware.
- `fixtures/parity/` + `tests/parity.rs`: the interop parity corpus — Rust, generated
  C and generated Python decoders held to the same goldens.
- `flightzen book`: the generated data book (deterministic Markdown ICD).
- `editors/vscode/`: VS Code extension (grammar, diagnostics, formatter, book preview).

## Phase 1a — model v1 candidates

Ordered by dependency; each item must keep the harness green.

1. ~~**Fixed arrays and strings.** `type = "u8[16]"`-style fixed-size members and
   `string[N]` text fields — decode, sim, book, codegen (C/Python), XTCE.~~ *shipped*
2. ~~**Sub-dictionary composition.** Shared dictionaries (common headers, platform
   packets) included by mission dictionaries, linted as one merged document.~~ *shipped*
3. ~~**Variable-length fields — behind byte-bounds caps.** Length-prefixed or
   packet-terminated fields; hard caps keep generated decoders static-allocatable.~~ *shipped*
4. ~~**XTCE 1.3 export.** On top of the shipped 1.2 export and its ancillary-data
   conventions.~~ *shipped* — `--target xtce13`; member-sourced variable tails
   go native (`DynamicValue`/`Variable`), everything else keeps the 1.2 forms
   plus `FlightZen:*` ancillary data.

## Phase 1b — language features (determinism-protected)

1. ~~**Conditional containers** — members present only when a condition on an
   earlier member holds. Same discipline as variable members: interior
   members keep their span (absent = ignored bytes, layout fixed); a last
   member's span may be absent entirely.~~ *shipped* — `if = "<member> <op>
   <int>"`; a wire-last conditional member also emits XTCE's native
   `IncludeCondition`, everything else rides `FlightZen:if` ancillary.
2. ~~**Derived parameters** — values computed from other members: integer
   `+ − × ÷` with fixed evaluation order. No floats, no transcendentals —
   bit-determinism on every surface.~~ *shipped* — `expr = "<arithmetic>"`
   on fields: saturating `i64` `+ - * /` (division truncates toward zero)
   over earlier members' raws; absent on a zero divisor or absent operand.
   XTCE rides `FlightZen:expr` + `FlightZen:derived` ancillaries and
   restores both.

## Phase 2 — differentiation + credibility

- ~~**Units**: warn-level dimensional lint first, typed codegen
  second.~~ *shipped* — FZ021 parses `unit` against a closed SI-anchored
  vocabulary (`A.m2`, `kg*m/s^2`, `nT`, `deg2`…), flags physical units
  on `length` counts and checks that a derived member's declared unit
  matches the dimensions its `expr` computes; `gen` emits a distinct C
  struct / Python `float` subclass per declared unit, so a `mV` value
  can't be passed where a `V` is expected. First-mover: no tool in this
  space does dimensional analysis.
- ~~**Parity-certified XTCE**: a published coverage boundary — what the
  exporter writes and the importer reads, stated, not implied.~~ *shipped*
  — `docs/xtce-coverage.md` states the export/import boundary as three
  consequence classes (imported / `note:`-dropped / hard error), pinned
  by `tests/xtce_boundary.rs`; it caught real bugs: schema-invalid
  `IncludeCondition` emission, silent `used_as_base` self-cycles, dead
  skip-notes for unbound dynamic members, silent malformed `FlightZen:*`
  ancillaries, and unsized unsupported members failing without a reason.
- ~~**MISRA-friendly C**: "not qualified" guardrails — a documented C subset
  plus CI checks, without claiming certification.~~ *shipped* —
  `docs/misra.md` states the subset, the guardrail warning set, the
  deliberate exclusions and the caller obligations; `tests/c_subset.rs`
  enforces it (banned-construct scan + strict compile on every corpus
  dictionary + a doc-drift test).
- ~~**Signed dictionaries**: provenance for dictionaries shipped to ground
  systems.~~ *shipped* — `[signature]` embeds an Ed25519 signature over
  the dictionary's canonical form (`fmt`-surviving); in-crate RFC
  8032-verified Ed25519 + SHA-512, `flightzen keygen`/`sign` commands,
  every dict-loading command refuses an invalid signature and `lint`
  reports it as FZ022.

## Phase 3 — ecosystem

- ~~Curated vendor dictionaries (EnduroSat/ISISpace class) before any
  registry.~~ *shipped, adapted:* vendor ICDs of that class are request-only
  (EnduroSat/ISISpace distribute theirs under NDA or on request), so the
  curated set in `dictionaries/` is built from *verifiably public* licensed
  sources instead — NASA cFE EDS sheets, the FPP reference dictionary
  (both Apache-2.0, vendored in `fixtures/`), plus a hand-written PUS-C
  services skeleton. Getting here also closed a stale importer surface:
  EDS/F Prime/C-header imports now emit real `scalar[N]` arrays and
  `string[N]` members (the expansions and "not in the v0 model" skips
  predated those types) — and F Prime strings import as a
  `FwSizeStoreType` count plus `length`-counted `string[N]`, after which
  nothing can be placed (the wire size is the count).
- ~~AOS/USLP/TC protocol breadth.~~ All four space data link protocols
  shipped — `[mission] aos_frame` (CCSDS 732.0-B: 10-bit SCID +
  extension, 24-bit VC counts, M_PDU packet service, insert zone,
  OCF/FECF), `[mission] tc_frame` (CCSDS 232.0-B: self-delimiting
  frames, segment-header sequence flags, telecommand routing) and
  `[mission] uslp_frame` (CCSDS 732.1-B: variable primary header,
  16-bit SCID, 0–7-octet VC counts, TFDZ construction rules, truncated
  frames, Proximity-1 CRC-32). `decode`/`verify`/`explain`/`sim --frames`
  cover all four through a protocol-neutral packet extractor.
- ~~npm packaging, MCP server, flown-mission heritage.~~
  *npm shipped:* the `flightzen` package is the WASM build of
  flightzen-core — `lint`/`decode`/`explain`/`diff`/`fmt`/`gen` as plain-JSON
  JS calls in Node ≥ 18 or a browser, plus an `npx flightzen` shim;
  `npm.yml` publishes via npm trusted publishing (manual dispatch, like
  `pypi.yml`). *MCP shipped:* `flightzen-mcp` (in the same package) puts
  those tools in agent hosts over MCP stdio — zero-dep NDJSON-RPC,
  `docs/mcp.md`. *Heritage shipped:* `docs/heritage.md` records the flown
  lineage of the formats FlightZen handles — cFE/cFS (40+ NASA missions
  since LRO), F Prime (Ingenuity and JPL CubeSats), CCSDS links and PUS-C —
  sourced, with disclaimers about what it does not claim.

## Do not build

- Live ops — the charter keeps FlightZen neutral, so ground systems
  (Yamcs/COSMOS class) treat it as friendly infrastructure.

## Later

- Publishing (`cargo publish`, marketplace for the extension).
- HTML data book, `fmt --migrate` (required by the model-v1 contract when it lands).
