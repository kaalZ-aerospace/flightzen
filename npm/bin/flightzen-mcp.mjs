#!/usr/bin/env node
// flightzen-mcp — MCP (Model Context Protocol) server over stdio.
// Exposes the dictionary tooling to agent hosts as tools: lint, decode,
// explain, diff, fmt and gen — all backed by the same WASM core as the
// flightzen CLI. Add to a host with:
//
//   { "mcpServers": { "flightzen": {
//       "command": "npx", "args": ["-y", "-p", "flightzen", "flightzen-mcp"] } } }
//
// Protocol: newline-delimited JSON-RPC 2.0 (MCP stdio transport). Nothing
// but JSON-RPC messages may go to stdout — diagnostics go to stderr.

import readline from "node:readline";
import { init } from "../index.mjs";

const PROTOCOL_VERSIONS = ["2025-06-18", "2025-03-26", "2024-11-05"];

const STRING = (description) => ({ type: "string", description });
const HEX = STRING("Hex bytes (whitespace-tolerant, e.g. \"18 c8 c0 00 ...\")");
const DICT = STRING("The .flightzen dictionary text (TOML)");

const TOOLS = [
  {
    name: "lint",
    description:
      "Lint a FlightZen spacecraft packet dictionary. Returns mission info, packet/parameter/command counts and diagnostics [{code, severity, path, message}].",
    inputSchema: {
      type: "object",
      properties: { dictionary: DICT },
      required: ["dictionary"],
      additionalProperties: false,
    },
  },
  {
    name: "decode",
    description:
      "Decode hex telemetry/telecommand bytes against a FlightZen dictionary. mode \"packets\" decodes CCSDS space packets (default); \"frames\" decodes TM/AOS/TC/USLP transfer frames when the dictionary declares a [mission] *_frame layout. Returns one event object per decoded item.",
    inputSchema: {
      type: "object",
      properties: {
        dictionary: DICT,
        data: HEX,
        mode: { type: "string", enum: ["packets", "frames"], default: "packets" },
      },
      required: ["dictionary", "data"],
      additionalProperties: false,
    },
  },
  {
    name: "explain",
    description:
      "Bit-by-bit breakdown of hex bytes — every field, offset and value — optionally annotated with a dictionary. mode \"auto\" (default) tries frames then packets.",
    inputSchema: {
      type: "object",
      properties: {
        data: HEX,
        dictionary: { ...DICT, description: "Optional .flightzen dictionary text" },
        mode: { type: "string", enum: ["auto", "packets", "frames"], default: "auto" },
      },
      required: ["data"],
      additionalProperties: false,
    },
  },
  {
    name: "diff",
    description:
      "Semantic diff of two dictionary versions. Returns change class (NONE/MINOR/MAJOR), the required semantic-version bump, whether the declared bump satisfies it, and a per-change list.",
    inputSchema: {
      type: "object",
      properties: {
        old_dictionary: DICT,
        new_dictionary: DICT,
      },
      required: ["old_dictionary", "new_dictionary"],
      additionalProperties: false,
    },
  },
  {
    name: "fmt",
    description: "Format a dictionary into canonical .flightzen text.",
    inputSchema: {
      type: "object",
      properties: { dictionary: DICT },
      required: ["dictionary"],
      additionalProperties: false,
    },
  },
  {
    name: "gen",
    description:
      "Generate code from a dictionary: a C decoder struct + accessors (\"c\"), a Python decoder module (\"python\"), or an XTCE sheet (\"xtce\"/\"xtce13\"). Refuses dictionaries with lint errors.",
    inputSchema: {
      type: "object",
      properties: {
        dictionary: DICT,
        target: { type: "string", enum: ["c", "python", "xtce", "xtce13"], default: "c" },
      },
      required: ["dictionary"],
      additionalProperties: false,
    },
  },
];

const fz = await init();
const version = fz.version().flightzen;

function send(message) {
  process.stdout.write(JSON.stringify(message) + "\n");
}

function callTool(name, args = {}) {
  const result = (() => {
    switch (name) {
      case "lint":
        return fz.lint(args.dictionary ?? "");
      case "decode":
        return fz.decode(args.data ?? "", args.dictionary ?? "", args.mode ?? "packets");
      case "explain":
        return fz.explain(args.data ?? "", args.dictionary ?? "", args.mode ?? "auto");
      case "diff":
        return fz.diff(args.old_dictionary ?? "", args.new_dictionary ?? "");
      case "fmt":
        return fz.fmt(args.dictionary ?? "");
      case "gen":
        return fz.gen(args.dictionary ?? "", args.target ?? "c");
      default:
        return { ok: false, stage: "mcp", error: `unknown tool \`${name}\`` };
    }
  })();
  if (result.ok) {
    return { content: [{ type: "text", text: JSON.stringify(result) }], structuredContent: result };
  }
  return {
    isError: true,
    content: [{ type: "text", text: `${result.stage}: ${result.error}` }],
  };
}

function handle(msg) {
  if (msg === null || typeof msg !== "object" || msg.jsonrpc !== "2.0") {
    return { id: null, error: { code: -32600, message: "invalid JSON-RPC request" } };
  }
  const { id, method, params } = msg;

  // Notifications (no id) get no response.
  if (id === undefined) {
    if (method === "exit") process.exit(0);
    return undefined;
  }

  switch (method) {
    case "initialize":
      return {
        id,
        result: {
          protocolVersion: PROTOCOL_VERSIONS.includes(params?.protocolVersion)
            ? params.protocolVersion
            : PROTOCOL_VERSIONS[0],
          capabilities: { tools: { listChanged: false } },
          serverInfo: { name: "flightzen-mcp", version },
        },
      };
    case "ping":
      return { id, result: {} };
    case "shutdown":
      return { id, result: null };
    case "tools/list":
      return { id, result: { tools: TOOLS } };
    case "tools/call":
      if (!TOOLS.some((t) => t.name === params?.name)) {
        return { id, error: { code: -32602, message: `unknown tool \`${params?.name}\`` } };
      }
      try {
        return { id, result: callTool(params.name, params.arguments) };
      } catch (e) {
        return {
          id,
          result: { isError: true, content: [{ type: "text", text: String(e.message ?? e) }] },
        };
      }
    case "resources/list":
      return { id, result: { resources: [] } };
    case "prompts/list":
      return { id, result: { prompts: [] } };
    default:
      return { id, error: { code: -32601, message: `method not found: ${method}` } };
  }
}

const rl = readline.createInterface({ input: process.stdin, terminal: false });
rl.on("line", (line) => {
  if (!line.trim()) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    send({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "parse error" } });
    return;
  }
  const response = handle(msg);
  if (response !== undefined) send({ jsonrpc: "2.0", ...response });
});
rl.on("close", () => process.exit(0));
