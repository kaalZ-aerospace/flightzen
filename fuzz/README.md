# Fuzzing

cargo-fuzz targets for FlightZen's parsers. Invariant: **no input may panic**.

| Target | Input |
| :--- | :--- |
| `decode_packets` | Raw bytes as a space packet stream, decoded against KZ-SIM-1 |
| `decode_frames` | Raw bytes as ASM/TM frames (KZ-SIM-1 layout and fuzzer-chosen layouts) |
| `parse_dictionary` | Text as a `.flightzen` dictionary; loaded dictionaries must round-trip |

```bash
cargo install cargo-fuzz          # needs a nightly toolchain
cargo +nightly fuzz run decode_packets
cargo +nightly fuzz run decode_frames -- -max_total_time=300
```

`corpus/` holds the seed corpus (built from `fixtures/`). It is published with the repo; add minimised inputs for any crash you fix.
