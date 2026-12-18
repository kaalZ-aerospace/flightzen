//! Report renderers shared by every front end (CLI, WASM, Python).
//!
//! The CLI's `--format json` / `jsonl` / `csv` output is produced here so all
//! front ends emit byte-identical reports for the same inputs.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;

use crate::bits::Raw;
use crate::decode::{Anomaly, DecodedPacket, Definition, Event};
use crate::dict::DictError;
use crate::diff::{Bump, DiffReport};
use crate::json;
use crate::lint::{Diagnostic, Severity};
use crate::locate;
use crate::Dictionary;

// ---------------------------------------------------------------------------
// lint

/// One lint diagnostic as a JSON line (`lint --format json`).
/// `file` is set only when several dictionaries were linted together;
/// `source` is the dictionary text — when given, each finding also carries
/// the `line` its `path` resolves to.
pub fn lint_finding_json(x: &Diagnostic, file: Option<&str>, source: Option<&str>) -> String {
    let mut o = json::Obj::new();
    if let Some(f) = file {
        o.str("file", f);
    }
    o.str("code", x.code);
    o.str("severity", x.severity.as_str());
    o.str("path", &x.path);
    o.str("message", &x.message);
    if let Some(l) = source.and_then(|t| locate::line(t, &x.path)) {
        o.num("line", l);
    }
    o.finish()
}

/// All diagnostics as JSON lines, one per line.
pub fn lint_jsonl(diags: &[Diagnostic], file: Option<&str>, source: Option<&str>) -> String {
    let mut s = String::new();
    for x in diags {
        s.push_str(&lint_finding_json(x, file, source));
        s.push('\n');
    }
    s
}

/// The `PARSE` finding for a dictionary that failed to load, in `--format
/// json` shape (as used by lint and diff). `None` for `text` output, where the
/// error goes to stderr instead.
pub fn parse_issue_json(path: &str, e: &DictError) -> String {
    let mut o = json::Obj::new();
    o.str("file", path);
    o.str("code", "PARSE");
    o.str("severity", "error");
    if let Some(l) = e.line {
        o.num("line", l);
    }
    o.str("path", &e.path);
    o.str("message", &alloc::format!("{path}: {e}"));
    o.finish()
}

// ---------------------------------------------------------------------------
// decode

fn raw_json(r: &Raw) -> String {
    match r {
        Raw::Uint(u) => u.to_string(),
        Raw::Int(i) => i.to_string(),
        Raw::Float(f) => json::float(*f),
        Raw::Text(s) | Raw::Bytes(s) => json::string(s),
    }
}

fn raw_text(r: &Raw) -> String {
    match r {
        Raw::Uint(u) => u.to_string(),
        Raw::Int(i) => i.to_string(),
        Raw::Float(f) => alloc::format!("{f:?}"),
        Raw::Text(s) | Raw::Bytes(s) => s.clone(),
    }
}

/// The `values` key for a value: `name` or `name[i]` for array elements.
pub fn value_key(v: &crate::decode::Value<'_>) -> String {
    match v.index {
        Some(i) => alloc::format!("{}[{i}]", v.name),
        None => v.name.to_string(),
    }
}

/// One decode anomaly as a JSON object.
pub fn anomaly_json(a: &Anomaly) -> String {
    let mut o = json::Obj::new();
    o.str("code", a.code());
    match *a {
        Anomaly::CrcFail { computed, received } => {
            o.str("computed", &alloc::format!("0x{computed:04X}"));
            o.str("received", &alloc::format!("0x{received:04X}"));
        }
        Anomaly::SeqGap {
            expected,
            received,
            missing,
        } => {
            o.num("expected", expected);
            o.num("received", received);
            o.num("missing", missing);
        }
        Anomaly::LenMismatch { expected, actual } => {
            o.num("expected", expected);
            o.num("actual", actual);
        }
        Anomaly::FieldOutOfBounds { field }
        | Anomaly::TerminatorMissing { field }
        | Anomaly::PartialTail { field } => o.num("field", field),
        Anomaly::VcFrameGap {
            vcid,
            expected,
            received,
        } => {
            o.num("vcid", vcid);
            o.num("expected", expected);
            o.num("received", received);
        }
        Anomaly::VcDiscarded { vcid, octets } => {
            o.num("vcid", vcid);
            o.num("octets", octets);
        }
        Anomaly::UnknownPacket | Anomaly::BadSecondaryHeader | Anomaly::Malformed => {}
    }
    o.finish()
}

/// One decoded packet as a JSON object (`decode --format jsonl` line shape).
pub fn packet_json(p: &DecodedPacket<'_>, d: &Dictionary, frames: bool) -> String {
    let mut o = json::Obj::new();
    o.num(if frames { "frame" } else { "offset" }, p.position);
    o.num("apid", p.header.apid);
    match p.definition {
        Some(def) => o.str("name", def.name()),
        None => o.raw("name", "null"),
    }
    o.str("type", if p.header.is_telecommand { "TC" } else { "TM" });
    o.num("seq", p.header.seq_count);
    o.num("seq_flags", p.header.seq_flags);
    o.num("length", p.length);
    if let Some(pus) = p.pus {
        o.num("service", pus.service);
        o.num("subservice", pus.subservice);
    }
    if let Some(t) = p.onboard_time {
        o.num("onboard_tai_ns", t.tai_ns);
    }
    o.str("dictionary_version", &d.mission.version.to_string());
    let anomalies: Vec<String> = p.anomalies.iter().map(anomaly_json).collect();
    o.raw("anomalies", &alloc::format!("[{}]", anomalies.join(",")));
    let mut vals = json::Obj::new();
    for v in &p.values {
        let mut x = json::Obj::new();
        x.raw("raw", &raw_json(&v.raw));
        match v.eng {
            Some(e) => x.raw("eng", &json::float(e)),
            None => x.raw("eng", "null"),
        }
        if let Some(u) = v.unit {
            x.str("unit", u);
        }
        if let Some(s) = v.state {
            x.str("state", s);
        }
        if let Some(l) = v.limit {
            x.str("limit", l.as_str());
        }
        vals.raw(&value_key(v), &x.finish());
    }
    o.raw("values", &vals.finish());
    o.finish()
}

/// All decode events as JSON lines (`decode --format jsonl`).
pub fn events_jsonl(events: &[Event<'_>], d: &Dictionary, frames: bool) -> String {
    let mut out = String::new();
    for e in events {
        match e {
            Event::Packet(p) => {
                out.push_str(&packet_json(p, d, frames));
                out.push('\n');
            }
            Event::Anomaly { position, anomaly } => {
                let mut o = json::Obj::new();
                o.num(if frames { "frame" } else { "offset" }, position);
                o.raw("anomaly", &anomaly_json(anomaly));
                out.push_str(&o.finish());
                out.push('\n');
            }
        }
    }
    out
}

/// Header of `decode --format csv` output.
pub const CSV_HEADER: &str =
    "position,packet,apid,type,seq,onboard_tai_ns,param,raw,eng,unit,state,limit,anomalies\n";

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        alloc::format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn packet_csv(p: &DecodedPacket<'_>, out: &mut String) {
    let name = p.definition.as_ref().map_or("", Definition::name);
    let codes: Vec<&str> = p.anomalies.iter().map(Anomaly::code).collect();
    let codes = codes.join(";");
    let time = p
        .onboard_time
        .map_or(String::new(), |t| t.tai_ns.to_string());
    let prefix = alloc::format!(
        "{},{},{},{},{},{}",
        p.position,
        csv_field(name),
        p.header.apid,
        if p.header.is_telecommand { "TC" } else { "TM" },
        p.header.seq_count,
        time
    );
    if p.values.is_empty() {
        let _ = writeln!(out, "{prefix},,,,,,,{codes}");
    }
    for v in &p.values {
        let _ = writeln!(
            out,
            "{prefix},{},{},{},{},{},{},{codes}",
            csv_field(&value_key(v)),
            raw_text(&v.raw),
            v.eng.map_or(String::new(), |e| alloc::format!("{e:?}")),
            csv_field(v.unit.unwrap_or("")),
            csv_field(v.state.unwrap_or("")),
            v.limit.map_or("", |l| l.as_str()),
        );
    }
}

/// All decode events as CSV (`decode --format csv`, header included).
pub fn events_csv(events: &[Event<'_>]) -> String {
    let mut out = String::from(CSV_HEADER);
    for e in events {
        match e {
            Event::Packet(p) => packet_csv(p, &mut out),
            Event::Anomaly { position, anomaly } => {
                let _ = writeln!(out, "{position},,,,,,,,,,,,{}", anomaly.code());
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// diff

/// Human text for a version bump ("a minor bump", ...), as printed by the
/// `diff` summary lines.
pub fn bump_text(b: Bump) -> &'static str {
    match b {
        Bump::None => "no bump",
        Bump::Patch => "a patch bump",
        Bump::Minor => "a minor bump",
        Bump::Major => "a major bump",
        Bump::Downgrade => "a downgrade",
    }
}

/// Whether `flightzen diff` exits non-zero for this report, given the
/// `--allow-breaking` / `--no-version-check` flags.
pub fn diff_fails(r: &DiffReport, allow_breaking: bool, no_version_check: bool) -> bool {
    let breaking = r.count(crate::diff::Class::Breaking);
    let version_ok = no_version_check || r.version_ok();
    let breaking_ok = breaking == 0 || (allow_breaking && r.bump() == Bump::Major);
    !version_ok || !breaking_ok
}

/// The `diff --format json` object. `fail` is [`diff_fails`] for the caller's
/// flags.
pub fn diff_json(r: &DiffReport, fail: bool) -> String {
    let mut o = json::Obj::new();
    o.str(
        "class",
        r.class().map_or("NONE", crate::diff::Class::as_str),
    );
    o.str("old_version", &r.old_version.to_string());
    o.str("new_version", &r.new_version.to_string());
    o.str("declared_bump", bump_text(r.bump()));
    o.str("required_bump", bump_text(r.required_bump()));
    o.raw("version_ok", if r.version_ok() { "true" } else { "false" });
    o.raw("pass", if fail { "false" } else { "true" });
    let changes: Vec<String> = r
        .changes
        .iter()
        .map(|c| {
            let mut x = json::Obj::new();
            x.str("class", c.class.as_str());
            x.str("path", &c.path);
            x.str("message", &c.message);
            x.finish()
        })
        .collect();
    o.raw("changes", &alloc::format!("[{}]", changes.join(",")));
    o.finish()
}

/// True when an [`crate::explain::Explanation`] reports a real problem
/// (the `explain` command's exit-code condition).
pub fn explain_fails(e: &crate::explain::Explanation) -> bool {
    !e.problems.is_empty()
        || e.sections.iter().flat_map(|s| &s.rows).any(|r| {
            r.problem
                .as_deref()
                .is_some_and(|p| !p.starts_with("WARN") && !p.starts_with("ALARM"))
        })
}

/// Count anomalies across decode events (for `--fail-on-anomaly` semantics).
pub fn anomaly_count(events: &[Event<'_>]) -> usize {
    events
        .iter()
        .map(|e| match e {
            Event::Packet(p) => p.anomalies.len(),
            Event::Anomaly { .. } => 1,
        })
        .sum()
}

// ---------------------------------------------------------------------------
// lint severity helpers used by CI renderers

/// Map a diagnostic to a CI level: `error` when it is an error or warnings are
/// denied, `warning` otherwise.
pub fn ci_level(x: &Diagnostic, deny_warnings: bool) -> &'static str {
    if x.severity == Severity::Error || deny_warnings {
        "error"
    } else {
        "warning"
    }
}
