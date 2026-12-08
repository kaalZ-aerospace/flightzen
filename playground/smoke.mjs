// Smoke test for the built playground: node playground/smoke.mjs <dist-dir>
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import assert from "node:assert/strict";
import { init } from "./flightzen.js";

const dist = process.argv[2] ?? "target/playground";
const fz = await init(await readFile(join(dist, "flightzen.wasm")));
const dict = await readFile(join(dist, "kz-sim-1.flightzen"), "utf8");

const v = fz.version();
assert.equal(v.model, "0");

const lint = fz.lint(dict);
assert.equal(lint.ok, true);
assert.equal(lint.parameters, 201);
assert.deepEqual(lint.diagnostics, []);

const ping = fz.explain("18 c8 c0 00 00 04 2f 11 01 00 01", dict);
assert.equal(ping.ok, true);
assert.match(ping.explanation.sections[0].title, /PING/);

for (const [file, mode, sections] of [
  ["examples/eps-hk.hex", "auto", 4],
  ["examples/frame.hex", "auto", 2],
]) {
  const r = fz.explain(await readFile(join(dist, file), "utf8"), dict, mode);
  assert.equal(r.ok, true, file);
  assert.ok(r.explanation.sections.length >= sections, file);
  assert.deepEqual(r.explanation.problems, [], file);
}
// For the CI parity check against the native CLI.
if (process.env.FZ_TEXT_OUT) {
  const { writeFile } = await import("node:fs/promises");
  const r = fz.explain(await readFile(join(dist, "examples/eps-hk.hex"), "utf8"), dict);
  await writeFile(process.env.FZ_TEXT_OUT, r.text + "\n"); // the CLI ends with a newline
}

const bad = fz.explain(await readFile(join(dist, "examples/crc-fail.hex"), "utf8"), dict);
assert.ok(bad.explanation.problems.some((p) => p.includes("CRC_FAIL")));
assert.equal(fz.explain("zz", dict).stage, "hex");

// Same text as the native CLI renders (determinism across targets).
console.log(ping.text.split("\n")[0]);
console.log("playground smoke test: ok");
