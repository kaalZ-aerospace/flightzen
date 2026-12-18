# Generating code

`flightzen gen` turns a `.flightzen` dictionary into code that other tools and teams use directly: a C99 header for flight or ground software, a Python module for scripts and test benches, or an XTCE document for ground systems that read XTCE (1.2 or 1.3). The generated decoders give the same raw and engineering values as `flightzen decode`, bit for bit; the test suite checks that against the KZ-SIM-1 fixtures.

```console
$ flightzen gen fixtures/kz-sim-1.flightzen --target c -o kz_sim_1.h
$ flightzen gen fixtures/kz-sim-1.flightzen --target python -o kz_sim_1.py
$ flightzen gen fixtures/kz-sim-1.flightzen --target xtce -o kz-sim-1.xml
```

`gen` refuses a dictionary with lint errors (exit 1), so generated code never encodes an overlap or collision the linter would have caught. Output goes to stdout unless `-o` is given. Generated files carry a "Do not edit" banner with the dictionary name and version: regenerate them instead.

## What every target shares

| Rule | Detail |
| :--- | :--- |
| Scope | Application data only: the octets after the primary and secondary headers, where `offset_bits` counts from. Headers are left to your framing code. |
| Names | Packet and field names become valid identifiers (`.`, `[`, `]` and other characters become `_`; keywords get a trailing `_`; clashes get `_2`, `_3` …). |
| Calibration | Polynomials are evaluated with Horner's rule and tables by linear interpolation with end-segment extrapolation, in the same order as FlightZen, so results match exactly. |
| Units | A member's `unit` is a distinct **type** on the engineering surface — a C struct per unit, a `float` subclass per unit in Python — keyed on the literal string, so `mV` and `V` are not interchangeable. |
| Enumerations | Fields with an enumeration and no calibration have no engineering value, as in `flightzen decode`. |
| Arrays | A `scalar[N]` member becomes a real array (`float quat[4]` in C, a `list` in Python); calibration, enumeration and units apply per element. |
| Strings | A `string[N]` member becomes a NUL-terminated `char[N+1]` in C and a `str` in Python; it has no engineering value. |
| Byte blocks | A `bytes[N]` member becomes `uint8_t [N]` in C and `bytes` in Python; it has no engineering value. |
| Variable members | A `scalar[N]`/`string[N]`/`bytes[N]` member with `length` keeps its cap `N` in the struct (so decoders stay static); decode reads `min(source, cap, whole units present)` elements/octets. A last member's encode emits only its runtime count and returns that many fewer octets. |
| Terminator members | A `string[N]`/`bytes[N]` member with `terminator` stores the payload (span minus the terminator octet); decode scans the capped window, and a missed terminator stores a full cap of payload — matching the `TERMINATOR_MISSING` anomaly on the host decoder. |
| Conditional members | A member with `if` is decoded only when its source member's raw satisfies the comparison. In C the struct gains `uint8_t <f>_present` (set it before `encode`; a wire-last member's absence returns fewer octets). In Python the member is `Optional` — `None` when absent. |
| Derived members | A member with `expr` is computed after earlier members decode, in saturating `i64` arithmetic (division truncates toward zero) so every surface yields the same value. It is absent — C `<f>_present = 0`, Python `None` — when a divisor is zero or an operand is absent, and `encode()` writes nothing for it (a derived `if`/`length` source is evaluated so the gate still resolves). |

## C (`--target c`)

One self-contained header: `<stdint.h>`, `<stddef.h>` and `<string.h>` only, no allocation, every function `static inline`. Decoding uses shifts and masks, so it works with any compiler and host byte order. Names start with the mission prefix (`KZ-SIM-1` → `kz_sim_1_`, `KZ_SIM_1_`).

| Per packet or command | Example (KZ-SIM-1 `EPS_HK`) |
| :--- | :--- |
| Constants | `KZ_SIM_1_EPS_HK_APID`, `_SERVICE`, `_SUBSERVICE`, `_DATA_BYTES`, `_DATA_MIN_BYTES`, `_SECONDARY_HEADER`, `_ID_VALUE` |
| Enumeration values | `KZ_SIM_1_EPS_HK_EPS_MODE_NOMINAL` |
| Struct of raw values | `kz_sim_1_eps_hk_t` (smallest fitting `uint*_t`, `int*_t`, `float`, `double`) |
| Decode | `int kz_sim_1_eps_hk_decode(const uint8_t *data, size_t len, kz_sim_1_eps_hk_t *out)`: 0, or -1 if `len` is too short |
| Encode | `int kz_sim_1_eps_hk_encode(const kz_sim_1_eps_hk_t *in, uint8_t *data, size_t len)`: octets written, or -1 |
| Engineering value | `<ret> kz_sim_1_eps_hk_batt_voltage_eng(const kz_sim_1_eps_hk_t *v)` for each calibrated or unit-declared field; array fields take an element index (`…_eng(&v, i)`). The return type is a unit struct below when the member declares `unit`, `double` otherwise |
| Unit types | `typedef struct { double v; } kz_sim_1_V;` — one per declared unit, plus `#define KZ_SIM_1_V_UNIT "V"`. Passing a `kz_sim_1_mV` where a `kz_sim_1_V` is expected is a compile error; `.v` is the escape hatch |
| Command defaults | `void kz_sim_1_eps_set_mode_init(kz_sim_1_eps_set_mode_t *c)` sets every argument to its `default` |
| Variable members | For `length = "packet"` or a `terminator` member the struct gains a `<f>_len` — the decoded *payload* count (a terminator member's wire span minus the terminator octet), sized to the cap (`uint8_t` up to 255, `uint16_t` up to 65535); set it before `encode()` to write that many octets. For `length = "n"` the runtime count is `min(v.n, cap)` like decode; decode also clamps to the octets present |
| Conditional members | For `if` the struct gains `uint8_t <f>_present` — set it before `encode()` to include or omit the member; a wire-last member's absence returns fewer octets |
| Derived members | For `expr` the struct gains `<f>_present` too (a zero divisor or absent operand clears it) plus a `<t>_<f>_eval` helper that recomputes the member in saturating `int64_t` — `encode()` writes nothing for it |

Compile with `-ffp-contract=off` (GCC, Clang) for engineering values bit-identical to FlightZen; otherwise the compiler may fuse multiply-adds and change the last bit. The emitted code stays inside a documented C99 subset — no allocation, no `goto`, no unions, no function pointers, no recursion, no mutable globals, bounded loops only — checked in CI with a strict warning set (`tests/c_subset.rs`). See [MISRA-friendly C](misra.md) for the subset, the flags and what is not claimed.

## Python (`--target python`)

One module, standard library only. Each packet and command is a `@dataclass` named in CamelCase (`EPS_HK` → `EpsHk`).

| Member | What it is |
| :--- | :--- |
| `NAME`, `APID`, `SERVICE`, `SUBSERVICE`, `SECONDARY_HEADER`, `ID_FIELD`, `ID_VALUE`, `DATA_BYTES`, `DATA_MIN_BYTES` | Identity and size |
| `FIELDS`, `UNITS`, `STATES`, `LIMITS` | Field names in order, units, enumeration labels, warn/alarm ranges |
| `decode(data)` (classmethod), `encode()` | Raw values from and to application data |
| `eng()` | Engineering values by field name — a `list` per array field (`None` for an uncalibrated enumerated field). A member with `unit` yields that unit's `float` subclass (`e['rate']` is `Hz(5.0)`: `isinstance` and static checkers distinguish it from `mV`; `.UNIT` carries the string) |
| `states()` | Enumeration labels by field name — a `list` per array field |
| `<f>_len` | For `length = "packet"` and `terminator` members: the decoded payload count; set it before `encode()` to write that many octets (a terminator member's span is the count plus the terminator octet) |
| Conditional members | `Optional[…] = None`: `None` when the condition failed on the wire; set to `None` before `encode()` to omit |
| Derived members | `Optional[int]`: the `expr` result saturated into the member's type, `None` on a zero divisor or absent operand; `encode()` writes nothing |

`PACKETS` and `COMMANDS` list every class. A variable member's decoded
`list`/`str` holds exactly the runtime count — `len(p.payload)` is the
count. The module is written for Python 3.8 or later.

> ⚠️ Unverified: the test suite runs the module on the Python 3 found on `PATH` (3.15 when this was written); older versions have not been tested.

## XTCE (`--target xtce`, `--target xtce13`)

`--target xtce` writes XTCE 1.2 (`20180204` namespace); `--target xtce13` writes XTCE 1.3 (`20250214` namespace). One `SpaceSystem`:

- **Telemetry**: an abstract `CCSDSPacket` container holds the primary header, and `PusTmHeader` (PUS-C TM data field header plus the mission's onboard time code) extends it for `pus_tm_v2` packets.
  - Each packet is a container restricted by APID and `ccsds_sec_hdr_flag` (0 or 1, matching `secondary_header`), plus service and subservice for PUS packets and the `id` field when set. The flag restriction is what brings a `custom` header back on import: its fields describe the header as ordinary entries.
  - Entries are placed with `previousEntry` offsets.
- **Commands**: abstract `CCSDSCommand` and `PusTcCommand` meta-commands hold the headers. Each command assigns its APID, `ccsds_sec_hdr_flag`, the `id` argument when set, and service and subservice for PUS commands, and lists its own arguments with `initialValue` (from `default`) and valid ranges.
- **Types**: one per field: integer, float or enumerated. Each carries its encoding (with `byteOrder` always explicit), polynomial or spline calibrator, units and static alarm ranges. A `scalar[N]` field becomes an `ArrayParameterType`/`ArrayArgumentType` over the element type with one dimension (`0` to `N-1`), entered as an `ArrayParameterRefEntry`/`ArrayArgumentRefEntry`; a `string[N]` field becomes a fixed-length `StringParameterType`/`StringArgumentType`.
- **Enumerated, calibrated fields**: XTCE 1.2 cannot attach an `EnumerationList` to a calibrated or float type, so the labels ride in a `FlightZen:enum` ancillary element on the type (`raw\t"label"` lines). `flightzen import` restores them; other tools can read or ignore the convention.
- **Variable members**: a member-sourced count that sits last on the wire is stated natively in 1.3 — an `EndingIndex` `DynamicValue` (`count - 1` of a `ParameterInstanceRef`/`ArgumentInstanceRef`) for an array, a `Variable` encoding (`maxSizeInBits` = cap, `8 * count` bits) for a string — so XTCE 1.3 readers size it without any FlightZen convention. Since `DynamicValue` carries no maximum, the array's cap also rides in a `FlightZen:cap` ancillary (a string's cap is already `maxSizeInBits`). Every other variable member — an interior one (it still occupies its cap on the wire, which `Fixed` states truthfully) or `length = "packet"` — stays at its fixed cap in both versions. The `length` source always rides in a `FlightZen:length` ancillary element on the parameter or argument; `flightzen import` restores it from the native forms as well as from the ancillary.
- **Conditional members**: an `if` member that is last on the wire becomes a native `IncludeCondition` on its entry — a single `Comparison` on the source's raw value (`useCalibratedValue="false"`, `parameterRef` for telemetry, an `ArgumentInstanceRef` child for commands) — in both XTCE versions. An interior member keeps its wire span, which no XTCE form states, so it carries `FlightZen:if` ancillary only. `flightzen import` restores `if` from both forms.
- **Derived members**: an `expr` member is a `Parameter` with a `FlightZen:expr` ancillary holding the expression text and never appears as a container entry (it has no wire span) — XTCE has no derived-parameter entry form that pins integer-only, saturating, declaration-order evaluation, so the text rides as ancillary data in both versions. The container's `FlightZen:derived` ancillary lists `index⇥name` lines so `flightzen import` restores each derived member at its declaration position; `flightzen import` restores `expr` (commands cannot have derived arguments, matching the model).

The full import boundary — every XTCE construct and its consequence (imported, `note:`-reduced, or refused) — is published and test-pinned in [XTCE coverage](xtce-coverage.md).
- **Names**: parameter names shared by several packets get the packet name as a prefix. Argument names stay as written, since XTCE scopes them to their command.

Reading the output back with `flightzen import` gives the same dictionary: secondary headers, service and subservice, `id`, field offsets, types, units, calibrations, limits, enumerations, ranges, defaults, `length`, `if` and `expr`. The test suite checks this on KZ-SIM-1, and the agreement harness (`tests/agreement.rs`) checks it on random lint-clean dictionaries. XTCE has no place for the mission's onboard time code in this layout, so pass it again on import (`--cuc 4,2 --epoch …`); without it, PUS TM headers come back as ordinary fields. A CUC `fine_octets` past 8 yields a time field wider than 64 bits, which the model cannot represent — such a time code does not round-trip.

## Related

- [Dictionary format](dictionary-format.md)
- [Using FlightZen in CI](ci.md)
- [Importing existing definitions](importing.md)
- [XTCE coverage boundary](xtce-coverage.md)
- [MISRA-friendly C](misra.md)
