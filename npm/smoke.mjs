// Smoke test for the npm package: node npm/smoke.mjs [dist-dir]
// Expects flightzen.wasm next to index.mjs (copied there by the pack step
// or scripts/build-npm.sh).
import { readFile } from "node:fs/promises";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { init } from "./index.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const fz = await init();

const v = fz.version();
assert.ok(v.flightzen && v.model === "0", JSON.stringify(v));

const root = join(here, "..");
const dict = await readFile(join(root, "fixtures/kz-sim-1.flightzen"), "utf8");

// lint: clean reference dictionary.
const lint = fz.lint(dict);
assert.equal(lint.ok, true);
assert.equal(lint.parameters, 201);
assert.deepEqual(lint.diagnostics, []);
assert.equal(fz.lint("[mission").ok, false);

// decode: the PING telecommand and a TM packet.
const ping = fz.decode("18 c8 c0 00 00 04 2f 11 01 00 01", dict);
assert.equal(ping.ok, true);
assert.equal(ping.events.length, 1);
assert.equal(ping.events[0].name, "PING");
assert.equal(ping.events[0].type, "TC");
const nominal = fz.decode(
  await readFile(join(root, "fixtures/packets/nominal.hex"), "utf8"),
  dict,
);
assert.equal(nominal.ok, true);
assert.ok(nominal.events.length > 0);
assert.ok(nominal.events.every((e) => !e.anomalies || e.anomalies.length === 0));
assert.equal(fz.decode("zz", dict).stage, "hex");

// frames decode on the TM-frame fixture.
const frames = fz.decode(
  await readFile(join(root, "fixtures/frames/nominal.hex"), "utf8"),
  dict,
  "frames",
);
assert.equal(frames.ok, true);
assert.ok(frames.events.some((e) => e.type === "frame" || e.name));

// explain matches the playground's usage.
const ex = fz.explain("18 c8 c0 00 00 04 2f 11 01 00 01", dict);
assert.equal(ex.ok, true);
assert.match(ex.explanation.sections[0].title, /PING/);

// diff: same dict twice is a no-op; a version bump alone is NONE/MINOR.
const same = fz.diff(dict, dict);
assert.equal(same.ok, true);
assert.equal(same.diff.class, "NONE");
assert.equal(same.diff.pass, true);
const bumped = fz.diff(dict, dict.replace('version = "1.0.0"', 'version = "1.1.0"'));
assert.equal(bumped.ok, true);
assert.equal(bumped.diff.required_bump, "no bump");

// fmt emits canonical text that parses again.
const fmted = fz.fmt(dict);
assert.equal(fmted.ok, true);
assert.equal(fz.lint(fmted.text).ok, true);

// gen: every target, plus the lint gate.
for (const t of ["c", "python", "xtce", "xtce13"]) {
  const g = fz.gen(dict, t);
  assert.equal(g.ok, true, t);
  assert.ok(g.text.length > 100, t);
}
assert.equal(fz.gen("[mission").ok, false);
const broken = dict + "\n[[packet]]\nname=\"B\"\napid=0x7ff\n  [[packet.field]]\n  name=\"x\"\n  offset_bits=0\n  type=\"u8[4]\"\n  length=\"missing\"\n";
assert.equal(fz.gen(broken, "c").stage, "lint");

// The C output is what the native CLI emits — spot-check the helper name.
assert.ok(fz.gen(dict, "c").text.includes("kz_sim_1_get"));

console.log("npm smoke test: ok");
