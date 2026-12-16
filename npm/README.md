# flightzen (npm)

Spacecraft packet dictionaries as code — lint, decode, diff, explain and
generate CCSDS packets from JavaScript. This package ships the same
`no_std` Rust core as the `flightzen` CLI, compiled to WebAssembly: **no
native addon, no downloads, no dependencies**. Works in Node ≥ 18 and in
browsers.

```sh
npm install flightzen
```

```js
import { init } from "flightzen";
const fz = await init();

fz.lint(dictionaryText);                       // {ok, mission, diagnostics: []}
fz.decode(hexText, dictionaryText).events;     // decoded packets (JSON objects)
fz.decode(hex, dict, "frames");                // through [mission] *_frame
fz.explain(hexText, dictionaryText);           // bit-by-bit breakdown
fz.diff(oldDict, newDict).diff.required_bump;  // semver classification
fz.fmt(dictionaryText);                        // canonical text
fz.gen(dictionaryText, "python");              // "c" | "python" | "xtce" | "xtce13"
```

Every call returns `{ ok: true, ... }` or
`{ ok: false, stage, error }` — never throws for bad input.

## CLI

`npx flightzen` runs the same engine over files:

```sh
npx flightzen lint mission.flightzen
npx flightzen decode --dict mission.flightzen capture.hex
npx flightzen diff mission-v1.flightzen mission-v2.flightzen
```

For the full native CLI (frames simulation, `verify`, `book`, `import`,
`sign`, CSV output) install the platform binary from the
[releases page](https://github.com/kaalZ-aerospace/flightzen/releases).

## MCP server

`flightzen-mcp` exposes the same tools to MCP hosts (Claude, Windsurf,
Cursor, ...) over stdio — no dependencies, no network:

```json
{ "mcpServers": { "flightzen": {
    "command": "npx", "args": ["-y", "-p", "flightzen", "flightzen-mcp"] } } }
```

Tools: `lint`, `decode` (packets or transfer frames), `explain`, `diff`,
`fmt`, `gen`. Dictionaries and data are passed as text/hex strings, so it
works anywhere the agent can read files.

## Notes

- Event objects are exactly the `flightzen decode --format jsonl` shape —
  the same parser works for both.
- `diff.pass` is `false` when the declared version bump under-covers the
  semantic changes (the CI gate condition).
- Source: <https://github.com/kaalZ-aerospace/flightzen> — the WASM build is
  `wasm/`; this package is `npm/`.
