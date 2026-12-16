# Curated dictionaries

Ready-to-use FlightZen dictionaries for public, licensed spacecraft data
models. Copy one, set your mission's `[mission]` fields (APIDs, spacecraft
ID, time code), and lint/diff/decode from there.

| File | Source | Licence |
| :--- | :--- | :--- |
| [`cfe.flightzen`](cfe.flightzen) | NASA cFE EDS data sheets (`cfe_es`, `cfe_time`), imported from `fixtures/eds/cfe/` | Apache-2.0 (fixture `LICENSE`) |
| [`fprime-ref.flightzen`](fprime-ref.flightzen) | FPP test-suite reference `FirstTopTopologyDictionary.json`, imported from `fixtures/fprime/fpp/` | Apache-2.0 (fixture `LICENSE`/`NOTICE`) |
| [`pus-services.flightzen`](pus-services.flightzen) | PUS-C service skeleton (ECSS-E-ST-70-41C), written by hand | CC0 |

## What "curated" means here

- **Provenance is in the file header.** Imported files name their upstream
  source, licence and revision. Hand-written files name the standard they
  follow.
- **Faithful to the source, including its gaps.** The cFE dictionary has no
  telecommands (cFE keys commands on the primary-header function code, which
  the model does not expose). The F Prime dictionary drops members after a
  string — an FPP string's wire size is its character count, so later
  members have no fixed offset — and keeps one `FZ006` warning the source
  carries (a limited channel with no unit). Import notes are preserved as
  header comments.
- **Skeletons are marked.** `pus-services.flightzen` models the *shape* of
  standard PUS services; APIDs are placeholders and service source data is
  reduced to what the v0 model expresses.

## Regenerating the imports

```sh
flightzen import \
  fixtures/eds/cfe/cfe_es.xml fixtures/eds/cfe/cfe_time.xml \
  fixtures/eds/cfe/base_types.xml fixtures/eds/cfe/cfe_resourceid.xml \
  fixtures/eds/cfe/cfe-topicids.xml fixtures/eds/cfe/config.xml

flightzen import fixtures/fprime/fpp/FirstTopTopologyDictionary.json
```

CI lints every `dictionaries/*.flightzen` file (`lint` in
`crates/flightzen-core/tests/dictionaries.rs`).

The flight heritage behind these formats — cFE/cFS missions, F Prime on
Ingenuity, the CCSDS/PUS lineage — is recorded in
[docs/heritage.md](../docs/heritage.md).
