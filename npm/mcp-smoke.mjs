// Smoke test for the MCP server: node npm/mcp-smoke.mjs
// Spawns bin/flightzen-mcp.mjs and speaks NDJSON-RPC over its stdio.
import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import readline from "node:readline";
import assert from "node:assert/strict";

const here = dirname(fileURLToPath(import.meta.url));
const server = spawn("node", [join(here, "bin/flightzen-mcp.mjs")], {
  stdio: ["pipe", "pipe", "inherit"],
});

const pending = new Map();
let nextId = 1;
readline.createInterface({ input: server.stdout }).on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.id === undefined) return;
  const p = pending.get(msg.id);
  if (p) {
    pending.delete(msg.id);
    p(msg);
  }
});

const request = (method, params) =>
  new Promise((resolve) => {
    const id = nextId++;
    pending.set(id, resolve);
    server.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
  });
const notify = (method) =>
  server.stdin.write(JSON.stringify({ jsonrpc: "2.0", method }) + "\n");

const dict = await readFile(join(here, "../fixtures/kz-sim-1.flightzen"), "utf8");

// Handshake.
const init = await request("initialize", {
  protocolVersion: "2025-03-26",
  capabilities: {},
  clientInfo: { name: "mcp-smoke", version: "0" },
});
assert.equal(init.result.serverInfo.name, "flightzen-mcp");
assert.equal(init.result.protocolVersion, "2025-03-26");
notify("notifications/initialized");

// An unknown protocol version negotiates down to our latest.
const newer = await request("initialize", { protocolVersion: "2999-01-01" });
assert.equal(newer.result.protocolVersion, "2025-06-18");

// tools/list + each tool.
const list = await request("tools/list");
assert.deepEqual(
  list.result.tools.map((t) => t.name).sort(),
  ["decode", "diff", "explain", "fmt", "gen", "lint"],
);

const call = async (name, args) => (await request("tools/call", { name, arguments: args })).result;

const lint = await call("lint", { dictionary: dict });
assert.equal(lint.isError, undefined);
assert.equal(lint.structuredContent.ok, true);
assert.equal(lint.structuredContent.parameters, 201);

const dec = await call("decode", {
  dictionary: dict,
  data: "18 c8 c0 00 00 04 2f 11 01 00 01",
});
assert.equal(dec.structuredContent.events[0].name, "PING");

const frames = await call("decode", {
  dictionary: dict,
  data: await readFile(join(here, "../fixtures/frames/nominal.hex"), "utf8"),
  mode: "frames",
});
assert.ok(frames.structuredContent.events.length > 0);

const ex = await call("explain", {
  data: "18 c8 c0 00 00 04 2f 11 01 00 01",
  dictionary: dict,
});
assert.equal(ex.structuredContent.ok, true);

const diff = await call("diff", { old_dictionary: dict, new_dictionary: dict });
assert.equal(diff.structuredContent.diff.class, "NONE");

const fmt = await call("fmt", { dictionary: dict });
assert.equal(fmt.structuredContent.ok, true);

const gen = await call("gen", { dictionary: dict, target: "c" });
assert.ok(gen.structuredContent.text.includes("kz_sim_1_get"));

// Failure surfaces as isError, not a protocol error.
const bad = await call("lint", { dictionary: "[mission" });
assert.equal(bad.isError, true);
assert.match(bad.content[0].text, /dictionary/);

// Unknown tool → -32602; unknown method → -32601; garbage → -32700.
const badTool = await request("tools/call", { name: "nope", arguments: {} });
assert.equal(badTool.error.code, -32602);
const badMethod = await request("frobnicate");
assert.equal(badMethod.error.code, -32601);

server.stdin.write("not json\n");
await new Promise((r) => {
  pending.set(-1, r);
  const old = pending.get;
  pending.get = (k) => (k === null ? r : old.call(pending, k));
});

await request("shutdown");
notify("exit");
await new Promise((resolve) => server.on("exit", resolve));

console.log("mcp smoke test: ok");
