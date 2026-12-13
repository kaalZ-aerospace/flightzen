# flightzen

**Spacecraft packet dictionaries as code** — lint, decode, diff and explain
CCSDS space packets and TM frames from Python.

FlightZen keeps a mission's telemetry and telecommand definitions in a
`.flightzen` file (a strict TOML subset), checks them like code, and decodes
packet bytes against them. This package wraps the same `no_std` Rust core the
`flightzen` CLI and the browser playground use, so the results are identical.

## Install

```bash
pip install flightzen
```

Prebuilt abi3 wheels (one wheel per platform, all Python ≥3.9): Linux
x86_64/aarch64, macOS x86_64/arm64, Windows x86_64.

## Use

```python
import flightzen

# lint a dictionary — findings come back as plain dicts
findings = flightzen.lint("mission.flightzen")
assert findings == []          # ok: 0 findings

# decode packets / frames — hex text or raw bytes
rows = flightzen.decode("mission.flightzen", open("packets.hex").read())
rows[0]["values"]["batt_voltage"]      # {"raw": 7210, "eng": 7.21, "unit": "V", "limit": "NOMINAL"}

# diff two dictionaries — the same verdict the CI gate produces
report = flightzen.diff("old.flightzen", "new.flightzen")
report["pass"], report["class"]        # False, "BREAKING"

# explain a packet bit by bit
flightzen.explain("18c8c00000042f11010001")           # headers only
flightzen.explain("18c8c0...", dictionary="mission.flightzen")

# reuse a parsed dictionary across calls
d = flightzen.load("mission.flightzen")
flightzen.lint(d)
flightzen.decode(d, raw_bytes)
```

Everything returns plain `dict`s and `list`s — the same JSON the CLI's
`--format json` produces, so pipelines can move between the two.

See the [docs](https://github.com/kaalZ-aerospace/flightzen/tree/main/docs) for
the dictionary format, the 16 lint codes and the CI gates.

## No network calls

The package does file parsing and bit math only — it never opens a socket.
That makes it safe to run in air-gapped ground networks (there is also an
offline bundle on each GitHub release).
