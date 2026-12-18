//! `flightzen` command-line interface.
//!
//! FlightZen: spacecraft packet dictionaries as code.

use flightzen_core::decode::{Decoder, Event};
use flightzen_core::lint;
use flightzen_core::{
    book, cheader, codegen, dict, diff, eds, explain, fprime, hex, icd, json, migrate, report, sig,
    sim, tm, verify, xtce, Dictionary, Endianness, FrameConfig, TimeCode, Version,
};
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

mod ci;
mod completions;
#[cfg(feature = "xlsx")]
mod xlsx;

const USAGE: &str = "\
FlightZen: spacecraft packet dictionaries as code

Usage:
  flightzen init [<FILE>] [--name <NAME>] [--version <SEMVER>]
                 [--endianness big|little] [--spacecraft-id <N>]
                 [--packet <NAME>=<APID>]... [--command <NAME>=<APID>]...
                 [--force] [-o <OUT>]
  flightzen lint <DICT>... [--format text|json|github|gitlab] [--deny-warnings]
  flightzen decode --dict <DICT> [INPUT|-] [--frames] [--binary]
                   [--format jsonl|csv] [--keep-idle] [--fail-on-anomaly]
  flightzen verify --dict <DICT> [INPUT|-] [--frames] [--binary]
                   [--golden <FILE>] [--bless] [--keep-idle]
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
  flightzen gen <DICT> --target c|python|xtce|xtce13 [-o <OUT>]
  flightzen book <DICT> [-o <OUT>]
  flightzen sim --dict <DICT> [NAME]... [--count N] [--seed S]
                [--frames [--vcid N]] [--binary]
  flightzen keygen <KEYFILE>
  flightzen sign <DICT> [--key <KEYFILE>] [-o <OUT>]
  flightzen completions bash|zsh|fish|powershell
  flightzen rules
  flightzen --help | --version

init writes a starter dictionary — a [mission] block plus optional packet
and command stubs — so a new mission has a lint-clean file to fill in
instead of a blank page. It refuses to overwrite without --force.

Input for decode and verify is hex text by default (whitespace and #
comments ignored); use --binary for raw bytes. --frames reads TM, AOS or
TC or USLP frames as laid out in the [mission] frame key
(tm_frame, aos_frame, tc_frame, uslp_frame).

gen writes code from the dictionary: a C99 header, a Python 3 module (stdlib
only) or an XTCE 1.2 document. It refuses a dictionary with lint errors.

book writes the data book: a Markdown ICD — mission block, calibrations and
a field or argument table per packet and command. Deterministic, so it
diffs cleanly in git. It refuses a dictionary with lint errors.

--format github prints GitHub Actions annotations; --format gitlab prints a
GitLab Code Quality report. Both point at the line in the dictionary.

explain prints a bit-by-bit breakdown of packets (or frames). Without
--dict it explains headers only.

diff classifies changes as PATCH / MINOR / BREAKING. It exits 1 on any
BREAKING change (use --allow-breaking to accept them when the version has a
major bump) and when the dictionary version bump is too small for the
changes (skip with --no-version-check).

verify decodes a recorded capture and compares it with a committed golden
file — <INPUT>.golden.jsonl unless --golden says otherwise. It exits 1
when a decoded value moved: diff guards the schema, verify guards the
data. Re-record goldens with --bless — treat that as a review event:
read the reported differences first.

sim generates valid synthetic packets from the dictionary — every packet
when no NAME is given, or the named packets and commands. Values are
seeded (--seed makes runs reproducible), honour enums, id matches,
defaults and limit/range bands. Output is hex text — `sim | decode`
pipelines directly — or raw bytes with --binary. --frames packs packets
into frames per [mission].tm_frame or aos_frame (telemetry downlink) or
tc_frame (telecommand uplink); uslp_frame follows its `uplink` flag.

Exit codes: 0 ok, 1 findings (lint errors, breaking or under-versioned diff,
anomalies with --fail-on-anomaly, fmt --check differences, verify
differences), 2 usage or input error.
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
    compose_dict(&text, path)
}

/// Parses `text` and resolves its `import` list relative to `path`'s
/// directory — the merged dictionary every command works on. A `[signature]`
/// on the file itself is verified first: a signed dictionary that fails
/// verification refuses to load anywhere.
fn compose_dict(text: &str, path: &str) -> Result<Dictionary, Fail> {
    let own = dict::from_str(text).map_err(|e| input_err(format!("{path}: {e}")))?;
    if own.signature.is_some() {
        sig::verify_dictionary(&own).map_err(|msg| input_err(format!("{path}: {msg}")))?;
    }
    dict::compose(text, path, &mut |p| {
        std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
    })
    .map_err(|e| input_err(format!("{path}: {e}")))
}

/// One formatted finding for a dictionary load failure, in a CI output
/// format. `None` for "text", which reports the error on stderr instead.
fn load_issue(format: &str, path: &str, e: &dict::DictError) -> Option<String> {
    let msg = format!("{path}: {e}");
    match format {
        "github" => Some(ci::github("error", path, e.line, "dictionary", &msg)),
        "gitlab" => Some(ci::gitlab("dictionary", "critical", path, e.line, &msg)),
        "json" => Some(report::parse_issue_json(path, e) + "\n"),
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
        let d = match dict::compose(&text, path, &mut |p| {
            std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
        }) {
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
        let mut diags = lint::lint(&d);
        // A signed file whose signature fails is an FZ022 finding (the
        // composed model drops signatures, so check the file's own form).
        if let Ok(own) = dict::from_str(&text) {
            if own.signature.is_some() {
                if let Err(msg) = sig::verify_dictionary(&own) {
                    diags.push(lint::Diagnostic {
                        code: "FZ022",
                        severity: lint::Severity::Error,
                        path: "signature".into(),
                        message: msg.into(),
                    });
                    diags.sort_by(|a, b| {
                        (a.severity, &a.path, a.code, &a.message)
                            .cmp(&(b.severity, &b.path, b.code, &b.message))
                    });
                }
            }
        }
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
                let file = (paths.len() > 1).then_some(path.as_str());
                for x in &diags {
                    s.push_str(&report::lint_finding_json(x, file, Some(&text)));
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
                        flightzen_core::locate::line(&text, &x.path),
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
                        flightzen_core::locate::line(&text, &x.path),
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

/// Shared input handling for `decode` and `verify`: hex text or `--binary`
/// bytes, space packets or `--frames`, decoded against `d`.
fn decode_events<'d>(
    d: &'d Dictionary,
    dict_path: &str,
    input: &str,
    frames: bool,
    binary: bool,
    keep_idle: bool,
) -> Result<Vec<Event<'d>>, Fail> {
    let bytes = if binary {
        read_bytes(input)?
    } else {
        hex::decode(&read_text(input)?).map_err(|e| input_err(format!("{input}: {e}")))?
    };
    let mut dec = Decoder::new(d);
    dec.keep_idle = keep_idle;
    let events = if frames {
        let cfg = d.mission.frame.ok_or_else(|| {
            input_err(format!(
                "{dict_path}: --frames needs a [mission] frame key (tm_frame, aos_frame, tc_frame, uslp_frame) in the dictionary"
            ))
        })?;
        dec.decode_frames(&bytes, &cfg)
    } else {
        dec.decode_packets(&bytes)
    };
    Ok(events)
}

fn cmd_init(mut a: Args) -> CliResult {
    let name = a.value(&["--name"])?.unwrap_or_else(|| "Mission".into());
    let version_s = a.value(&["--version"])?;
    let version = match version_s {
        None => Version::new(0, 1, 0),
        Some(s) => Version::parse(&s)
            .ok_or_else(|| usage_err(format!("--version `{s}` is not MAJOR.MINOR.PATCH")))?,
    };
    let endianness = match a.value(&["--endianness"])?.as_deref() {
        None | Some("big") => Endianness::Big,
        Some("little") => Endianness::Little,
        Some(o) => {
            return Err(usage_err(format!(
                "--endianness `{o}` must be big or little"
            )))
        }
    };
    let scid_s = a.value(&["--spacecraft-id"])?;
    let spacecraft_id = match scid_s {
        None => None,
        Some(s) => {
            let v = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                Some(h) => u16::from_str_radix(h, 16).ok(),
                None => s.parse().ok(),
            };
            match v {
                Some(v) if v < 0x400 => Some(v),
                _ => {
                    return Err(usage_err(format!(
                        "--spacecraft-id `{s}` must be a number below 0x400"
                    )))
                }
            }
        }
    };
    let force = a.flag(&["--force"]);
    let out = a.value(&["-o", "--output"])?;

    let mut structs = |flag: &str| -> Result<Vec<(String, u16)>, Fail> {
        let mut v = Vec::new();
        for s in a.values(&[flag])? {
            let (n, apid) = s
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
                    usage_err(format!("{flag} `{s}` must be NAME=APID (APID below 0x7FF)"))
                })?;
            v.push((n, apid));
        }
        Ok(v)
    };
    let packets = structs("--packet")?;
    let commands = structs("--command")?;
    let pos = a.positionals(1)?;
    let file = out
        .or_else(|| pos.into_iter().next())
        .unwrap_or_else(|| "mission.flightzen".into());
    if Path::new(&file).exists() && !force {
        return Err(usage_err(format!(
            "{file} exists; pass --force to overwrite"
        )));
    }

    let mut t = String::new();
    let _ = writeln!(
        t,
        "# {name} — FlightZen packet dictionary.\n\
         #\n\
         # Generated by `flightzen init`. This file is the source of truth for\n\
         # the mission's telemetry and telecommand layouts: lint it, diff it in\n\
         # CI, and generate decoders and the data book from it.\n\
         # Format reference: docs/dictionary-format.md\n"
    );
    let _ = writeln!(t, "\n[mission]");
    let _ = writeln!(t, "name = {}", flightzen_core::toml::quote(&name));
    let _ = writeln!(
        t,
        "version = {}",
        flightzen_core::toml::quote(&version.to_string())
    );
    let _ = writeln!(
        t,
        "endianness = {}",
        flightzen_core::toml::quote(match endianness {
            Endianness::Big => "big",
            Endianness::Little => "little",
        })
    );
    if let Some(id) = spacecraft_id {
        let _ = writeln!(t, "spacecraft_id = {id:#06X}");
    }
    let _ = writeln!(
        t,
        "\n# Onboard time code for secondary headers (CUC 4+2 octets, TAI epoch).\n\
         # Adjust coarse/fine octets and epoch to the mission standard, or delete\n\
         # this line if packets carry no onboard time.\n\
         time_code = {{ kind = \"CUC\", coarse_octets = 4, fine_octets = 2, epoch = \"1958-01-01T00:00:00 TAI\" }}"
    );

    if !packets.is_empty() {
        let _ = writeln!(
            t,
            "\n# --- Telemetry packets ----------------------------------------------------\n\
             # One [[packet]] per downlink packet. Field offsets are in bits from the\n\
             # start of the packet data field — after the CCSDS primary header and any\n\
             # secondary_header. See docs/dictionary-format.md.\n"
        );
        for (n, apid) in &packets {
            let _ = writeln!(
                t,
                "\n[[packet]]\nname = {}\napid = {apid}\n\n  \
                 # TODO: replace with the packet's real fields — it needs at least\n  \
                 # one octet of data to lint clean.\n  \
                 [[packet.field]]\n  name = \"flags\"\n  offset_bits = 0\n  type = \"u8\"\n",
                flightzen_core::toml::quote(n)
            );
        }
    }
    if !commands.is_empty() {
        let _ = writeln!(
            t,
            "\n# --- Telecommands ---------------------------------------------------------\n\
             # [[command]] entries are uplink packets; arguments go in\n\
             # [[command.argument]] blocks.\n"
        );
        for (n, apid) in &commands {
            let _ = writeln!(
                t,
                "\n[[command]]\nname = {}\napid = {apid}\n",
                flightzen_core::toml::quote(n)
            );
        }
    }

    std::fs::write(&file, &t).map_err(|e| input_err(format!("{file}: {e}")))?;
    let np = packets.len();
    let nc = commands.len();
    write_out(&format!(
        "wrote {file}: {name} v{version} — {np} packet(s), {nc} command(s)\n\
         next: flightzen lint {file}\n"
    ))?;
    Ok(0)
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
    let events = decode_events(&d, &dict_path, input, frames, binary, keep_idle)?;

    let out = if format == "csv" {
        report::events_csv(&events)
    } else {
        report::events_jsonl(&events, &d, frames)
    };
    let anomalies = report::anomaly_count(&events);
    write_out(&out)?;
    Ok(u8::from(fail_on_anomaly && anomalies > 0))
}

// ---------------------------------------------------------------------------
// verify

fn cmd_verify(mut a: Args) -> CliResult {
    let dict_path = a
        .value(&["--dict", "-d"])?
        .ok_or_else(|| usage_err("verify needs --dict <DICT>"))?;
    let golden = a.value(&["--golden"])?;
    let bless = a.flag(&["--bless"]);
    let frames = a.flag(&["--frames"]);
    let binary = a.flag(&["--binary"]);
    let keep_idle = a.flag(&["--keep-idle"]);
    let pos = a.positionals(1)?;
    let input = pos.first().map_or("-", String::as_str);
    let golden_path = match golden {
        Some(g) => g,
        None if input == "-" => {
            return Err(usage_err("verify from stdin needs --golden <FILE>"));
        }
        None => format!("{input}.golden.jsonl"),
    };

    let d = load_dict(&dict_path)?;
    let events = decode_events(&d, &dict_path, input, frames, binary, keep_idle)?;
    let jsonl = report::events_jsonl(&events, &d, frames);

    if bless {
        std::fs::write(&golden_path, &jsonl)
            .map_err(|e| input_err(format!("{golden_path}: {e}")))?;
        let mut s = String::new();
        let _ = writeln!(s, "blessed {} event(s) -> {golden_path}", events.len());
        write_out(&s)?;
        return Ok(0);
    }

    let golden_text = match std::fs::read_to_string(&golden_path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(input_err(format!(
                "{golden_path}: no golden file — record one with `flightzen verify --dict {dict_path} {input} --bless`"
            )));
        }
        Err(e) => return Err(input_err(format!("{golden_path}: {e}"))),
    };
    let diffs = verify::compare(&golden_text, &jsonl)
        .map_err(|e| input_err(format!("{golden_path}: {e}")))?;
    let mut s = String::new();
    if diffs.is_empty() {
        let _ = writeln!(s, "ok: {} event(s) match {golden_path}", events.len());
        write_out(&s)?;
        return Ok(0);
    }
    const MAX_DIFFS: usize = 20;
    let _ = writeln!(s, "FAIL: {} difference(s) vs {golden_path}", diffs.len());
    for d in diffs.iter().take(MAX_DIFFS) {
        let _ = writeln!(s, "  {}: {} -> {}", d.path, d.expected, d.actual);
    }
    if diffs.len() > MAX_DIFFS {
        let _ = writeln!(s, "  … and {} more", diffs.len() - MAX_DIFFS);
    }
    let _ = writeln!(
        s,
        "review the changes, then re-record with `flightzen verify --dict {dict_path} {input} --bless`"
    );
    write_out(&s)?;
    Ok(1)
}

// ---------------------------------------------------------------------------
// sim

/// A definition `sim` can emit.
enum SimDef<'d> {
    Telemetry(&'d flightzen_core::Packet),
    Command(&'d flightzen_core::Command),
}

/// A seed for runs that do not pass --seed: wall-clock nanos mixed with the
/// pid. Determinism across machines is a --seed property, not a default.
fn entropy_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ ((std::process::id() as u64) << 32)
}

fn cmd_sim(mut a: Args) -> CliResult {
    let dict_path = a
        .value(&["--dict", "-d"])?
        .ok_or_else(|| usage_err("sim needs --dict <DICT>"))?;
    let count = match a.value(&["--count", "-n"])? {
        Some(s) => s
            .parse::<u32>()
            .map_err(|_| usage_err(format!("--count `{s}` is not a number")))?,
        None => 1,
    };
    let seed = match a.value(&["--seed"])? {
        Some(s) => s
            .parse::<u64>()
            .map_err(|_| usage_err(format!("--seed `{s}` is not a number")))?,
        None => entropy_seed(),
    };
    let frames = a.flag(&["--frames"]);
    let binary = a.flag(&["--binary"]);
    let vcid_arg = a.value(&["--vcid"])?;
    let vcid = match &vcid_arg {
        Some(s) => s
            .parse::<u8>()
            .map_err(|_| usage_err(format!("--vcid `{s}` is not an octet")))?,
        None => 0,
    };
    if vcid_arg.is_some() && !frames {
        return Err(usage_err("--vcid only makes sense with --frames"));
    }
    let names = a.positionals(usize::MAX)?;

    let d = load_dict(&dict_path)?;
    let mut sel: Vec<SimDef> = Vec::new();
    if names.is_empty() {
        sel.extend(d.packets.iter().map(SimDef::Telemetry));
        // A command-only dictionary still simulates — the TC uplink path
        // needs them as much as the downlink needs telemetry.
        if sel.is_empty() {
            sel.extend(d.commands.iter().map(SimDef::Command));
        }
        if sel.is_empty() {
            eprintln!("note: {dict_path} declares no telemetry packets or commands");
        }
    } else {
        for n in &names {
            let p = d.packets.iter().find(|p| &p.name == n);
            let c = d.commands.iter().find(|c| &c.name == n);
            match (p, c) {
                (Some(_), Some(_)) => {
                    return Err(usage_err(format!(
                        "`{n}` names both a packet and a command — rename one"
                    )))
                }
                (Some(p), None) => sel.push(SimDef::Telemetry(p)),
                (None, Some(c)) => sel.push(SimDef::Command(c)),
                (None, None) => return Err(usage_err(format!("no packet or command named `{n}`"))),
            }
        }
    }
    let cfg = if frames {
        let cfg = d.mission.frame.ok_or_else(|| {
            input_err(format!(
                "{dict_path}: --frames needs a [mission] frame key (tm_frame, aos_frame, tc_frame, uslp_frame) in the dictionary"
            ))
        })?;
        let has_cmds = sel.iter().any(|d| matches!(d, SimDef::Command(_)));
        let has_tm = sel.iter().any(|d| matches!(d, SimDef::Telemetry(_)));
        match &cfg {
            FrameConfig::Tc(_) if has_tm => {
                return Err(usage_err(
                    "--frames on a TC uplink carries telecommand; telemetry cannot be framed",
                ))
            }
            FrameConfig::Tm(_) | FrameConfig::Aos(_) if has_cmds => {
                return Err(usage_err(
                    "--frames carries telemetry; commands cannot be framed",
                ))
            }
            FrameConfig::Uslp(u) => {
                if u.uplink && has_tm {
                    return Err(usage_err(
                        "--frames on a USLP uplink carries telecommand; telemetry cannot be framed",
                    ));
                }
                if !u.uplink && has_cmds {
                    return Err(usage_err(
                        "--frames on a USLP downlink carries telemetry; commands cannot be framed",
                    ));
                }
            }
            _ => {}
        }
        let max_vc = match &cfg {
            FrameConfig::Tm(_) => 7,
            FrameConfig::Aos(_) | FrameConfig::Tc(_) | FrameConfig::Uslp(_) => 63,
        };
        if vcid > max_vc {
            return Err(usage_err(format!("--vcid {vcid} exceeds 0..={max_vc}")));
        }
        let _ = d.mission.spacecraft_id.ok_or_else(|| {
            input_err(format!(
                "{dict_path}: --frames needs [mission].spacecraft_id in the dictionary"
            ))
        })?;
        Some(cfg)
    } else {
        None
    };

    let mut sim = sim::Sim::with_seed(&d, seed);
    let mut packets = Vec::new();
    for def in &sel {
        for _ in 0..count {
            let pkt = match def {
                SimDef::Telemetry(p) => sim
                    .packet(p)
                    .map_err(|e| input_err(format!("packet `{}`: {e:?}", p.name)))?,
                SimDef::Command(c) => sim
                    .command(c)
                    .map_err(|e| input_err(format!("command `{}`: {e:?}", c.name)))?,
            };
            packets.push(pkt);
        }
    }

    if binary {
        let mut out = Vec::new();
        match cfg {
            Some(cfg) => out.extend_from_slice(&sim::frames(
                &cfg,
                d.mission.spacecraft_id.unwrap_or(0),
                vcid,
                &packets,
            )),
            None => packets.iter().for_each(|p| out.extend_from_slice(p)),
        }
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(&out)
            .and_then(|_| stdout.flush())
            .map_err(|e| input_err(format!("stdout: {e}")))?;
        return Ok(0);
    }
    let mut s = String::new();
    match cfg {
        // One hex line per frame; chunk length covers the optional ASM.
        Some(cfg) => {
            let stream = sim::frames(&cfg, d.mission.spacecraft_id.unwrap_or(0), vcid, &packets);
            let flen = cfg.length() as usize + if cfg.asm() { tm::ASM.len() } else { 0 };
            for f in stream.chunks(flen) {
                let _ = writeln!(s, "{}", hex::encode(f));
            }
        }
        None => {
            for p in &packets {
                let _ = writeln!(s, "{}", hex::encode(p));
            }
        }
    }
    write_out(&s)?;
    Ok(0)
}

// ---------------------------------------------------------------------------
// import

/// Inserts `# flattened: <type> <path> <span>` comments before the
/// `[[packet.field]]`/`[[command.arg]]` tables `import --flatten`
/// marked, so `fmt --migrate` can fold the run back into `[[type]]`.
fn inject_flatten_markers(toml: &str, marks: &[icd::FlattenMark]) -> String {
    use std::collections::HashMap;
    if marks.is_empty() {
        return toml.to_string();
    }
    let map: HashMap<(&str, &str), &icd::FlattenMark> = marks
        .iter()
        .map(|m| ((m.owner.as_str(), m.member.as_str()), m))
        .collect();
    let mut out = String::with_capacity(toml.len() + marks.len() * 48);
    let mut owner = String::new();
    let mut owner_kind = String::new();
    let mut member_of: Option<String> = None; // table kind awaiting `name`
    let mut held: Option<String> = None; // deferred `[[*.field]]`/`[[*.arg]]` header
    for line in toml.lines() {
        let t = line.trim_start();
        if t == "[[packet]]" || t == "[[command]]" {
            member_of = None;
            held = None;
            if let Some(v) = t.strip_prefix("[[").and_then(|r| r.split(']').next()) {
                member_of = Some(format!("owner:{v}"));
                owner_kind = v.to_string();
            }
        } else if t == "[[packet.field]]" || t == "[[command.arg]]" {
            member_of = Some("member".into());
            held = Some(line.to_string());
            continue;
        } else if t.starts_with("[[") {
            member_of = None;
            held = None;
        }
        if let Some(kind) = &member_of {
            if kind == "member" && t.starts_with("name") {
                let name = t
                    .split_once('"')
                    .and_then(|(_, r)| r.split_once('"'))
                    .map(|(v, _)| v)
                    .unwrap_or("");
                if let Some(h) = held.take() {
                    if let Some(m) = map.get(&(owner.as_str(), name)) {
                        out.push_str(&format!(
                            "  # flattened: {} {} {}\n",
                            m.ty, m.path, m.span_bits
                        ));
                    }
                    out.push_str(&h);
                    out.push('\n');
                }
                member_of = None;
            } else if kind.starts_with("owner:") && t.starts_with("name") {
                let n = t
                    .split_once('"')
                    .and_then(|(_, r)| r.split_once('"'))
                    .map(|(v, _)| v)
                    .unwrap_or("");
                owner = format!("{owner_kind}:{n}");
                member_of = None;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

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
    let flatten = a.flag(&["--flatten"]);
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
    let is_eds = is_xml && xml_root(path)? != "SpaceSystem";
    if flatten && !is_eds && !is_json && !is_c {
        return Err(usage_err(
            "--flatten is only used for EDS, F Prime and C headers",
        ));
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
            flatten,
        };
        cheader::import(&sources, opts).map_err(|e| input_err(e.to_string()))?
    } else if is_json {
        let opts = fprime::FprimeOptions {
            name: mission,
            version,
            flatten,
        };
        fprime::import(&read_text(path)?, opts).map_err(|e| input_err(format!("{path}: {e}")))?
    } else if is_eds {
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
            flatten,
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
        inject_flatten_markers(&dict::to_string(d), &imported.markers)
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
    Ok(u8::from(report::explain_fails(&e)))
}

// ---------------------------------------------------------------------------
// diff

use report::bump_text;

fn cmd_diff(mut a: Args) -> CliResult {
    let format = a.value(&["--format"])?.unwrap_or_else(|| "text".into());
    let allow_breaking = a.flag(&["--allow-breaking"]);
    let no_version_check = a.flag(&["--no-version-check"]);
    let pos = a.positionals(2)?;
    let [old_path, new_path] = pos.as_slice() else {
        return Err(usage_err("diff needs <OLD> and <NEW> dictionaries"));
    };
    let old_text = read_text(old_path)?;
    let old = match dict::compose(&old_text, old_path, &mut |p| {
        std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
    }) {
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
    let new = match dict::compose(&new_text, new_path, &mut |p| {
        std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))
    }) {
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
    let fail = report::diff_fails(&r, allow_breaking, no_version_check);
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
            s.push_str(&report::diff_json(&r, fail));
            s.push('\n');
        }
        "github" | "gitlab" => {
            let mut issues = Vec::new();
            let mut emit = |level: &str, title: &str, path: &str, msg: &str| {
                let line = flightzen_core::locate::line(&new_text, path);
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
        .ok_or_else(|| usage_err("gen needs --target c|python|xtce|xtce13"))?;
    let out = a.value(&["-o", "--output"])?;
    let pos = a.positionals(1)?;
    let path = pos
        .first()
        .ok_or_else(|| usage_err("gen needs a dictionary file"))?;
    let gen: fn(&Dictionary) -> String = match target.as_str() {
        "c" => codegen::c::generate,
        "python" | "py" => codegen::python::generate,
        "xtce" => codegen::xtce::generate,
        "xtce13" => codegen::xtce::generate_v13,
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

fn cmd_book(mut a: Args) -> CliResult {
    let out = a.value(&["-o", "--output"])?;
    let pos = a.positionals(1)?;
    let path = pos
        .first()
        .ok_or_else(|| usage_err("book needs a dictionary file"))?;
    let d = load_dict(path)?;
    let errors = lint::error_count(&lint::lint(&d));
    if errors > 0 {
        eprintln!("{path}: {errors} lint error(s); run `flightzen lint {path}` and fix them first");
        return Ok(1);
    }
    let text = book::book(&d);
    match out {
        Some(o) => std::fs::write(&o, text).map_err(|e| input_err(format!("{o}: {e}")))?,
        None => write_out(&text)?,
    }
    Ok(0)
}

// fmt / rules

fn cmd_fmt(mut a: Args) -> CliResult {
    let check = a.flag(&["--check"]);
    let write = a.flag(&["--write", "-w"]);
    let migrate = a.flag(&["--migrate"]);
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
        let canonical = if migrate {
            match migrate::migrate_marked(&text) {
                Ok(Some(m)) => {
                    // Drop the consumed `# flattened:` comment lines, then
                    // re-emit canonically with the remaining comments.
                    let drop: std::collections::BTreeSet<usize> = migrate::mark_lines(&text)
                        .into_iter()
                        .filter(|(_, o, mem)| m.consumed.contains(&(o.clone(), mem.clone())))
                        .map(|(l, _, _)| l)
                        .collect();
                    let filtered: String = text
                        .lines()
                        .enumerate()
                        .filter(|(i, _)| !drop.contains(i))
                        .map(|(_, l)| l)
                        .collect::<Vec<_>>()
                        .join("\n");
                    dict::reformat_model(&filtered, &m.dictionary)
                }
                _ => dict::reformat(&text).map_err(|e| input_err(format!("{path}: {e}")))?,
            }
        } else {
            dict::reformat(&text).map_err(|e| input_err(format!("{path}: {e}")))?
        };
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

// ---------------------------------------------------------------------------
// sign

/// `flightzen keygen <FILE>` — write a fresh random 32-byte Ed25519 seed as
/// hex text, then print the public key (the `signer` a signed dictionary
/// will carry).
fn cmd_keygen(a: Args) -> CliResult {
    let pos = a.positionals(1)?;
    let Some(path) = pos.first() else {
        return Err(usage_err("keygen needs a key file to write"));
    };
    if std::path::Path::new(path).exists() {
        return Err(input_err(format!(
            "{path}: exists; refusing to overwrite a key"
        )));
    }
    let mut seed = [0u8; 32];
    // no_std core cannot draw entropy, so the CLI reads the OS source
    // directly. No dependency; Unix only.
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| io::Read::read_exact(&mut f, &mut seed))
        .map_err(|e| {
            input_err(format!(
                "cannot read /dev/urandom ({e}) — on other platforms write 32 random bytes \
                 as hex to {path} yourself"
            ))
        })?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| input_err(format!("{path}: {e}")))?;
    let text = format!("{}\n", flightzen_core::hex::encode(&seed));
    io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| input_err(format!("{path}: {e}")))?;
    let (pk, _) = sig::keypair(&seed);
    write_out(&format!(
        "{path}: key written (keep it secret)\nsigner = {}\n",
        flightzen_core::hex::encode(&pk)
    ))?;
    Ok(0)
}

/// `flightzen sign <DICT>` — verify the embedded `[signature]`; with
/// `--key <FILE>` sign the dictionary in place (or to `-o <OUT>`).
fn cmd_sign(mut a: Args) -> CliResult {
    let key = a.value(&["--key"])?;
    let out = a.value(&["-o", "--out"])?;
    let pos = a.positionals(1)?;
    let Some(path) = pos.first() else {
        return Err(usage_err("sign needs a dictionary file"));
    };
    let text = read_text(path)?;
    // the file's own canonical form is signed — composition drops signatures,
    // so parse without resolving imports
    let mut d = dict::from_str(&text).map_err(|e| input_err(format!("{path}: {e}")))?;
    match key {
        None => match sig::verify_dictionary(&d) {
            Ok(signer) => {
                write_out(&format!(
                    "{path}: valid signature by {}\n",
                    flightzen_core::hex::encode(&signer)
                ))?;
                Ok(0)
            }
            Err(msg) => {
                eprintln!("{path}: {msg}");
                Ok(1)
            }
        },
        Some(key_path) => {
            let key_text = read_text(&key_path)?;
            let seed_bytes = flightzen_core::hex::decode(&key_text)
                .map_err(|e| input_err(format!("{key_path}: {}", e.message)))?;
            let seed: [u8; 32] = seed_bytes.try_into().map_err(|_| {
                input_err(format!(
                    "{key_path}: expected 32 bytes of hex (a `flightzen keygen` file)"
                ))
            })?;
            sig::sign_dictionary(&mut d, &seed);
            let signed = dict::reformat_model(&text, &d);
            match out {
                Some(o) => {
                    std::fs::write(&o, &signed).map_err(|e| input_err(format!("{o}: {e}")))?
                }
                None => {
                    std::fs::write(path, &signed).map_err(|e| input_err(format!("{path}: {e}")))?
                }
            }
            write_out(&format!(
                "{path}: signed by {}\n",
                flightzen_core::hex::encode(&d.signature.unwrap().signer)
            ))?;
            Ok(0)
        }
    }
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
        Some("init") => cmd_init(args),
        Some("lint") => cmd_lint(args),
        Some("decode") => cmd_decode(args),
        Some("verify") => cmd_verify(args),
        Some("import") => cmd_import(args),
        Some("diff") => cmd_diff(args),
        Some("explain") => cmd_explain(args),
        Some("fmt") => cmd_fmt(args),
        Some("gen") => cmd_gen(args),
        Some("book") => cmd_book(args),
        Some("sim") => cmd_sim(args),
        Some("completions") => cmd_completions(args),
        Some("rules") => cmd_rules(),
        Some("keygen") => cmd_keygen(args),
        Some("sign") => cmd_sign(args),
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
