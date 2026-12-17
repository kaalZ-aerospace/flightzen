# The `.flightzen` dictionary format (model v0)

A `.flightzen` file is TOML. It describes one mission: its onboard conventions, telemetry packets, telecommands and shared calibrations. FlightZen's loader is strict: unknown keys and wrong types are errors, so typos never pass silently. Semantic problems are reported by `flightzen lint`. Starting from nothing? `flightzen init` writes a lint-clean starter — a `[mission]` block plus optional `--packet`/`--command` stubs — to fill in.

Model v0 is frozen: keys are only ever added. Supported TOML: tables, arrays of tables, dotted keys, strings, integers (decimal, `0x`, `0o`, `0b`, `_`), floats, booleans, arrays, inline tables. Date-time values are not used (epochs are strings).

## `import` (composition)

A dictionary can pull in other dictionaries — shared platform packets, a common calibration library — instead of duplicating them:

```toml
import = ["shared/bus.flightzen", "shared/calibrations.flightzen"]

[mission]
name = "SAT"
version = "2.0.0"
endianness = "big"
```

The `import` array must sit before the first table header (above `[mission]`); TOML would otherwise read it as a mission key. Paths resolve relative to the file that declares them. Loading composes the files into one dictionary:

- **Order** — each import is fully composed first (depth-first, in listed order), then the importing file's own members follow. `[[packet]]`, `[[command]]`, `[[calibration]]` concatenate.
- **Diamonds** — a file reached through two import paths merges once.
- **Cycles** — an import cycle is an error naming the file.
- **Mission** — only the root file's `[mission]` counts; a fragment's own `[mission]` is read only to pin down its members' defaults.
- **Endianness** — each fragment's multi-octet members keep the endianness declared in *their* file: at merge time, an explicit `endianness` is materialized on those members. A big-endian host importing a little-endian fragment never reinterprets its bytes.
- **Lint** — `flightzen lint` checks the merged dictionary as one document: a host field can reference an imported calibration, and a duplicate packet name across fragments is an ordinary duplicate-name error.

Everything that reads a dictionary composes it: `lint`, `decode`, `sim`, `verify`, `book`, `explain`, `gen`, `diff` (which compares the *composed* dictionaries, so reorganizing files without changing members is not a diff). `fmt` is the exception — it reformats each file's own text and leaves `import` lines untouched. The WASM and Python bindings take dictionary *text* rather than paths, so they lint and decode single files without resolving imports.

## `[signature]` (provenance)

A dictionary can carry an Ed25519 signature over itself:

```toml
[signature]
signer = "a2a76e6f…"   # Ed25519 public key, 64 hex chars
value  = "44cbfb20…"   # signature, 128 hex chars
```

The signature covers the dictionary's **canonical form** — the text
`flightzen fmt` emits, minus this table — so `fmt` runs and comment edits
stay valid while any change to names, values, types or layout breaks it.
Each *file* signs itself: `import` composition merges members, not
signatures, so a fragment's signature speaks only for that fragment.

```sh
flightzen keygen mission.key      # write a 32-byte seed file (keep it secret)
flightzen sign mission.flightzen --key mission.key   # embed [signature]
flightzen sign mission.flightzen  # verify it
```

Every command that loads a dictionary verifies a `[signature]` it finds
and refuses the file when it fails; `lint` reports the failure as FZ022.
`flightzen sign` and `keygen` need no third-party tools — the Ed25519
implementation ships in `flightzen-core` (`sig`).

## `[mission]`

| Key | Type | Required | Meaning |
| :--- | :--- | :-: | :--- |
| `name` | string | ✓ | Mission name |
| `version` | string | ✓ | Semantic version `MAJOR.MINOR.PATCH` of this dictionary |
| `endianness` | `"big"` / `"little"` | | Default byte order (default `big`) |
| `time_code` | inline table | | Onboard time code, see below. Needed by `pus_tm_v2` |
| `spacecraft_id` | integer 0–1023 (0–65535 with `uslp_frame`) | | Frame SCID — 10 bits on TM/AOS/TC, 16 on USLP |
| `tm_frame` | inline table | | `{ length, ocf, fecf, asm }`: TM frame (CCSDS 132.0-B) length in octets (without ASM), OCF present, FECF present, ASM before each frame |
| `aos_frame` | inline table | | `{ length, insert_zone, fhec, ocf, fecf, asm }`: AOS frame (CCSDS 732.0-B) — `insert_zone` octets and the 2-octet header error control (`fhec`) are skipped opaquely. M_PDU packet service only |
| `tc_frame` | inline table | | `{ length, fecf, asm, seg_hdr }`: TC telecommand frame (CCSDS 232.0-B). `length` is the mission-phase *maximum* (1–1024) — each frame declares its own length — and `seg_hdr` adds the 1-octet segment header (sequence flags + MAP ID) that MAP multiplexing and packet spanning need |
| `uslp_frame` | inline table | | `{ length, insert_zone, vc_count_octets, map_id, uplink, fecf, truncated_length, asm }`: USLP frame (CCSDS 732.1-B). `length` is the mission-phase *maximum* (9–65535) bounding the 16-bit length field — each frame declares its own length. `vc_count_octets` (0–7, default 4) sizes the VC frame count `sim --frames` writes — decode reads whatever each frame declares, including no count at all. `map_id` (0–15) is the multiplexer access point `sim` writes. `uplink` sets the source-or-destination flag (SCID is the destination) and makes `sim --frames` carry commands rather than telemetry. `fecf` is `"none"`, `"crc16"` (default) or `"crc32"` — the Proximity-1 CRC-32 (polynomial `0xA00805`, MSB-first). `truncated_length` is required to decode truncated frames (end-of-primary-header flag set, no length field) |

Only one of `tm_frame`, `aos_frame`, `tc_frame` and `uslp_frame` may be declared — a mission has one physical channel layout.
| `description` | string | | Free text |

Time codes (CCSDS 301.0-B), with the epoch always given in TAI:

```toml
time_code = { kind = "CUC", coarse_octets = 4, fine_octets = 2, epoch = "2000-01-01T00:00:00 TAI" }
time_code = { kind = "CDS", day_octets = 2, submillis_octets = 2, epoch = "1958-01-01T00:00:00 TAI" }
```

Onboard time decodes to TAI nanoseconds since 1958-01-01T00:00:00 TAI.

## `[[calibration]]` (shared)

| Key | Meaning |
| :--- | :--- |
| `name` | Referenced from fields and arguments as `calibration = "name"` |
| `kind` | `"poly"` (`coeffs = [c0, c1, ...]`, eng = c0 + c1·raw + c2·raw² ...) or `"table"` (`points = [[raw, eng], ...]`, piecewise linear, raw strictly increasing, extrapolated at the ends) |
| `description` | Free text |

The same `{ kind = ..., coeffs/points = ... }` shape can be written inline on a field.

## `[[packet]]` (telemetry)

| Key | Type | Required | Meaning |
| :--- | :--- | :-: | :--- |
| `name` | string | ✓ | Unique packet name |
| `apid` | integer 0–0x7FE | ✓ | Application process id (0x7FF is idle) |
| `secondary_header` | string | | `"none"` (default), `"pus_tm_v2"` (PUS-C TM: 7 octets + time code) or `"custom"` (flag set; the header is described by the packet's own fields, which start right after the primary header) |
| `service`, `subservice` | integer 0–255 | | PUS type/subtype; distinguishes packets sharing an APID |
| `id` | inline table | | `{ field = "packet_id", value = 3 }`: distinguishes packets sharing an APID by the value of one of their own unsigned integer fields (a packet ID in the application data, as in F Prime). A match wins over a packet without `id` |
| `rate_hz` | number | | Nominal rate |
| `length_bytes` | integer | | Application-data length in octets (after the secondary header, before the CRC). Enables `LEN_MISMATCH` |
| `crc` | boolean | | Last two octets are a CRC-16-CCITT packet error control |
| `description` | string | | Free text |

### `[[packet.field]]`

| Key | Type | Required | Meaning |
| :--- | :--- | :-: | :--- |
| `name` | string | ✓ | Unique within the packet |
| `offset_bits` | integer | ✓* | Bit offset from the start of application data, MSB-first — *absent on `expr` members* |
| `type` | string | ✓ | `u1`–`u64`, `i2`–`i64`, `f32`, `f64`, a fixed array `u8[16]`/`f32[4]`, a fixed string `string[32]` or a byte block `bytes[64]` |
| `length` | string | | Variable member length: `"packet"` or the name of an earlier unsigned-integer member — see below |
| `terminator` | integer | | Terminating octet (0–255) on a `string[N]`/`bytes[N]` member — see below |
| `if` | string | | Presence condition: `"<member> <op> <int>"` — see below |
| `expr` | string | | Derived member: `"<arithmetic>"` over earlier members' raws — see below |
| `endianness` | string | | Override; little-endian fields must be octet-aligned whole octets |
| `calibration` | string or inline table | | Named or inline calibration |
| `unit` | string | | Engineering unit — checked against the unit vocabulary, see below |
| `limits` | inline table | | `{ warn = [lo, hi], alarm = [lo, hi] }` in engineering units |
| `enum` | inline table | | `{ 0 = "OFF", 1 = "ON" }` raw value to label |
| `description` | string | | Free text |

Enum keys are signed 64-bit integers, so a `u64` field's top half
(≥ 2⁶³) cannot carry enumerations. Scalar fields are at most 64 bits
wide.

**Fixed arrays** — `scalar[N]`, e.g. `u8[16]`, `f32[4]`, `i2[8]` — hold
`N` contiguous elements of one scalar type starting at `offset_bits`.
Endianness, calibration, unit, limits and enumeration apply per element.
An `id` field and a `default` cannot be an array; a packet `id` must name
a scalar unsigned member.

**Fixed strings** — `string[N]`, e.g. `string[32]` — are `N` octets of
text, octet-aligned on the wire. Decoders read up to the first NUL octet
(decoded `"raw"` is the text) and treat the rest as padding; encoders
NUL-pad shorter content. Strings take no calibration, enumeration,
limits, range, default or endianness.

**Byte blocks** — `bytes[N]`, e.g. `bytes[64]` — are `N` opaque octets,
octet-aligned like strings. Decoded `"raw"` is `0x`-prefixed lowercase
hex (`"0x"` for an empty block); encoders accept the same form or bare
hex, zero-padded or truncated to the cap. Like strings they take no
calibration, enumeration, limits, range, default or endianness — and a
member that is *entirely* an opaque block is the right way to carry a
hash, key or binary blob without pretending it is text.

**Terminating octets** — `terminator = <int>` on a `string[N]` or
`bytes[N]` member ends the payload *inside* the cap: decoders scan the
capped window for the octet and report the payload before it (`bytes`
raw drops the terminator; a `string` payload is the text before it).
When the terminator never arrives the member still consumes its cap —
`offset_bits` of later members stays absolute — but a
`TERMINATOR_MISSING` anomaly is raised; a missing terminator is never
silently truncated. `terminator` is exclusive with `length` (FZ018):
a length-prefixed member knows its extent already.

**Variable-length members** — a `scalar[N]` array, `string[N]` or
`bytes[N]` may carry `length`; `N` stays the byte-bounds cap so generated
decoders remain static-allocatable. The count is in the member's sequence
units — **elements** for an array (`u16[8]`, `f32[4]`, `u12[4]`…),
octets for strings and byte blocks.

- `length = "count"` names an *earlier* unsigned-integer member whose
  wire value is the runtime element/octet count (a length-prefixed
  payload). The count clamps to the cap and to the whole elements
  actually present; each source member drives one variable member.
- `length = "packet"` means the member occupies the rest of application
  data — a file block or message — and must be the **last** member on
  the wire. When the remaining bits do not fill a whole element (a
  `f32[4]` member left with 9 octets) the tail drops under a
  `PARTIAL_TAIL` anomaly — never silently.

A *non-last* variable member still reserves its full cap span on the
wire, so `offset_bits` of later members stays absolute — only the last
member's span shrinks to the runtime count. A member that decodes zero
elements is legitimately empty, not out of bounds.

**Conditional members** — `if = "mode == 2"` decodes a member only when
an *earlier* member's **raw** value satisfies a single comparison
against an integer: `==`, `!=`, `<`, `<=`, `>`, `>=`. The source must be
an unconditional integer member that ends before the gated member on the
wire.

- An interior conditional member still occupies its span: when the
  condition fails its bytes are ignored and the packet size is
  unchanged. Rust decode emits no values for it; generated C sets
  `f_present = 0` and zeroes the member; generated Python decodes
  `None`.
- Only the **last** member's span may genuinely be absent — the packet
  then ends at the member's `offset_bits` (the same wire semantics
  XTCE `IncludeCondition` gives every entry).
- The `id` member cannot be conditional, and a conditional last member
  contradicts `length_bytes` (FZ019). A condition that can never hold —
  `if = "mode == 9"` on a `u2` — lints as a warning.

**Derived members** — `expr = "rate * 2 + mode"` computes a member from
earlier members' **raw** values instead of reading the wire: the member
takes no `offset_bits`, `endianness` or `length`, and `type` must be an
integer (`u1`–`u64`, `i2`–`i64`) that the result saturates into. The
expression is integer `+ - * /` over member names and integer literals
(decimal, `0x` hex, `0b` binary), parentheses and unary `-`; `*`/`/` bind
tighter than `+`/`-` and every operator saturates at `i64` so results are
bit-identical on every surface — there are no floats, transcendentals or
NaNs to vary. Division truncates toward zero; a **zero divisor** or an
**absent operand** makes the member absent (it emits no value, like a
failed `if`). Operands must be declared earlier and may themselves be
derived — chains are fine — but a `u64` member cannot be an operand
(its domain exceeds `i64`). A derived member may carry `if`, `calibration`,
`unit`, `limits`, `enum` and `description` like any other member, and an
always-present derived member (no `/`, always-present operands) may serve
as an `if` source. The `id` member cannot be derived (FZ020). Commands
have no derived arguments.

**Units** — `unit` accepts a closed, SI-anchored vocabulary that `lint`
checks dimensionally (FZ021, warning-level): the base units
(`kg m s A K mol cd`), the usual derived units (`Hz N Pa J W C V F Ohm
S Wb T H`), data units (`bit`, `B`…`TB`, `bps`…`Gbps`), common non-SI
forms (`min h d`, `degC degF`, `AU`, `bar psi atm`, `rpm`, `dBm`,
`gee`) and dimensionless labels (`1`, `count`, `dn`, `raw`, `LSB`,
`step`, `fr`, `enum`, `%`, `ppm`, `deg`, `rad`, `arcmin`, `px`…).
Powers compose through `*`, `·`, `.` or whitespace (`kg*m/s^2`,
`A.m2`, `N m`), exponents ride `^n` or a digit suffix (`cm3`, `deg2`),
and `/` inverts the factor that follows it. SI prefixes resolve by
longest match (`mV`, `kHz`, `nT`, `kWh`). Scale is ignored — `mV` and
`V` share dimensions, `degC` and `K` share temperature; the check sees
dimensions, not conversions.

Three findings ride it, all warnings:

- a `unit` outside the vocabulary — the mission can still use it, it
  just is not dimensioned;
- a `length` count carrying a physical unit — a count of `s` is suspect
  (a count of `B` is fine: it counts octets);
- dimensional disagreement on a derived member — `+`/`-` operands must
  share dimensions (a bare literal adopts the other side's, so
  `rate + 5` keeps `rate`'s), and a declared `unit` must equal the
  dimensions the expression computes (`expr = "rate * volts"` with
  `unit = "Hz"` warns that `Hz*V` is not `Hz`).

`decode` still treats `unit` as a label — the analysis lives entirely
in `lint`, so warnings never change a decoded value. Generated code
goes further: `unit` becomes a distinct *type* on the engineering
surface (a C struct / Python `float` subclass per literal unit string —
see [codegen](codegen.md)), so a `mV` value can't be passed where a `V`
is expected. An unknown unit still gets a type; it just isn't
dimensioned.

## `[[command]]` (telecommands)

| Key | Required | Meaning |
| :--- | :-: | :--- |
| `name` | ✓ | Unique command name |
| `apid` | ✓ | Destination APID |
| `service`, `subservice` | | PUS type/subtype |
| `secondary_header` | | `"pus_tc_v2"` (default, 5 octets), `"none"` or `"custom"` |
| `id` | | `{ field = "opcode", value = 512 }`: as for packets, naming one of the command's own arguments |
| `description` | | Free text |

`[[command.arg]]` takes the same keys as a field except `limits` and `expr`, plus `range = [min, max]` (engineering) and `default` (engineering). The name-charset rule applies to argument names too.

Member, type and argument names may not contain `.`, `[` or `]` —
dotted keys are reserved for derived/nested structures (FZ023); importers
replace them with `_` on the way in.

## Decode output

`flightzen decode` emits one JSON object per packet with `apid`, `name`, `type` (TM/TC), `seq`, `service`, `subservice`, `onboard_tai_ns`, `dictionary_version`, `anomalies` and `values`. Each value has `raw`, `eng`, and when relevant `unit`, `state` (enum label) and `limit` (`NOMINAL`, `WARN_LOW`, `WARN_HIGH`, `ALARM_LOW`, `ALARM_HIGH`).

An array field produces one value *per element*, keyed `name[0]`,
`name[1]`, … — engineering value, state and limit apply elementwise.
A string field produces one value whose `raw` is the decoded text and
whose `eng` is null. A `bytes[N]` member produces one value whose `raw`
is `0x`-prefixed lowercase hex and whose `eng` is null.

| Anomaly code | Meaning |
| :--- | :--- |
| `CRC_FAIL` | Packet error control or frame FECF mismatch |
| `SEQ_GAP` | Sequence count jump on an APID |
| `LEN_MISMATCH` | Data field length differs from the dictionary |
| `UNKNOWN_PACKET` | No definition for this APID (and service/subservice) |
| `BAD_SECONDARY_HEADER` | Secondary header flag or length disagrees with the dictionary |
| `FIELD_OUT_OF_BOUNDS` | A field lies beyond the end of the packet (skipped) |
| `MALFORMED` | Truncated or invalid packet/frame in the stream |
| `TERMINATOR_MISSING` | A `terminator` member's cap was reached without finding the octet — payload kept at the cap, never truncated |
| `PARTIAL_TAIL` | A `length = "packet"` member's remaining bits did not fill a whole element — the tail bits were dropped, flagged not silent |
| `VC_FRAME_GAP` / `VC_DISCARDED` | Virtual channel frame count jump / octets dropped while resynchronising |

## Lint rules

Run `flightzen rules` for the list. Codes are stable.

| Code | Finding |
| :--- | :--- |
| FZ001 | Duplicate packet, command, field, argument or calibration name |
| FZ002 | APID collision |
| FZ003 | Overlapping bit fields |
| FZ004 | Impossible length |
| FZ005 | Endianness inconsistency |
| FZ006 | Missing unit |
| FZ007 | Non-monotonic or malformed calibration |
| FZ008 | Inverted, unreachable or out-of-range limits and ranges |
| FZ009 | Unknown calibration reference |
| FZ010 | Enum value does not fit, or duplicate enum entry |
| FZ011 | Reserved APID 0x7FF |
| FZ012 | Secondary header inconsistent with time code or PUS ids |
| FZ013 | Packet with no fields |
| FZ014 | Transfer frame layout inconsistent |
| FZ015 | Named calibration never used |
| FZ016 | `id` does not name an unsigned integer field or argument, or its value does not fit |
| FZ017 | Calibration, enum, limits, range, default, endianness or misalignment misused on an array, string or bytes member |
| FZ018 | `length` on a non-sequence type, off an octet boundary, `"packet"` not last, an invalid/ambiguous source member, or `terminator` combined with `length` / on a non-string/bytes type |
| FZ019 | `if` source is not an earlier always-present integer member, the gated member is the `id`, or a conditional last member contradicts `length_bytes` |
| FZ020 | `expr` on a non-integer type, an operand that is not an earlier integer member (or is `u64`), or a derived `id` member |
| FZ021 | Unit outside the vocabulary, a `length` count with a physical unit, or a derived member whose declared unit or `+`/`-` operands disagree dimensionally |
| FZ022 | `[signature]` does not verify — the dictionary was edited after signing |
| FZ023 | `.`, `[` or `]` in a member, type or argument name — also a dictionary load error |
| FZ024 | Invalid `[[type]]` or record member: unknown/missing type reference, `length`/`expr`/`terminator`/unit/limits inside a type, or an unreferenced type |
| FZ025 | Padding inside a `[[type]]`: a gap between members or `size_bits` tail padding cannot be expressed in an XTCE aggregate — pad with an explicit member (warning) |

## Versioning: `flightzen diff`

`flightzen diff OLD NEW` classifies every change by what existing telemetry and ground tools would see. The rule: if the same bytes now decode differently, it is breaking.

| Class | Meaning | Examples |
| :--- | :--- | :--- |
| BREAKING | Same bytes decode differently, or something stops decoding or validating | Field moved, retyped or removed; calibration or unit changed; enum label changed; packet length or APID changed; argument range narrowed |
| MINOR | Something new can be decoded or sent; old output unchanged | Packet, field, command or enum value added; limits changed; range widened |
| PATCH | Documentation only | Descriptions, rates, unused calibrations |

It also checks that `[mission] version` was bumped enough (major for breaking, minor for minor, patch for patch). Under `0.y.z`, a minor bump may carry breaking changes. Exit code 1 means a breaking change (unless `--allow-breaking` with a major bump) or a too-small version bump; skip the version check with `--no-version-check`.

## Stability commitment

The contract — and what is *not* covered by it:

- **Model v0 is additive-only.** Keys are only ever added: a `.flightzen` file that parses today parses under every future v0 tool. A rename, removal or meaning change requires a new `MODEL_VERSION` and a major FlightZen version bump — and ships with `flightzen fmt --migrate` to rewrite dictionaries mechanically. Semantics never change silently.
- **Stable identifiers.** Lint codes (`FZ0xx`), diff classes (`PATCH`/`MINOR`/`BREAKING`), decode anomaly codes (`CRC_FAIL`, `SEQ_GAP`, …) and CLI exit codes never change meaning once published; new checks take new codes.
- **Not part of the contract:** diagnostic message *text*, JSON field order, generated-code internals and `note:` wording on imports — these may change between minor versions.
- The five-surface agreement harness (`crates/flightzen-core/tests/agreement.rs`) enforces this mechanically: random lint-clean dictionaries must round-trip the text format identically, diff clean against themselves, and decode generated packets identically across surfaces.
