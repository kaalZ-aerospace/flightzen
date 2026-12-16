# FAQ

Answers organised by where you sit in a mission. If your question is not
here, [open an issue](https://github.com/kaalZ-aerospace/flightzen/issues/new/choose)
— the answer usually becomes a doc improvement or a feature.

## Everyone

**What is FlightZen?**
Spacecraft packet dictionaries as code. Your telemetry and telecommand
definitions live in a `.flightzen` file — a strict TOML subset that diffs
cleanly in git — and the CLI lints it, decodes CCSDS packets and TM frames
against it, explains hex bit-by-bit, diffs versions, and imports/exports
the formats you already have.

**What do "lint it, diff it" mean?**
The same verbs you'd use on source code, applied to the dictionary.
`lint` checks one `.flightzen` file on its own for things that are
internally wrong — fields claiming the same bits, colliding addresses,
lengths the fields can't fit in, missing units — like a compiler refusing
broken code. `diff` compares two *versions* and classifies every change
as PATCH / MINOR / BREAKING — a moved bit, a changed unit, a dropped
packet — so a breaking change fails CI before it merges. Lint catches the
mistake that was always there; diff catches the one someone just
introduced. Both are "correct" files alone — only the comparison sees
the break.

**Who makes it?**
[kaalZ aerospace](https://github.com/kaalZ-aerospace), a People of Product
venture. Apache-2.0, free forever, no telemetry, nothing phones home.

**What does it deliberately not do?**
Replay engines, verdict/command-checking logic, storage, multi-user
servers, auth, reports. FlightZen is the *grammar* of spacecraft packets —
those features belong to mission-operations products, not a shared
dictionary core. That boundary is what keeps it safe to adopt.

**Is it flight-proven?**
It is a ground-side developer tool today, tested against CCSDS standards,
NASA cFS EDS and F Prime data, and ~6M fuzz runs with zero crashes. The
`no_std` core is designed to run onboard eventually, but it is not
qualified flight software — treat it accordingly.

## Flight software & embedded engineers

**Can it run onboard?**
`flightzen-core` is `no_std` + `alloc`, zero dependencies, no `unsafe`,
and CI builds it for `thumbv7em-none-eabihf`. It never reads the clock,
the environment or randomness — everything comes from packet bytes, so it
is deterministic across hosts and platforms.

**Will decoding differ between my desktop and the target?**
No. Calibrations use Horner/linear maths only — no `sin`, `exp` or `powf`,
so nothing depends on the platform `libm`. Same bytes + same dictionary =
bit-identical output, which is why the golden fixtures work.

**What about time?**
Onboard time (CUC/CDS) decodes to TAI nanoseconds since 1958-01-01 using
the dictionary's epoch. UTC appears only at the UI layer. Onboard time and
ground receive time stay separate values.

**Can I generate onboard code?**
`flightzen gen --target c` emits one C99 header: raw-value struct,
`decode`/`encode` via shifts and masks (independent of compiler and host
endianness), engineering-value functions, `init` for command defaults.
`-ffp-contract=off` keeps results bit-identical.

## Ground segment & mission operations

**How do I get telemetry out?**
`decode` writes JSONL or CSV — pipe it into whatever pipeline you run.
Idle packets, VC demux, OCF and FECF on frames, and nine stable anomaly
codes (`CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH`, ...) are all handled.

**We run COSMOS / YAMCS / Open MCT — is this a replacement?**
No, and it isn't trying to be. FlightZen is the dictionary and decoding
*core*; it does not ship a UI, a server or a plugin system. Use it where
those tools are weak: versioned dictionaries in git, breaking-change gates
in CI, generated bindings, and a reproducible decoder you can embed in
scripts and services.

**How does FlightZen differ from ground-segment processors and mission
control software (like ISRO TTCP/ACSS, OpenC3 COSMOS or Yamcs)?**
FlightZen sits **upstream** of your ground station and mission control
software — it is a build-time packet-dictionary compiler and CI linter,
not a runtime telemetry processor.

- **Baseband & front-end processors** (e.g., ISRO TTCP, Cortex CRT):
  handle RF/IF modulation, bit and frame sync, forward error correction
  (Viterbi, Reed–Solomon, LDPC) and raw frame routing. FlightZen does not
  touch RF hardware or physical-layer framing.
- **Mission control & checkout systems** (e.g., ISRO ACSS, OpenC3 COSMOS,
  Yamcs): run live operations — ingesting telemetry, rendering operator
  displays, evaluating limit alarms, scheduling telecommands, archiving
  history. FlightZen deliberately excludes runtime replay, storage and
  operator UIs.
- **FlightZen (build & CI layer):** governs the static packet contract
  *before* flight or cleanroom checkout begins. It validates `.flightzen`
  dictionaries in git CI (`lint`), blocks breaking bit-offset and unit
  shifts (`diff`), and generates bit-identical C99 headers, Python decoders
  and XTCE 1.2 (`gen`) that feed your flight binary and ground stack.

In short: **FlightZen compiles and verifies the interface contract; your
ground processor and mission control software execute it.**

**How do I export `.flightzen` dictionaries to XTCE 1.2 for Yamcs or agency
checkout systems?**
`flightzen gen` compiles the dictionary to a standard XTCE 1.2 `SpaceSystem`:

```bash
flightzen gen mission.flightzen --target xtce -o build/mission-xtce.xml
```

- **Single source of truth.** `.flightzen` is the canonical, reviewed schema
  in git; the XML is a build artifact — generated files carry a "Do not
  edit" banner, so regenerate, never hand-edit.
- **End-to-end parity.** The export preserves APIDs, PUS-C secondary
  headers (service/subservice), bit offsets, explicit byte order,
  calibrators, enumerations, units and static alarm ranges — `flightzen
  import` reads the file back to the same dictionary, checked on random
  dictionaries by the agreement harness. One boundary: the onboard time
  code has no XTCE slot, so pass `--cuc`/`--epoch` again on import —
  details and edge cases in [codegen.md](codegen.md).
- **Ground ingestion.** Yamcs loads it as an XTCE mission database;
  OpenC3 COSMOS via its XTCE converter tooling; checkout and ground
  toolchains that read XTCE take it directly — no parallel spreadsheets.
- **CI gatekeeping.** `gen` itself refuses a dictionary with lint errors;
  run `lint` and `diff` first so a broken schema or an unversioned bit
  shift fails the build before the XML reaches your ground team.

To publish the XML on every tagged release of a mission repo:

```yaml
# .github/workflows/xtce.yml
on:
  push:
    tags: ["v*"]
jobs:
  xtce:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: cargo install flightzen --git https://github.com/kaalZ-aerospace/flightzen --tag v0.4.0 --locked
      - run: |
          flightzen lint mission.flightzen --deny-warnings
          flightzen gen mission.flightzen --target xtce -o mission-xtce.xml
      - run: gh release create "$GITHUB_REF_NAME" mission-xtce.xml --generate-notes || gh release upload --clobber "$GITHUB_REF_NAME" mission-xtce.xml
        env: { GH_TOKEN: ${{ secrets.GITHUB_TOKEN }} }
```

GitLab equivalent: a `rules: [if: $CI_COMMIT_TAG]` job running the same
`cargo install`, `lint` and `gen`, with `mission-xtce.xml` under
`artifacts:` — or attach it to the release with `release-cli`.

**Can I debug one weird packet quickly?**
That's what `explain` is for: paste hex, see every bit, with problems
flagged in place — or open the zero-install [browser playground](../playground/).

## Systems engineers & ICD authors

**We keep the ICD in a spreadsheet — why change?**
You don't have to change your source: `flightzen import ICD.xlsx` produces
the dictionary. What changes is what happens next — the dictionary becomes
reviewable text in git, linted for the mistakes spreadsheets can't see
(overlapping fields, APID collisions, impossible lengths), and `diff`
blocks breaking changes from merging silently.

**We already use XTCE.**
FlightZen imports XTCE 1.2 (`import mission.xml`) and exports it
(`gen --target xtce`), so it fits an XTCE toolchain. The difference is
ergonomics: `.flightzen` is a small strict TOML file a human can write,
review and diff without XML tooling; anything the model cannot express is
reported as a note on import, never guessed.

**EDS? F Prime? C headers?**
Yes: cFS EDS (NASA's own data sheets verified), F Prime JSON dictionaries,
and C header structs — including packed bit-fields, so your dictionary can
be generated from the headers flight software already compiles.

## Test & verification (AIT) engineers

**How does this help during integration?**
`explain` for the "what does this byte mean" moments, `decode --fail-on-anomaly`
to fail a script on `CRC_FAIL`/`SEQ_GAP`, and `gen --target python` for
stdlib-only decoder modules in EGSE scripts — no package installs on the
test bench.

**Is it reproducible?**
Deterministic by design; golden fixtures in `fixtures/` pin the reference
mission's decode output, and release archives carry SHA-256 checksums.

## CubeSat, NewSpace & university teams

**Do I need infrastructure or a budget?**
No. One static binary (or `cargo install`), one text file. The shipped
`KZ-SIM-1` reference mission — a full synthetic 6U cubesat — gives you a
working dictionary to copy from, and the playground teaches the packet
layout in a browser.

**We're students — is CCSDS knowledge assumed?**
Minimal. `explain` shows you what every bit means as you go; the
dictionary format doc reads top-to-bottom; lint errors tell you what to
fix and where.

## Engineering managers

**What's the risk of depending on this?**
Low switching cost: the core is a file format plus a decoder, Apache-2.0,
with zero dependencies — you could vendor `flightzen-core` and maintain it
yourself tomorrow. The failure mode it prevents (a moved field reaching
integration, an ICD version that drifted from the code) is the expensive
one it exists to catch in CI.

**Open core? Will the useful part go proprietary?**
The grammar, codec, decoders, importers and generators are the open
product. Mission-operations features (replay, verdicts, storage) are out
of scope *by charter* — they will never be merged here, so the repo cannot
be quietly downgraded later.

## Contributors

**How do I help?**
[CONTRIBUTING.md](../CONTRIBUTING.md) covers build/test, how to add a lint
rule (FZ codes are stable — never renumber), and the data rules. Small,
focused PRs; synthetic data only — never real ICDs or captures.

## Compared with

| Alternative | Where FlightZen differs |
| :--- | :--- |
| Spreadsheet ICDs | Same source of truth, but reviewable, linted, diffed and CI-gated — and `import` means you keep the spreadsheet workflow if you want it |
| XTCE XML | Import/export, but a human-scale TOML file you can read, write and review without tooling |
| COSMOS / YAMCS / Open MCT | Not a ground system — the embeddable dictionary + decode core those workflows lack |
| In-house scripts | Replaces the unmaintained decoder with a tested, fuzzed, documented one — and generated C/Python bindings |

## Tell us what would make it more useful

This FAQ — and the roadmap — grows from real use. Role, workflow, what
you tried, what you wished for:

- [Issues](https://github.com/kaalZ-aerospace/flightzen/issues/new/choose):
  bug, feature request, dictionary question, or the **Feedback** template.
- Email `team@theproduct.city`.
- Synthetic examples only, please — no real ICDs, captures or
  export-controlled material.
