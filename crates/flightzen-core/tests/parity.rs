//! Interop parity corpus: committed `(dictionary, capture, golden)` cases in
//! `fixtures/parity/`. Every decoder surface — Rust, the generated C header,
//! the generated Python module and an XTCE export re-import — must decode
//! each capture to the same values.
//!
//! The golden is `verify --bless` output (`decode --format jsonl` shape).
//! Generated code decodes application data only — routing, sequence checks,
//! enum labels, units and limits stay the host decoder's job — so C/Python
//! output is held to a *projection* of the golden: the packet name plus
//! `{raw, eng}` per field (see `fixtures/parity/README.md`). Comparison is
//! `verify::compare` semantics throughout: exact integers past 2⁵³,
//! `-0.0`/`0.0` equal, `dictionary_version` ignored.
//!
//! The C driver is compiled and run with the host `cc`, the Python driver
//! with `python3`; either is skipped (with a message) when the tool is
//! missing, matching `codegen.rs`.

mod common;

use common::{camel, have, scratch};
use flightzen_core::codegen::{c, python, xtce as gen_xtce};
use flightzen_core::decode::{Decoder, Definition};
use flightzen_core::json::{self, Value};
use flightzen_core::model::{Argument, Field, LenSource, TypeRef};
use flightzen_core::report::events_jsonl;
use flightzen_core::spp::PacketIter;
use flightzen_core::{dict, hex, lint, verify, xtce, DataType, Dictionary};
use std::fmt::Write as _;
use std::process::Command;

struct Case {
    dict: &'static str,
    capture: &'static str,
    golden: &'static str,
}

const CASES: &[(&str, Case)] = &[
    (
        "kz",
        Case {
            dict: include_str!("../../../fixtures/parity/kz/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/kz/capture.hex"),
            golden: include_str!("../../../fixtures/parity/kz/golden.jsonl"),
        },
    ),
    (
        "endian-mix",
        Case {
            dict: include_str!("../../../fixtures/parity/endian-mix/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/endian-mix/capture.hex"),
            golden: include_str!("../../../fixtures/parity/endian-mix/golden.jsonl"),
        },
    ),
    (
        "id-match",
        Case {
            dict: include_str!("../../../fixtures/parity/id-match/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/id-match/capture.hex"),
            golden: include_str!("../../../fixtures/parity/id-match/golden.jsonl"),
        },
    ),
    (
        "arrays",
        Case {
            dict: include_str!("../../../fixtures/parity/arrays/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/arrays/capture.hex"),
            golden: include_str!("../../../fixtures/parity/arrays/golden.jsonl"),
        },
    ),
    (
        "varlen",
        Case {
            dict: include_str!("../../../fixtures/parity/varlen/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/varlen/capture.hex"),
            golden: include_str!("../../../fixtures/parity/varlen/golden.jsonl"),
        },
    ),
    (
        "cond",
        Case {
            dict: include_str!("../../../fixtures/parity/cond/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/cond/capture.hex"),
            golden: include_str!("../../../fixtures/parity/cond/golden.jsonl"),
        },
    ),
    (
        "derived",
        Case {
            dict: include_str!("../../../fixtures/parity/derived/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/derived/capture.hex"),
            golden: include_str!("../../../fixtures/parity/derived/golden.jsonl"),
        },
    ),
    (
        "bytes",
        Case {
            dict: include_str!("../../../fixtures/parity/bytes/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/bytes/capture.hex"),
            golden: include_str!("../../../fixtures/parity/bytes/golden.jsonl"),
        },
    ),
    (
        "widelen",
        Case {
            dict: include_str!("../../../fixtures/parity/widelen/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/widelen/capture.hex"),
            golden: include_str!("../../../fixtures/parity/widelen/golden.jsonl"),
        },
    ),
    (
        "records",
        Case {
            dict: include_str!("../../../fixtures/parity/records/dict.flightzen"),
            capture: include_str!("../../../fixtures/parity/records/capture.hex"),
            golden: include_str!("../../../fixtures/parity/records/golden.jsonl"),
        },
    ),
];

/// One decoded event as the generated-code drivers see it.
/// `(member name, type, length source, terminator, maybe-absent,
/// calibrated, enumerated, unit-declared)` in dictionary order —
/// "maybe-absent" covers both `if` and `expr` members, which generated
/// code exposes behind a presence gate.
type MemberRow<'d> = (
    &'d str,
    DataType,
    Option<&'d LenSource>,
    Option<u8>,
    bool,
    bool,
    bool,
    bool,
);

struct Route<'d> {
    name: &'d str,
    items: Vec<MemberRow<'d>>,
    /// Scalar leaves reached through `[[type]]` record members, in
    /// dictionary order — the member itself emits no row.
    leaves: Vec<Leaf>,
    /// Application data: the octets after primary + secondary header.
    data: Vec<u8>,
}

/// The member attributes record-leaf expansion needs, shared by
/// [`Field`] and [`Argument`].
trait Mem {
    fn m_name(&self) -> &str;
    fn m_tref(&self) -> Option<&TypeRef>;
    fn m_if(&self) -> bool;
    fn m_len(&self) -> bool;
}

impl Mem for Field {
    fn m_name(&self) -> &str {
        &self.name
    }
    fn m_tref(&self) -> Option<&TypeRef> {
        self.type_ref.as_ref()
    }
    fn m_if(&self) -> bool {
        self.if_.is_some()
    }
    fn m_len(&self) -> bool {
        self.length.is_some()
    }
}

impl Mem for Argument {
    fn m_name(&self) -> &str {
        &self.name
    }
    fn m_tref(&self) -> Option<&TypeRef> {
        self.type_ref.as_ref()
    }
    fn m_if(&self) -> bool {
        self.if_.is_some()
    }
    fn m_len(&self) -> bool {
        self.length.is_some()
    }
}

/// One scalar leaf under a record member. `path` is relative to the
/// decoded struct (`state.pos.x`, `track[0].x`); drivers prepend `v.` /
/// `p.`. `eng_key` is the collapsed dotted form the eng map uses
/// (`track.x`), indexed once per array dimension in `eng_idx`.
struct Leaf {
    key: String,
    path: String,
    eng_key: String,
    eng_idx: Vec<usize>,
    /// `, 0, 1` — the baked `size_t` arguments for the eng helper.
    eng_args: String,
    /// `{t}_{suffix}_eng` suffix when the leaf qualifies for an eng
    /// helper (calibration, or unit on an unenumerated leaf).
    eng_suffix: Option<String>,
    /// The helper returns a `{p}_<unit>` struct — unwrap `.v`.
    eng_dot: bool,
    /// Enumerated and uncalibrated — eng is `null` (the label is `state`).
    eng_null: bool,
    ty: DataType,
    /// `_present` flag paths relative to `v`, outermost first.
    c_guards: Vec<String>,
    /// Attribute paths relative to `p` that must be non-`None`.
    py_guards: Vec<String>,
}

/// The unit names the generated C header typedefs — it collects them
/// from top-level members alone, so a record leaf's eng helper returns
/// the struct type only when its unit appears there too.
fn unit_structs(d: &Dictionary) -> std::collections::BTreeSet<String> {
    let mut units = std::collections::BTreeSet::new();
    let mut see = |ty: DataType, unit: &Option<String>, cal: bool, en: usize| {
        if ty.is_text() {
            return;
        }
        if let Some(u) = unit {
            if cal || en == 0 {
                units.insert(u.clone());
            }
        }
    };
    for p in &d.packets {
        for f in &p.fields {
            see(f.ty, &f.unit, f.calibration.is_some(), f.enumeration.len());
        }
    }
    for c in &d.commands {
        for a in &c.args {
            see(a.ty, &a.unit, a.calibration.is_some(), a.enumeration.len());
        }
    }
    units
}

/// Expand the scalar leaves of one record member `m` (a `[[type]]`
/// reference, possibly an array of them) into [`Leaf`] rows.
fn record_leaves<M: Mem>(
    d: &Dictionary,
    m: &M,
    units: &std::collections::BTreeSet<String>,
    out: &mut Vec<Leaf>,
) {
    let Some(tref) = m.m_tref() else {
        panic!("{}: record member without type ref", m.m_name())
    };
    if m.m_len() {
        panic!(
            "{}: variable-length record arrays are not in the parity corpus",
            m.m_name()
        )
    }
    let Some(nt) = d.named_type(&tref.name) else {
        panic!("{}: unknown type {}", m.m_name(), tref.name)
    };
    let count = usize::from(tref.count.max(1));
    for i in 0..count {
        let mut path = m.m_name().to_string();
        let mut eng_idx = Vec::new();
        if count > 1 {
            path = format!("{path}[{i}]");
            eng_idx.push(i);
        }
        let mut c_guards = Vec::new();
        let mut py_guards = Vec::new();
        if m.m_if() {
            c_guards.push(format!("{}_present", m.m_name()));
            py_guards.push(m.m_name().to_string());
        }
        walk_type(
            d,
            nt,
            units,
            &path,
            &path,
            m.m_name(),
            &mut eng_idx,
            &mut c_guards,
            &mut py_guards,
            out,
        );
    }
}

/// Walk the fields of record type `nt` accessed at `path`/`key` (the
/// same string — member names and baked `[i]` indices), emitting one
/// [`Leaf`] per scalar. `eng_pre` is the dotted eng-key prefix;
/// `eng_idx`/`guards` carry the accumulated array indices and
/// conditional-ancestor paths.
#[allow(clippy::too_many_arguments)]
fn walk_type(
    d: &Dictionary,
    nt: &flightzen_core::model::NamedType,
    units: &std::collections::BTreeSet<String>,
    path: &str,
    key: &str,
    eng_pre: &str,
    eng_idx: &mut Vec<usize>,
    c_guards: &mut Vec<String>,
    py_guards: &mut Vec<String>,
    out: &mut Vec<Leaf>,
) {
    for lf in &nt.fields {
        if lf.expr.is_some() || lf.length.is_some() || lf.terminator.is_some() {
            panic!(
                "{}: derived/variable members inside [[type]] are out of scope",
                lf.name
            )
        }
        let access = format!("{path}.{}", lf.name);
        let lkey = format!("{key}.{}", lf.name);
        let eng_key = format!("{eng_pre}.{}", lf.name);
        // A conditional member gates the leaves below it — a record's
        // whole subtree, a scalar's own elements.
        let gated = lf.if_.is_some();
        if gated {
            c_guards.push(format!("{access}_present"));
            py_guards.push(lkey.clone());
        }
        match lf.ty {
            DataType::Record => {
                let Some(t) = lf.type_ref.as_ref() else {
                    panic!("{}: record leaf without type ref", lf.name)
                };
                let Some(inner) = d.named_type(&t.name) else {
                    panic!("{}: unknown type {}", lf.name, t.name)
                };
                let n = usize::from(t.count.max(1));
                for i in 0..n {
                    let sub = if n > 1 {
                        format!("{access}[{i}]")
                    } else {
                        access.clone()
                    };
                    let sub_key = if n > 1 {
                        format!("{lkey}[{i}]")
                    } else {
                        lkey.clone()
                    };
                    if n > 1 {
                        eng_idx.push(i);
                    }
                    walk_type(
                        d, inner, units, &sub, &sub_key, &eng_key, eng_idx, c_guards, py_guards,
                        out,
                    );
                    if n > 1 {
                        eng_idx.pop();
                    }
                }
            }
            DataType::Array(elem, n) => {
                let dt = elem.dtype();
                if !matches!(
                    dt,
                    DataType::Uint(_) | DataType::Int(_) | DataType::F32 | DataType::F64
                ) {
                    panic!("{}: non-numeric array leaf inside [[type]]", lf.name)
                }
                for i in 0..usize::from(n) {
                    eng_idx.push(i);
                    let idx = eng_idx.clone();
                    eng_idx.pop();
                    out.push(leaf_row(
                        lf,
                        units,
                        &format!("{access}[{i}]"),
                        &format!("{lkey}[{i}]"),
                        &eng_key,
                        idx,
                        dt,
                        c_guards,
                        py_guards,
                    ));
                }
            }
            DataType::Uint(_) | DataType::Int(_) | DataType::F32 | DataType::F64 => {
                out.push(leaf_row(
                    lf,
                    units,
                    &access,
                    &lkey,
                    &eng_key,
                    eng_idx.clone(),
                    lf.ty,
                    c_guards,
                    py_guards,
                ));
            }
            other => panic!(
                "{}: {other:?} leaf inside [[type]] is not in the parity corpus",
                lf.name
            ),
        }
        if gated {
            c_guards.pop();
            py_guards.pop();
        }
    }
}

/// Build one [`Leaf`] row for scalar `dt`.
#[allow(clippy::too_many_arguments)]
fn leaf_row(
    lf: &Field,
    units: &std::collections::BTreeSet<String>,
    path: &str,
    key: &str,
    eng_key: &str,
    eng_idx: Vec<usize>,
    dt: DataType,
    c_guards: &[String],
    py_guards: &[String],
) -> Leaf {
    let qualifies = lf.calibration.is_some() || (lf.unit.is_some() && lf.enumeration.is_empty());
    // Mirror emit_record_eng: the helper returns a `{p}_<unit>` struct
    // only when the unit is one the header typedef'd (top-level members
    // alone populate that map) and the leaf's own predicate holds.
    let eng_dot = qualifies
        && lf.unit.as_ref().is_some_and(|u| {
            units.contains(u) && (lf.calibration.is_some() || lf.enumeration.is_empty())
        });
    Leaf {
        key: key.to_string(),
        path: path.to_string(),
        eng_key: eng_key.to_string(),
        eng_args: eng_idx.iter().map(|i| format!(", {i}")).collect(),
        eng_idx,
        // eng_leaves joins the member path with `_` — the eng key with
        // dots replaced is the same suffix.
        eng_suffix: qualifies.then(|| eng_key.replace('.', "_")),
        eng_dot,
        eng_null: !qualifies && !lf.enumeration.is_empty(),
        ty: dt,
        c_guards: c_guards.to_vec(),
        py_guards: py_guards.to_vec(),
    }
}

/// Route a capture through the Rust decoder: `(definition, app data)` per
/// packet, in stream order.
fn routed<'d>(d: &'d Dictionary, bytes: &[u8]) -> Vec<Route<'d>> {
    let mut dec = Decoder::new(d);
    let units = unit_structs(d);
    let mut out = Vec::new();
    for (i, part) in PacketIter::new(bytes).enumerate() {
        let (_, sp) = part;
        let sp = sp.unwrap_or_else(|e| panic!("stream: {e}"));
        let ev = dec.decode_packet(&sp, i);
        let Some(def) = ev.definition else {
            panic!("apid {:#05x}: no definition matched", sp.header.apid)
        };
        // Anomalies (a missed terminator, a short tail) are golden-side
        // data — generated code decodes the same members regardless.
        // Record members emit no member row; their scalar leaves expand
        // into `leaves` instead.
        let mut leaves = Vec::new();
        let (name, sh, items) = match def {
            Definition::Telemetry(p) => (
                p.name.as_str(),
                p.secondary_header,
                p.fields
                    .iter()
                    .filter(|f| f.ty != DataType::Record)
                    .map(|f: &Field| {
                        (
                            f.name.as_str(),
                            f.ty,
                            f.length.as_ref(),
                            f.terminator,
                            f.if_.is_some() || f.expr.is_some(),
                            f.calibration.is_some(),
                            !f.enumeration.is_empty(),
                            f.unit.is_some(),
                        )
                    })
                    .collect(),
            ),
            Definition::Command(cmd) => (
                cmd.name.as_str(),
                cmd.secondary_header,
                cmd.args
                    .iter()
                    .filter(|a| a.ty != DataType::Record)
                    .map(|a: &Argument| {
                        (
                            a.name.as_str(),
                            a.ty,
                            a.length.as_ref(),
                            a.terminator,
                            a.if_.is_some(),
                            a.calibration.is_some(),
                            !a.enumeration.is_empty(),
                            a.unit.is_some(),
                        )
                    })
                    .collect(),
            ),
        };
        match def {
            Definition::Telemetry(p) => {
                for f in p.fields.iter().filter(|f| f.ty == DataType::Record) {
                    record_leaves(d, f, &units, &mut leaves);
                }
            }
            Definition::Command(cmd) => {
                for a in cmd.args.iter().filter(|a| a.ty == DataType::Record) {
                    record_leaves(d, a, &units, &mut leaves);
                }
            }
        }
        let skip = sh.len(d.mission.time_code.as_ref());
        out.push(Route {
            name,
            items,
            leaves,
            data: sp.data[skip..].to_vec(),
        });
    }
    out
}

/// The mission-derived C/Python module prefix (`KZ-SIM-1` → `kz_sim_1`):
/// ASCII-lower, non-alphanumeric to `_`, `_` before a leading digit —
/// what `codegen` writes.
fn module_name(d: &Dictionary) -> String {
    let mut m: String = d
        .mission
        .name
        .to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    if m.chars().next().is_none_or(|ch| ch.is_ascii_digit()) {
        m.insert(0, '_');
    }
    m
}

fn json_render(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("{b}"),
        Value::Num(n) => n.clone(),
        Value::Str(s) => json::string(s),
        Value::Arr(items) => format!(
            "[{}]",
            items.iter().map(json_render).collect::<Vec<_>>().join(",")
        ),
        Value::Obj(members) => format!(
            "{{{}}}",
            members
                .iter()
                .map(|(k, v)| format!("{}:{}", json::string(k), json_render(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

/// Golden JSONL projected to what generated code computes:
/// `{"name":..., "values":{field:{"raw":R,"eng":E}}}` per packet event.
/// Anomaly events (no `values` key) keep no place in the projection —
/// corpus captures have none.
fn project(golden: &str) -> String {
    let mut out = String::new();
    for line in golden.lines().filter(|l| !l.trim().is_empty()) {
        let Value::Obj(ev) = json::parse(line).unwrap() else {
            panic!("golden line is not an object: {line}")
        };
        let mut o = json::Obj::new();
        let name = ev
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| json_render(v))
            .expect("packet event has a name");
        o.raw("name", &name);
        let mut vals = json::Obj::new();
        if let Some(Value::Obj(fields)) = ev.iter().find(|(k, _)| k == "values").map(|(_, v)| v) {
            for (f, v) in fields {
                let Value::Obj(x) = v else {
                    panic!("{f} not an object")
                };
                let mut p = json::Obj::new();
                for key in ["raw", "eng"] {
                    let val = x
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| json_render(v))
                        .unwrap_or_else(|| "null".into());
                    p.raw(key, &val);
                }
                vals.raw(f, &p.finish());
            }
        }
        o.raw("values", &vals.finish());
        out.push_str(&o.finish());
        out.push('\n');
    }
    out
}

/// C driver source: one static body per routed event — decode the
/// application data, print `{"name":N,"values":{f:{"raw":R,"eng":E}}}`.
/// Names are baked as C string literals; the corpus keeps them JSON-safe
/// (identifier characters only — see fixtures/parity/README.md).
fn c_driver(prefix: &str, routes: &[Route<'_>]) -> String {
    let mut m = String::from(
        "#include <stdio.h>\n#include <math.h>\n#include <inttypes.h>\n\n\
         static void js(const char *s) { printf(\"\\\"%s\\\"\", s); }\n\
         static void num_u(uint64_t v) { printf(\"%\" PRIu64, v); }\n\
         static void num_i(int64_t v) { printf(\"%\" PRId64, v); }\n\
         static void jnum(double f) { if (isfinite(f)) printf(\"%.17g\", f); else printf(\"null\"); }\n\
         static void hexn(const uint8_t *p, uint32_t n) { printf(\"\\\"0x\"); for (uint32_t i = 0; i < n; i++) printf(\"%02x\", p[i]); printf(\"\\\"\"); }\n\n\
         int main(void) {\n  (void)js; (void)num_u; (void)num_i; (void)jnum; (void)hexn;\n",
    );
    for (i, r) in routes.iter().enumerate() {
        let ty = format!("{}_{}", prefix, r.name.to_ascii_lowercase());
        let bytes: Vec<String> = r.data.iter().map(|b| format!("0x{b:02x}")).collect();
        let _ = writeln!(
            m,
            "  {{ static const uint8_t d[] = {{{}}}; {ty}_t v; int first = 1;\n    \
             if ({ty}_decode(d, sizeof d, &v) != 0) return 10 + {i};\n    \
             printf(\"{{\\\"name\\\":\"); js(\"{}\");\n    \
             printf(\",\\\"values\\\":{{\");",
            bytes.join(","),
            r.name
        );
        for (f, t, len, term, cond, cal, en, un) in r.items.iter() {
            // A conditional member's keys exist only when its `_present`
            // flag says the member was on the wire.
            let mut body = String::new();
            // Element access + eng call, parameterised on the index expr so
            // a variable member's runtime count can drive a C loop.
            // `un` members get a typed `*_eng()` returning `{p}_<unit>`
            // — `.v` unwraps the engineering value.
            let elem_io = |i: &str| -> Option<(String, String)> {
                let DataType::Array(elem, _) = t else {
                    return None;
                };
                let raw = match elem.dtype() {
                    DataType::Uint(_) => format!("num_u((uint64_t)v.{f}[{i}])"),
                    DataType::Int(_) => format!("num_i((int64_t)v.{f}[{i}])"),
                    _ => format!("jnum((double)v.{f}[{i}])"),
                };
                let eng = if *cal || (*un && !*en) {
                    let dot = if *un { ".v" } else { "" };
                    format!("jnum({ty}_{f}_eng(&v, {i}){dot})")
                } else if *en {
                    "printf(\"null\")".into()
                } else {
                    format!("jnum((double)v.{f}[{i}])")
                };
                Some((raw, eng))
            };
            match (t, len) {
                // A variable member decodes `min(source, room, cap)`
                // elements; emit one `f[i]` key per element actually read.
                (DataType::Array(_, cap), Some(src)) => {
                    let count = match src {
                        LenSource::Member(n) => {
                            format!("((uint64_t)v.{n} > {cap}u ? {cap}u : (uint32_t)v.{n})")
                        }
                        LenSource::RestOfPacket => format!("v.{f}_len"),
                    };
                    let (raw, eng) = elem_io("_i").unwrap();
                    let _ = writeln!(
                        body,
                        "    for (uint32_t _i = 0; _i < {count}; _i++) {{\n        \
                         if (!first) printf(\",\");\n        first = 0;\n        \
                         printf(\"\\\"{f}[%u]\\\":{{\\\"raw\\\":\", (unsigned)_i); \
                         {raw}; printf(\",\\\"eng\\\":\"); {eng}; printf(\"}}\");\n    }}"
                    );
                }
                (DataType::Array(_, n), _) => {
                    for i in 0..*n {
                        let (raw, eng) = elem_io(&i.to_string()).unwrap();
                        let _ = writeln!(
                            body,
                            "    if (!first) printf(\",\");\n    first = 0;\n    \
                             js(\"{f}[{i}]\"); printf(\":{{\\\"raw\\\":\"); {raw}; \
                             printf(\",\\\"eng\\\":\"); {eng}; printf(\"}}\");"
                        );
                    }
                }
                (DataType::Bytes(cap), _) => {
                    // `0x`-hex over the payload octets: the runtime count
                    // for a sourced member, `{f}_len` for a packet-rest or
                    // terminator member, the cap otherwise.
                    let payload = match (len, term) {
                        (Some(LenSource::Member(n)), _) => format!(
                            "hexn(v.{f}, ((uint64_t)v.{n} > {cap}u ? {cap}u : (uint32_t)v.{n}))"
                        ),
                        (Some(LenSource::RestOfPacket), _) | (_, Some(_)) => {
                            format!("hexn(v.{f}, v.{f}_len)")
                        }
                        (None, _) => format!("hexn(v.{f}, {cap})"),
                    };
                    let _ = writeln!(
                        body,
                        "    if (!first) printf(\",\");\n    first = 0;\n    \
                         js(\"{f}\"); printf(\":{{\\\"raw\\\":\"); {payload}; \
                         printf(\",\\\"eng\\\":null}}\");"
                    );
                }
                _ => {
                    let (raw, eng) = match t {
                        DataType::Text(_) => (format!("js(v.{f})"), "printf(\"null\")".into()),
                        _ => {
                            let raw = match t {
                                DataType::Uint(_) => format!("num_u((uint64_t)v.{f})"),
                                DataType::Int(_) => format!("num_i((int64_t)v.{f})"),
                                _ => format!("jnum((double)v.{f})"),
                            };
                            let eng = if *cal || (*un && !*en) {
                                let dot = if *un { ".v" } else { "" };
                                format!("jnum({ty}_{f}_eng(&v){dot})")
                            } else if *en {
                                "printf(\"null\")".into()
                            } else {
                                format!("jnum((double)v.{f})")
                            };
                            (raw, eng)
                        }
                    };
                    let _ = writeln!(
                        body,
                        "    if (!first) printf(\",\");\n    first = 0;\n    \
                         js(\"{f}\"); printf(\":{{\\\"raw\\\":\"); {raw}; \
                         printf(\",\\\"eng\\\":\"); {eng}; printf(\"}}\");"
                    );
                }
            }
            if *cond {
                let _ = writeln!(m, "    if (v.{f}_present) {{");
                for line in body.lines() {
                    let _ = writeln!(m, "{line}");
                }
                m.push_str("    }\n");
            } else {
                m.push_str(&body);
            }
        }
        // Record leaves: same `{raw, eng}` shape, paths carry the record
        // member chain and baked array indices. Conditional ancestors
        // gate emission on their `_present` flags.
        for l in &r.leaves {
            let raw = match l.ty {
                DataType::Uint(_) => format!("num_u((uint64_t)v.{})", l.path),
                DataType::Int(_) => format!("num_i((int64_t)v.{})", l.path),
                _ => format!("jnum((double)v.{})", l.path),
            };
            let eng = if let Some(sfx) = &l.eng_suffix {
                let dot = if l.eng_dot { ".v" } else { "" };
                format!("jnum({ty}_{sfx}_eng(&v{}){dot})", l.eng_args)
            } else if l.eng_null {
                "printf(\"null\")".into()
            } else {
                format!("jnum((double)v.{})", l.path)
            };
            let body = format!(
                "    if (!first) printf(\",\");\n    first = 0;\n    \
                 js(\"{}\"); printf(\":{{\\\"raw\\\":\"); {raw}; \
                 printf(\",\\\"eng\\\":\"); {eng}; printf(\"}}\");",
                l.key
            );
            if l.c_guards.is_empty() {
                m.push_str(&body);
                m.push('\n');
            } else {
                let cond = l
                    .c_guards
                    .iter()
                    .map(|g| format!("v.{g}"))
                    .collect::<Vec<_>>()
                    .join(" && ");
                let _ = writeln!(m, "    if ({cond}) {{");
                m.push_str(&body);
                m.push('\n');
                m.push_str("    }\n");
            }
        }
        m.push_str("    printf(\"}}\\n\");\n  }\n");
    }
    m.push_str("  return 0;\n}\n");
    m
}

/// Python driver: same as `c_driver`, on the generated module.
fn python_driver(module: &str, routes: &[Route<'_>]) -> String {
    let mut s = String::from(
        "import json, math, sys\n\
         sys.path.insert(0, sys.argv[1])\n\
         def clean(v):\n    return None if isinstance(v, float) and not math.isfinite(v) else v\n",
    );
    let _ = writeln!(s, "import {module} as m\n");
    for r in routes {
        // A missed terminator leaves `{f}_len` at the cap — re-encoding
        // that span can't tell cap-payload from cap-minus-one, so the
        // round-trip assertion applies only to definable-spans members.
        let roundtrip = if r.items.iter().any(|it| it.3.is_some()) {
            String::new()
        } else {
            format!("assert m.{}.decode(p.encode()) == p\n", camel(r.name))
        };
        let _ = writeln!(
            s,
            "p = m.{cls}.decode(bytes.fromhex('{hex}'))\n\
             e = p.eng()\n\
             {roundtrip}vals = {{}}",
            cls = camel(r.name),
            hex = r
                .data
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        );
        for (f, t, len, _, cond, _, _, _) in r.items.iter() {
            // One `f[i]` key per element — a variable member's decoded list
            // already holds exactly the runtime count. A conditional member
            // is None when absent, so its keys stay out entirely.
            let ind = if *cond { "    " } else { "" };
            if *cond {
                let _ = writeln!(s, "if p.{f} is not None:");
            }
            match t {
                DataType::Array(_, n) => match len {
                    Some(_) => {
                        let _ = writeln!(
                            s,
                            "{ind}for _i in range(len(p.{f})):\n{ind}    \
                             vals[f'{f}[{{_i}}]'] = {{'raw': clean(p.{f}[_i]), \
                             'eng': clean(e[{f:?}][_i])}}"
                        );
                    }
                    None => {
                        for i in 0..*n {
                            let _ = writeln!(
                                s,
                                "{ind}vals[{k:?}] = {{'raw': clean(p.{f}[{i}]), \
                                 'eng': clean(e[{f:?}][{i}])}}",
                                k = format!("{f}[{i}]")
                            );
                        }
                    }
                },
                DataType::Text(_) => {
                    // A terminator member stores its payload already
                    // stripped; a NUL-padded span needs the split.
                    let _ = writeln!(s, "{ind}vals[{f:?}] = {{'raw': p.{f}, 'eng': None}}");
                }
                DataType::Bytes(_) => {
                    let _ = writeln!(
                        s,
                        "{ind}vals[{f:?}] = {{'raw': '0x' + p.{f}.hex(), 'eng': None}}"
                    );
                }
                _ => {
                    let _ = writeln!(
                        s,
                        "{ind}vals[{f:?}] = {{'raw': clean(p.{f}), 'eng': clean(e[{f:?}])}}"
                    );
                }
            }
        }
        // Record leaves — `p.state.pos.x` reads, `e["state.pos.x"]` /
        // `e["track.x"][i]` eng lookups, `_present`-equivalent `is not
        // None` guards on conditional ancestors.
        for l in &r.leaves {
            let eng_idx = l
                .eng_idx
                .iter()
                .map(|i| format!("[{i}]"))
                .collect::<String>();
            let emit = format!(
                "vals[{key:?}] = {{'raw': clean(p.{path}), 'eng': clean(e[{ek:?}]{eidx})}}",
                key = l.key,
                path = l.path,
                ek = l.eng_key,
                eidx = eng_idx,
            );
            if l.py_guards.is_empty() {
                let _ = writeln!(s, "{emit}");
            } else {
                let cond = l
                    .py_guards
                    .iter()
                    .map(|g| format!("p.{g} is not None"))
                    .collect::<Vec<_>>()
                    .join(" and ");
                let _ = writeln!(s, "if {cond}:");
                let _ = writeln!(s, "    {emit}");
            }
        }
        let _ = writeln!(
            s,
            "print(json.dumps({{'name': {:?}, 'values': vals}}))",
            r.name
        );
    }
    s
}

fn run_case(name: &str, case: &Case) {
    let d = dict::from_str(case.dict).unwrap_or_else(|e| panic!("{name}: {e}"));
    let diags = lint::lint(&d);
    assert_eq!(lint::error_count(&diags), 0, "{name}: {diags:?}");
    let bytes = hex::decode(case.capture).unwrap();

    // The Rust decoder against the full golden.
    let mut dec = Decoder::new(&d);
    let events = dec.decode_packets(&bytes);
    let fresh = events_jsonl(&events, &d, false);
    let diffs = verify::compare(case.golden, &fresh).unwrap();
    assert!(
        diffs.is_empty(),
        "{name}: rust decode vs golden\n{diffs:?}\n{fresh}"
    );

    let projected = project(case.golden);
    let routes = routed(&d, &bytes);
    let module = module_name(&d);
    let dir = scratch(&format!("parity-{name}"));

    // The generated C header against the projected golden.
    if have("cc", "--version") {
        std::fs::write(dir.join(format!("{module}.h")), c::generate(&d)).unwrap();
        let driver = c_driver(&module, &routes);
        std::fs::write(
            dir.join("main.c"),
            format!("#include \"{module}.h\"\n{driver}"),
        )
        .unwrap();
        let exe = dir.join("main");
        let cc = Command::new("cc")
            .args([
                "-std=c99",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-pedantic",
                "-ffp-contract=off",
                "-o",
            ])
            .arg(&exe)
            .arg(dir.join("main.c"))
            .output()
            .unwrap();
        assert!(
            cc.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = Command::new(&exe).output().unwrap();
        assert!(run.status.success(), "{name}: exit {:?}", run.status.code());
        let got = String::from_utf8(run.stdout).unwrap();
        let diffs = verify::compare(&projected, &got).unwrap();
        assert!(diffs.is_empty(), "{name}: C decoder\n{diffs:?}\n{got}");
    } else {
        eprintln!("{name}: skipped C surface, no `cc` on PATH");
    }

    // The generated Python module against the projected golden.
    if have("python3", "--version") {
        std::fs::write(dir.join(format!("{module}.py")), python::generate(&d)).unwrap();
        let driver = python_driver(&module, &routes);
        let script = dir.join("driver.py");
        std::fs::write(&script, &driver).unwrap();
        let run = Command::new("python3")
            .arg("-I")
            .arg(&script)
            .arg(&dir)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let got = String::from_utf8(run.stdout).unwrap();
        let diffs = verify::compare(&projected, &got).unwrap();
        assert!(diffs.is_empty(), "{name}: Python decoder\n{diffs:?}\n{got}");
    } else {
        eprintln!("{name}: skipped Python surface, no `python3` on PATH");
    }

    // The XTCE export re-imported against the full golden — 1.2 and 1.3.
    for (ver, text) in [
        ("1.2", gen_xtce::generate(&d)),
        ("1.3", gen_xtce::generate_v13(&d)),
    ] {
        let back = xtce::import(
            &text,
            xtce::XtceOptions {
                time_code: d.mission.time_code.clone(),
                endianness: Some(d.mission.endianness),
                ..xtce::XtceOptions::default()
            },
        )
        .unwrap_or_else(|e| panic!("{name}: XTCE {ver} reimport: {e}"));
        let mut dec2 = Decoder::new(&back.dictionary);
        let events2 = dec2.decode_packets(&bytes);
        let fresh2 = events_jsonl(&events2, &back.dictionary, false);
        let diffs = verify::compare(case.golden, &fresh2).unwrap();
        assert!(
            diffs.is_empty(),
            "{name}: XTCE {ver} reimport vs golden\n{diffs:?}\n{fresh2}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parity_corpus() {
    for (name, case) in CASES {
        run_case(name, case);
    }
}
