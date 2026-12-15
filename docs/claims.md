# What FlightZen claims — and what it does not

Every public statement about FlightZen — in docs, on the site, in talks and in
release notes — must stay inside this file. Each claim lists the evidence that
backs it and the boundary where it stops. If a claim and reality ever disagree,
reality wins: file a bug, do not quietly edit the claim.

## Determinism

**Claim.** The same bytes and the same dictionary produce the same output on
any supported platform — Linux, macOS, Windows, WASM and `no_std` targets.

**Evidence.** Calibrations use Horner and linear-interpolation arithmetic only
(no platform `libm` calls); the core never reads the clock, the environment or
randomness — onboard time comes from packet bytes; golden fixtures run in CI
on all three desktop operating systems.

**Boundary.** Engineering values are IEEE-754 `f64`. Generated C matches bit
for bit only when compiled with `-ffp-contract=off`; fused multiply-add may
differ in the last bit. Any future dictionary feature that cannot meet this
bar must say so in `docs/dictionary-format.md`, not weaken this section.

## Never panics on input

**Claim.** Parsers and decoders return errors — they do not panic — on any
byte stream or text fed to them.

**Evidence.** The "never panic" property tests in
`crates/flightzen-core/tests/props.rs`, the `fuzz/` corpus, and the fuzz runs
reported at release time.

**Boundary.** This covers input handling only; it is not a proof of semantic
correctness. That is what the five-surface agreement harness
(`crates/flightzen-core/tests/agreement.rs`) and the golden fixtures are for.

## Generated decoders match `flightzen decode`

**Claim.** The C99 header and the Python module emitted by `flightzen gen`
produce the same raw and engineering values as `flightzen decode`, bit for
bit — and the XTCE they emit re-imports to the same dictionary semantics.

**Evidence.** `tests/parity.rs` holds the committed `fixtures/parity/`
cases — dictionaries, captures and `verify` goldens — to every surface:
Rust decode, generated C (compiled and run), generated Python (run), and
XTCE re-import. `tests/codegen.rs` compiles and runs both targets against
the KZ-SIM-1 fixture; `tests/agreement.rs` extends the check to randomly
generated lint-clean dictionaries.

**Boundary.** Application data only: primary and secondary headers and
framing stay with the integrator's code.

## Transfer frames

**Claim.** `decode --frames` (and `explain --frames`) reads CCSDS 132.0-B TM
transfer frames, CCSDS 732.0-B AOS transfer frames, CCSDS 232.0-B TC
telecommand frames and CCSDS 732.1-B USLP unified frames — ASM-synced or
back-to-back — and reassembles space packets per virtual channel with
first-header-pointer tracking (or, for TC, segment-header sequence
flags), frame-count gap detection, OCF and frame-check-sequence
verification (CRC-16-CCITT, or the Proximity-1 CRC-32 on USLP).
`sim --frames` produces all four layouts: telemetry on the downlink
protocols, telecommand on TC or a USLP uplink.

**Boundary.** AOS is read on the M_PDU packet service path: every virtual
channel but 63 (only-idle-data) is taken to carry the 2-octet M_PDU header.
B_PDU bitstream service and insert-zone semantics are out of scope, and a
configured `fhec` is carried opaquely — FlightZen does not Reed-Solomon-
correct the header. TC is read on the packet multiplexing path: control-
command (BC) frames and VCID 63 carry no packets and are skipped, and
packet spanning across frames needs the segment header configured — an
overhanging packet without it is reported discarded, which is what the
protocol specifies. USLP is read on the packet service path —
construction rules 000 (first header pointer) and 111 (packet at the
zone start); other rules and protocol identifiers are reported
`Malformed` rather than guessed, MAP IDs are read and reported, and
SDLS security, COP procedures and the bitstream/VCA services are out of
scope. Truncated frames (end-of-primary-header flag) decode only when
the link's `truncated_length` is configured — their header carries no
length field to walk by. CLTU coding and COP/FARM procedures are
physical-layer and out of scope, like FEC everywhere.

## XTCE

**Claim.** FlightZen imports XTCE 1.2 and 1.3 and emits schema-valid XTCE
1.2 (`--target xtce`) and 1.3 (`--target xtce13`) — both round-trip through
`flightzen import`.

**Boundary.** The coverage boundary is published as `docs/xtce-coverage.md`
and pinned by `tests/xtce_boundary.rs`: imports are *imported* cleanly,
*skipped* or *reduced* with a `note:` when only detail is lost, and fail
with an error when the layout cannot be trusted — never guessed. Mission
link-layer metadata (`tm_frame`, `spacecraft_id`), `length_bytes`, `crc` and
`rate_hz` have no home in the generated XTCE layout and are dropped on that
path. Enumerations on calibrated or float types ride in a `FlightZen:enum`
ancillary element — FlightZen reads it back; other tools may ignore it.
Fixed arrays ride `ArrayParameterType`/`ArrayArgumentType` with one
dimension and fixed start/end indices — the byte order applies per element
— and fixed strings ride `StringParameterType`/`StringArgumentType` with a
fixed bit length. A member-sourced variable member that is last on the wire
is stated natively in 1.3 (`DynamicValue`, `Variable`); interior variable
members and `length = "packet"` stay at their fixed cap and ride
`FlightZen:length` ancillary data. Dynamic bounds that are not plain member
counts, entries after a dynamically-sized member and multi-dimensional
arrays fail the import. Conditional members ride `FlightZen:if` ancillary data, and a conditional
last member also emits XTCE's native `IncludeCondition` — both restore on
import, while calibrated or compound match criteria fail the import.
Derived members (`expr`) ride a `FlightZen:expr` ancillary on
the parameter plus `FlightZen:derived` placement lines on the container —
FlightZen reads them back; other tools see an ordinary parameter. A CUC `fine_octets` past 8 implies a time field wider than 64
bits, which the model cannot represent and does not round-trip.

## Interoperability parity

Any "decodes identically to tool X" claim refers to a named, published corpus
with a stated coverage boundary — never to general equivalence. The corpus
and its boundary ship next to the claim. For FlightZen's own surfaces that
corpus is `fixtures/parity/` (see `fixtures/parity/README.md`), checked by
`tests/parity.rs`.

## No network calls

**Claim.** The `flightzen` binary performs no network calls.

**Evidence.** `ci/check-no-network.sh` proves the binary contains no
socket/HTTP/TLS code paths and no networking crates in its dependency tree;
it runs in the CI `zero-deps` job.

**Boundary.** The claim covers the binaries. The browser playground runs
entirely client-side — nothing leaves the page — but it is served as static
assets like any web page.

## Dependencies

**Claim.** `flightzen-core` has zero third-party dependencies (CI enforces it).

**Boundary.** The CLI links `calamine` for XLSX import; building with
`--no-default-features` removes it and the XLSX feature.

## Dictionary signatures

**Claim.** A `[signature]` table embeds an Ed25519 signature over the
dictionary's canonical form; every dictionary-reading command refuses a
signed file that fails verification, and `lint` reports it as FZ022.

**Evidence.** `sig.rs` implements Ed25519 (RFC 8032) and SHA-512 in-crate
— checked against the RFC's test vectors — and `sig::tests` cover the
round-trip, tamper detection and `fmt`-survival. Signing covers the
canonical semantics only: comments and whitespace are not signed.

**Boundary.** This is integrity, not key distribution. The `signer` key
self-describes the signature; trusting it means knowing the key out of
band. Nothing here is a substitute for transport security, and the
implementation is ours — review it like any hand-rolled cryptographic
code. `keygen` needs `/dev/urandom` (Unix); other platforms can write
any 32 random bytes as hex to the key file.

## Units

**Claim.** Units are machine-checked types on generated interfaces, not
comments: `gen` emits a distinct C struct and Python `float` subclass per
declared `unit` (keyed on the literal string — `mV` and `V` differ), and
`lint` checks dimensions over a closed SI-anchored vocabulary (FZ021,
warning-level).

**Evidence.** `tests/codegen.rs::units_are_types_in_generated_code`
asserts the emitted types and that `mV`/`V` are not interchangeable; the
parity corpus and KZ-SIM-1 decode bit-identically through them;
`tests/c_subset.rs` compiles every parity header under the strict flag
set.

**Boundary.** Approved phrasing: *"units as machine-checked types, not
comments — the class of failure Mars Climate Orbiter made famous, made
structurally impossible between FlightZen-generated interfaces."* Three
limits, all deliberate. The typed surface is the *decode* direction —
`encode` takes raw integers, which are dimensionless by definition.
Static checkers and `isinstance` distinguish the Python classes, but a
`float` subclass is still a `float` at runtime — the C struct is the
strong form. And never claim FlightZen "would have caught MCO": that was
an inter-system process failure, and typed units only protect interfaces
where both sides use them.

## Flight qualification

FlightZen — including generated C — is **not** qualified flight software and
not a qualified mission-operations tool. The generated header does stay
inside a documented, machine-checked C99 subset (`docs/misra.md`: no
allocation, `goto`, unions, function pointers, recursion or mutable
globals; bounded loops; defined saturation instead of signed overflow),
and that may be claimed — as a *subset with stated checks*, never as
MISRA compliance. No claim of MISRA certification, WCET bounds or flight
heritage may be made until the corresponding evidence exists in this
repository. Approved phrasing: *"the generated C follows a documented,
CI-checked safety subset — it is not MISRA-certified, and FlightZen is
not a qualified tool; treat it as unqualified."*

## Heritage and testing numbers

Counts such as "millions of fuzz runs" cite the corpus state at release time.
Update them honestly; never round them into marketing.

## Correcting a claim

If you find a statement outside these boundaries, open an issue. Security
claims follow [SECURITY.md](../SECURITY.md).
