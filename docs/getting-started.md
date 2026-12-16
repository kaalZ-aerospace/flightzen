# Getting started

From zero to decoding packets in about five minutes. If anything on this
page does not work for you, that is a bug in our docs — tell us (see
[Feedback](#feedback) at the end).

## 1. Install `flightzen`

Pick one:

```bash
# prebuilt binary — no Rust toolchain needed
curl -LO https://github.com/kaalZ-aerospace/flightzen/releases/latest/download/flightzen-x86_64-unknown-linux-musl.tar.gz
tar -xzf flightzen-x86_64-unknown-linux-musl.tar.gz
sudo mv flightzen /usr/local/bin/

# or a package manager
brew tap kaalz-aerospace/tap && brew trust kaalz-aerospace/tap && brew install flightzen   # macOS / Linux
scoop bucket add kaalz https://github.com/kaalZ-aerospace/scoop-bucket && scoop install flightzen   # Windows

# or from Python / Docker
pip install flightzen                                            # Python package
docker run --rm ghcr.io/kaalz-aerospace/flightzen --version      # static image

# or from crates.io / source (Rust 1.89+)
cargo install flightzen
cargo install --path crates/flightzen
```

Optional but nice — shell completions and the man page (`man flightzen`; `docs/flightzen.1` ships in every archive):

```bash
flightzen completions bash > ~/.local/share/bash-completion/completions/flightzen
flightzen completions zsh  > "${fpath[1]}/_flightzen"
flightzen completions fish > ~/.config/fish/completions/flightzen.fish
```

Check it works:

```console
$ flightzen --version
flightzen 0.2.0
$ flightzen rules        # every lint code, one line each
FZ001  duplicate packet, command, field, argument or calibration name
FZ002  APID collision: two definitions decode the same packets
```

## 2. Try `explain` on any hex — no dictionary needed

Paste space-packet bytes; get every header bit back:

```console
$ flightzen explain 18c8c00000042f11010001
packet 0 @ octet 0 — primary header
          0-2  000                   version                       0
            3  1                     type                          TC (telecommand)
         5-15  000 1100 1000         APID                          0x0C8 = 200
        ...
```

Hex with whitespace or `#` comments is fine — paste captures straight from a
log. `--binary` reads raw bytes from a file or stdin.

## 3. Lint the reference dictionary

The repo ships `KZ-SIM-1`, a complete synthetic 6U cubesat dictionary:

```console
$ flightzen lint fixtures/kz-sim-1.flightzen
ok: KZ-SIM-1 v1.0.0: 8 packets, 201 parameters, 30 commands; 0 error(s), 0 warning(s)
```

`lint` catches the mistakes that usually reach orbit: overlapping bit
fields, APID collisions, impossible lengths, endianness slips, missing
units, non-monotonic calibrations, out-of-range limits.

## 4. Write your first dictionary

Starting from nothing? `flightzen init` writes a lint-clean starter —
a `[mission]` block plus optional packet/command stubs:

```console
$ flightzen init my-sat.flightzen --name MY-SAT --packet EPS_HK=0x064
wrote my-sat.flightzen: MY-SAT v0.1.0 — 1 packet(s), 0 command(s)
next: flightzen lint my-sat.flightzen
```

A `.flightzen` file is strict TOML. Minimal working example — save as
`my-sat.flightzen`:

```toml
[mission]
name = "MY-SAT"
version = "0.1.0"
endianness = "big"

[[packet]]
name = "EPS_HK"
apid = 0x064
secondary_header = "none"

  [[packet.field]]
  name = "batt_voltage"
  offset_bits = 0
  type = "u16"
  calibration = { kind = "poly", coeffs = [0.0, 0.001] }
  unit = "V"
  limits = { warn = [6.5, 8.4], alarm = [6.0, 9.0] }
```

The full grammar (packets, commands, calibrations, enums, limits, TM
frames) is in [dictionary-format.md](dictionary-format.md). Already have an
ICD? `flightzen import` reads spreadsheet ICDs (CSV/XLSX), XTCE 1.2, cFS
EDS, F Prime dictionaries and C header structs — see
[importing.md](importing.md).

```console
$ flightzen lint my-sat.flightzen
ok: MY-SAT v0.1.0: 1 packets, 1 parameters, 0 commands; 0 error(s), 0 warning(s)
```

## 5. Decode real bytes

`decode` turns hex into JSONL (one line per packet) or CSV:

```console
$ flightzen decode --dict fixtures/kz-sim-1.flightzen fixtures/packets/nominal.hex | head -1
{"offset":0,"apid":100,"name":"EPS_HK","type":"TM","seq":0,"seq_flags":3,"length":86,"service":3,"subservice":25,"onboard_tai_ns":2175376000000000000,"dictionary_version":"1.0.0","anomalies":[],"values":{"batt_voltage":{"raw":7210,"eng":7.21,"unit":"V","limit":"NOMINAL"}, ... }}
```

TM and AOS transfer frames (ASM-synced) work too: add `--frames`. Anomalies like
`CRC_FAIL`, `SEQ_GAP` and `LEN_MISMATCH` are flagged in place; add
`--fail-on-anomaly` to turn them into a non-zero exit code for scripts.

## 6. Keep it tidy: `fmt` and `diff`

```bash
flightzen fmt --check my-sat.flightzen    # canonical form? (comments survive)
flightzen fmt --write my-sat.flightzen
flightzen diff v1.flightzen v2.flightzen  # PATCH / MINOR / BREAKING, exit 1 on BREAKING
```

`diff` is the CI gate: it fails when a change breaks existing decoders or
when the `version` bump is too small for what changed.

## 7. Put it in CI

GitHub:

```yaml
- uses: actions/checkout@v4
  with: { fetch-depth: 0 }
- uses: kaalZ-aerospace/flightzen@v0.2.0
  with:
    dictionaries: dict/*.flightzen
```

GitLab and pre-commit are one file each — all three are in
[ci.md](ci.md). Findings annotate the exact dictionary line in the pull
request.

## 8. Need code, not a CLI?

```bash
flightzen gen my-sat.flightzen --target c       # C99 header, shifts+masks
flightzen gen my-sat.flightzen --target python  # stdlib-only module
flightzen gen my-sat.flightzen --target xtce    # XTCE 1.2 SpaceSystem
```

Generated decoders match `flightzen decode` bit for bit.

## 9. From Python

```python
import flightzen

flightzen.lint("my-sat.flightzen")                          # [] when clean
rows = flightzen.decode("my-sat.flightzen", hex_text)       # list of dicts
flightzen.diff("old.flightzen", "new.flightzen")["pass"]    # the CI verdict
flightzen.explain("18c8c00000042f11010001")                 # headers, no dict
```

`pip install flightzen` gives you the same core as the CLI — same JSON,
bit for bit (that's what the CI `pytest` job checks against the fixtures).

## 10. From Docker (air-gapped too)

```bash
docker run --rm ghcr.io/kaalz-aerospace/flightzen lint - < my-sat.flightzen
docker run --rm -v "$PWD:/w" ghcr.io/kaalz-aerospace/flightzen \
    decode --dict /w/my-sat.flightzen /w/packets.hex
```

The image is `FROM scratch` + the static musl binary — no shell, no libc,
no package manager. For networks with no registry access, each release also
carries a `-offline` archive per platform with the binary, docs and
fixtures inside. flightzen never makes network calls (CI-verified).

## Feedback

FlightZen is built in the open and shaped by the people who use it. Tell
us how it lands for you:

- [Open an issue](https://github.com/kaalZ-aerospace/flightzen/issues/new/choose)
  — bug, feature request, dictionary question, or the **Feedback** template
  for "here's how it went" notes.
- Email `team@theproduct.city` if that's easier.
- Say what you were trying to do, not just what broke — a sanitised
  dictionary or hex line helps us reproduce it (never post real ICDs,
  captures or export-controlled material; see CONTRIBUTING.md).
