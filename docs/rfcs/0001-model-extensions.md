# RFC 0001 — Model extensions: variable arrays, named types, byte blocks

**Status:** Approved with changes (PR #14 review) — implementation in the
PR order below
**Target:** v0.4.0 · all changes additive to model v0 (see the stability
commitment in `docs/dictionary-format.md`)

## Motivation

FlightZen lints, diffs and CI-gates dictionaries, but three common wire
shapes are still outside the model. The importers already meet them and
today they skip — `note:` lines in `eds.rs`/`fprime.rs`/`xtce.rs`/
`cheader.rs` tell the user exactly which members fell out. The goal is
zero skips for arrays, structures and strings on the public fixture
corpora (NASA cFE EDS, the F Prime reference dictionary, the XTCE
fixtures).

What the model already covers (shipped): fixed arrays `u8[16]`/`f32[4]`,
fixed strings `string[N]` (NUL-terminated inside a fixed cap), and
`length = "member"` / `length = "packet"` — but **only on `u8[N]` and
`string[N]`** (lint code FZ018 rejects `length` on anything else).

This RFC extends three seams:

| Seam | Now | Proposed |
|---|---|---|
| (a) Variable-count arrays | `u8[N]`, `string[N]` only | Any `scalar[N]`, and arrays of named types — `length` counts **elements** |
| (b) Nested / reusable types | Nothing — importers flatten or skip | `[[type]]` + `[[type.field]]`; members reference it by name |
| (c) Variable byte blocks | `u8[N]`/`string[N]` + `length` | `bytes[N]` blob type + `terminator` for delimiter-ended members |

---

## (a) Variable-count arrays

### Syntax

```toml
[[packet.field]]
name = "chan_count"
type = "u8"
offset_bits = 0

[[packet.field]]
name = "samples"
type = "u16[64]"        # cap 64 elements of 16 bits
offset_bits = 8
length = "chan_count"   # runtime element count
```

`length` gains eligibility on `scalar[N]` for **every** scalar element
type — `u16[8]`, `i32[4]`, `f32[16]`, `u1[64]` — not just `u8[N]`.

### Semantics

- `length = "m"` names an earlier unsigned-integer member whose raw
  value is the runtime **element count** (for `u8[N]` element count and
  octet count coincide — existing dictionaries are unaffected).
- `length = "packet"` still means "rest of application data"; for a
  non-octet element type the element count is
  `floor(remaining_bits / element_bits)`. A partial tail (leftover bits
  that cannot form an element) is **never silent** — the event carries a
  non-fatal `PARTIAL_TAIL` anomaly naming the member and the leftover
  bit count.
- The cap-vs-runtime discipline is unchanged: an interior variable
  member reserves its whole cap; only a wire-last member's span shrinks
  to the runtime count.
- A variable member with a sub-octet element (`u1[N]`…`u7[N]`) must be
  **wire-last**: an interior one cannot be followed at an absolute bit
  offset because the runtime span is not octet-quantized. Wire-last is
  already the only position a variable member may shrink into, so this
  costs nothing.

### Per-surface treatment

- **lint (FZ018 widened):** `length` valid on `scalar[N]`, `string[N]`,
  `bytes[N]` and `Name[K]`; octet-boundary start required as today; a
  sub-octet element must be wire-last (new finding); the count source
  must be earlier, unsigned-integer, always present.
- **diff:** `length` add/remove/change on an array is already breaking;
  element-width changes are breaking.
- **decode:** runtime count clamps to cap and to octets present, exactly
  as `u8[N]` does today; emits `name[i]` per element.
- **gen C:** the `<f>_len` accessor's integer type is sized from the
  **cap**: `uint8_t` for cap ≤ 255, `uint16_t` for cap ≤ 65535 (a
  `u16[512]` or `bytes[512]` member needs 16 bits). Element-wise loops
  bounded by `min(count, cap, octets present)` — the same codegen shape
  `u8[N]` uses, now parameterized by element width.
- **gen Python:** same, emitting `list` (or `bytearray` for `u8`/`bytes`).
- **gen XTCE 1.3:** `EndingIndex/DynamicValue` already exists for
  `u8[N]`; it now covers `u16[N]`+ — `DynamicValue` counts elements, so
  the mapping is native. XTCE 1.2 keeps `FlightZen:length`/`FlightZen:cap`
  ancillaries.
- **importers:** EDS `ArrayDataType` and F Prime `array` members map to
  real arrays (the `MAX_EXPANDED_ARRAY` expansion and its skip note are
  removed); XTCE `EndingIndex/DynamicValue` and `FixedValue` bounds map
  to `length` for all element widths; CSV/XLSX and C headers gain
  `name[count]`/real array syntax where they flatten today (C-header
  importer: real `DataType::Array` instead of `_0`…`_63` expansion).

## (b) Named types — `[[type]]`

### Syntax

```toml
[[type]]
name = "Vec3"

  [[type.field]]
  name = "x"
  type = "f32"
  offset_bits = 0
  unit = "m"

  [[type.field]]
  name = "y"
  type = "f32"
  offset_bits = 32
  unit = "m"

  [[type.field]]
  name = "z"
  type = "f32"
  offset_bits = 64
  unit = "m"

[[packet]]
name = "nav"
apid = 0x30

  [[packet.field]]
  name = "position"
  type = "Vec3"        # one record, 96 bits
  offset_bits = 0

  [[packet.field]]
  name = "history"
  type = "Vec3[4]"     # fixed array of records
  offset_bits = 96

  [[packet.field]]
  name = "track_len"
  type = "u8"
  offset_bits = 480

  [[packet.field]]
  name = "track"
  type = "Vec3[8]"
  offset_bits = 488
  length = "track_len" # variable array of records
```

A named type is declared once and referenced from packet fields,
command arguments **and other types** (nesting allowed; reference
cycles are a load error naming the cycle — the same rule `import`
composition uses).

### Semantics

- `[[type.field]]` members are ordinary `Field`s with `offset_bits`
  **relative to the record start** — the same declaration style packets
  use; a record's bit span is the max end offset over its members.
- Inside a type, members may carry `type`, `endianness`, `calibration`,
  `unit`, `limits`, `enum`, `description` and `if`. They may **not**
  carry `length`, `expr`, or their own `type_ref` *with* `length` —
  a record's variable members would make its span runtime-sized, which
  the model deliberately does not open (v0: a record is fixed-width).
  A named type may itself *contain* a named-type member — `type =
  "Inner"` — as long as `Inner` is fixed-width.
- Values are emitted with **dotted flat keys** — `position.x`,
  `history[2].z` — consistent with the existing `name[i]` array keys.
  Each leaf applies its own calibration/unit/enum/limits. To keep
  dotted keys unambiguous, `.` and `[` become **forbidden characters in
  every member, type and argument name** — a new lint finding, and a
  load error on dictionaries that use them (no v0 dictionary could
  have used them legally: decode would already have produced ambiguous
  keys — see *Name charset* below).
- `id` members, derived `expr` members and presence conditions may read
  a dotted leaf name; the leaf must resolve to a scalar (a lint rule
  names "record member" vs "leaf").
- A record member's *own* `calibration`/`unit`/`limits`/`enum` are
  meaningless (its value is a group) — FZ0xx lint finding, not silently
  kept.
- **Endianness.** Leaf members resolve endianness exactly like packet
  members: an explicit `endianness` key on the type member wins;
  otherwise the member inherits the endianness of the **containing
  packet** (its mission default). When a `[[type]]` arrives through
  `import` from a fragment that declared a different `[mission]
  endianness`, the existing merge rule applies — fragment endianness is
  materialized as an explicit `endianness` on the type's multi-octet
  members at merge time — so a record keeps its source byte order in
  whatever packet uses it. Tests cover: big-endian packet using a
  little-endian-sourced type, and the converse.

### Model (additive)

- `Dictionary.types: Vec<NamedType>` — `NamedType { name, fields:
  Vec<Field>, description }`.
- `DataType::Record` — a new **unit** variant keeping `DataType: Copy`;
  the reference lives on the member:
  `Field.type_ref: Option<TypeRef>`, `TypeRef { name: String, count:
  u16 }` (like `CalibrationRef` beside `ty`). `type = "Vec3"` →
  `Record` + `{name, count: 1}`; `Vec3[4]` → `count: 4`; `+ length` →
  variable-count records.
- Writer emits `[[type]]` before `[[packet]]`; a canonical dictionary
  keeps type names exactly — rename is a breaking diff.
- Fields inside types do not require `offset_bits` ordering to be
  declared order — same rule as packets (absolute offsets, gaps are
  padding).

### Per-surface treatment

- **lint:** unknown `type` name → named error (the same shape as an
  unknown `calibration` name); cycles named; fixed-width rule enforced;
  record-member annotation misuse flagged.
- **diff:** adding a member to a used `[[type]]` is **breaking** (every
  packet containing it shifts); adding an unused `[[type]]` is minor;
  removing a used type is breaking; widening a leaf's span is breaking.
  A change to a *used* `[[type]]` reports the **blast radius** — the
  diff lists every packet and command that references the type, not
  only the type itself.
- **decode:** leaf values as `outer.inner` / `outer[i].inner` keys; a
  record member contributes no value of its own.
- **explain:** record members print a bounded sub-table (name → the
  type, offset range), leaves render as normal rows with dotted names.
- **gen C:** `typedef struct { … } ns_TypeName;` emitted once; members
  typed `ns_TypeName` / `ns_TypeName name[K]`; `<f>_len` for variable
  record arrays.
- **gen Python:** one `dataclass` per type; `eng()`/decode values nest
  (`values["position.x"]` stays flat in the value map — the typed
  *struct* surface is in the decode struct, same split as today).
- **gen XTCE:** `AggregateParameterType`/`AggregateArgumentType` with
  `MemberList` — native, both XTCE versions; arrays of records are
  `ArrayType` of an aggregate ref with `EndingIndex`. **PR-3 merge
  condition:** XTCE 1.2 and 1.3 export → re-import must round-trip
  every record shape the agreement harness generates; any shape
  `Aggregate*` cannot carry is reported in the PR description, not
  silently dropped.
- **importers:** EDS `ContainerDataType` entries and F Prime
  serializable-typed members map to `[[type]]` + reference; XTCE
  `Aggregate*` types map to `[[type]]`; C-header nested `struct`
  members map to `[[type]]` + reference; CSV/XLSX flatten with
  dotted names on import and keep `note:` (a flat sheet cannot express
  reuse — honest lossy path, unchanged).

### Importer representation change — `--flatten` and `fmt --migrate`

Replacing `_`-joined flattening (`accel_x`, `history_2_z`) with
`[[type]]` + dotted keys changes the decoded key names for identical
source documents. That is a representation change to importers, and it
ships with an escape hatch and a migration path:

- `flightzen import --flatten` keeps the old behaviour for **at least
  one release**: EDS containers and F Prime serializables emit `_`-joined
  flat members exactly as v0.3 did, with a `# flattened: <TypeName>`
  marker comment per group so the run stays machine-recognisable. The
  flag is documented as deprecated on arrival; the release notes say
  when it goes away.
- `flightzen fmt --migrate` rewrites an *existing* `.flightzen` file: it
  folds marker-annotated `_`-joined member runs (and unmarked runs whose
  shape matches a `[[type]]` already in the file) into `[[type]]` +
  references, and leaves everything else byte-identical. `--check`
  reports what would change. This is the promised migration path for
  users who imported under v0.3.
- CHANGELOG: this lands as a **"Changed"** entry (importer output for
  EDS/F Prime sources), not "Added" — the user-visible names move.

## (c) Byte blocks and terminated strings

### Syntax

```toml
[[packet.field]]
name = "blob"
type = "bytes[512]"       # opaque octet block, cap 512
offset_bits = 0
length = "blob_len"       # variable like u8[N]

[[packet.field]]
name = "callsign"
type = "string[16]"
offset_bits = 0
terminator = 0            # ends at the first NUL; span is runtime
```

### Semantics

- **`bytes[N]`** (`DataType::Bytes(u16)`): an opaque block — one value
  per member with `raw` as a `0x…` hex string, no `eng` (a blob has no
  scalar engineering value). `length` applies exactly as on `u8[N]`.
  Contrast with `u8[N]`, which emits `name[i]` per element — both stay
  because the *shape of the value* differs and both occur in the wild
  (EDS `OpaqueDataType`, XTCE `BinaryParameterType`).
- **`terminator = <int>`** on `string[N]`/`bytes[N]`: the member's
  *runtime span* ends at the first terminator octet (inclusive —
  terminator stays on the wire). Distinct from today's fixed-cap-NUL
  decode: the member occupies up to `N` octets and may end early, so it
  follows the variable-member rules (octet-aligned start, wire-last to
  shrink; interior members still reserve the cap). `terminator` and
  `length` are mutually exclusive on one member — a member has one
  length rule.
- **Missing terminator:** if no terminator octet appears within the
  cap (or within the octets actually present for a wire-last member),
  the span is the cap and the event carries a non-fatal
  `TERMINATOR_MISSING` anomaly naming the member. Never silent — a
  terminator that didn't arrive is a wire fact worth flagging.
- XTCE: `TerminationChar` already exists on export — `terminator` is
  its dictionary-facing surface; import maps `TerminationChar` and
  `LeadingSize` onto `terminator`/`length` respectively instead of
  skipping.
- `string[N]` without `terminator`/`length` keeps today's exact
  behavior — additive only.

## Cross-cutting rules

- **Additive to model v0:** all new keys optional; a v0 dictionary is
  unchanged in meaning and in `fmt` output. New `DataType` variants are
  unreachable from a v0 file.
- **Name charset:** `.` and `[` are forbidden in member, `[[type]]` and
  argument names — new lint finding plus a load-time error, so decoded
  dotted keys (`position.x`, `history[2].z`) can never be ambiguous
  with a literal member name. (`]` is equally forbidden for symmetry.)
- **Lint codes:** new findings take fresh FZ numbers (FZ018 stays the
  variable-member rule; a new code names record misuse); codes are
  stable per the stability commitment.
- **Explain/book:** both render record members and byte blocks; book
  lists `[[type]]` sections between mission and packets.
- **Agreement/fuzz:** `tests/common` strategies generate records,
  wide-element variable arrays, `bytes` and `terminator` members; the
  agreement harness asserts bit-identical C/Python/Rust decode for them.
- **Signature:** `[signature]` canonical form covers `[[type]]`
  sections automatically (they are part of the model text).
- **verify (ADR-0026):** `verify` stays in scope as the **golden-file
  check only** — decode a recorded capture, diff against a committed
  golden file. Its fixture coverage is *extended* for this RFC: golden
  files must exercise the new value shapes — dotted leaf keys
  (`position.x`, `history[2].z`) and `bytes` `0x…` raw values — so a
  regression in either is caught by the gate itself. Nothing else about
  `verify` changes.

## Explicitly out of scope

- Variable-width members inside `[[type]]` (fixed-width records only).
- `id` discriminators inside records, bit-packed records crossing
  octet-unsafe layout, unions/tagged variants, C-style bitfields.
- Multi-dimensional arrays (`u8[4][4]` — EDS folds them into one
  dimension today; that stays).
- Count expressions (`length = "n-1"`) — a count is a member name.

## Implementation order (small PRs)

1. `bytes[N]` + `terminator` (smallest seam — type + LenSource-adjacent)
   including `TERMINATOR_MISSING` and the name-charset rule.
2. `length` on `scalar[N]` of any width + importer array fixes,
   including `PARTIAL_TAIL`.
3. `[[type]]` records + `type_ref` + per-surface codegen/importers,
   `import --flatten` and `fmt --migrate`. **Merge condition:** XTCE
   1.2 *and* 1.3 export → re-import round-trips every record shape the
   agreement harness generates; any shape `Aggregate*` cannot carry is
   reported in the PR description.
4. `docs/coverage.md` from the importer run.
