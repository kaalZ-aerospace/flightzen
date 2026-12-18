# FlightZen in the landscape — a documented analysis

**The question this answers:** *"FlightZen vs what already exists —
CCSDSPy, space-packet-parser, Yamcs, OpenC3 COSMOS, NASA AMPCS/TTS,
Hermes, and ops systems like ISRO's ACSS and TTCP — what does it do
that they don't, and where do we honestly stand?"*

This is a point-in-time assessment, not a ranking. Every claim below is
bounded by [claims.md](claims.md): FlightZen has **no flight heritage**,
no demonstrated mission usage, and is not a ground system. What it has
is a working, tested tool — the evidence is the test suite, the parity
corpus and the fixture record, not adoption.

## Method and evidence

Survey performed 16–17 December 2026 against current releases. Three
tools were exercised hands-on in a clean environment (installed, run
against hand-built packets); the rest were assessed from official
documentation and source metadata. Versions surveyed:

| Tool | Version | Licence | Assessment depth |
|---|---|---|---|
| CCSDSPy | 2.1.0 | BSD-3-Clause | hands-on |
| space-packet-parser (LASP) | 6.2.0 | BSD-3-Clause | hands-on |
| tts-dictionary-interface | 0.4.0 | Apache-2.0 | hands-on (structure) |
| Yamcs | 5.14.2 | AGPL-3.0 | docs |
| OpenC3 COSMOS | 7.6.0 | Builder License (non-OSI) | docs |
| NASA Hermes | 5.0.8 | Apache-2.0 | docs |
| AMPCS dict schemas | R8.9 | MIT | docs + metadata |
| ISRO TTCP | TT-105 datasheet | in-house (URSC/SCG) | docs + secondary sources |
| ISRO ACSS | GSAW 2010 + papers | in-house (ISAC/SCG) | docs + secondary sources |

"Gap vs FlightZen" below means *capability FlightZen has that the tool
does not*, verified or documented — not a judgement of the tool's own
merit in its lane.

## The three tiers

The surveyed tools sort into three categories that rarely overlap:

1. **Ground / mission-control systems** — Yamcs, COSMOS, Hermes,
   AMPCS/MGSS, and ops systems such as ISRO's ACSS/TTCP. They run live
   telemetry and commanding: frame demux, TM/TC databases, displays,
   links (COP-1, SLE, USLP). They **consume** packet dictionaries.
2. **Decode libraries** — CCSDSPy, space-packet-parser. They parse
   packet bytes against a spec at runtime. Narrower still: no frames,
   no commands.
3. **Dictionary governance** — FlightZen. It treats the packet
   dictionary as a versioned engineering artifact: lint, semver diff,
   CI gating, multi-format import, decoder codegen, and an ICD
   pipeline (`book`, `explain`, `verify`).

No surveyed tool occupies tier 3. That is the honest headline: the
niche is real but **uncontested**, which cuts both ways — there is no
incumbent to displace, and no proof yet that programs will pay
attention to the layer.

## Tool-by-tool findings

### CCSDSPy 2.1.0 — decode library (hands-on)

Python library decoding CCSDS packet streams to NumPy arrays.
Specs are Python `FixedLength`/`VariableLength` field lists (or a
simple 3–4 column CSV); the 48-bit primary header is implicit.
Post-decode converters cover enums and linear/polynomial calibration.
Verified: correct signed/unsigned decode, enum labels, calibration.

**Not present:** transfer frames (TM/AOS/TC/USLP), commands, XTCE/EDS/
FPP/C-header interchange, dictionary registry, lint/diff, codegen,
packaging beyond pip. A capable *runtime decoder* — the wrong layer
for dictionary governance, and complementary to FlightZen's `gen`
output conceptually.

### space-packet-parser 6.2.0 — XTCE decode library (hands-on)

LASP's generic XTCE-driven decoder: `XtcePacketDefinition` parses
bytes against an XTCE 1.2 document, including container inheritance
and `RestrictionCriteria` dispatch. Ships a `spp` CLI (`parse`,
`validate` = XSD check, `describe-*`), CCSDS-length-field stream
generators over files/sockets, and packet encode.

**Not present:** commands (`MetaCommand` is schema-only), transfer
frames, any non-XTCE input format, dictionary lint/diff, codegen.
It is the closest thing to a FlightZen *runtime* — read-only XTCE in,
decoded values out — but it consumes dictionaries rather than
governing them, and it has no command side or frame layer.

### Yamcs 5.14.2 — ground system (docs)

Full mission-control server (Java, AGPL-3.0). Its Mission Database
loads **XTCE** (1.2, XInclude) or a proprietary `.xls`-only spreadsheet
format at startup; since 5.8.8 subtrees persist back to XTCE. Does
real frame processing: TM/AOS/USLP demux, Reed-Solomon, COP-1 uplink.

**Not present:** EDS/FPP/C-header/CSV import, semver diffing, CI
gating, decoder codegen. Its `.xls`-only sheet loader is a genuine
interoperability gap FlightZen's `import` already covers (CSV/XLSX).
AGPL is a real adoption consideration for commercial integrators.

### OpenC3 COSMOS 7.6.0 — ground system (docs)

Ruby/Python command-and-control platform under the **Builder
License** — source-available, not OSI-approved (prohibits hosted
service and commercial redistribution of changes). Packet definitions
are line-oriented `cmd_tlm/*.txt` keyword files — plain text,
git-diffable, ERB-templatable — plus **XTCE import 1.0/1.1/1.2 and
export 1.2**.

**Not present:** EDS/FPP/C-header/CSV import, a lint/rule surface,
semver diffing, CI gating as a product feature, decoder codegen.
Its native DSL is the closest conceptual analog to a packet
dictionary among ground systems — and it is precisely the kind of
artifact FlightZen's `import`/`diff`/`lint` tooling is built to
govern upstream of.

### NASA AMPCS / TTS dictionary interface — query SDK + schema (hands-on structure)

Two related artifacts: `tts-dictionary-interface` 0.4.0 (Apache-2.0,
installed and inspected — an interop query layer over AMPCS XML and
AIT YAML dictionaries for JPL TeamTools Studio) and
`ampcs-dict-schemas` (MIT — RELAX NG schemas for the AMPCS XML
dictionary family consumed by the MGSS mission-control system).

**Not present:** packet-layout self-description (AMPCS models
channels/EVRs/APIDs, not bit-level packet fields), lint/diff, codegen,
frames. **Potential interop target, not a competitor** — an AMPCS XML
importer would be a reasonable future `flightzen import` source.

### NASA Hermes 5.0.8 — cmd/tlm framework (docs)

JPL's lightweight commanding/telemetry framework (Apache-2.0, Rust
core + plugin APIs + VS Code frontend). Its "dictionary" is the FSW's
interface spec — F Prime FPP JSON — **generated by the flight-software
build** and consumed for live cmd/tlm validation and dispatch.

**Not present:** dictionary authoring/governance (the model is
inverted — FSW generates, Hermes consumes), XTCE/EDS/C-header/CSV
import, frame-dictionary modelling, diff/CI, codegen. Notable: it is
the one surveyed tool whose dictionary source (FPP) FlightZen imports
directly — `flightzen import` on an FPP dictionary produces the same
channel/packet definitions Hermes consumes, plus the governance layer
Hermes lacks.

### ACSS and TTCP (ISRO ops systems, researched)

Named in programme discussions as systems used for spacecraft testing,
telemetry processing and validation. Sources: the URSC TT-105 product
sheet, Space India (Jan–Jun 2017), the GSAW 2010 ACSS presentation,
and the IJERT/IJAREEIE/IJRITCC papers from SCG authors — secondary
sources, no hands-on. What they actually are:

- **TTCP** (Telemetry & Telecommand Processor) is an **FPGA baseband
  unit** built by the Spacecraft Checkout Group (SCG) at URSC for
  Integrated Spacecraft Testing — an indigenous replacement for
  imported TT&C equipment. TM side: configurable frame sync, VCID
  processing, de-randomizer, CRC, Viterbi and Turbo decode at 70 MHz
  IF or PCM. TC side: PM/FM carrier, PSK/FSK subcarrier, **COP-BD, BC
  and AD**, carrier sweep, CLTU generation, IRIG timestamping, TCP/IP
  distribution to up to 16 clients. It is configurable for **both
  CCSDS and "ISRO formats"** — national missions fly an ISRO-proprietary
  TM/TC layout; interplanetary missions fly CCSDS.
- **ACSS** (Automated Checkout System Software) is the
  parameter-processing tier above it: a set of real-time, offline and
  support packages on the Spacecraft Checkout Computer (Linux) —
  multi-stream/multi-format data acquisition, commanding, archive and
  playback, page displays and plots, test-procedure execution in the
  in-house **Checkout Command Language (CCL)**. Its mission dictionary
  is the **"standard database for TM, TC and configuration" — a MySQL
  relational schema** (~20,000 TM/TC/ground parameters per spacecraft),
  loaded into shared memory by a `DBLoader` component for real-time
  tasks. The schema is proprietary and unpublished.

**The dictionary-format question, answered:** TTCP consumes link-layer
configuration (frame sync patterns, VCIDs, coding, COP parameters), not
a parameter dictionary — the question does not apply at that layer.
ACSS consumes a **relational database, not a document** — XTCE does not
enter the picture; feeding it means emitting table rows against an
internal schema that is not public. There is no Yamcs-style "drop an
XTCE file in" interop path.

**FlightZen's realistic position** is upstream of both: ISRO-format and
CCSDS-format missions alike maintain packet definitions in spreadsheets
and ICDs *before* they reach the ACSS database. FlightZen governs that
artifact — `lint` in CI, semver `diff`, `verify` on recorded captures —
and could emit ACSS table rows if the schema were disclosed. Until
then the relationship is the same as with any ops system: governance in
front, not competition inside.

**FlightZen does not replace them and should not be positioned against
them.**

## Where FlightZen stands

**What it does that none of the surveyed tools do:**

- **Dictionary governance as a product**: `lint` rules (overlaps,
  gaps, endianness, APID collisions, dangling offsets), semver `diff`
  with blast radius ("type[Track] changed — used by packet[HK]"),
  `blocks-breaking-change` CI gating, `fmt --check`, `init`
  scaffolding. Every other tool treats the dictionary as runtime
  config.
- **One format, many sources**: EDS, F Prime FPP, C headers, ICD
  CSV/XLSX and XTCE all converge to `.flightzen` — wire-identity
  proven by the agreement/parity harnesses
  ([coverage.md](coverage.md), `fixtures/parity/`).
- **Bidirectional XTCE with records**: `[[type]]` aggregates/arrays
  round-trip through XTCE 1.2 *and* 1.3 — verified per-shape in the
  parity corpus. space-packet-parser is XTCE-read-only and decode-
  only; COSMOS exports 1.2 only; Yamcs persists XTCE but does not
  author record structure from foreign formats.
- **Decoder codegen**: C99 and stdlib-only Python decoders held to the
  Rust decoder bit-for-bit by `fixtures/parity/` — no surveyed tool
  emits decoders.
- **Delivery surfaces**: single static binary (Windows/macOS/Linux,
  offline bundles), wasm npm package + MCP server — none of the
  surveyed tools offer either.
- **Evidence discipline**: `docs/claims.md` bounds every public claim;
  the parity corpus and golden fixtures make correctness checkable
  rather than asserted.

**What it honestly does not do:**

- **No live link processing** — no frame demux, COP-1/SLE/USLP
  commanding, TSDB, displays. That is Yamcs/COSMOS/ACSS territory;
  competing there is a multi-year effort with no near-term payoff.
- **No flight heritage** — `docs/heritage.md` records the lineage of
  the *formats* (cFE, F Prime, CCSDS, PUS-C), not missions that flew
  FlightZen. `claims.md` forbids implying otherwise.
- **XTCE aggregate boundary** — implicit padding inside `[[type]]`
  does not survive XTCE export (aggregates are sequential); members
  needing gaps must pad explicitly. Published in
  [xtce-coverage.md](xtce-coverage.md) and `fixtures/parity/README.md`.
- **No AMPCS-XML / ISRO-native import** — the JPL dictionary family
  and any ISRO-internal formats are unrepresented importer sources.
- **Untested at mission scale** — the fixture corpus is synthetic and
  reference-derived; no programme has run a real ICD through it.

## Positioning

The defensible claim is narrow and verifiable: **FlightZen is the
dictionary governance layer that sits in front of whatever ground
segment a programme already runs.** Concretely:

- Gate the dictionary in CI (`lint`, `diff`, `verify`) — catches
  bit-layout bugs before flat-sat, the failure mode every ops system
  inherits silently.
- Import what the programme already has (EDS/FPP/C-header/ICD sheet/
  XTCE) into one source of truth.
- Export XTCE for Yamcs/COSMOS/space-packet-parser-class consumers,
  C for on-board/test tooling, Python for ground scripts, and the
  data book (`book`) as the ICD document that cannot drift from the
  wire format.

The pitch is not "replace your ground segment" — it is "stop finding
packet bugs in flat-sat," aimed at the engineer who owns the ICD, not
the operator who runs the link. See [why-flightzen.md](why-flightzen.md)
for the pain-first version of this argument.

## What would change this assessment

- A surveyed tool shipping dictionary lint + semver diff + CI gating —
  the niche would no longer be unique.
- FlightZen gaining a live frame/command path — moves it into tier 1
  competition, a different resourcing question.
- Adoption evidence: a programme ICD run through `import` → `lint` →
  `diff` → `verify` end-to-end. Until then "uncontested niche" and
  "unproven demand" are both true.
- The ACSS MySQL schema becoming accessible — the dictionary format is
  now documented (relational tables, proprietary schema); an
  `import`/export path for it would convert the section above from
  upstream-governance positioning to concrete interop.

## Evidence index

- Capability claims and boundaries: [claims.md](claims.md)
- Importer coverage on the fixture corpus: [coverage.md](coverage.md)
- XTCE construct-level boundary: [xtce-coverage.md](xtce-coverage.md)
- Decoder parity across Rust/C/Python/XTCE: `fixtures/parity/`
- Format lineage: [heritage.md](heritage.md)
- Pain-first argument: [why-flightzen.md](why-flightzen.md)
