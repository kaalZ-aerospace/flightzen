# Heritage

FlightZen itself has never flown — it is a ground-side tool, and the
charter keeps it that way. What *has* flown is everything it reads and
writes. This page records that lineage, with sources, so the provenance
claims in [`dictionaries/`](../dictionaries/) are checkable.

## Flight-proven formats FlightZen handles today

### core Flight Executive (cFE) / core Flight System (cFS) — EDS import

NASA GSFC's reusable flight software architecture. The cFE first flew on
the Lunar Reconnaissance Orbiter (2009) and the cFS application suite on
GPM (2014); GSFC's engineering directorate counts **40+ missions**
including the Roman Space Telescope. The lineage runs through XTE, TRMM,
MAP, SWAS, WIRE, TRACE and SAMPEX heritage. Flown also on MMS, RBSP,
LADEE, Solar Probe Plus (Parker Solar Probe), JWST ISIM, and the Dellingr
6U CubeSat.

- Sources: [GSFC ETD — core Flight System](https://etd.gsfc.nasa.gov/capabilities/core-flight-system/),
  [coreflightsystem.net — cFS history](https://www.coreflightsystem.net/),
  [Cudmore, FSW'11 workshop](https://flightsoftware.jhuapl.edu/files/2011/FSW11_Cudmore.pdf).
- In FlightZen: `flightzen import --format eds` reads cFE EDS sheets
  (`fixtures/eds/cfe/`); [`dictionaries/cfe.flightzen`](../dictionaries/cfe.flightzen)
  is the imported ES + TIME housekeeping set.

### F Prime (FPP) — dictionary import

JPL's open-source flight software framework — **flown on the Ingenuity
Mars Helicopter** (2021, first powered flight on another planet) and on
ISS-RapidScat (2014), ASTERIA (2017), Lunar Flashlight (2022) and NEA
Scout (2022).

- Sources: [fprime.jpl.nasa.gov — projects](https://fprime.jpl.nasa.gov/overview/projects/),
  [JPL — Ingenuity's open-source software](https://www.jpl.nasa.gov/news/meet-the-open-source-software-powering-nasas-ingenuity-mars-helicopter/).
- In FlightZen: `flightzen import --format fprime` reads FPP topology
  dictionaries; [`dictionaries/fprime-ref.flightzen`](../dictionaries/fprime-ref.flightzen)
  is the FPP reference deployment (`Ref` example, 8 packets / 17 commands).

### CCSDS space data link protocols — native

TM (132.0-B), AOS (732.0-B), TC (232.0-B) and USLP (732.1-B) are the
link-layer standards flown by every CCSDS member agency mission.
`decode`/`explain`/`sim`/`verify` cover all four. Verified against the
reference implementations in Yamcs and CCSDSPy where layouts are
ambiguous (per `docs/` protocol notes and the agreement harness).

### PUS-C — native secondary headers

ECSS's Packet Utilisation Standard (E-ST-70-41C), the service layer on
ESA and most European missions. `[mission] pus = "tm_v2"|"tc_v2"` models
the 7-octet + time-code secondary headers; `service`/`subservice`/`id`
key packets. [`dictionaries/pus-services.flightzen`](../dictionaries/pus-services.flightzen)
is a services skeleton (S1, S3, S8, S17).

### XTCE — export

The ground-systems dictionary standard (XTCE 1.2/1.3) — `gen --target
xtce` produces sheets importable into Yamcs and similar systems, so a
FlightZen dictionary can drive the same ground software real missions
use.

## What this does not claim

- No claim that FlightZen decoded or verified actual mission captures —
  public CCSDS captures are rare; the agreement harness instead
  cross-checks the decoder against reference implementations on
  generated traffic.
- No claim that the curated dictionaries are *flight* dictionaries —
  they are the public reference/EDS sheets those frameworks ship.
  Provenance and licence text live in each file's header and in
  [`dictionaries/README.md`](../dictionaries/README.md).
