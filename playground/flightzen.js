// FlightZen WASM loader. Works in browsers and in Node (>= 18).
//
//   import { init } from "./flightzen.js";
//   const fz = await init(new URL("flightzen.wasm", import.meta.url));
//   fz.explain("18c8c00000042f11010001", dictionaryText);
//
// The module has no imports and no JS glue beyond this file: strings go in
// through shared buffers (fz_input) and JSON comes back (fz_output).

const enc = new TextEncoder();
const dec = new TextDecoder();
const MODES = { auto: 0, packets: 1, frames: 2 };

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

  /** Bit-by-bit breakdown. mode: "auto" | "packets" | "frames". */
  explain(hex, dictionary = "", mode = "auto") {
    this.#put(0, hex);
    this.#put(1, dictionary);
    return this.#take(this.x.fz_explain(MODES[mode] ?? 0));
  }

  /** Lint a .flightzen dictionary. */
  lint(dictionary) {
    this.#put(1, dictionary);
    return this.#take(this.x.fz_lint());
  }

  version() {
    return this.#take(this.x.fz_version());
  }
}

/** source: a URL/string to fetch, or the module bytes (ArrayBuffer/Uint8Array). */
export async function init(source) {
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
