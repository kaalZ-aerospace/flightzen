# Why FlightZen

A pain-first case for treating spacecraft packet dictionaries as code.
Every claim here maps to a command that exists today; see
[claims.md](claims.md) for the evidence boundary on each.

## The core problem

Every program has a packet dictionary — an ICD in Excel, a XTCE file
generated once, a C header with `#pragma pack`, an EDS file the FSW team
maintains separately. The problem is not that it does not exist. It is
that **nobody can prove it is right**, and the cost of finding out is
integration, flat-sat, or — the bad case — on orbit.

## The pains, and what answers them

### "We found the bug in flat-sat"

A field overlapped its neighbour by 4 bits. A `uint16` was big-endian
where the ICD said little. A length field counted bytes where the FSW
counted words. These are arithmetic errors that survive review because
reviewers check tables by eye.

`flightzen lint` catches overlapping fields, gaps, endianness mistakes,
APID collisions, impossible lengths and dangling references in
milliseconds — and runs in CI, so the dictionary cannot merge broken.

### "The ICD changed and now three documents disagree"

The system ICD, the FSW ICD and the EDS are maintained by hand in three
tools. `flightzen import` reads ICD spreadsheets (CSV/XLSX), XTCE
1.2/1.3, cFS EDS, F Prime FPP and C headers into one dictionary;
`flightzen gen` writes XTCE, a C99 header or a Python module back out.
One source of truth, mechanically enforced.

### "Did this change break the wire format?"

Someone moves a field two bits to make room. Is that safe? It depends on
everything downstream that keys off that offset — a question nobody can
answer without tracing it by hand.

`flightzen diff` classifies a change as PATCH / MINOR / BREAKING and
prints the blast radius — which types, packets, commands and
calibrations a member change reaches — before the CDR, not during
anomaly review.

### "What does this hex dump actually contain?"

A telemetry frame lands on your desk, or a contractor sends a capture.
Today that is printf archaeology or a script someone left behind.

`flightzen explain` walks a packet bit by bit against the dictionary —
every field, enum state, unit and calibration. `flightzen decode` does
the same at volume, on space packets or TM/AOS/TC/USLP frames, with
anomaly flags (`CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH`) instead of silent
misparses.

### "The reviewers check my ICD by eye"

`flightzen book` generates the data book — a Markdown ICD with mission
block, calibrations and per-packet field tables — from the dictionary.
Deterministic output means it commits cleanly in git, so the document
and the wire format cannot drift apart.

### "We simulate the FSW but not the interface"

`flightzen sim` generates valid packets and commands from the
dictionary — seeded, honouring enums, ids, limits and conditionals —
and pipes straight into `decode`/`verify`. `flightzen verify` decodes a
recorded capture against a committed golden file, so a dictionary or
decoder change that moves a value fails CI. The packet boundary is the
thing that actually breaks in integration, and it is the one thing that
is cheap to test before hardware exists.

## Why an aeronautical engineer specifically

- **Bit-exact, not approximate.** Arbitrary bit offsets, `bytes[N]`
  blocks, terminators, CCSDS space packets, TM/AOS/TC/USLP transfer
  frames, PUS-C secondary headers. The model is the wire, not a
  convenient approximation of it.
- **You inherit other people's formats.** cFE EDS, F Prime FPP, C
  headers, XTCE, ICD spreadsheets — `flightzen import` accepts all of
  them and the agreement tests prove generated decoders match
  `flightzen decode` bit for bit. You do not have to be the format's
  author to use it.
- **It costs nothing to try.** Single binary, Apache-2.0, no runtime
  dependencies, Linux/macOS/Windows, `cargo install flightzen`. There is
  no sales cycle between you and a lint error on your real dictionary.

## What FlightZen is not

- **Not a ground system.** It does not command, does not run a mission
  operations loop, and does not replace Yamcs, COSMOS or a bespoke MCC.
  It is the layer *before* them: dictionary governance, verification
  and decoder generation. If your ground segment consumes XTCE, FlightZen
  emits it. How that positioning holds up against the surveyed tools —
  including ISRO-referenced systems like ACSS and TTCP — is analysed in
  [landscape.md](landscape.md).
- **No flight heritage is claimed.** The format lineage — CCSDS,
  cFE/cFS, F Prime, PUS-C — is documented in
  [heritage.md](heritage.md) as format-level compatibility, not flown
  usage.

## The one-line version

> Your ICD is a guess until a tool proves it isn't. FlightZen is that
> tool — it lints the dictionary, diffs changes with blast radius,
> generates the decoders and the data book from it, and gates all of it
> in CI.
