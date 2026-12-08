# Fixtures

Everything here is **synthetic**. KZ-SIM-1 is a made-up 6U Earth-observation cubesat; it describes no real spacecraft, ICD or vendor product. Do not add real ICDs or captures.

| Path | What |
| :--- | :--- |
| `kz-sim-1.flightzen` | Reference mission dictionary: 8 packets, 201 parameters, 30 commands. Lints clean. |
| `packets/nominal.hex` | One of each TM packet, two cycles (16 packets) |
| `packets/nominal.expected.tsv` | Every expected decoded value: raw, engineering (bit-exact), state, limit |
| `packets/faults.hex` / `.expected.tsv` | `CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH`, `UNKNOWN_PACKET` |
| `packets/commands.hex` / `.expected.tsv` | Five telecommands with PUS-C TC headers |
| `frames/nominal.hex` | The nominal TM stream in ASM + 256-octet TM frames (OCF + FECF) |
| `frames/faults.hex` / `.expected.tsv` | A frame with a bad FECF and a dropped frame (VC count gap) |
| `icd/sample-icd.csv` / `.xlsx` | A small spreadsheet ICD for `flightzen import` |
| `xtce/kz-sim-1-eps.xml` | KZ-SIM-1's EPS housekeeping packet and one command in XTCE 1.2, written by hand. Decoding `packets/nominal.hex` with the imported dictionary must match the reference values |
| `tools/gen_fixtures.py` | Independent Python encoder that writes the golden hex and expected values |
| `tools/make_sample_xlsx.py` | Builds `sample-icd.xlsx` from the CSV (stdlib only) |

## Hex format

Hex digit pairs; whitespace, `:` and `_` are ignored; `#` starts a comment. Each packet or frame is preceded by a comment line naming it.

## Regenerating

The golden files come from a second implementation (Python, standard library only) so the Rust decoder is checked against something it did not produce. After changing `kz-sim-1.flightzen`:

```bash
python3 fixtures/tools/gen_fixtures.py
cargo test --workspace
```

Review the diff of the generated files before committing.
