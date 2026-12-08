import { init } from "./flightzen.js";

const $ = (id) => document.getElementById(id);
const fz = await init(new URL("flightzen.wasm", import.meta.url));
const sample = await (await fetch("kz-sim-1.flightzen")).text();
$("version").textContent = `flightzen ${fz.version().flightzen}`;

const dictionaryText = () =>
  ({ kz: sample, none: "", custom: $("dict").value })[$("dict-choice").value];

function el(tag, attrs = {}, text) {
  const e = document.createElement(tag);
  Object.assign(e, attrs);
  if (text !== undefined) e.textContent = text;
  return e;
}

function showDictionary() {
  const choice = $("dict-choice").value;
  $("custom-dict").hidden = choice !== "custom";
  if (choice === "none") return ($("dict-status").textContent = "Headers only: no parameter names or calibrations.");
  const r = fz.lint(dictionaryText());
  if (!r.ok) return ($("dict-status").textContent = `Dictionary error: ${r.error}`);
  const errors = r.diagnostics.filter((d) => d.severity === "error").length;
  $("dict-status").textContent =
    `${r.mission} v${r.version}: ${r.packets} packets, ${r.parameters} parameters, ${r.commands} commands` +
    (r.diagnostics.length ? ` · ${r.diagnostics.length} lint finding(s), ${errors} error(s)` : " · lint clean");
}

function render() {
  const r = fz.explain($("hex").value, dictionaryText(), $("mode").value);
  const sections = $("sections");
  sections.replaceChildren();
  $("problems").replaceChildren();
  if (!r.ok) {
    $("summary").textContent = r.stage === "hex" ? `Not valid hex: ${r.error}` : `Dictionary error: ${r.error}`;
    return;
  }
  const { explanation: x } = r;
  $("summary").textContent = r.octets === 0
    ? "Paste hex on the left, or pick an example."
    : `${r.octets} octets · ${x.sections.length} sections · ${x.problems.length} problem(s)`;
  for (const p of x.problems) $("problems").append(el("li", {}, p));
  for (const s of x.sections) {
    const box = el("div", { className: "section" });
    box.append(el("h2", {}, s.title));
    const table = el("table");
    const head = el("tr");
    for (const h of ["bit", "bits", "field", "value"]) head.append(el("th", {}, h));
    table.append(head);
    for (const row of s.rows) {
      const tr = el("tr", { className: row.problem ? "bad" : "" });
      const last = row.bit + row.width - 1;
      tr.append(
        el("td", { className: "bit" }, row.width > 1 ? `${row.bit}-${last}` : `${row.bit}`),
        el("td", { className: "bits" }, row.bits),
        el("td", {}, row.name),
        el("td", { className: "value" }, row.problem ? `${row.value} ⚠ ${row.problem}` : row.value),
      );
      table.append(tr);
    }
    box.append(table);
    sections.append(box);
  }
}

let timer;
const later = () => { clearTimeout(timer); timer = setTimeout(render, 120); };
$("hex").addEventListener("input", () => { $("example").value = ""; later(); });
$("dict").addEventListener("input", () => { showDictionary(); later(); });
$("mode").addEventListener("change", render);
$("dict-choice").addEventListener("change", () => { showDictionary(); render(); });
$("example").addEventListener("change", async (e) => {
  if (!e.target.value) return;
  $("hex").value = await (await fetch(e.target.value)).text();
  render();
});

// #hex=... deep link. A URL fragment is never sent to the server.
const q = new URLSearchParams(location.hash.slice(1)).get("hex");
if (q) $("hex").value = q;
else { $("example").value = "examples/eps-hk.hex"; $("hex").value = await (await fetch("examples/eps-hk.hex")).text(); }
showDictionary();
render();
