# MCP server

`flightzen-mcp` is an [MCP](https://modelcontextprotocol.io) server that
gives agent hosts (Claude Code/Desktop, Windsurf, Cursor, …) direct access
to the dictionary tooling over stdio. It ships inside the `flightzen` npm
package — the WASM build of `flightzen-core`, so **no dependencies and no
network access** are involved.

## Setup

Point your host at it:

```json
{ "mcpServers": { "flightzen": {
    "command": "npx", "args": ["-y", "-p", "flightzen", "flightzen-mcp"] } } }
```

Or from a checkout (no install):

```json
{ "mcpServers": { "flightzen": {
    "command": "node",
    "args": ["/path/to/flightzen/npm/bin/flightzen-mcp.mjs"] } } }
```

## Tools

| Tool      | What it does |
| --------- | ------------ |
| `lint`    | Lint a dictionary; returns diagnostics `{code, severity, path, message}`. |
| `decode`  | Decode hex bytes — CCSDS packets, or TM/AOS/TC/USLP frames when the dictionary declares `[mission] *_frame`. |
| `explain` | Bit-by-bit field breakdown of hex bytes, optionally annotated with a dictionary. |
| `diff`    | Semantic diff of two dictionary versions; reports the required semver bump and whether the declared one satisfies it. |
| `fmt`     | Canonical formatting. |
| `gen`     | Generate a decoder: `c`, `python`, `xtce` or `xtce13`. |

Every tool takes the dictionary as text and data as hex — the server
never touches the filesystem, so it works under any sandbox the host
applies. Results come back as JSON (`structuredContent`) plus a text
copy, and failures surface as tool errors (`isError`), not crashes.

Typical agent flows this enables: "is this capture valid for the current
dictionary?", "what breaks if I move this field?", "diff the dictionary
on main against this branch and tell me the version bump I need".

## Protocol

Newline-delimited JSON-RPC 2.0 on stdio (the MCP stdio transport).
Speaks protocol versions `2024-11-05`, `2025-03-26` and `2025-06-18`;
an `initialize` request for anything newer negotiates down. Tools-only —
no resources or prompts.
