# F Prime fixtures

| Path | What |
| :--- | :--- |
| `kz-mini.json` | A small hand-written F Prime v4-style JSON dictionary for edge cases (packet sets, events, commands, structs with member arrays, enums, bools, strings, large arrays, limits). Synthetic |
| `fpp/FirstTopTopologyDictionary.json` | A reference JSON dictionary from the FPP compiler's own test suite (`fpp-to-dict`): two telemetry packets, 17 commands, 6 events, structs, arrays, enums and aliases |

## Source and licence

`fpp/FirstTopTopologyDictionary.json` is an unmodified copy of `compiler/tools/fpp-to-dict/test/top/FirstTopTopologyDictionary.ref.json` from [nasa/fpp](https://github.com/nasa/fpp) at commit `3dc48312f81b4b284530cb575aa8292b6d4b6fc8`.

It is Copyright (c) 2020 California Institute of Technology ("Caltech"), U.S. Government sponsorship acknowledged, and is licensed under the Apache License, Version 2.0 (see [`fpp/LICENSE`](fpp/LICENSE) and [`fpp/NOTICE`](fpp/NOTICE)). It is used here only as test data. Its use does not imply any endorsement by Caltech, JPL or NASA.
