//! `flightzen` command-line interface.
//!
//! FlightZen: spacecraft packet dictionaries as code.

use flightzen_core::decode::{Anomaly, DecodedPacket, Decoder, Definition, Event};
use flightzen_core::lint;
use flightzen_core::{
    bits::Raw, cheader, codegen, dict, diff, eds, explain, fprime, hex, icd, xtce, Dictionary,
    Endianness, TimeCode, Version,
};
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

mod ci;
mod completions;
mod json;
#[cfg(feature = "xlsx")]
mod xlsx;

const USAGE: &str = "\
FlightZen: spacecraft packet dictionaries as code

Usage:
  flightzen lint <DICT>... [--format text|json|github|gitlab] [--deny-warnings]
  flightzen decode --dict <DICT> [INPUT|-] [--frames] [--binary]
                   [--format jsonl|csv] [--keep-idle] [--fail-on-anomaly]
  flightzen import <ICD.csv|ICD.xlsx|XTCE.xml|EDS.xml...|FPRIME.json|HEADER.h...>
                   [--mission <NAME>] [--version <SEMVER>]
                   [--define <PKG/NAME>=<VALUE>]...
                   [--packet <STRUCT>=<APID>]... [--command <STRUCT>=<APID>]...
                   [--endianness big|little] [--cuc <COARSE>,<FINE>]
                   [--epoch <YYYY-MM-DDThh:mm:ss TAI>] [--sheet <NAME>] [-o <OUT>]
  flightzen explain [--dict <DICT>] [HEX... | --input <FILE> | -] [--binary]
                    [--packets | --frames] [--format text|json]
  flightzen diff <OLD> <NEW> [--format text|json|github|gitlab] [--allow-breaking]
                 [--no-version-check]
  flightzen fmt <DICT>... [--check | --write]
  flightzen gen <DICT> --target c|python|xtce [-o <OUT>]
  flightzen completions bash|zsh|fish|powershell
  flightzen rules
  flightzen --help | --version

Input for decode is hex text by default (whitespace and # comments ignored);
use --binary for raw bytes. --frames reads ASM/TM frames as laid out in
[mission].tm_frame.

gen writes code from the dictionary: a C99 header, a Python 3 module (stdlib
only) or an XTCE 1.2 document. It refuses a dictionary with lint errors.

--format github prints GitHub Actions annotations; --format gitlab prints a
GitLab Code Quality report. Both point at the line in the dictionary.

explain prints a bit-by-bit breakdown of packets (or frames). Without
--dict it explains headers only.

diff classifies changes as PATCH / MINOR / BREAKING. It exits 1 on any
BREAKING change (use --allow-breaking to accept them when the version has a
major bump) and when the dictionary version bump is too small for the
changes (skip with --no-version-check).

Exit codes: 0 ok, 1 findings (lint errors, breaking or under-versioned diff,
anomalies with --fail-on-anomaly, fmt --check differences), 2 usage or
input error.
";

/// A CLI failure: message plus exit code.
struct Fail(String, u8);

type CliResult = Result<u8, Fail>;

fn usage_err(msg: impl Into<String>) -> Fail {
    Fail(format!("{}\n\n{USAGE}", msg.into()), 2)
}

fn input_err(msg: impl Into<String>) -> Fail {
    Fail(msg.into(), 2)
}

/// Minimal argument cursor: positional args plus `--flag [value]`.
struct Args {
    items: Vec<String>,
}

impl Args {
    fn flag(&mut self, names: &[&str]) -> bool {
        let before = self.items.len();
        self.items.retain(|a| !names.contains(&a.as_str()));
        before != self.items.len()
    }

    fn value(&mut self, names: &[&str]) -> Result<Option<String>, Fail> {
        let mut found = None;
        let mut i = 0;
        while i < self.items.len() {
            let a = &self.items[i];
            if let Some((k, v)) = a.split_once('=') {
                if names.contains(&k) {
                    found = Some(v.to_string());
                    self.items.remove(i);
                    continue;
                }
            }
            if names.contains(&a.as_str()) {
                if i + 1 >= self.items.len() {
                    return Err(usage_err(format!("{a} needs a value")));
                }
                found = Some(self.items.remove(i + 1));
                self.items.remove(i);
                continue;
            }
            i += 1;
        }
        Ok(found)
    }

    /// Every value of a repeatable option, in order.
    fn values(&mut self, names: &[&str]) -> Result<Vec<String>, Fail> {
        let mut out = Vec::new();
        while let Some(v) = self.value_first(names)? {
            out.push(v);
        }
        Ok(out)
    }

    fn value_first(&mut self, names: &[&str]) -> Result<Option<String>, Fail> {
        for i in 0..self.items.len() {
            let a = &self.items[i];
            if let Some((k, v)) = a.split_once('=') {
                if names.contains(&k) {
                    let v = v.to_string();
                    self.items.remove(i);
                    return Ok(Some(v));
                }
            }
            if names.contains(&a.as_str()) {
                if i + 1 >= self.items.len() {
                    return Err(usage_err(format!("{a} needs a value")));
                }
                let v = self.items.remove(i + 1);
                self.items.remove(i);
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    fn positionals(self, max: usize) -> Result<Vec<String>, Fail> {
        if let Some(bad) = self
            .items
            .iter()
            .find(|a| a.starts_with('-') && a.len() > 1)
        {
            return Err(usage_err(format!("unknown option `{bad}`")));
        }
        if self.items.len() > max {
            return Err(usage_err(format!(
                "unexpected argument `{}`",
                self.items[max]
            )));
        }
        Ok(self.items)
    }
}

fn read_text(path: &str) -> Result<String, Fail> {
    if path == "-" {
        let mut s = String::new();
        io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| input_err(format!("stdin: {e}")))?;
        return Ok(s);
    }
    std::fs::read_to_string(path).map_err(|e| input_err(format!("{path}: {e}")))
}

fn read_bytes(path: &str) -> Result<Vec<u8>, Fail> {
    if path == "-" {
        let mut b = Vec::new();
        io::stdin()
            .read_to_end(&mut b)
            .map_err(|e| input_err(format!("stdin: {e}")))?;
        return Ok(b);
    }
    std::fs::read(path).map_err(|e| input_err(format!("{path}: {e}")))
}

fn load_dict(path: &str) -> Result<Dictionary, Fail> {
    let text = read_text(path)?;
    dict::from_str(&text).map_err(|e| input_err(format!("{path}: {e}")))
}

/// One formatted finding for a dictionary load failure, in a CI output
/// format. `None` for "text", which reports the error on stderr instead.
fn load_issue(format: &str, path: &str, e: &dict::DictError) -> Option<String> {
    let msg = format!("{path}: {e}");
    match format {
        "github" => Some(ci::github("error", path, e.line, "dictionary", &msg)),
        "gitlab" => Some(ci::gitlab("dictionary", "critical", path, e.line, &msg)),
        "json" => {
            let mut o = json::Obj::new();
            o.str("file", path);
            o.str("code", "PARSE");
            o.str("severity", "error");
            if let Some(l) = e.line {
                o.num("line", l);
            }
            o.str("path", &e.path);
            o.str("message", &msg);
            Some(o.finish() + "\n")
        }
        _ => None,
    }
}

fn write_out(s: &str) -> Result<(), Fail> {
    let mut out = io::stdout().lock();
    match out.write_all(s.as_bytes()).and_then(|_| out.flush()) {
        Ok(()) => Ok(()),
        // Downstream closed the pipe (e.g. `| head`): stop quietly.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(input_err(format!("stdout: {e}"))),
    }
}

// ---------------------------------------------------------------------------
// lint

fn cmd_lint(mut a: Args) -> CliResult {
    let format = a.value(&["--format"])?.unwrap_or_else(|| "text".into());
    let deny_warnings = a.flag(&["--deny-warnings", "-D"]);
    let paths = a.positionals(usize::MAX)?;
    if paths.is_empty() {
        return Err(usage_err("lint needs a dictionary file"));
    }
    if !matches!(format.as_str(), "text" | "json" | "github" | "gitlab") {
        return Err(usage_err(format!("unknown lint format `{format}`")));
    }
    let mut any_fail = false;
    let mut s = String::new();
    let mut issues = Vec::new();
    for path in &paths {
        let text = read_text(path)?;
        let d = match dict::from_str(&text) {
            Ok(d) => d,
            Err(e) => {
                match load_issue(&format, path, &e) {
                    // gitlab findings collect into the report array.
                    Some(issue) if format == "gitlab" => {
                        issues.push(issue);
                        let _ = writeln!(s, "[{}]", issues.join(","));
                        write_out(&s)?;
                    }
                    Some(issue) => {
                        s.push_str(&issue);
                        write_out(&s)?;
                    }
                    None => {}
                }
                return Err(input_err(format!("{path}: {e}")));
            }
        };
        let diags = lint::lint(&d);
        let errors = lint::error_count(&diags);
        let warnings = diags.len() - errors;
        let fail = errors > 0 || (deny_warnings && warnings > 0);
        any_fail |= fail;
        match format.as_str() {
            "text" => {
                for x in &diags {
                    let _ = writeln!(
                        s,
                        "{}[{}]: {}\n  --> {path}: {}",
                        x.severity.as_str(),
                        x.code,
                        x.message,
                        x.path
                    );
                }
                if paths.len() > 1 {
                    let _ = write!(s, "{path}: ");
                }
                let _ = writeln!(
                    s,
                    "{}: {} v{}: {} packets, {} parameters, {} commands; {errors} error(s), {warnings} warning(s)",
                    if fail { "FAIL" } else { "ok" },
                    d.mission.name,
                    d.mission.version,
                    d.packets.len(),
                    d.parameter_count(),
                    d.commands.len(),
                );
            }
            "json" => {
                for x in &diags {
                    let mut o = json::Obj::new();
                    if paths.len() > 1 {
                        o.str("file", path);
                    }
                    o.str("code", x.code);
                    o.str("severity", x.severity.as_str());
                    o.str("path", &x.path);
                    o.str("message", &x.message);
                    s.push_str(&o.finish());
                    s.push('\n');
                }
            }
            "github" => {
                for x in &diags {
                    let is_error = x.severity == lint::Severity::Error;
                    let level = if is_error || deny_warnings {
                        "error"
                    } else {
                        "warning"
                    };
                    let msg = format!("{} ({})", x.message, x.path);
                    s.push_str(&ci::github(
                        level,
                        path,
                        ci::locate(&text, &x.path),
                        x.code,
                        &msg,
                    ));
                }
            }
            _ => {
                for x in &diags {
                    let sev = if x.severity == lint::Severity::Error {
                        "major"
                    } else {
                        "minor"
                    };
                    let msg = format!("{}: {} ({})", x.code, x.message, x.path);
                    issues.push(ci::gitlab(
                        x.code,
                        sev,
                        path,
                        ci::locate(&text, &x.path),
                        &msg,
                    ));
                }
            }
        }
    }
    if format == "gitlab" {
        let _ = writeln!(s, "[{}]", issues.join(","));
    }
    write_out(&s)?;
    Ok(u8::from(any_fail))
}

// ---------------------------------------------------------------------------
// decode

fn raw_json(r: Raw) -> String {
    match r {
        Raw::Uint(u) => u.to_string(),
        Raw::Int(i) => i.to_string(),
        Raw::Float(f) => json::float(f),
    }
}

fn raw_text(r: Raw) -> String {
    match r {
        Raw::Uint(u) => u.to_string(),
        Raw::Int(i) => i.to_string(),
        Raw::Float(f) => format!("{f:?}"),
    }
}

fn anomaly_json(a: &Anomaly) -> String {
    let mut o = json::Obj::new();
    o.str("code", a.code());
    match *a {
        Anomaly::CrcFail { computed, received } => {
            o.str("computed", &format!("0x{computed:04X}"));
            o.str("received", &format!("0x{received:04X}"));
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
        Anomaly::FieldOutOfBounds { field } => o.num("field", field),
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

fn packet_json(p: &DecodedPacket<'_>, d: &Dictionary, frames: bool) -> String {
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
    o.raw("anomalies", &format!("[{}]", anomalies.join(",")));
    let mut vals = json::Obj::new();
    for v in &p.values {
        let mut x = json::Obj::new();
        x.raw("raw", &raw_json(v.raw));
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
        vals.raw(v.name, &x.finish());
    }
    o.raw("values", &vals.finish());
    o.finish()
}

const CSV_HEADER: &str =
    "position,packet,apid,type,seq,onboard_tai_ns,param,raw,eng,unit,state,limit,anomalies\n";

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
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
    let prefix = format!(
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
            csv_field(v.name),
            raw_text(v.raw),
            v.eng.map_or(String::new(), |e| format!("{e:?}")),
            csv_field(v.unit.unwrap_or("")),
            csv_field(v.state.unwrap_or("")),
            v.limit.map_or("", |l| l.as_str()),
        );
    }
}

fn cmd_decode(mut a: Args) -> CliResult {
    let dict_path = a
        .value(&["--dict", "-d"])?
        .ok_or_else(|| usage_err("decode needs --dict <DICT>"))?;
    let format = a.value(&["--format"])?.unwrap_or_else(|| "jsonl".into());
    let frames = a.flag(&["--frames"]);
    let binary = a.flag(&["--binary"]);
    let keep_idle = a.flag(&["--keep-idle"]);
    let fail_on_anomaly = a.flag(&["--fail-on-anomaly"]);
    let pos = a.positionals(1)?;
    let input = pos.first().map_or("-", String::as_str);
    if !matches!(format.as_str(), "jsonl" | "csv") {
        return Err(usage_err(format!("unknown decode format `{format}`")));
    }

    let d = load_dict(&dict_path)?;
    let bytes = if binary {
        read_bytes(input)?
    } else {
        hex::decode(&read_text(input)?).map_err(|e| input_err(format!("{input}: {e}")))?
    };
    let mut dec = Decoder::new(&d);
    dec.keep_idle = keep_idle;
    let events = if frames {
        let cfg = d.mission.tm_frame.ok_or_else(|| {
            input_err(format!(
                "{dict_path}: --frames needs [mission].tm_frame in the dictionary"
            ))
        })?;
        dec.decode_frames(&bytes, &cfg)
    } else {
        dec.decode_packets(&bytes)
    };

    let mut out = String::new();
    if format == "csv" {
        out.push_str(CSV_HEADER);
    }
    let mut anomalies = 0usize;
    for e in &events {
        match e {
            Event::Packet(p) => {
                anomalies += p.anomalies.len();
                if format == "csv" {
                    packet_csv(p, &mut out);
                } else {
                    out.push_str(&packet_json(p, &d, frames));
                    out.push('\n');
                }
            }
            Event::Anomaly { position, anomaly } => {
                anomalies += 1;
                if format == "csv" {
                    let _ = writeln!(out, "{position},,,,,,,,,,,,{}", anomaly.code());
                } else {
                    let mut o = json::Obj::new();
                    o.num(if frames { "frame" } else { "offset" }, position);
                    o.raw("anomaly", &anomaly_json(anomaly));
                    out.push_str(&o.finish());
                    out.push('\n');
                }
            }
        }
    }
    write_out(&out)?;
    Ok(u8::from(fail_on_anomaly && anomalies > 0))
}

// ---------------------------------------------------------------------------
// import

fn cmd_import(mut a: Args) -> CliResult {
    let mission = a.value(&["--mission"])?;
    let version = match a.value(&["--version"])? {
        None => None,
        Some(s) => Some(
            Version::parse(&s)
                .ok_or_else(|| usage_err(format!("--version `{s}` is not MAJOR.MINOR.PATCH")))?,
        ),
    };
    let endianness_arg = a.value(&["--endianness"])?;
    let endianness = match endianness_arg.as_deref() {
        None | Some("big") => Endianness::Big,
        Some("little") => Endianness::Little,
        Some(o) => {
            return Err(usage_err(format!(
                "--endianness `{o}` must be big or little"
            )))
        }
    };
    let cuc = a.value(&["--cuc"])?;
    let epoch_s = a.value(&["--epoch"])?;
    let time_code = match (cuc, epoch_s) {
        (None, None) => None,
        (None, Some(_)) => return Err(usage_err("--epoch needs --cuc")),
        (Some(c), e) => {
            let (co, fi) = c
                .split_once(',')
                .and_then(|(a, b)| {
                    Some((a.trim().parse::<u8>().ok()?, b.trim().parse::<u8>().ok()?))
                })
                .filter(|(co, fi)| (1..=7).contains(co) && *fi <= 10)
                .ok_or_else(|| {
                    usage_err(format!("--cuc `{c}` must be COARSE,FINE octets, e.g. 4,2"))
                })?;
            // CCSDS 301.0-B recommends the 1958 TAI epoch when none is given.
            let e = e.unwrap_or_else(|| "1958-01-01T00:00:00 TAI".into());
            let epoch = flightzen_core::time::parse_epoch(&e).ok_or_else(|| {
                usage_err(format!("--epoch `{e}` must be YYYY-MM-DDThh:mm:ss TAI"))
            })?;
            Some(TimeCode::Cuc {
                coarse_octets: co,
                fine_octets: fi,
                epoch,
            })
        }
    };
    let sheet = a.value(&["--sheet"])?;
    let out = a.value(&["-o", "--output"])?;
    let mut defines = std::collections::BTreeMap::new();
    for d in a.values(&["--define"])? {
        let (k, v) = d
            .split_once('=')
            .ok_or_else(|| usage_err(format!("--define `{d}` must be PKG/NAME=VALUE")))?;
        defines.insert(k.trim().to_string(), v.trim().to_string());
    }
    let mut structs = |flag: &str| -> Result<std::collections::BTreeMap<String, u16>, Fail> {
        let mut m = std::collections::BTreeMap::new();
        for v in a.values(&[flag])? {
            let (n, apid) = v
                .split_once('=')
                .and_then(|(n, x)| {
                    let x = x.trim();
                    let apid = match x.strip_prefix("0x").or_else(|| x.strip_prefix("0X")) {
                        Some(h) => u16::from_str_radix(h, 16).ok(),
                        None => x.parse().ok(),
                    }?;
                    (apid < 0x7FF).then(|| (n.trim().to_string(), apid))
                })
                .ok_or_else(|| {
                    usage_err(format!(
                        "{flag} `{v}` must be STRUCT=APID (APID below 0x7FF)"
                    ))
                })?;
            m.insert(n, apid);
        }
        Ok(m)
    };
    let packets = structs("--packet")?;
    let commands = structs("--command")?;
    let pos = a.positionals(64)?;
    let path = pos
        .first()
        .ok_or_else(|| usage_err("import needs an ICD file"))?;

    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let xml_root = |p: &str| -> Result<String, Fail> {
        let t = read_text(p)?;
        Ok(flightzen_core::xml::parse(&t)
            .map(|r| r.name)
            .unwrap_or_default())
    };
    let is_xml = matches!(ext.as_str(), "xml" | "xtce");
    let is_json = ext == "json";
    let is_c = matches!(ext.as_str(), "h" | "hpp" | "hh");
    if (!packets.is_empty() || !commands.is_empty()) && !is_c {
        return Err(usage_err(
            "--packet and --command are only used for C headers",
        ));
    }
    if pos.len() > 1 && !is_c && !(is_xml && xml_root(path)? != "SpaceSystem") {
        return Err(usage_err(
            "several input files are only accepted for EDS and C headers",
        ));
    }
    if !defines.is_empty() && !is_xml {
        return Err(usage_err("--define is only used for EDS"));
    }
    let imported = if is_c {
        let texts = pos
            .iter()
            .map(|p| read_text(p))
            .collect::<Result<Vec<_>, _>>()?;
        let sources: Vec<eds::Source<'_>> = pos
            .iter()
            .zip(&texts)
            .map(|(label, text)| eds::Source { label, text })
            .collect();
        let opts = cheader::CHeaderOptions {
            name: mission
                .ok_or_else(|| usage_err("import needs --mission <NAME> for C headers"))?,
            version: version.unwrap_or(Version::new(0, 1, 0)),
            endianness: endianness_arg.as_ref().map(|_| endianness),
            time_code,
            packets,
            commands,
        };
        cheader::import(&sources, opts).map_err(|e| input_err(e.to_string()))?
    } else if is_json {
        let opts = fprime::FprimeOptions {
            name: mission,
            version,
        };
        fprime::import(&read_text(path)?, opts).map_err(|e| input_err(format!("{path}: {e}")))?
    } else if is_xml && xml_root(path)? != "SpaceSystem" {
        let texts = pos
            .iter()
            .map(|p| read_text(p))
            .collect::<Result<Vec<_>, _>>()?;
        let sources: Vec<eds::Source<'_>> = pos
            .iter()
            .zip(&texts)
            .map(|(label, text)| eds::Source { label, text })
            .collect();
        let opts = eds::EdsOptions {
            name: mission,
            version,
            time_code,
            defines,
        };
        eds::import(&sources, opts).map_err(|e| input_err(e.to_string()))?
    } else if is_xml {
        let opts = xtce::XtceOptions {
            name: mission,
            version,
            endianness: endianness_arg.map(|_| endianness),
            time_code,
        };
        xtce::import(&read_text(path)?, opts).map_err(|e| input_err(format!("{path}: {e}")))?
    } else {
        let rows = match ext.as_str() {
            "xlsx" | "xlsm" | "xls" | "ods" => read_sheet(path, sheet.as_deref())?,
            _ => {
                icd::parse_csv(&read_text(path)?).map_err(|e| input_err(format!("{path}: {e}")))?
            }
        };
        let info = icd::MissionInfo {
            name: mission.ok_or_else(|| usage_err("import needs --mission <NAME>"))?,
            version: version.unwrap_or(Version::new(0, 1, 0)),
            endianness,
            time_code,
        };
        icd::import_rows(&rows, info).map_err(|e| input_err(format!("{path}: {e}")))?
    };
    for n in &imported.notes {
        eprintln!("note: {n}");
    }
    let d = &imported.dictionary;
    let file_name = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path);
    let text = format!(
        "# Imported by flightzen from {file_name}.\n# Review before use: add [mission].time_code, secondary headers and lengths.\n\n{}",
        dict::to_string(d)
    );
    match out {
        Some(o) => std::fs::write(&o, text).map_err(|e| input_err(format!("{o}: {e}")))?,
        None => write_out(&text)?,
    }
    let diags = lint::lint(d);
    let errors = lint::error_count(&diags);
    eprintln!(
        "imported {} packets ({} parameters), {} commands; lint: {} error(s), {} warning(s)",
        d.packets.len(),
        d.parameter_count(),
        d.commands.len(),
        errors,
        diags.len() - errors
    );
    Ok(0)
}

#[cfg(feature = "xlsx")]
fn read_sheet(path: &str, sheet: Option<&str>) -> Result<Vec<Vec<String>>, Fail> {
    xlsx::read(path, sheet).map_err(|e| input_err(format!("{path}: {e}")))
}

#[cfg(not(feature = "xlsx"))]
fn read_sheet(path: &str, _sheet: Option<&str>) -> Result<Vec<Vec<String>>, Fail> {
    Err(input_err(format!(
        "{path}: this flightzen was built without XLSX support (feature `xlsx`); export the sheet as CSV"
    )))
}

// ---------------------------------------------------------------------------
// explain

fn cmd_explain(mut a: Args) -> CliResult {
    let dict_path = a.value(&["--dict", "-d"])?;
    let input = a.value(&["--input", "-i"])?;
    let format = a.value(&["--format"])?.unwrap_or_else(|| "text".into());
    let binary = a.flag(&["--binary"]);
    let mode = match (a.flag(&["--packets"]), a.flag(&["--frames"])) {
        (true, true) => return Err(usage_err("choose one of --packets and --frames")),
        (true, false) => explain::Mode::Packets,
        (false, true) => explain::Mode::Frames,
        (false, false) => explain::Mode::Auto,
    };
    // Hex digits may be passed as arguments, so accept anything positional.
    let hex_args: Vec<String> = std::mem::take(&mut a.items);
    let d = dict_path.as_deref().map(load_dict).transpose()?;
    let bytes = match (input, hex_args.as_slice()) {
        (Some(_), [_, ..]) => return Err(usage_err("give hex arguments or --input, not both")),
        (Some(path), []) if binary => read_bytes(&path)?,
        (Some(path), []) => {
            hex::decode(&read_text(&path)?).map_err(|e| input_err(format!("{path}: {e}")))?
        }
        (None, []) | (None, [_]) if binary => read_bytes("-")?,
        (None, []) => {
            hex::decode(&read_text("-")?).map_err(|e| input_err(format!("stdin: {e}")))?
        }
        (None, [one]) if one == "-" => {
            hex::decode(&read_text("-")?).map_err(|e| input_err(format!("stdin: {e}")))?
        }
        (None, many) => {
            hex::decode(&many.join(" ")).map_err(|e| input_err(format!("hex argument: {e}")))?
        }
    };
    let e = explain::explain(&bytes, d.as_ref(), mode);
    match format.as_str() {
        "text" => write_out(&(e.to_text() + "\n"))?,
        "json" => write_out(&(e.to_json() + "\n"))?,
        other => return Err(usage_err(format!("unknown explain format `{other}`"))),
    }
    let bad = !e.problems.is_empty()
        || e.sections.iter().flat_map(|s| &s.rows).any(|r| {
            r.problem
                .as_deref()
                .is_some_and(|p| !p.starts_with("WARN") && !p.starts_with("ALARM"))
        });
    Ok(u8::from(bad))
}

// ---------------------------------------------------------------------------
// diff

fn bump_text(b: diff::Bump) -> &'static str {
    match b {
        diff::Bump::None => "no bump",
        diff::Bump::Patch => "a patch bump",
        diff::Bump::Minor => "a minor bump",
        diff::Bump::Major => "a major bump",
        diff::Bump::Downgrade => "a downgrade",
    }
}

fn cmd_diff(mut a: Args) -> CliResult {
    let format = a.value(&["--format"])?.unwrap_or_else(|| "text".into());
    let allow_breaking = a.flag(&["--allow-breaking"]);
    let no_version_check = a.flag(&["--no-version-check"]);
    let pos = a.positionals(2)?;
    let [old_path, new_path] = pos.as_slice() else {
        return Err(usage_err("diff needs <OLD> and <NEW> dictionaries"));
    };
    let old_text = read_text(old_path)?;
    let old = match dict::from_str(&old_text) {
        Ok(d) => d,
        Err(e) => {
            if let Some(issue) = load_issue(&format, old_path, &e) {
                write_out(&if format == "gitlab" {
                    format!("[{issue}]\n")
                } else {
                    issue
                })?;
            }
            return Err(input_err(format!("{old_path}: {e}")));
        }
    };
    let new_text = read_text(new_path)?;
    let new = match dict::from_str(&new_text) {
        Ok(d) => d,
        Err(e) => {
            if let Some(issue) = load_issue(&format, new_path, &e) {
                write_out(&if format == "gitlab" {
                    format!("[{issue}]\n")
                } else {
                    issue
                })?;
            }
            return Err(input_err(format!("{new_path}: {e}")));
        }
    };
    let r = diff::diff(&old, &new);
    let breaking = r.count(diff::Class::Breaking);
    let version_ok = no_version_check || r.version_ok();
    let breaking_ok = breaking == 0 || (allow_breaking && r.bump() == diff::Bump::Major);
    let fail = !version_ok || !breaking_ok;
    let class = r.class().map_or("NONE", diff::Class::as_str);
    let mut s = String::new();
    match format.as_str() {
        "text" => {
            for c in &r.changes {
                let _ = writeln!(s, "{c}");
            }
            if !r.changes.is_empty() {
                s.push('\n');
            }
            let _ = writeln!(
                s,
                "{}: {} {} -> {}: {class} ({breaking} breaking, {} minor, {} patch)",
                if fail { "FAIL" } else { "ok" },
                new.mission.name,
                r.old_version,
                r.new_version,
                r.count(diff::Class::Minor),
                r.count(diff::Class::Patch),
            );
            let _ = writeln!(
                s,
                "version: declares {}, changes need {}{}",
                bump_text(r.bump()),
                bump_text(r.required_bump()),
                if no_version_check {
                    " (not checked)"
                } else if r.version_ok() {
                    ""
                } else {
                    " (FAIL)"
                }
            );
            if breaking > 0 && !breaking_ok {
                let _ = writeln!(
                    s,
                    "breaking changes are not allowed{}",
                    if allow_breaking {
                        " without a major version bump"
                    } else {
                        " (pass --allow-breaking with a major version bump)"
                    }
                );
            }
        }
        "json" => {
            let mut o = json::Obj::new();
            o.str("class", class);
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
            o.raw("changes", &format!("[{}]", changes.join(",")));
            s.push_str(&o.finish());
            s.push('\n');
        }
        "github" | "gitlab" => {
            let mut issues = Vec::new();
            let mut emit = |level: &str, title: &str, path: &str, msg: &str| {
                let line = ci::locate(&new_text, path);
                if format == "github" {
                    s.push_str(&ci::github(level, new_path, line, title, msg));
                } else {
                    let sev = match level {
                        "error" => "critical",
                        "warning" => "major",
                        _ => "info",
                    };
                    issues.push(ci::gitlab(title, sev, new_path, line, msg));
                }
            };
            for c in &r.changes {
                let level = match c.class {
                    diff::Class::Breaking if !breaking_ok => "error",
                    diff::Class::Breaking => "warning",
                    _ => "notice",
                };
                let title = format!("{} change", c.class.as_str());
                emit(
                    level,
                    &title,
                    &c.path,
                    &format!("{}: {}", c.path, c.message),
                );
            }
            if !version_ok {
                emit(
                    "error",
                    "version bump",
                    "mission.version",
                    &format!(
                        "version {} -> {} declares {}, but the changes need {}",
                        r.old_version,
                        r.new_version,
                        bump_text(r.bump()),
                        bump_text(r.required_bump())
                    ),
                );
            }
            if format == "gitlab" {
                let _ = writeln!(s, "[{}]", issues.join(","));
            }
        }
        other => return Err(usage_err(format!("unknown diff format `{other}`"))),
    }
    write_out(&s)?;
    Ok(u8::from(fail))
}

// ---------------------------------------------------------------------------
// gen

fn cmd_gen(mut a: Args) -> CliResult {
    let target = a
        .value(&["--target", "-t"])?
        .ok_or_else(|| usage_err("gen needs --target c|python|xtce"))?;
    let out = a.value(&["-o", "--output"])?;
    let pos = a.positionals(1)?;
    let path = pos
        .first()
        .ok_or_else(|| usage_err("gen needs a dictionary file"))?;
    let gen: fn(&Dictionary) -> String = match target.as_str() {
        "c" => codegen::c::generate,
        "python" | "py" => codegen::python::generate,
        "xtce" => codegen::xtce::generate,
        other => return Err(usage_err(format!("unknown target `{other}`"))),
    };
    let d = load_dict(path)?;
    let errors = lint::error_count(&lint::lint(&d));
    if errors > 0 {
        eprintln!("{path}: {errors} lint error(s); run `flightzen lint {path}` and fix them first");
        return Ok(1);
    }
    let code = gen(&d);
    match out {
        Some(o) => std::fs::write(&o, code).map_err(|e| input_err(format!("{o}: {e}")))?,
        None => write_out(&code)?,
    }
    Ok(0)
}

// fmt / rules

fn cmd_fmt(mut a: Args) -> CliResult {
    let check = a.flag(&["--check"]);
    let write = a.flag(&["--write", "-w"]);
    let paths = a.positionals(usize::MAX)?;
    if paths.is_empty() {
        return Err(usage_err("fmt needs a dictionary file"));
    }
    if paths.len() > 1 && !check && !write {
        return Err(usage_err("fmt with several files needs --check or --write"));
    }
    let mut differ = false;
    for path in &paths {
        let text = read_text(path)?;
        let canonical = dict::reformat(&text).map_err(|e| input_err(format!("{path}: {e}")))?;
        if check {
            if canonical != text {
                eprintln!("{path}: not in canonical form (run `flightzen fmt --write {path}`)");
                differ = true;
            }
        } else if write {
            if canonical != text {
                std::fs::write(path, canonical).map_err(|e| input_err(format!("{path}: {e}")))?;
            }
        } else {
            write_out(&canonical)?;
        }
    }
    Ok(u8::from(differ))
}

/// `flightzen completions bash|zsh|fish|powershell`: shell completion script.
fn cmd_completions(a: Args) -> CliResult {
    let pos = a.positionals(1)?;
    let Some(shell) = pos.first() else {
        return Err(usage_err(
            "completions needs a shell: bash|zsh|fish|powershell",
        ));
    };
    match completions::script(shell) {
        Some(s) => {
            write_out(s)?;
            Ok(0)
        }
        None => Err(usage_err(format!(
            "unknown shell `{shell}` (try bash, zsh, fish or powershell)"
        ))),
    }
}

fn cmd_rules() -> CliResult {
    let mut s = String::new();
    for (code, what) in lint::RULES {
        let _ = writeln!(s, "{code}  {what}");
    }
    write_out(&s)?;
    Ok(0)
}

fn run(argv: Vec<String>) -> CliResult {
    let mut it = argv.into_iter();
    let cmd = it.next();
    let args = Args {
        items: it.collect(),
    };
    match cmd.as_deref() {
        None | Some("-h" | "--help" | "help") => {
            write_out(USAGE)?;
            Ok(0)
        }
        Some("-V" | "--version") => {
            write_out(&format!(
                "flightzen {} (dictionary model v{})\n",
                env!("CARGO_PKG_VERSION"),
                flightzen_core::MODEL_VERSION
            ))?;
            Ok(0)
        }
        Some("lint") => cmd_lint(args),
        Some("decode") => cmd_decode(args),
        Some("import") => cmd_import(args),
        Some("diff") => cmd_diff(args),
        Some("explain") => cmd_explain(args),
        Some("fmt") => cmd_fmt(args),
        Some("gen") => cmd_gen(args),
        Some("completions") => cmd_completions(args),
        Some("rules") => cmd_rules(),
        Some(other) => Err(usage_err(format!("unknown command `{other}`"))),
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => ExitCode::from(code),
        Err(Fail(msg, code)) => {
            eprintln!("error: {msg}");
            ExitCode::from(code)
        }
    }
}
