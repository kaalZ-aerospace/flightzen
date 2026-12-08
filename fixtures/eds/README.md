# EDS fixtures

| Path | What |
| :--- | :--- |
| `cfe/cfe_es.xml`, `cfe/cfe_time.xml`, `cfe/base_types.xml`, `cfe/cfe_resourceid.xml` | NASA cFE Electronic Data Sheets (CCSDS 876.0): Executive Services, Time Services, base types, resource IDs |
| `cfe/config.xml`, `cfe/cfe-topicids.xml` | cFE sample mission configuration (`DesignParameters`): the defines and topic IDs the data sheets refer to |
| `kz-mini.xml` | A small hand-written EDS for edge cases (little-endian, padding, arrays, aliases, enums, floats). Synthetic |

## Source and licence

The files in `cfe/` are unmodified copies from [nasa/cFE](https://github.com/nasa/cFE) at commit `0c0f521ddf63cbc8177142c624e7b18b38590777`:

| File | Path in nasa/cFE |
| :--- | :--- |
| `cfe_es.xml` | `modules/es/eds/cfe_es.xml` |
| `cfe_time.xml` | `modules/time/eds/cfe_time.xml` |
| `base_types.xml` | `modules/core_api/eds/base_types.xml` |
| `cfe_resourceid.xml` | `modules/resourceid/eds/cfe_resourceid.xml` |
| `config.xml` | `cmake/sample_defs/eds/config.xml` |
| `cfe-topicids.xml` | `cmake/sample_defs/eds/cfe-topicids.xml` |

They are Copyright (c) 2023 United States Government as represented by the Administrator of the National Aeronautics and Space Administration, and are licensed under the Apache License, Version 2.0 (see [`cfe/LICENSE`](cfe/LICENSE)). They are used here only as test data. Their use does not imply any endorsement by NASA.
