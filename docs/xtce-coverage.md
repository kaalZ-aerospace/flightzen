# XTCE coverage boundary

What `flightzen gen --target xtce`/`xtce13` writes and what
`flightzen import` reads — stated, and pinned by tests. This document is
the contract: `docs/claims.md` allows no wider claim than this page, and
`tests/xtce_boundary.rs` produces every consequence class below so the
table cannot drift from the implementation.

Both XTCE 1.2 (`xtce`) and 1.3 (`xtce13`) are supported in both
directions. The differences are called out where they exist.

## Export — what a dictionary becomes

Every member becomes a `Parameter`/`Argument`, a `*ParameterType`/
`*ArgumentType`, and a `*RefEntry`. Member keys land as:

| Model feature | XTCE form |
| :--- | :--- |
| `type` (integers, floats, `u1`) | `Integer`/`Float`/`Enumerated`/`Boolean` type + `IntegerDataEncoding`/`FloatDataEncoding` with `sizeInBits`, `encoding`, `byteOrder` (always explicit) |
| `scalar[N]` array | `ArrayParameterType`/`ArrayArgumentType`, one `Dimension`, fixed `StartingIndex`/`EndingIndex`, `ArrayParameterRefEntry`/`ArrayArgumentRefEntry` |
| `string[N]` | `StringParameterType`/`StringArgumentType`, `Fixed` `SizeInBits` = `8 * N` |
| `bytes[N]` | `BinaryParameterType`/`BinaryArgumentType`, `FixedSizeInBits` = `8 * N`, `BinaryDataEncoding` |
| `terminator` | `TerminationChar` in the member's `StringDataEncoding`/`BinaryDataEncoding` in **1.3**; `FlightZen:terminator` ancillary in **1.2** (where `TerminationChar` is string-only) |
| `endianness` | `byteOrder` on the member's own encoding |
| `calibration` | `DefaultCalibrator`: `PolynomialCalibrator` (orders ≤ 16) or order-1 `SplineCalibrator` |
| `limits` | `DefaultAlarm/StaticAlarmRanges` (`WarningRange`, `CriticalRange`) |
| `enum` | `EnumerationList` on integer types; `FlightZen:enum` ancillary (`raw⇥"label"` lines, `&#10;`-encoded) when the type is calibrated or float and cannot carry the list |
| `unit` | `UnitSet/Unit` text |
| `range`, `default` | `ValidRangeSet/ValidRange`, `initialValue` |
| `id` | `Comparison` restriction (TM) / `ArgumentAssignment` (TC) on the named member |
| `length = "<member>"` | `FlightZen:length` ancillary on the member — plus, in **1.3 only**, the native form where the wire semantics coincide: `EndingIndex/DynamicValue` (`count - 1` of an instance ref) for a last-member array, `Variable` encoding (`maxSizeInBits`, `8 * count` buffer, `TerminationChar 00`) for a last-member string. Interior variable members keep `Fixed` — XTCE's dynamic forms declare the span absent, which is only true for the last member — and `length = "packet"` has no XTCE form; it is ancillary only. An array's cap rides `FlightZen:cap` whenever the native `DynamicValue` is emitted |
| `if = "<member> <op> <int>"` | `FlightZen:if` ancillary on the member — plus native `IncludeCondition`/`MatchCriteria`/`Comparison` (raw value only) when the member is last on the wire, since `IncludeCondition` declares the span absent |
| `type = "Name"` on a member / `[[type]]` | `AggregateParameterType`/`AggregateArgumentType` named `fz_Agg_<name>` (emitted once per side — parameter-side and argument-side aggregates share the name, and the importer dedups identical definitions silently). A record array becomes `ArrayParameterType`/`ArrayArgumentType` whose `arrayTypeRef` is the aggregate; a bare record references it directly. Members inside an aggregate are **sequential** — XTCE has no intra-aggregate location, so a gap between `[[type]]` members or `size_bits` tail padding would change the wire layout; lint FZ025 warns and the fix is an explicit pad member (see `fixtures/parity/records`) |
| `expr` | `FlightZen:expr` ancillary on the parameter (the expression text), `FlightZen:derived` ancillary on the container (`index⇥name` placement lines so declaration order round-trips). The member has no entry |
| Names XTCE cannot spell | `FlightZen:name` ancillary |
| `[mission]` | `SpaceSystem@name`, `Header@version`; secondary headers ride base containers and restrictions (`pus_tm_v2`/`pus_tc_v2` when the time code is known). The onboard time code itself has no XTCE form — pass `--cuc`/`--epoch` on import |

`FlightZen:` ancillary names are the compatibility contract:
`FlightZen:name`, `FlightZen:length`, `FlightZen:cap`, `FlightZen:if`,
`FlightZen:expr`, `FlightZen:derived`, `FlightZen:enum`,
`FlightZen:terminator`. Importers that
don't know them see an ordinary XTCE document; FlightZen's own importer
restores the model from them.

## Import — what XTCE becomes

Three consequences, in increasing severity.

### Skipped member — `note:`, packet imports

The member drops out; everything else is unaffected.

- A dynamic array (1.3 `EndingIndex/DynamicValue`, `count - 1` of an
  integer member) without a `FlightZen:cap` bound — *last entry only*;
  mid-container it is a hard error.
- Any member whose type is unsupported **but declares a bit size** —
  e.g. an odd integer encoding
  (`onesComplement`, `signMagnitude`), a non-IEEE float, an integer
  wider than 64 bits. The span is kept; the member is skipped.

### Dropped detail — `note:`, member imports

- Calibrators: polynomial exponent outside `0..=16` or non-integer,
  spline order ≠ 1, other calibrator kinds (`MathOperationCalibrator`),
  `ContextCalibratorList` (the default calibrator is used).
- Alarms: `ContextAlarmList` ignored; one-sided ranges ignored.
- Enumerations: `maxValue` ranges become single values; entries without
  value+label, or a non-integer `value`, are dropped.
- A restriction that is not on the APID, secondary-header flag,
  service/subservice or a single data field (which becomes `id`).
- A container without an APID restriction, or a meta-command without an
  APID assignment — skipped entirely.
- A PUS-header-shaped base that does not match the expected size: kept
  as fields/arguments with a note (and a `--cuc`/`--epoch` hint for TM).
- `FixedValueEntry` inside a command body (`note:`; the bits are
  accounted for).
- Malformed `FlightZen:*` ancillary lines (`enum` entries, `derived`
  placement lines) — dropped, never guessed.
- Duplicate names across nested `SpaceSystem`s — the first wins.
- A `[[type]]`-shaped aggregate declared identically in the parameter
  and argument type sets (our own `fz_Agg_*` export does this) — the
  definitions agree, so the first is kept without a note; genuinely
  different aggregates under one name still note `defined by more than
  one aggregate`.
- A non-semver `Header@version` becomes `0.1.0` with a note.

### Hard error — the import fails

The layout cannot be trusted; nothing is guessed. `flightzen import`
exits non-zero naming the construct:

- Unsupported member **without** a declared bit size: aggregates,
  `AbsoluteTime`/`RelativeTime`, unsized strings or binary blocks, a
  `LeadingSize` wider than `u64`, multi-dimensional or unindexed
  arrays, a `DynamicValue` bound that is
  not `count - 1` of an integer member, a variable string not `8 *
  count` shaped.
- An entry kind other than `ParameterRefEntry` / `ArrayParameterRefEntry`
  / `ArgumentRefEntry` / `ArrayArgumentRefEntry` / `ContainerRefEntry` —
  `StreamSegmentEntry`, `IndirectParameterRefEntry`, `FixedValueEntry`
  on the TM side, `ParameterRefEntry` on the TC side.
- Any entry after a dynamically-sized or conditional member, and a
  conditional entry that is not last in the container chain.
- Include conditions other than one raw-value `Comparison`: calibrated
  comparisons (`useCalibratedValue="true"` on the `Comparison` or its
  `*InstanceRef`), `ComparisonList`, `BooleanExpression`,
  `CustomAlgorithm`, other operators.
- `LocationInContainerInBits` other than a `FixedValue` relative to
  `previousEntry` or `containerStart`.
- Unresolvable references: parameter/argument/type/base not found, a
  `DynamicValue` with no member source.
- APID outside `0..=2047`, container or meta-command cycles, a member
  straddling the primary header, nesting deeper than 32/64 levels.
- Malformed `FlightZen:*` payloads that *would change semantics* — a
  `FlightZen:if`/`FlightZen:expr` that does not parse is an error, not
  silence. (Malformed list-y ancillaries like `FlightZen:enum` lines are
  dropped with a note instead, since they only add detail.)

## What this is not

- Not a schema validator: the importer reads the structure it uses and
  ignores the rest — pass a real validator if the file itself is
  suspect.
- Not parity with a *modelling* XTCE file: XTCE can say things the model
  cannot (context alarms, custom algorithms, aggregates); those reach
  the boundary above, never silently.
