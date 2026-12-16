// FlightZen — spacecraft packet dictionaries as code, for Node and browsers.
//
//   import { init } from "flightzen";
//   const fz = await init();
//   fz.lint(dictionaryText);
//   fz.decode(hexText, dictionaryText).events;
//
// The API mirrors the Python package: dictionary text and hex go in, plain
// JSON objects come out. The implementation is the same no_std Rust core the
// `flightzen` CLI ships, compiled to WebAssembly — no native addon, no
// downloads, no dependencies.

const enc = new TextEncoder();
const dec = new TextDecoder();

const MODES = { auto: 0, packets: 1, frames: 2 };
const TARGETS = { c: 0, python: 1, xtce: 2, xtce13: 3 };

class FlightZen {
  constructor(exports) {
    this.x = exports;
  }

  #put(slot, text) {
    const bytes = enc.encode(text ?? "");
    const ptr = this.x.fz_input(slot, bytes.length);
    // Re-read memory.buffer after every call: it can grow and detach.
    new Uint8Array(this.x.memory.buffer, ptr, bytes.length).set(bytes);
  }

  #take(len) {
    const ptr = this.x.fz_output();
    return JSON.parse(dec.decode(new Uint8Array(this.x.memory.buffer, ptr, len)));
  }

  /** {"flightzen": <crate version>, "model": <model version>} */
  version() {
    return this.#take(this.x.fz_version());
  }

  /**
   * Lint a dictionary.
   * Returns { ok, mission, version, packets, parameters, commands,
   *           diagnostics: [{code, severity, path, message}] }
   * or { ok:false, stage, error }.
   */
  lint(dictionary) {
    this.#put(1, dictionary);
    return this.#take(this.x.fz_lint());
  }

  /**
   * Decode hex text (or raw bytes) against a dictionary.
   * mode: "packets" (default) or "frames" (reads [mission] *_frame).
   * Returns { ok, events: [one decoded event object per line] } or
   * { ok:false, stage, error }.
   */
  decode(data, dictionary, mode = "packets") {
    const hex = data instanceof Uint8Array ? bytesToHex(data) : data;
    this.#put(0, hex);
    this.#put(1, dictionary);
    const r = this.#take(this.x.fz_decode(MODES[mode] ?? 1));
    if (r.ok) {
      r.events = r.jsonl.split("\n").filter(Boolean).map(JSON.parse);
      delete r.jsonl;
    }
    return r;
  }

  /**
   * Bit-by-bit breakdown of hex text, optionally against a dictionary.
   * mode: "auto" | "packets" | "frames".
   */
  explain(hex, dictionary = "", mode = "auto") {
    this.#put(0, hex);
    this.#put(1, dictionary);
    return this.#take(this.x.fz_explain(MODES[mode] ?? 0));
  }

  /**
   * Semantic diff of two dictionaries. Returns
   * { ok, diff: {class, old_version, new_version, declared_bump,
   *   required_bump, version_ok, pass, changes: [{class, path, message}]} }
   * or { ok:false, stage, error }.
   */
  diff(oldDictionary, newDictionary) {
    this.#put(1, oldDictionary);
    this.#put(2, newDictionary);
    return this.#take(this.x.fz_diff());
  }

  /** Canonical fmt output. Returns { ok, text } or { ok:false, ... }. */
  fmt(dictionary) {
    this.#put(1, dictionary);
    return this.#take(this.x.fz_fmt());
  }

  /**
   * Generate code. target: "c" | "python" | "xtce" | "xtce13".
   * Returns { ok, target, text } or { ok:false, stage, error } — a dictionary
   * with lint errors is refused (stage "lint"), like `flightzen gen`.
   */
  gen(dictionary, target = "c") {
    this.#put(1, dictionary);
    return this.#take(this.x.fz_gen(TARGETS[target] ?? 255));
  }
}

function bytesToHex(bytes) {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Instantiate the module. `source`: a URL/string to fetch, module bytes
 * (ArrayBuffer/Uint8Array) — or omitted, to load the bundled flightzen.wasm
 * next to this file (works in Node and in bundled/browser builds).
 */
export async function init(source) {
  if (source === undefined) {
    // The bundled flightzen.wasm next to this file. Node's fetch() cannot
    // read file: URLs, so read it.
    if (typeof process !== "undefined" && process.versions?.node) {
      const { readFile } = await import("node:fs/promises");
      const { fileURLToPath } = await import("node:url");
      source = await readFile(fileURLToPath(new URL("flightzen.wasm", import.meta.url)));
    } else {
      source = new URL("flightzen.wasm", import.meta.url);
    }
  }
  let instance;
  if (typeof source === "string" || source instanceof URL) {
    const response = await fetch(source);
    if (!response.ok) throw new Error(`could not load ${source}: ${response.status}`);
    const bytes = await response.arrayBuffer();
    ({ instance } = await WebAssembly.instantiate(bytes, {}));
  } else {
    ({ instance } = await WebAssembly.instantiate(source, {}));
  }
  return new FlightZen(instance.exports);
}
