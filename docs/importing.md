# Importing existing definitions

`flightzen import` turns the files a team already has into a `.flightzen` dictionary. Anything the source can say that the model cannot is either reduced with a `note:` line or refused with an error — never guessed. The result is linted straight away. Review it before use.

| Source | Command | Mission name and version |
| :--- | :--- | :--- |
| Spreadsheet ICD (CSV, XLSX) | `flightzen import icd.xlsx --mission NAME [--sheet TM]` | `--mission` required |
| XTCE 1.2 / 1.3 | `flightzen import mission.xml` | From the `SpaceSystem`; options override |
| cFS EDS | `flightzen import cfe_es.xml base_types.xml config.xml … [--define PKG/NAME=VALUE]` | From the package; options override |
| F Prime JSON dictionary | `flightzen import MyTopologyDictionary.json` | From `metadata`; options override |
| C headers | `flightzen import eps.h [more.h …] --mission NAME --endianness big\|little` | `--mission` required |

Common options: `--version`, `--endianness`, `--cuc COARSE,FINE` and `--epoch` (onboard time code, needed by `pus_tm_v2`), `-o OUT`.

## XTCE

Containers and meta-commands become packets and commands when their chain sets an APID. A PUS-C header in the base containers becomes `pus_tm_v2` or `pus_tc_v2`, with service and subservice from the restrictions or argument assignments. For telemetry this needs the onboard time code (`--cuc`, `--epoch`), since the header length depends on it; without it the header stays as ordinary fields and a note says so. A restriction on one field of the data becomes the packet's `id`.

An XTCE 1.3 `DynamicValue` array bound or `Variable` string size becomes `length = "<member>"` when it is a plain member count (`count - 1` element index, or a `8 * count`-bit buffer). A dynamic array bound carries no maximum, so it also needs `FlightZen:cap` — without one a last member is skipped with a note (mid-container, where later offsets depend on it, the import fails). Dynamic forms that cannot map — calibrated size sources, discrete-lookup sizes — fail the import, as does an entry placed after a dynamically-sized member.

A `LeadingSize` size tag (the `sizeInBitsOfSizeTag` attribute) imports as a synthetic `<name>_len` unsigned member placed before the real member, which gets `length = "<name>_len"` — the length-prefixed wire shape lands as the same `count` + counted-member pair the model already has. A `TerminationChar` on a string or binary encoding (the 1.3 element or the 1.2 `terminationChar` attribute) becomes `terminator = <octet>`; `BinaryParameterType`/`BinaryArgumentType` members become `bytes[N]` blocks.

An entry's `IncludeCondition` becomes `if = "<member> <op> <int>"` when it is a single raw-value `Comparison` on an earlier member (`useCalibratedValue` unset or false). A calibrated comparison, a `ComparisonList`, a `BooleanExpression` or a `CustomAlgorithm` fails the import instead. The `FlightZen:if` ancillary (which FlightZen writes on every conditional member) carries the same condition for members whose span is occupied regardless — XTCE's `IncludeCondition` only models the last entry's span being absent, and entries after a conditional last entry fail the import since their offsets cannot be resolved.

The full consequence boundary — which constructs are imported, which are skipped or reduced with a `note:`, and which fail the import — is stated in [xtce-coverage.md](xtce-coverage.md) and pinned by `tests/xtce_boundary.rs`.

A parameter's `FlightZen:expr` ancillary becomes a derived member (`expr = "…"`, parsed as integer `+ - * /` over earlier members' raws) when its container's `FlightZen:derived` ancillary names it with a declaration index — the splice restores the member at its original position so operand ordering holds. XTCE documents from other tools carry neither ancillary, so a foreign "derived parameter" does not map and no guess is made.

## C headers

C structs carry the layout but not the APID, so you say which structs are packets. Either put a `@flightzen` line in the comment right before the struct:

```c
/**
 * EPS housekeeping.
 * @flightzen packet apid=0x064 service=3 subservice=25 secondary_header=pus_tm_v2
 */
typedef struct __attribute__((packed)) {
    uint16_t batt_voltage;   /**< [mV] battery voltage */
    uint8_t  mode : 3;
    uint8_t       : 5;       /* spare */
} EpsHk_t;
```

or, for headers you cannot edit, pass `--packet EpsHk_t=0x064` (and `--command NAME=APID`).

| `@flightzen` key | Meaning |
| :--- | :--- |
| `packet` / `command` | First word: what the struct is |
| `apid=` | Required |
| `service=`, `subservice=` | PUS type/subtype |
| `secondary_header=` | `none` (default), `pus_tm_v2`, `pus_tc_v2` or `custom` |
| `id=FIELD:VALUE` | Tells packets sharing an APID apart by one of their own fields |
| `name=` | Packet name (default: the typedef or tag) |
| `primary_header` | The struct starts with the 6-octet CCSDS primary header; its members are dropped |

Layout rules, fixed rather than guessed per file:

- **Byte order** is `--endianness`; a header does not say. Without it, big-endian is assumed and a note says so.
- **Alignment** is natural (each type to its size, structs to their largest member, tail padding) unless `#pragma pack(N)` or a `packed` attribute (also `__packed`, or a `#define` that expands to one) says otherwise.
- **Bit-fields** follow GCC and Clang (System V): MSB-first on big-endian targets, LSB-first on little-endian targets, where a field must sit within one octet. MSVC differs.
- **Types**: `char`/`short`/`int`/`long long` are 8/16/32/64 bits, `<stdint.h>` types as named, `float`, `double`, `bool`. Plain `long` and pointers are rejected. An `enum` member is 32-bit unless the enum is GCC `packed` or has a C23 fixed type (`enum : uint8_t`).
- **Structs** become `[[type]]` records: a struct member is `type = "Name"`, an array of structs `type = "Name[N]"`, and decoded keys gain dots (`sa[0].voltage`). Unions, VLA members and structs with no fixed wire size keep their space undecoded.
- **Arrays**: `type m[N]` of a scalar type is one `scalar[N]` field (multi-dimension members fold flat: `float f[4][2]` is `f32[8]`); `char s[N]` is `string[N]` and `char s[M][N]` expands into `s_0`, `s_1`, ….
- **Units**: a member comment starting with `[unit]` sets the unit.
- **Not decoded** (space kept, note printed): unions, arrays over 65 535 elements, `char` arrays of more than 64 strings. The preprocessor is not run: `#include` is ignored and both branches of `#if` are read.

## F Prime

Imports the packets F Prime's TlmPacketizer builds, plus events and commands, for a deployment on the F Prime v4 CCSDS stack. All packetized telemetry shares one APID, so each packet gets `id = { field = "packet_id", value = … }`. Channels outside packet sets have no fixed layout and are skipped with a note.

A `string` member becomes a `<name>_len` count field (`FwSizeStoreType`, u16 unless the dictionary's aliases say otherwise) plus a `string[N]` field with `length = "<name>_len"`. An FPP string's wire size is that count — so a member *after* a string has no fixed offset and is skipped with a note (put strings last). Arrays of a scalar, `enum` or `bool` element are `scalar[N]` fields; arrays of strings expand elementwise up to 64 elements. A serializable `struct` (and an array of structs) becomes a `[[type]]` record — `type = "Name"`/`"Name[N]"` — so channel `Kz.eps.Batt` of type `Kz.Batt` decodes as `Kz_eps_Batt.voltage`, not `Kz_eps_Batt_voltage`.

## cFS EDS

Pass every file the data sheets refer to, including the mission's `DesignParameters` files. The topic ID becomes the APID. Missing defines are named in a note; `--define` supplies them.

`ArrayDataType` of a scalar element imports as `scalar[N]`; `StringDataType` as `string[N]` (it must start on an octet boundary); a member-position `ContainerDataType` becomes a `[[type]]` record (`type = "Name"`, or `"Name[N]"` for an `ArrayDataType` of containers), with `baseType` entries inlined as the type's leading fields. Telecommands are skipped — cFE tells commands apart by the header function code, which the model does not key on.

## Flattened imports and `fmt --migrate`

`import --flatten` (EDS, F Prime and C headers) keeps the v0.3 `_`-joined member names instead of emitting `[[type]]` records — for dictionaries that feed tooling not yet updated for dotted keys. Flattened output is wire-identical; only the decoded key names differ. Each flattened leaf also carries a `# flattened:` comment recording the record type, member path and span it came from.

`flightzen fmt --migrate <DICT>` folds those markers back into `[[type]]` records: it groups a container's leaves by type and path, rebuilds the member tree (synthesizing intermediate containers that had no direct leaves), and strips the consumed marker comments. Groups that cannot be records — members with `length`, `expr` or `terminator`, inconsistent or unmatched marks — stay flat rather than corrupt the layout. A migrated dictionary decodes identically; it can differ from a fresh non-flatten import where flatten naming erased structure (an EDS `Payload`-style name-skipped wrapper stays flat).

## Related

- [Importer coverage](coverage.md) — what each source format produces on the fixture corpus
- [Dictionary format](dictionary-format.md)
- [Using FlightZen in CI](ci.md)
- [Generating code](codegen.md)
