#!/usr/bin/env node
// flightzen — the WASM-powered CLI shim. Usage mirrors the native CLI for
// the subset it covers:
//
//   flightzen lint <dict> [--deny-warnings]
//   flightzen decode --dict <dict> <input.hex|-> [--frames]
//   flightzen explain --dict <dict> [--input <file>|--frames] <hex...>
//   flightzen diff <old> <new>
//   flightzen fmt <dict>
//   flightzen gen <dict> --target c|python|xtce|xtce13
//   flightzen --version

import { readFile } from "node:fs/promises";
import { init } from "../index.mjs";

const die = (msg, code = 2) => {
  console.error(`flightzen: ${msg}`);
  process.exit(code);
};

const arg = (argv, flag) => {
  const i = argv.indexOf(flag);
  return i < 0 ? undefined : argv[i + 1];
};
const has = (argv, flag) => argv.includes(flag);
const positional = (argv, flags) =>
  argv.filter((a, i) => !a.startsWith("-") && !flags.includes(argv[i - 1]));

const text = async (f) =>
  f === "-" || f === undefined ? await readStdin() : await readFile(f, "utf8");

function readStdin() {
  return new Promise((resolve, reject) => {
    let s = "";
    process.stdin.setEncoding("utf8");
    process.stdin.on("data", (d) => (s += d));
    process.stdin.on("end", () => resolve(s));
    process.stdin.on("error", reject);
  });
}

const fz = await init();
const argv = process.argv.slice(2);
const cmd = argv[0];

const check = (r) => {
  if (!r.ok) die(`${r.stage}: ${r.error}`);
  return r;
};

try {
  switch (cmd) {
    case "lint": {
      const files = positional(argv.slice(1), []);
      if (!files.length) die("lint needs a dictionary file");
      let errors = 0;
      for (const f of files) {
        const r = check(fz.lint(await text(f)));
        for (const d of r.diagnostics) {
          console.log(`${d.severity}[${d.code}]: ${f}: ${d.path}: ${d.message}`);
        }
        errors += r.diagnostics.filter((d) => d.severity === "error").length;
        if (has(argv, "--deny-warnings")) errors += r.diagnostics.length;
      }
      process.exit(errors ? 1 : 0);
    }
    case "decode": {
      const dict = arg(argv, "--dict") ?? die("decode needs --dict <FILE>");
      const input = positional(argv.slice(1), ["--dict"])[0];
      const r = check(
        fz.decode(await text(input), await text(dict), has(argv, "--frames") ? "frames" : "packets"),
      );
      for (const e of r.events) console.log(JSON.stringify(e));
      break;
    }
    case "explain": {
      const dict = arg(argv, "--dict") ?? "";
      const input = arg(argv, "--input") ?? positional(argv.slice(1), ["--dict"])[0];
      const r = check(
        fz.explain(
          await text(input),
          dict ? await text(dict) : "",
          has(argv, "--frames") ? "frames" : "auto",
        ),
      );
      console.log(r.text);
      break;
    }
    case "diff": {
      const [old, nw] = positional(argv.slice(1), []);
      if (!old || !nw) die("diff needs two dictionary files");
      const r = check(fz.diff(await text(old), await text(nw)));
      console.log(JSON.stringify(r.diff, null, 2));
      process.exit(r.diff.pass ? 0 : 1);
    }
    case "fmt": {
      const f = positional(argv.slice(1), [])[0] ?? die("fmt needs a dictionary file");
      process.stdout.write(check(fz.fmt(await text(f))).text);
      break;
    }
    case "gen": {
      const f = positional(argv.slice(1), ["--target"])[0] ?? die("gen needs a dictionary file");
      const r = check(fz.gen(await text(f), arg(argv, "--target") ?? "c"));
      process.stdout.write(r.text);
      break;
    }
    case "--version":
    case "-V": {
      const v = fz.version();
      console.log(`flightzen ${v.flightzen} (model v${v.model}, wasm)`);
      break;
    }
    default:
      die(`unknown command \`${cmd}\` — lint, decode, explain, diff, fmt, gen, --version`);
  }
} catch (e) {
  die(e.message, 1);
}
