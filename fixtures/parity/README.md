# Interop parity corpus

Committed `(dictionary, capture, golden)` triples that hold every decoder
surface to the same values. `crates/flightzen-core/tests/parity.rs` runs
them in CI.

## Layout

```
<case>/dict.flightzen    the dictionary (must lint clean)
<case>/capture.hex       a recorded or synthetic packet stream, hex text
<case>/golden.jsonl      `flightzen verify --bless` output — the values
                         the Rust decoder produced when the case was pinned
```

| Case | Exercises |
|---|---|
| `kz` | PUS TM v2 + CUC, named and inline calibrations, enumerations, limits, f32, big endian, CRC (the KZ-SIM-1 reference mission, copied as a stable snapshot) |
| `endian-mix` | Little-endian mission with explicit big-endian fields, CDS time code, an enumerated *and* calibrated field, a `custom` secondary header, a command with argument defaults/range |
| `id-match` | Two packets sharing one APID told apart by `id` match on their own `mux` field, plus a PUS telecommand |
| `varlen` | `length = "n"` on an interior `u8[16]` and a `u8[32]` command argument, `length = "packet"` on a tail `string[16]` — including empty members (`n` = 0) |
| `cond` | `if = "mode == 2"` on an interior `u16` (span kept) and `if = "mode != 0"` on a tail `u8[8]` (span absent — the packet shortens), plus a conditional command argument |
| `derived` | `expr` members: mul/add, `rate²` saturating into `u8`, `rate / mode` absent on a zero divisor, a chained derived member, `if` gated on a derived source, `if` + `expr` on one member, calibration on a derived member |
| `bytes` | `bytes[N]` raw blocks (`0x`-hex values), `terminator` on a `bytes` member and a `string` argument, `length = "n"` on bytes, `length = "packet"` tail — including a missed terminator (`TERMINATOR_MISSING`) and empty members |
| `widelen` | `length` on non-octet elements: `u16[8]` driven by a count member, `f32[4]` rest-of-packet tail, an empty member — and a 9-octet tail on `f32[4]` that drops 8 bits under `PARTIAL_TAIL` |
| `records` | `[[type]]` records: nested record members (`state.pos.x`), a fixed record array (`track[0].z`), a conditional record member (`state.pos` absent when `mode != 1`), sub-octet leaves (`u2`, `u6`), `bytes` alongside records, and a record command argument |

## What each surface is held to

- **Rust decoder** — `decode` output must equal `golden.jsonl` in full
  (`verify::compare` semantics: exact integers past 2⁵³, `-0.0`/`0.0`
  equal, `dictionary_version` ignored).
- **Generated C and Python code** — the same captures, decoded field by
  field, must produce the same `raw` and `eng` for every value. Generated
  code works on application data only: stream routing, sequence checks,
  limits, enum labels and units stay the host decoder's job, so the
  comparison is projected to `{name, values:{field:{raw,eng}}}`.
- **XTCE export** — `gen --target xtce` re-imported must decode the same
  captures to the same values. XTCE aggregates are sequential, so a
  `[[type]]` must not rely on implicit padding between members — write
  the pad as an explicit member (`records` does this with `state.pad`).

Captures were generated with `flightzen sim` (`--seed` in each case's
history — see the git log) or are recorded fixtures. To re-record a golden
after an intentional decoder change:

```console
$ flightzen verify --dict fixtures/parity/<case>/dict.flightzen \
    fixtures/parity/<case>/capture.hex \
    --golden fixtures/parity/<case>/golden.jsonl --bless
```

Treat re-blessing as a review event: read the reported differences first
(docs/ci.md). New cases: pick names that are C/Python identifier-safe
(alphanumeric and `_`, not starting with a digit) so generated code can
name its members after them.
