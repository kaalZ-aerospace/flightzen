//! Reading and writing `.flightzen` dictionaries.
//!
//! The loader is strict: unknown keys and wrong types are errors, so typos in
//! a dictionary never pass silently. Semantic checks (overlaps, collisions,
//! limits) live in [`crate::lint`].

use crate::model::*;
use crate::time::parse_epoch;
use crate::toml::{self, Table, Value};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::fmt::Write as _;

/// A dictionary load error: where it happened and what went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictError {
    /// Line number for TOML syntax errors.
    pub line: Option<usize>,
    /// Logical path such as `packet[EPS_HK].field[batt_voltage].type`.
    pub path: String,
    pub message: String,
}

impl fmt::Display for DictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.path.is_empty()) {
            (Some(l), _) => write!(f, "line {l}: {}", self.message),
            (None, false) => write!(f, "{}: {}", self.path, self.message),
            (None, true) => f.write_str(&self.message),
        }
    }
}

type R<T> = Result<T, DictError>;

fn err<T>(path: &str, msg: impl Into<String>) -> R<T> {
    Err(DictError {
        line: None,
        path: path.into(),
        message: msg.into(),
    })
}

/// Parses `.flightzen` text into a [`Dictionary`].
pub fn from_str(src: &str) -> R<Dictionary> {
    let root = toml::parse(src).map_err(|e| DictError {
        line: Some(e.line),
        path: String::new(),
        message: e.message,
    })?;
    from_table(&root)
}

struct Obj<'a> {
    t: &'a Table,
    path: String,
    allowed: &'static [&'static str],
}

impl<'a> Obj<'a> {
    fn new(v: &'a Value, path: String, allowed: &'static [&'static str]) -> R<Self> {
        let t = match v.as_table() {
            Some(t) => t,
            None => return err(&path, format!("expected a table, found {}", v.type_name())),
        };
        let o = Self { t, path, allowed };
        for k in o.t.keys() {
            if !o.allowed.contains(&k) {
                return err(&o.sub(k), format!("unknown key `{k}`"));
            }
        }
        Ok(o)
    }
    fn sub(&self, k: &str) -> String {
        format!("{}.{k}", self.path)
    }
    fn get(&self, k: &str) -> Option<&'a Value> {
        self.t.get(k)
    }
    fn req(&self, k: &str) -> R<&'a Value> {
        match self.get(k) {
            Some(v) => Ok(v),
            None => err(&self.path, format!("missing required key `{k}`")),
        }
    }
    fn str_(&self, k: &str) -> R<Option<String>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => err(
                &self.sub(k),
                format!("expected a string, found {}", v.type_name()),
            ),
        }
    }
    fn req_str(&self, k: &str) -> R<String> {
        self.req(k)?;
        Ok(self.str_(k)?.unwrap_or_default())
    }
    fn int(&self, k: &str, min: i64, max: i64) -> R<Option<i64>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Integer(i)) if (min..=max).contains(i) => Ok(Some(*i)),
            Some(Value::Integer(i)) => {
                err(&self.sub(k), format!("{i} is out of range {min}..={max}"))
            }
            Some(v) => err(
                &self.sub(k),
                format!("expected an integer, found {}", v.type_name()),
            ),
        }
    }
    fn req_int(&self, k: &str, min: i64, max: i64) -> R<i64> {
        self.req(k)?;
        Ok(self.int(k, min, max)?.unwrap_or_default())
    }
    fn float(&self, k: &str) -> R<Option<f64>> {
        match self.get(k) {
            None => Ok(None),
            Some(v) => match v.as_float() {
                Some(f) => Ok(Some(f)),
                None => err(
                    &self.sub(k),
                    format!("expected a number, found {}", v.type_name()),
                ),
            },
        }
    }
    fn bool_(&self, k: &str) -> R<Option<bool>> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Boolean(b)) => Ok(Some(*b)),
            Some(v) => err(
                &self.sub(k),
                format!("expected a boolean, found {}", v.type_name()),
            ),
        }
    }
    fn tables(&self, k: &str) -> R<&'a [Value]> {
        match self.get(k) {
            None => Ok(&[]),
            Some(Value::Array(a)) => Ok(a),
            Some(v) => err(
                &self.sub(k),
                format!("expected an array of tables, found {}", v.type_name()),
            ),
        }
    }
}

fn pair(v: &Value, path: &str) -> R<[f64; 2]> {
    match v.as_array() {
        Some([a, b]) => match (a.as_float(), b.as_float()) {
            (Some(a), Some(b)) => Ok([a, b]),
            _ => err(path, "expected two numbers"),
        },
        _ => err(path, "expected a two-element array [low, high]"),
    }
}

fn endianness(s: &str, path: &str) -> R<Endianness> {
    match s {
        "big" => Ok(Endianness::Big),
        "little" => Ok(Endianness::Little),
        _ => err(
            path,
            format!("endianness must be \"big\" or \"little\", found \"{s}\""),
        ),
    }
}

fn secondary_header(s: Option<String>, default: SecondaryHeader, path: &str) -> R<SecondaryHeader> {
    match s {
        None => Ok(default),
        Some(s) => SecondaryHeader::parse(&s).map_or_else(
            || {
                err(
                    path,
                    format!(
                        "unknown secondary_header \"{s}\" (none, pus_tm_v2, pus_tc_v2, custom)"
                    ),
                )
            },
            Ok,
        ),
    }
}

/// Parses an integer key from an enum table (`0`, `-1`, `0x1F`).
fn parse_enum_key(k: &str) -> Option<i64> {
    if let Ok(v) = k.parse::<i64>() {
        return Some(v); // decimal, including i64::MIN
    }
    let (neg, body) = match k.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, k),
    };
    let v = if let Some(h) = body.strip_prefix("0x") {
        i64::from_str_radix(h, 16).ok()?
    } else if let Some(b) = body.strip_prefix("0b") {
        i64::from_str_radix(b, 2).ok()?
    } else {
        if body.is_empty() || !body.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        body.parse().ok()?
    };
    Some(if neg { -v } else { v })
}

fn enumeration(v: Option<&Value>, path: &str) -> R<Vec<EnumEntry>> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let Some(t) = v.as_table() else {
        return err(path, "expected a table of raw = \"LABEL\"");
    };
    let mut out = Vec::new();
    for (k, v) in &t.entries {
        let Some(raw) = parse_enum_key(k) else {
            return err(path, format!("enum key `{k}` is not an integer"));
        };
        let Some(label) = v.as_str() else {
            return err(path, format!("enum label for `{k}` must be a string"));
        };
        out.push(EnumEntry {
            raw,
            label: label.to_string(),
        });
    }
    Ok(out)
}

const CAL_KEYS: &[&str] = &["name", "kind", "coeffs", "points", "description"];
const CAL_INLINE_KEYS: &[&str] = &["kind", "coeffs", "points"];

fn calibration_body(o: &Obj<'_>) -> R<Calibration> {
    let kind = o.req_str("kind")?;
    match kind.as_str() {
        "poly" => {
            let arr = o.req("coeffs")?;
            let Some(a) = arr.as_array() else {
                return err(&o.sub("coeffs"), "expected an array of numbers");
            };
            let mut coeffs = Vec::new();
            for (i, c) in a.iter().enumerate() {
                match c.as_float() {
                    Some(f) => coeffs.push(f),
                    None => return err(&format!("{}[{i}]", o.sub("coeffs")), "expected a number"),
                }
            }
            if o.get("points").is_some() {
                return err(
                    &o.sub("points"),
                    "`points` is only valid for kind = \"table\"",
                );
            }
            Ok(Calibration::Poly { coeffs })
        }
        "table" => {
            let arr = o.req("points")?;
            let Some(a) = arr.as_array() else {
                return err(&o.sub("points"), "expected an array of [raw, eng] pairs");
            };
            let mut points = Vec::new();
            for (i, p) in a.iter().enumerate() {
                points.push(pair(p, &format!("{}[{i}]", o.sub("points")))?);
            }
            if o.get("coeffs").is_some() {
                return err(
                    &o.sub("coeffs"),
                    "`coeffs` is only valid for kind = \"poly\"",
                );
            }
            Ok(Calibration::Table { points })
        }
        other => err(
            &o.sub("kind"),
            format!("unknown calibration kind \"{other}\" (poly, table)"),
        ),
    }
}

fn calibration_ref(v: Option<&Value>, path: &str) -> R<Option<CalibrationRef>> {
    match v {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(CalibrationRef::Named(s.clone()))),
        Some(v @ Value::Table(_)) => {
            let o = Obj::new(v, path.into(), CAL_INLINE_KEYS)?;
            Ok(Some(CalibrationRef::Inline(calibration_body(&o)?)))
        }
        Some(v) => err(
            path,
            format!(
                "expected a calibration name or inline table, found {}",
                v.type_name()
            ),
        ),
    }
}

/// A member's `type` — a builtin `DataType` spelling, or a `[[type]]`
/// reference `Name` / `Name[count]`. The name is not resolved here (it may
/// be declared later in the file or come from an `import`): an unknown or
/// cyclic reference is a lint finding / load error downstream.
fn member_type(o: &Obj<'_>) -> R<(DataType, Option<TypeRef>)> {
    let s = o.req_str("type")?;
    if let Some(ty) = DataType::parse(&s) {
        return Ok((ty, None));
    }
    let (name, count) = match s.split_once('[') {
        Some((head, tail)) => {
            let n = tail
                .strip_suffix(']')
                .and_then(parse_count)
                .ok_or_else(|| DictError {
                    line: None,
                    path: o.sub("type"),
                    message: format!("invalid record count in \"{s}\" (expected `Name[count]`)"),
                })?;
            (head.to_string(), n)
        }
        None => (s.clone(), 1),
    };
    if let Some(c) = name.chars().find(|c| matches!(c, '.' | '[' | ']')) {
        return err(
            &o.sub("type"),
            format!("`{c}` is not allowed in a `[[type]]` reference"),
        );
    }
    Ok((DataType::Record, Some(TypeRef { name, count })))
}

fn label(name: &str, i: usize) -> String {
    if name.is_empty() {
        format!("{i}")
    } else {
        name.to_string()
    }
}

const MISSION_KEYS: &[&str] = &[
    "name",
    "version",
    "endianness",
    "time_code",
    "spacecraft_id",
    "tm_frame",
    "aos_frame",
    "tc_frame",
    "uslp_frame",
    "description",
];
const TC_KEYS: &[&str] = &[
    "kind",
    "coarse_octets",
    "fine_octets",
    "day_octets",
    "submillis_octets",
    "epoch",
];
const FRAME_KEYS: &[&str] = &["length", "ocf", "fecf", "asm"];
const AOS_FRAME_KEYS: &[&str] = &["length", "insert_zone", "fhec", "ocf", "fecf", "asm"];
const TC_FRAME_KEYS: &[&str] = &["length", "fecf", "asm", "seg_hdr"];
const USLP_FRAME_KEYS: &[&str] = &[
    "length",
    "insert_zone",
    "vc_count_octets",
    "map_id",
    "uplink",
    "fecf",
    "truncated_length",
    "asm",
];
const PACKET_KEYS: &[&str] = &[
    "name",
    "apid",
    "secondary_header",
    "service",
    "subservice",
    "id",
    "rate_hz",
    "length_bytes",
    "crc",
    "description",
    "field",
];
const FIELD_KEYS: &[&str] = &[
    "name",
    "offset_bits",
    "type",
    "endianness",
    "length",
    "terminator",
    "if",
    "expr",
    "calibration",
    "unit",
    "limits",
    "enum",
    "description",
];
const LIMIT_KEYS: &[&str] = &["warn", "alarm"];
const ID_KEYS: &[&str] = &["field", "value"];
const COMMAND_KEYS: &[&str] = &[
    "name",
    "apid",
    "service",
    "subservice",
    "secondary_header",
    "id",
    "description",
    "arg",
];
const ARG_KEYS: &[&str] = &[
    "name",
    "offset_bits",
    "type",
    "endianness",
    "length",
    "terminator",
    "if",
    "calibration",
    "unit",
    "range",
    "enum",
    "default",
    "description",
];

fn mission(v: &Value) -> R<Mission> {
    let o = Obj::new(v, "mission".into(), MISSION_KEYS)?;
    let name = o.req_str("name")?;
    let vs = o.req_str("version")?;
    let version = Version::parse(&vs).map_or_else(
        || {
            err(
                &o.sub("version"),
                format!("\"{vs}\" is not a semantic version MAJOR.MINOR.PATCH"),
            )
        },
        Ok,
    )?;
    let endianness = match o.str_("endianness")? {
        None => Endianness::Big,
        Some(s) => endianness(&s, &o.sub("endianness"))?,
    };
    let time_code = match o.get("time_code") {
        None => None,
        Some(v) => {
            let t = Obj::new(v, o.sub("time_code"), TC_KEYS)?;
            let ep = t.req_str("epoch")?;
            let epoch = parse_epoch(&ep).map_or_else(
                || {
                    err(
                        &t.sub("epoch"),
                        format!("\"{ep}\" is not YYYY-MM-DDThh:mm:ss[.f] TAI"),
                    )
                },
                Ok,
            )?;
            let kind = t.req_str("kind")?;
            Some(match kind.as_str() {
                "CUC" => {
                    if t.get("day_octets").is_some() || t.get("submillis_octets").is_some() {
                        return err(&t.path, "CUC takes coarse_octets and fine_octets");
                    }
                    TimeCode::Cuc {
                        coarse_octets: t.req_int("coarse_octets", 1, 7)? as u8,
                        fine_octets: t.int("fine_octets", 0, 10)?.unwrap_or(0) as u8,
                        epoch,
                    }
                }
                "CDS" => {
                    if t.get("coarse_octets").is_some() || t.get("fine_octets").is_some() {
                        return err(&t.path, "CDS takes day_octets and submillis_octets");
                    }
                    let day = t.int("day_octets", 2, 3)?.unwrap_or(2) as u8;
                    let sub = t.int("submillis_octets", 0, 4)?.unwrap_or(0) as u8;
                    if sub == 1 || sub == 3 {
                        return err(&t.sub("submillis_octets"), "must be 0, 2 or 4");
                    }
                    TimeCode::Cds {
                        day_octets: day,
                        submillis_octets: sub,
                        epoch,
                    }
                }
                other => {
                    return err(
                        &t.sub("kind"),
                        format!("unknown time code \"{other}\" (CUC, CDS)"),
                    )
                }
            })
        }
    };
    let declared: Vec<&str> = ["tm_frame", "aos_frame", "tc_frame", "uslp_frame"]
        .iter()
        .filter(|k| o.get(k).is_some())
        .copied()
        .collect();
    if declared.len() > 1 {
        return err(
            &o.sub(declared[1]),
            format!(
                "frame layout declared more than once ({}) — a mission has one link layout",
                declared.join(", ")
            ),
        );
    }
    let frame = match (
        o.get("tm_frame"),
        o.get("aos_frame"),
        o.get("tc_frame"),
        o.get("uslp_frame"),
    ) {
        (Some(v), None, None, None) => {
            let f = Obj::new(v, o.sub("tm_frame"), FRAME_KEYS)?;
            Some(FrameConfig::Tm(TmFrameConfig {
                length: f.req_int("length", 7, 2048)? as u16,
                ocf: f.bool_("ocf")?.unwrap_or(false),
                fecf: f.bool_("fecf")?.unwrap_or(false),
                asm: f.bool_("asm")?.unwrap_or(false),
            }))
        }
        (None, Some(v), None, None) => {
            let f = Obj::new(v, o.sub("aos_frame"), AOS_FRAME_KEYS)?;
            Some(FrameConfig::Aos(AosFrameConfig {
                length: f.req_int("length", 9, 65535)? as u16,
                insert_zone: f.int("insert_zone", 0, 255)?.unwrap_or(0) as u8,
                fhec: f.bool_("fhec")?.unwrap_or(false),
                ocf: f.bool_("ocf")?.unwrap_or(false),
                fecf: f.bool_("fecf")?.unwrap_or(false),
                asm: f.bool_("asm")?.unwrap_or(false),
            }))
        }
        (None, None, Some(v), None) => {
            let f = Obj::new(v, o.sub("tc_frame"), TC_FRAME_KEYS)?;
            Some(FrameConfig::Tc(TcFrameConfig {
                length: f.req_int("length", 6, 1024)? as u16,
                fecf: f.bool_("fecf")?.unwrap_or(false),
                asm: f.bool_("asm")?.unwrap_or(false),
                seg_hdr: f.bool_("seg_hdr")?.unwrap_or(false),
            }))
        }
        (None, None, None, Some(v)) => {
            let f = Obj::new(v, o.sub("uslp_frame"), USLP_FRAME_KEYS)?;
            let fecf = match f.str_("fecf")?.as_deref().unwrap_or("crc16") {
                "none" => UslpFecf::None,
                "crc16" => UslpFecf::Crc16,
                "crc32" => UslpFecf::Crc32,
                other => {
                    return err(
                        &f.sub("fecf"),
                        format!("fecf `{other}` — expected \"none\", \"crc16\" or \"crc32\""),
                    )
                }
            };
            Some(FrameConfig::Uslp(UslpFrameConfig {
                length: f.req_int("length", 9, 65535)? as u16,
                insert_zone: f.int("insert_zone", 0, 2048)?.unwrap_or(0) as u16,
                vc_count_octets: f.int("vc_count_octets", 0, 7)?.unwrap_or(4) as u8,
                map_id: f.int("map_id", 0, 15)?.unwrap_or(0) as u8,
                uplink: f.bool_("uplink")?.unwrap_or(false),
                fecf,
                truncated_length: f.int("truncated_length", 6, 65535)?.map(|n| n as u16),
                asm: f.bool_("asm")?.unwrap_or(false),
            }))
        }
        _ => None,
    };
    // TM/TC SCIDs are 10 bits (AOS: 8 + 2 extension); USLP widens to 16.
    let scid_max = if matches!(frame, Some(FrameConfig::Uslp(_))) {
        65535
    } else {
        1023
    };
    Ok(Mission {
        name,
        version,
        endianness,
        time_code,
        spacecraft_id: o.int("spacecraft_id", 0, scid_max)?.map(|v| v as u16),
        frame,
        description: o.str_("description")?,
    })
}

fn limits(v: Option<&Value>, path: String) -> R<Option<Limits>> {
    let Some(v) = v else { return Ok(None) };
    let o = Obj::new(v, path, LIMIT_KEYS)?;
    let warn = o.get("warn").map(|v| pair(v, &o.sub("warn"))).transpose()?;
    let alarm = o
        .get("alarm")
        .map(|v| pair(v, &o.sub("alarm")))
        .transpose()?;
    Ok(Some(Limits { warn, alarm }))
}

fn id_match(v: Option<&Value>, path: String) -> R<Option<IdMatch>> {
    let Some(v) = v else { return Ok(None) };
    let o = Obj::new(v, path, ID_KEYS)?;
    Ok(Some(IdMatch {
        field: o.req_str("field")?,
        value: o.req_int("value", 0, i64::MAX)? as u64,
    }))
}

fn len_source(v: Option<&Value>, path: &Obj<'_>) -> R<Option<LenSource>> {
    let Some(v) = v else { return Ok(None) };
    let s = v.as_str().ok_or_else(|| DictError {
        line: None,
        path: path.sub("length"),
        message: "expected a member name or `packet`".into(),
    })?;
    Ok(Some(if s == "packet" {
        LenSource::RestOfPacket
    } else {
        LenSource::Member(s.to_string())
    }))
}

/// Parses `if = "member op int"` into a [`Cond`].
fn cond(v: Option<&Value>, path: &Obj<'_>) -> R<Option<Cond>> {
    let Some(v) = v else { return Ok(None) };
    let bad = |message: String| DictError {
        line: None,
        path: path.sub("if"),
        message,
    };
    let s = v
        .as_str()
        .ok_or_else(|| bad("expected `member op int`, like \"mode == 2\"".into()))?;
    Cond::parse(s).map(Some).ok_or_else(|| {
        bad(format!(
            "expected `member op int`, like \"mode == 2\"; found \"{s}\""
        ))
    })
}

/// Parses `expr = "a * 2 + b"` into an [`Expr`].
fn expr(v: Option<&Value>, path: &Obj<'_>) -> R<Option<Expr>> {
    let Some(v) = v else { return Ok(None) };
    let bad = |message: String| DictError {
        line: None,
        path: path.sub("expr"),
        message,
    };
    let s = v
        .as_str()
        .ok_or_else(|| bad("expected an integer expression like \"a * 2 + b\"".into()))?;
    Expr::parse(s).map(Some).ok_or_else(|| {
        bad(format!(
            "expected an integer expression like \"a * 2 + b\"; found \"{s}\""
        ))
    })
}

/// A member/argument name — `.`, `[` and `]` are reserved for the dotted
/// and indexed keys decoded values carry (`position.x`, `a[2]`).
fn member_name(o: &Obj<'_>) -> R<String> {
    let name = o.req_str("name")?;
    if let Some(c) = name.chars().find(|c| matches!(c, '.' | '[' | ']')) {
        return err(
            &o.sub("name"),
            format!("`{c}` is not allowed in member names — reserved for decoded keys"),
        );
    }
    Ok(name)
}

fn field(v: &Value, path: String) -> R<Field> {
    let o = Obj::new(v, path, FIELD_KEYS)?;
    let expr = expr(o.get("expr"), &o)?;
    // A derived member carries no wire layout: offset, byte order and a
    // runtime count all describe spans it does not have.
    for wire_only in ["offset_bits", "endianness", "length"] {
        if expr.is_some() && o.get(wire_only).is_some() {
            return err(
                &o.sub(wire_only),
                format!("an `expr` member takes no `{wire_only}` — it is not on the wire"),
            );
        }
    }
    let (ty, type_ref) = member_type(&o)?;
    Ok(Field {
        name: member_name(&o)?,
        offset_bits: if expr.is_some() {
            0
        } else {
            o.req_int("offset_bits", 0, u32::MAX as i64)? as u32
        },
        ty,
        endianness: o
            .str_("endianness")?
            .map(|s| endianness(&s, &o.sub("endianness")))
            .transpose()?,
        length: len_source(o.get("length"), &o)?,
        terminator: o.int("terminator", 0, 255)?.map(|v| v as u8),
        if_: cond(o.get("if"), &o)?,
        expr,
        type_ref,
        calibration: calibration_ref(o.get("calibration"), &o.sub("calibration"))?,
        unit: o.str_("unit")?,
        limits: limits(o.get("limits"), o.sub("limits"))?,
        enumeration: enumeration(o.get("enum"), &o.sub("enum"))?,
        description: o.str_("description")?,
    })
}

/// A `[[type]]` name — same reserved characters as member names, and it
/// may not spell a builtin (`u8`, `f32`, `u8[4]`, `string[8]`, `bytes[2]`)
/// since `type = "…"` would then resolve ambiguously.
fn type_name(o: &Obj<'_>) -> R<String> {
    let name = o.req_str("name")?;
    if let Some(c) = name.chars().find(|c| matches!(c, '.' | '[' | ']')) {
        return err(
            &o.sub("name"),
            format!("`{c}` is not allowed in `[[type]]` names — reserved for decoded keys"),
        );
    }
    if DataType::parse(&name).is_some() {
        return err(
            &o.sub("name"),
            format!("`{name}` is a builtin type — a `[[type]]` may not shadow it"),
        );
    }
    Ok(name)
}

fn named_type(v: &Value, i: usize) -> R<NamedType> {
    let pre = Obj::new(v, format!("type[{i}]"), TYPE_KEYS)?;
    let name = pre.str_("name")?.unwrap_or_default();
    let o = Obj {
        path: format!("type[{}]", label(&name, i)),
        ..pre
    };
    let name = type_name(&o)?;
    let mut fields = Vec::new();
    for (j, f) in o.tables("field")?.iter().enumerate() {
        let fname = f
            .as_table()
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
            .map_or_else(|| format!("{j}"), ToString::to_string);
        fields.push(field(f, format!("{}.field[{fname}]", o.path))?);
    }
    Ok(NamedType {
        name,
        fields,
        description: o.str_("description")?,
        size_bits: o
            .int("size_bits", 1, i64::from(u32::MAX))?
            .map(|v| v as u64),
    })
}

/// `[[type]]` reference cycles are a load error — `type_span` recurses on
/// them, and XTCE Aggregate types cannot express them either. Reports one
/// cycle path (`A -> B -> A`).
fn check_type_cycles(types: &[NamedType]) -> R<()> {
    fn visit<'a>(
        types: &'a [NamedType],
        name: &'a str,
        stack: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        if let Some(at) = stack.iter().position(|n| *n == name) {
            let mut cyc: Vec<String> = stack[at..].iter().map(|s| s.to_string()).collect();
            cyc.push(name.into());
            return Some(cyc);
        }
        let t = types.iter().find(|t| t.name == name)?;
        stack.push(name);
        for f in &t.fields {
            if f.ty == DataType::Record {
                if let Some(r) = &f.type_ref {
                    if let Some(cyc) = visit(types, &r.name, stack) {
                        return Some(cyc);
                    }
                }
            }
        }
        stack.pop();
        None
    }
    for t in types {
        let mut stack = Vec::new();
        if let Some(cyc) = visit(types, &t.name, &mut stack) {
            return err(
                &format!("type[{}]", t.name),
                format!("type reference cycle: {}", cyc.join(" -> ")),
            );
        }
    }
    Ok(())
}

fn packet(v: &Value, i: usize) -> R<Packet> {
    let pre = Obj::new(v, format!("packet[{i}]"), PACKET_KEYS)?;
    let name = pre.str_("name")?.unwrap_or_default();
    let o = Obj {
        path: format!("packet[{}]", label(&name, i)),
        ..pre
    };
    let mut fields = Vec::new();
    for (j, f) in o.tables("field")?.iter().enumerate() {
        let fname = f
            .as_table()
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
            .map_or_else(|| format!("{j}"), ToString::to_string);
        fields.push(field(f, format!("{}.field[{fname}]", o.path))?);
    }
    Ok(Packet {
        name: o.req_str("name")?,
        apid: o.req_int("apid", 0, 0x7FF)? as u16,
        secondary_header: secondary_header(
            o.str_("secondary_header")?,
            SecondaryHeader::None,
            &o.sub("secondary_header"),
        )?,
        service: o.int("service", 0, 255)?.map(|v| v as u8),
        subservice: o.int("subservice", 0, 255)?.map(|v| v as u8),
        id: id_match(o.get("id"), o.sub("id"))?,
        rate_hz: o.float("rate_hz")?,
        length_bytes: o.int("length_bytes", 0, 65_536)?.map(|v| v as u32),
        crc: o.bool_("crc")?.unwrap_or(false),
        description: o.str_("description")?,
        fields,
    })
}

fn argument(v: &Value, path: String) -> R<Argument> {
    let o = Obj::new(v, path, ARG_KEYS)?;
    let (ty, type_ref) = member_type(&o)?;
    Ok(Argument {
        name: member_name(&o)?,
        offset_bits: o.req_int("offset_bits", 0, u32::MAX as i64)? as u32,
        ty,
        type_ref,
        endianness: o
            .str_("endianness")?
            .map(|s| endianness(&s, &o.sub("endianness")))
            .transpose()?,
        length: len_source(o.get("length"), &o)?,
        terminator: o.int("terminator", 0, 255)?.map(|v| v as u8),
        if_: cond(o.get("if"), &o)?,
        calibration: calibration_ref(o.get("calibration"), &o.sub("calibration"))?,
        unit: o.str_("unit")?,
        range: o
            .get("range")
            .map(|v| pair(v, &o.sub("range")))
            .transpose()?,
        enumeration: enumeration(o.get("enum"), &o.sub("enum"))?,
        default: o.float("default")?,
        description: o.str_("description")?,
    })
}

fn command(v: &Value, i: usize) -> R<Command> {
    let pre = Obj::new(v, format!("command[{i}]"), COMMAND_KEYS)?;
    let name = pre.str_("name")?.unwrap_or_default();
    let o = Obj {
        path: format!("command[{}]", label(&name, i)),
        ..pre
    };
    let mut args = Vec::new();
    for (j, a) in o.tables("arg")?.iter().enumerate() {
        let aname = a
            .as_table()
            .and_then(|t| t.get("name"))
            .and_then(Value::as_str)
            .map_or_else(|| format!("{j}"), ToString::to_string);
        args.push(argument(a, format!("{}.arg[{aname}]", o.path))?);
    }
    Ok(Command {
        name: o.req_str("name")?,
        apid: o.req_int("apid", 0, 0x7FF)? as u16,
        service: o.int("service", 0, 255)?.map(|v| v as u8),
        subservice: o.int("subservice", 0, 255)?.map(|v| v as u8),
        secondary_header: secondary_header(
            o.str_("secondary_header")?,
            SecondaryHeader::PusTcV2,
            &o.sub("secondary_header"),
        )?,
        id: id_match(o.get("id"), o.sub("id"))?,
        description: o.str_("description")?,
        args,
    })
}

const TYPE_KEYS: &[&str] = &["name", "description", "size_bits", "field"];
const ROOT_KEYS: &[&str] = &[
    "mission",
    "calibration",
    "type",
    "packet",
    "command",
    "import",
    "signature",
];

/// `[signature]` — Ed25519 provenance over the dictionary's canonical form
/// (everything but this table, as `to_string` emits it). `signer` and
/// `value` are lowercase hex, 64 and 128 characters.
fn signature(v: Option<&Value>, path: &str) -> R<Option<Signature>> {
    let Some(v) = v else { return Ok(None) };
    let o = Obj::new(v, path.into(), &["signer", "value"])?;
    let take = |key: &str, want: usize| -> R<[u8; 64]> {
        let s = o.req_str(key)?;
        let b = crate::hex::decode(&s).map_err(|e| DictError {
            line: None,
            path: o.path.clone(),
            message: e.message.into(),
        })?;
        if b.len() != want {
            return err(
                &o.path,
                format!("`{key}` must be {want} bytes of hex ({} found)", b.len()),
            );
        }
        let mut out = [0u8; 64];
        out[..want].copy_from_slice(&b);
        Ok(out)
    };
    let signer = take("signer", 32)?;
    let value = take("value", 64)?;
    let mut s = [0u8; 32];
    s.copy_from_slice(&signer[..32]);
    Ok(Some(Signature { signer: s, value }))
}

/// Converts a parsed TOML root table into a [`Dictionary`].
///
/// The `import` list lands in [`Dictionary::imports`] without resolving —
/// members here are only the file's own. [`compose`] performs the merge.
pub fn from_table(root: &Table) -> R<Dictionary> {
    for k in root.keys() {
        if !ROOT_KEYS.contains(&k) {
            return err(k, format!("unknown top-level key `{k}`"));
        }
    }
    let Some(m) = root.get("mission") else {
        return err("", "missing [mission] table");
    };
    let imports = match root.get("import") {
        None => Vec::new(),
        Some(Value::Array(a)) => {
            let mut v = Vec::with_capacity(a.len());
            for (i, e) in a.iter().enumerate() {
                match e.as_str() {
                    Some(s) if !s.is_empty() => v.push(s.to_string()),
                    _ => return err(&format!("import[{i}]"), "expected a dictionary path string"),
                }
            }
            v
        }
        Some(_) => {
            return err(
                "import",
                "expected an array of paths (`import = [\"shared/base.flightzen\"]`)",
            )
        }
    };
    let mission = mission(m)?;
    let arr = |k: &str| -> R<&[Value]> {
        match root.get(k) {
            None => Ok(&[]),
            Some(Value::Array(a)) => Ok(a),
            Some(_) => err(k, format!("`{k}` must be an array of tables ([[{k}]])")),
        }
    };
    let mut calibrations = Vec::new();
    for (i, c) in arr("calibration")?.iter().enumerate() {
        let o = Obj::new(c, format!("calibration[{i}]"), CAL_KEYS)?;
        calibrations.push(NamedCalibration {
            name: o.req_str("name")?,
            calibration: calibration_body(&o)?,
            description: o.str_("description")?,
        });
    }
    let mut types = Vec::new();
    for (i, t) in arr("type")?.iter().enumerate() {
        types.push(named_type(t, i)?);
    }
    let mut packets = Vec::new();
    for (i, p) in arr("packet")?.iter().enumerate() {
        packets.push(packet(p, i)?);
    }
    let mut commands = Vec::new();
    for (i, c) in arr("command")?.iter().enumerate() {
        commands.push(command(c, i)?);
    }
    check_type_cycles(&types)?;
    Ok(Dictionary {
        mission,
        imports,
        calibrations,
        types,
        packets,
        commands,
        signature: signature(root.get("signature"), "signature")?,
    })
}

// ---------------------------------------------------------------------------
// Composition: `import = ["other.flightzen", …]`

/// One component already merged via `import`, for cycle and duplicate checks.
fn norm_path(p: &str) -> String {
    // Textual only — `.`/`..` segments collapse, `\` is a separator, and a
    // `C:` drive prefix or `\\` UNC counts as absolute. Not a filesystem
    // canonicalization.
    let unix_abs = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    // Re-emit the root only for a leading `/`; `C:/…` and `//host/…` are
    // already absolute on Windows and must not gain a stray root.
    let prefix = if unix_abs {
        "/"
    } else if p.starts_with("\\\\") {
        "//"
    } else {
        ""
    };
    format!("{prefix}{}", parts.join("/"))
}

/// Parent directory of a normalized path (`""` when it has none).
fn dir_of(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[..i].to_string(),
        None => String::new(),
    }
}

/// `base` joined with an import path (absolute imports win).
fn join_path(base: &str, imp: &str) -> String {
    let is_abs = imp.starts_with('/')
        || imp.starts_with("\\\\")
        || (imp.len() >= 3 && imp.as_bytes()[1] == b':' && imp[2..].starts_with(['/', '\\']));
    if is_abs || base.is_empty() {
        norm_path(imp)
    } else {
        norm_path(&format!("{base}/{imp}"))
    }
}

/// Materializes the fragment's mission endianness on members that did not
/// spell one — imported bytes keep the meaning the fragment's author gave
/// them, whatever the host mission's default is. Members ≤ 8 bits per element
/// and strings have no endianness to preserve.
fn fix_member_endianness(m: &mut Dictionary, endian: Endianness) {
    let fix = |e: &mut Option<Endianness>, ty: DataType| {
        if e.is_none() && ty != DataType::Record && !ty.is_text() && ty.elem_dtype().bits() > 8 {
            *e = Some(endian);
        }
    };
    for t in m.types.iter_mut().flat_map(|t| t.fields.iter_mut()) {
        fix(&mut t.endianness, t.ty);
    }
    for f in m.packets.iter_mut().flat_map(|p| p.fields.iter_mut()) {
        fix(&mut f.endianness, f.ty);
    }
    for a in m.commands.iter_mut().flat_map(|c| c.args.iter_mut()) {
        fix(&mut a.endianness, a.ty);
    }
}

/// Parses `src` and merges its `import` list, transitively: each imported
/// file's calibrations, packets and commands land before the importing
/// file's own, in `import` order. `path` is where `src` came from — relative
/// imports resolve against its directory — and `read` maps a resolved path
/// to file text or an error message.
///
/// A file imported twice (a diamond) merges once; a file that imports itself
/// through a cycle is a load error naming the cycle. Imported members keep
/// their declared semantics — endianness defaults from their own file's
/// mission, not the host's. Lint then checks the merged dictionary, so
/// duplicate names and APID collisions across files are findings like any
/// other.
pub fn compose(
    src: &str,
    path: &str,
    read: &mut dyn FnMut(&str) -> Result<String, String>,
) -> R<Dictionary> {
    let mut seen = alloc::collections::BTreeSet::new();
    let mut stack = Vec::new();
    compose_at(src, path, read, &mut seen, &mut stack)
}

fn compose_at(
    src: &str,
    path: &str,
    read: &mut dyn FnMut(&str) -> Result<String, String>,
    seen: &mut alloc::collections::BTreeSet<String>,
    stack: &mut Vec<String>,
) -> R<Dictionary> {
    let mut d = from_str(src)?;
    stack.push(norm_path(path));
    let base = dir_of(&norm_path(path));
    let mut merged = Dictionary {
        mission: d.mission.clone(),
        imports: Vec::new(),
        calibrations: Vec::new(),
        types: Vec::new(),
        packets: Vec::new(),
        commands: Vec::new(),
        signature: None, // each file signs itself; the merged view is unsigned
    };
    let imports = core::mem::take(&mut d.imports);
    for imp in &imports {
        let sub_path = join_path(&base, imp);
        if stack.iter().any(|p| p == &sub_path) {
            let mut cyc = stack.clone();
            cyc.push(sub_path);
            return err("import", format!("import cycle: {}", cyc.join(" -> ")));
        }
        if !seen.insert(sub_path.clone()) {
            continue; // merged already through another route
        }
        let text = read(&sub_path).map_err(|e| DictError {
            line: None,
            path: format!("import[{imp}]"),
            message: e,
        })?;
        let mut sub = compose_at(&text, &sub_path, read, seen, stack)?;
        let sub_endian = sub.mission.endianness;
        fix_member_endianness(&mut sub, sub_endian);
        merged.calibrations.append(&mut sub.calibrations);
        merged.types.append(&mut sub.types);
        merged.packets.append(&mut sub.packets);
        merged.commands.append(&mut sub.commands);
    }
    stack.pop();
    merged.calibrations.append(&mut d.calibrations);
    merged.types.append(&mut d.types);
    merged.packets.append(&mut d.packets);
    merged.commands.append(&mut d.commands);
    check_type_cycles(&merged.types)?;
    // The merged result is self-contained: its members are already inlined,
    // so it must not re-import on a future load.
    Ok(merged)
}

// ---------------------------------------------------------------------------
// Writer

fn pair_str(p: [f64; 2]) -> String {
    format!("[{}, {}]", toml::float(p[0]), toml::float(p[1]))
}

fn calibration_inline(c: &Calibration) -> String {
    match c {
        Calibration::Poly { coeffs } => {
            let cs: Vec<String> = coeffs.iter().map(|&c| toml::float(c)).collect();
            format!("{{ kind = \"poly\", coeffs = [{}] }}", cs.join(", "))
        }
        Calibration::Table { points } => {
            let ps: Vec<String> = points.iter().map(|&p| pair_str(p)).collect();
            format!("{{ kind = \"table\", points = [{}] }}", ps.join(", "))
        }
    }
}

fn enum_inline(e: &[EnumEntry]) -> String {
    let items: Vec<String> = e
        .iter()
        .map(|x| {
            format!(
                "{} = {}",
                toml::key(&x.raw.to_string()),
                toml::quote(&x.label)
            )
        })
        .collect();
    format!("{{ {} }}", items.join(", "))
}

struct W {
    out: String,
    indent: &'static str,
}

impl W {
    fn kv(&mut self, k: &str, v: impl fmt::Display) {
        let _ = writeln!(self.out, "{}{} = {}", self.indent, k, v);
    }
    fn s(&mut self, k: &str, v: &str) {
        self.kv(k, toml::quote(v));
    }
    fn opt_s(&mut self, k: &str, v: &Option<String>) {
        if let Some(v) = v {
            self.s(k, v);
        }
    }
    fn id(&mut self, id: &Option<IdMatch>) {
        if let Some(id) = id {
            self.kv(
                "id",
                format!(
                    "{{ field = {}, value = {} }}",
                    toml::quote(&id.field),
                    id.value
                ),
            );
        }
    }
    fn cal(&mut self, c: &Option<CalibrationRef>) {
        match c {
            None => {}
            Some(CalibrationRef::Named(n)) => self.s("calibration", n),
            Some(CalibrationRef::Inline(c)) => self.kv("calibration", calibration_inline(c)),
        }
    }
}

/// The body of a `[[*.field]]` table — `name`, layout and annotation keys
/// shared by packet fields and `[[type.field]]` members.
fn member_body(w: &mut W, f: &Field) {
    w.s("name", &f.name);
    if let Some(e) = &f.expr {
        w.s("expr", &e.to_string());
    } else {
        w.kv("offset_bits", f.offset_bits);
    }
    match &f.type_ref {
        Some(t) => w.s("type", &t.to_string()),
        None => w.s("type", &f.ty.to_string()),
    }
    if f.expr.is_none() {
        if let Some(e) = f.endianness {
            w.s("endianness", e.as_str());
        }
        match &f.length {
            Some(LenSource::Member(n)) => w.s("length", n),
            Some(LenSource::RestOfPacket) => w.s("length", "packet"),
            None => {}
        }
        if let Some(t) = f.terminator {
            w.kv("terminator", t);
        }
    }
    if let Some(c) = &f.if_ {
        w.s("if", &c.to_string());
    }
    w.cal(&f.calibration);
    w.opt_s("unit", &f.unit);
    if let Some(l) = &f.limits {
        let mut parts = Vec::new();
        if let Some(x) = l.warn {
            parts.push(format!("warn = {}", pair_str(x)));
        }
        if let Some(x) = l.alarm {
            parts.push(format!("alarm = {}", pair_str(x)));
        }
        w.kv("limits", format!("{{ {} }}", parts.join(", ")));
    }
    if !f.enumeration.is_empty() {
        w.kv("enum", enum_inline(&f.enumeration));
    }
    w.opt_s("description", &f.description);
}

/// Serializes a dictionary to canonical `.flightzen` text. The output parses
/// back to an equal [`Dictionary`] (floats are written in round-trip form).
pub fn to_string(d: &Dictionary) -> String {
    let mut w = W {
        out: String::new(),
        indent: "",
    };
    if !d.imports.is_empty() {
        let paths: Vec<String> = d.imports.iter().map(|p| toml::quote(p)).collect();
        let _ = writeln!(w.out, "import = [{}]\n", paths.join(", "));
    }
    w.out.push_str("[mission]\n");
    let m = &d.mission;
    w.s("name", &m.name);
    w.s("version", &m.version.to_string());
    w.s("endianness", m.endianness.as_str());
    if let Some(id) = m.spacecraft_id {
        w.kv("spacecraft_id", id);
    }
    match &m.time_code {
        None => {}
        Some(TimeCode::Cuc {
            coarse_octets,
            fine_octets,
            epoch,
        }) => w.kv(
            "time_code",
            format!(
                "{{ kind = \"CUC\", coarse_octets = {coarse_octets}, fine_octets = {fine_octets}, epoch = {} }}",
                toml::quote(&epoch.text)
            ),
        ),
        Some(TimeCode::Cds {
            day_octets,
            submillis_octets,
            epoch,
        }) => w.kv(
            "time_code",
            format!(
                "{{ kind = \"CDS\", day_octets = {day_octets}, submillis_octets = {submillis_octets}, epoch = {} }}",
                toml::quote(&epoch.text)
            ),
        ),
    }
    match &m.frame {
        Some(FrameConfig::Tm(f)) => w.kv(
            "tm_frame",
            format!(
                "{{ length = {}, ocf = {}, fecf = {}, asm = {} }}",
                f.length, f.ocf, f.fecf, f.asm
            ),
        ),
        Some(FrameConfig::Aos(f)) => w.kv(
            "aos_frame",
            format!(
                "{{ length = {}, insert_zone = {}, fhec = {}, ocf = {}, fecf = {}, asm = {} }}",
                f.length, f.insert_zone, f.fhec, f.ocf, f.fecf, f.asm
            ),
        ),
        Some(FrameConfig::Tc(f)) => w.kv(
            "tc_frame",
            format!(
                "{{ length = {}, fecf = {}, asm = {}, seg_hdr = {} }}",
                f.length, f.fecf, f.asm, f.seg_hdr
            ),
        ),
        Some(FrameConfig::Uslp(f)) => {
            let fecf = match f.fecf {
                UslpFecf::None => "none",
                UslpFecf::Crc16 => "crc16",
                UslpFecf::Crc32 => "crc32",
            };
            let mut s = format!(
                "length = {}, insert_zone = {}, vc_count_octets = {}, map_id = {}, uplink = {}, fecf = {:?}, asm = {}",
                f.length, f.insert_zone, f.vc_count_octets, f.map_id, f.uplink, fecf, f.asm
            );
            if let Some(t) = f.truncated_length {
                s.push_str(&format!(", truncated_length = {t}"));
            }
            w.kv("uslp_frame", format!("{{ {s} }}"));
        }
        None => {}
    }
    w.opt_s("description", &m.description);

    for c in &d.calibrations {
        w.out.push_str("\n[[calibration]]\n");
        w.s("name", &c.name);
        match &c.calibration {
            Calibration::Poly { coeffs } => {
                w.s("kind", "poly");
                let cs: Vec<String> = coeffs.iter().map(|&c| toml::float(c)).collect();
                w.kv("coeffs", format!("[{}]", cs.join(", ")));
            }
            Calibration::Table { points } => {
                w.s("kind", "table");
                let ps: Vec<String> = points.iter().map(|&p| pair_str(p)).collect();
                w.kv("points", format!("[{}]", ps.join(", ")));
            }
        }
        w.opt_s("description", &c.description);
    }

    for t in &d.types {
        w.indent = "";
        w.out.push_str("\n[[type]]\n");
        w.s("name", &t.name);
        w.opt_s("description", &t.description);
        // `size_bits` only when it says more than the members do —
        // trailing padding an importer knows about.
        let natural = t
            .fields
            .iter()
            .map(|f| f.offset_bits as u64 + d.member_bits(f.ty, f.type_ref.as_ref()))
            .max()
            .unwrap_or(0);
        if t.size_bits.is_some_and(|b| b > natural) {
            w.kv("size_bits", t.size_bits.unwrap());
        }
        for f in &t.fields {
            w.indent = "";
            w.out.push_str("\n  [[type.field]]\n");
            w.indent = "  ";
            member_body(&mut w, f);
        }
    }

    for p in &d.packets {
        w.indent = "";
        w.out.push_str("\n[[packet]]\n");
        w.s("name", &p.name);
        w.kv("apid", format!("0x{:03X}", p.apid));
        if p.secondary_header != SecondaryHeader::None {
            w.s("secondary_header", p.secondary_header.as_str());
        }
        if let Some(s) = p.service {
            w.kv("service", s);
        }
        if let Some(s) = p.subservice {
            w.kv("subservice", s);
        }
        w.id(&p.id);
        if let Some(r) = p.rate_hz {
            w.kv("rate_hz", toml::float(r));
        }
        if let Some(l) = p.length_bytes {
            w.kv("length_bytes", l);
        }
        if p.crc {
            w.kv("crc", true);
        }
        w.opt_s("description", &p.description);
        for f in &p.fields {
            w.indent = "";
            w.out.push_str("\n  [[packet.field]]\n");
            w.indent = "  ";
            member_body(&mut w, f);
        }
    }

    for c in &d.commands {
        w.indent = "";
        w.out.push_str("\n[[command]]\n");
        w.s("name", &c.name);
        w.kv("apid", format!("0x{:03X}", c.apid));
        if c.secondary_header != SecondaryHeader::PusTcV2 {
            w.s("secondary_header", c.secondary_header.as_str());
        }
        w.id(&c.id);
        if let Some(s) = c.service {
            w.kv("service", s);
        }
        if let Some(s) = c.subservice {
            w.kv("subservice", s);
        }
        w.opt_s("description", &c.description);
        for a in &c.args {
            w.indent = "";
            w.out.push_str("\n  [[command.arg]]\n");
            w.indent = "  ";
            w.s("name", &a.name);
            w.kv("offset_bits", a.offset_bits);
            match &a.type_ref {
                Some(t) => w.s("type", &t.to_string()),
                None => w.s("type", &a.ty.to_string()),
            }
            if let Some(e) = a.endianness {
                w.s("endianness", e.as_str());
            }
            match &a.length {
                Some(LenSource::Member(n)) => w.s("length", n),
                Some(LenSource::RestOfPacket) => w.s("length", "packet"),
                None => {}
            }
            if let Some(t) = a.terminator {
                w.kv("terminator", t);
            }
            if let Some(c) = &a.if_ {
                w.s("if", &c.to_string());
            }
            w.cal(&a.calibration);
            w.opt_s("unit", &a.unit);
            if let Some(r) = a.range {
                w.kv("range", pair_str(r));
            }
            if !a.enumeration.is_empty() {
                w.kv("enum", enum_inline(&a.enumeration));
            }
            if let Some(d) = a.default {
                w.kv("default", toml::float(d));
            }
            w.opt_s("description", &a.description);
        }
    }
    if let Some(s) = &d.signature {
        w.indent = "";
        w.out.push_str("\n[signature]\n");
        w.s("signer", &crate::hex::encode(&s.signer));
        w.s("value", &crate::hex::encode(&s.value));
    }
    w.out
}

// ---------------------------------------------------------------------------
// Comment-preserving reformat
//
// `to_string` regenerates a dictionary from the model, which knows nothing
// about comments. `reformat` merges the source's comments back into the
// canonical output: a comment block attaches to the next code line below it
// (a table header or a key), a `#` after a value stays on its line, and
// comments inside a multi-line value move above it. The result is still
// canonical — `reformat` is a fixed point — but no longer eats the
// documentation written into a dictionary.

/// Canonical `.flightzen` text of `src`, preserving its comments. Returns the
/// same parse errors as [`from_str`].
pub fn reformat(src: &str) -> R<String> {
    let d = from_str(src)?;
    Ok(merge_comments(src, &to_string(&d)))
}

/// Canonical text of `d` with `src`'s comments merged back — the variant of
/// [`reformat`] for a model the caller changed (e.g. signing).
pub fn reformat_model(src: &str, d: &Dictionary) -> String {
    merge_comments(src, &to_string(d))
}

/// Which TOML string mode the scanner is in after each line.
#[derive(PartialEq)]
enum StrMode {
    Normal,
    Basic,
    Literal,
    MultiBasic,
    MultiLiteral,
}

/// Finds the first `#` outside strings in a line and counts the line's
/// unclosed `[`/`{` depth. `mode` carries multi-line string state across
/// lines; a `#` inside a (possibly multi-line) string is not a comment.
fn split_comment(line: &str, mode: &mut StrMode) -> (Option<usize>, i32) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    while i < b.len() {
        match *mode {
            StrMode::Normal => match b[i] {
                b'#' => return (Some(i), depth),
                b'"' if b[i..].starts_with(b"\"\"\"") => {
                    *mode = StrMode::MultiBasic;
                    i += 2;
                }
                b'"' => *mode = StrMode::Basic,
                b'\'' if b[i..].starts_with(b"'''") => {
                    *mode = StrMode::MultiLiteral;
                    i += 2;
                }
                b'\'' => *mode = StrMode::Literal,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                _ => {}
            },
            StrMode::Basic => match b[i] {
                b'\\' => i += 1,
                b'"' => *mode = StrMode::Normal,
                _ => {}
            },
            StrMode::Literal => {
                if b[i] == b'\'' {
                    *mode = StrMode::Normal;
                }
            }
            StrMode::MultiBasic => {
                if b[i] == b'\\' {
                    i += 1;
                } else if b[i..].starts_with(b"\"\"\"") {
                    *mode = StrMode::Normal;
                    i += 2;
                }
            }
            StrMode::MultiLiteral => {
                if b[i..].starts_with(b"'''") {
                    *mode = StrMode::Normal;
                    i += 2;
                }
            }
        }
        i += 1;
    }
    (None, depth)
}

/// Positions comments attach to: `H` a table header, `K` a key inside the
/// current header's table; both carry an ordinal so repeated shapes stay
/// distinct (packets, fields, `name` keys).
#[derive(Default)]
struct Anchors {
    headers: Vec<(String, usize)>,
    keys: Vec<(String, usize)>,
    section: String,
}

fn ord(counts: &mut Vec<(String, usize)>, what: &str) -> usize {
    match counts.iter_mut().find(|(k, _)| k == what) {
        Some((_, n)) => {
            *n += 1;
            *n
        }
        None => {
            counts.push((what.into(), 0));
            0
        }
    }
}

impl Anchors {
    fn header(&mut self, raw: &str) -> String {
        let norm: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let n = ord(&mut self.headers, &norm);
        self.keys.clear();
        self.section = format!("H{norm}#{n}");
        self.section.clone()
    }

    fn key(&mut self, raw: &str) -> String {
        let key = raw.trim_end();
        let scoped = format!("{}|{key}", self.section);
        let n = ord(&mut self.keys, &scoped);
        format!("{scoped}#{n}")
    }
}

fn attach(before: &mut Vec<(String, Vec<String>)>, anchor: String, comments: &mut Vec<String>) {
    if comments.is_empty() {
        return;
    }
    match before.iter_mut().find(|(a, _)| *a == anchor) {
        Some((_, cs)) => cs.append(comments),
        None => before.push((anchor, core::mem::take(comments))),
    }
}

/// Re-emits `canonical` with `src`'s comments interleaved at their anchors.
fn merge_comments(src: &str, canonical: &str) -> String {
    const EOF: &str = "EOF";
    let mut before: Vec<(String, Vec<String>)> = Vec::new();
    let mut trailing: Vec<(String, String)> = Vec::new();
    let mut anchors = Anchors::default();
    let mut pending: Vec<String> = Vec::new();
    let mut mode = StrMode::Normal;
    // A `key =` whose value is not finished on its line (multi-line array or
    // string): anchor, remaining bracket depth, comments collected inside.
    let mut open: Option<(String, i32, Vec<String>)> = None;

    for raw in src.lines() {
        if let Some((anchor, depth, inner)) = open.as_mut() {
            let (hash, d) = split_comment(raw, &mut mode);
            *depth += d;
            if let Some(h) = hash {
                inner.push(raw[h..].trim().to_string());
            }
            if *depth <= 0 && mode == StrMode::Normal {
                pending.append(inner);
                attach(&mut before, anchor.clone(), &mut pending);
                open = None;
            }
            continue;
        }
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with('#') {
            pending.push(t.to_string());
            continue;
        }
        let (hash, depth) = split_comment(raw, &mut mode);
        let code = raw[..hash.unwrap_or(raw.len())].trim();
        let anchor = if code.starts_with('[') {
            anchors.header(code)
        } else {
            anchors.key(code.split('=').next().unwrap_or(""))
        };
        attach(&mut before, anchor.clone(), &mut pending);
        if let Some(h) = hash {
            trailing.push((anchor.clone(), raw[h..].trim().to_string()));
        }
        if depth > 0 || mode != StrMode::Normal {
            open = Some((anchor, depth, Vec::new()));
        }
    }
    if let Some((anchor, _, mut inner)) = open {
        inner.append(&mut pending);
        attach(&mut before, anchor, &mut inner);
    }
    attach(&mut before, EOF.into(), &mut pending);

    let mut anchors = Anchors::default();
    let mut out = String::with_capacity(canonical.len() + 256);
    for line in canonical.lines() {
        let t = line.trim();
        let anchor = if t.starts_with('[') {
            Some(anchors.header(t))
        } else if t.contains('=') {
            Some(anchors.key(t.split('=').next().unwrap_or("")))
        } else {
            None
        };
        if let Some(i) = anchor
            .as_ref()
            .and_then(|a| before.iter().position(|(x, _)| x == a))
        {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            for c in before.remove(i).1 {
                let _ = writeln!(out, "{indent}{c}");
            }
        }
        out.push_str(line);
        if let Some(i) = anchor
            .as_ref()
            .and_then(|a| trailing.iter().position(|(x, _)| x == a))
        {
            let _ = write!(out, " {}", trailing.remove(i).1);
        }
        out.push('\n');
    }
    // Anything left (comments below the last line, or above a key the
    // canonical form renames) still belongs in the file: keep it at the end.
    let mut first = true;
    for (_, cs) in before {
        for c in cs {
            if first {
                out.push('\n');
                first = false;
            }
            let _ = writeln!(out, "{c}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"
[mission]
name = "KZ-SIM-1"
version = "1.4.0"
endianness = "big"
time_code = { kind = "CUC", coarse_octets = 4, fine_octets = 2, epoch = "2000-01-01T00:00:00 TAI" }

[[packet]]
name = "EPS_HK"
apid = 0x064
secondary_header = "pus_tm_v2"
rate_hz = 1

  [[packet.field]]
  name = "batt_voltage"
  offset_bits = 0
  type = "u16"
  calibration = { kind = "poly", coeffs = [0.0, 0.001] }
  unit = "V"
  limits = { warn = [6.8, 8.4], alarm = [6.4, 8.6] }

  [[packet.field]]
  name = "heater_state"
  offset_bits = 16
  type = "u1"
  enum = { 0 = "OFF", 1 = "ON" }
"#;

    #[test]
    fn loads_spec_example() {
        let d = from_str(SPEC).unwrap();
        assert_eq!(d.mission.version, Version::new(1, 4, 0));
        assert_eq!(d.mission.time_code.as_ref().unwrap().len(), 6);
        let p = &d.packets[0];
        assert_eq!(p.apid, 0x64);
        assert_eq!(p.secondary_header, SecondaryHeader::PusTmV2);
        assert_eq!(p.fields[0].ty, DataType::Uint(16));
        assert_eq!(p.fields[1].enumeration[1].label, "ON");
    }

    #[test]
    fn roundtrip() {
        let d = from_str(SPEC).unwrap();
        let text = to_string(&d);
        assert_eq!(from_str(&text).unwrap(), d);
        // Canonical form is a fixed point.
        assert_eq!(to_string(&from_str(&text).unwrap()), text);
    }

    #[test]
    fn tc_frame_parses_roundtrips_and_excludes_the_downlink_keys() {
        let src = r#"
[mission]
name = "T"
version = "1.0.0"
spacecraft_id = 42
tc_frame = { length = 512, fecf = true, asm = false, seg_hdr = true }
"#;
        let d = from_str(src).unwrap();
        let Some(FrameConfig::Tc(c)) = d.mission.frame else {
            panic!("expected tc_frame")
        };
        assert_eq!(
            (c.length, c.fecf, c.asm, c.seg_hdr),
            (512, true, false, true)
        );
        let d2 = from_str(&to_string(&d)).unwrap();
        assert_eq!(d, d2);
        for key in ["tm_frame", "aos_frame"] {
            let bad = src.replace("tc_frame", key);
            let e = from_str(&bad).unwrap_err();
            assert!(e.to_string().contains("unknown key"), "{key}: {e}");
        }
        // Two frame layouts at once is an error, not a precedence rule.
        let bad = src.replace(
            "tc_frame = { length = 512, fecf = true, asm = false, seg_hdr = true }",
            "tc_frame = { length = 512 }\naos_frame = { length = 512 }",
        );
        let e = from_str(&bad).unwrap_err();
        assert!(
            e.to_string().contains("mutually exclusive")
                || e.to_string().contains("one link layout"),
            "{e}"
        );
    }

    #[test]
    fn uslp_frame_parses_roundtrips_and_validates_fecf() {
        let src = r#"
[mission]
name = "T"
version = "1.0.0"
spacecraft_id = 0xBEEF
uslp_frame = { length = 1024, insert_zone = 4, vc_count_octets = 5, map_id = 3, uplink = true, fecf = "crc32", truncated_length = 16, asm = true }
"#;
        let d = from_str(src).unwrap();
        let Some(FrameConfig::Uslp(c)) = d.mission.frame else {
            panic!("expected uslp_frame")
        };
        assert_eq!(
            (
                c.length,
                c.insert_zone,
                c.vc_count_octets,
                c.map_id,
                c.uplink,
                c.fecf,
                c.truncated_length,
                c.asm
            ),
            (1024, 4, 5, 3, true, UslpFecf::Crc32, Some(16), true)
        );
        let d2 = from_str(&to_string(&d)).unwrap();
        assert_eq!(d, d2);
        for key in ["tm_frame", "aos_frame", "tc_frame"] {
            let bad = src.replace("uslp_frame", key);
            let e = from_str(&bad).unwrap_err();
            assert!(e.to_string().contains("unknown key"), "{key}: {e}");
        }
        let bad = src.replace("uslp_frame = { length = 1024", "uslp_frame = { length = 1024 }\ntc_frame = { length = 64 }\nuslp_frame = { length = 1024");
        let _ = bad; // (mutual exclusion covered by the tc test)
                     // A bad fecf string is a named error, not a silent default.
        let bad = src.replace("fecf = \"crc32\"", "fecf = \"md5\"");
        let e = from_str(&bad).unwrap_err();
        assert!(e.to_string().contains("crc16"), "{e}");
        // USLP's 16-bit SCID: 0xBEEF parses here but overflows the 10-bit
        // TM/TC field — swapping the key must fail on the SCID bound too.
        let bad = src.replace("uslp_frame", "tm_frame").replace(
            "insert_zone = 4, vc_count_octets = 5, map_id = 3, uplink = true, fecf = \"crc32\", truncated_length = 16, ",
            "ocf = false, fecf = true, ",
        );
        let e = from_str(&bad).unwrap_err();
        assert!(
            e.to_string().contains("spacecraft_id") || e.to_string().contains("1023"),
            "{e}"
        );
    }

    #[test]
    fn conditional_members_parse_and_write() {
        let src = r#"
[mission]
name = "T"
version = "0.1.0"

[[packet]]
name = "P"
apid = 1
  [[packet.field]]
  name = "mode"
  offset_bits = 0
  type = "u2"
  [[packet.field]]
  name = "sci"
  offset_bits = 8
  type = "u16"
  if = "mode == 2"

[[command]]
name = "C"
apid = 2
  [[command.arg]]
  name = "bank"
  offset_bits = 0
  type = "u4"
  [[command.arg]]
  name = "data"
  offset_bits = 8
  type = "u8[8]"
  if = "bank != 0"
"#;
        let d = from_str(src).unwrap();
        let f = &d.packets[0].fields[1];
        assert_eq!(
            f.if_.as_ref().map(Cond::to_string).as_deref(),
            Some("mode == 2")
        );
        let a = &d.commands[0].args[1];
        assert_eq!(
            a.if_.as_ref().map(Cond::to_string).as_deref(),
            Some("bank != 0")
        );
        let text = to_string(&d);
        assert!(text.contains("if = \"mode == 2\""), "{text}");
        assert!(text.contains("if = \"bank != 0\""), "{text}");
        assert_eq!(from_str(&text).unwrap(), d);
        // Operator spacing is canonical on write.
        let odd = from_str(&src.replace("mode == 2", "mode==2")).unwrap();
        assert_eq!(odd, d);
        // Rejected shapes.
        for bad in ["if = \"mode\"", "if = \"== 2\"", "if = \"mode ~~ 2\""] {
            assert!(
                from_str(&src.replace("if = \"mode == 2\"", bad)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn derived_members_parse_and_write() {
        let src = r#"
[mission]
name = "T"
version = "0.1.0"

[[packet]]
name = "P"
apid = 1
  [[packet.field]]
  name = "mode"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "rate"
  offset_bits = 8
  type = "u16"
  [[packet.field]]
  name = "volume"
  type = "u32"
  expr = "rate*2+mode"
  [[packet.field]]
  name = "half"
  type = "i16"
  expr = "(rate - mode) / 2"
"#;
        let d = from_str(src).unwrap();
        let f = &d.packets[0].fields;
        assert_eq!(
            f[2].expr.as_ref().map(Expr::to_string).as_deref(),
            Some("rate * 2 + mode")
        );
        assert_eq!(
            f[3].expr.as_ref().map(Expr::to_string).as_deref(),
            Some("(rate - mode) / 2")
        );
        // A derived member writes `expr` instead of `offset_bits`, and no
        // `endianness`/`length`.
        let text = to_string(&d);
        let vol = text.split("name = \"volume\"").nth(1).unwrap();
        let vol = vol.split("[[packet.field]]").next().unwrap();
        assert!(vol.contains("expr = \"rate * 2 + mode\""), "{vol}");
        assert!(!vol.contains("offset_bits"), "{vol}");
        assert!(!vol.contains("endianness"), "{vol}");
        assert_eq!(from_str(&text).unwrap(), d);
        // Canonicalisation is a fixed point on the second write too.
        assert_eq!(to_string(&from_str(&text).unwrap()), text);
        // Wire-only keys are rejected alongside `expr`.
        for bad in [
            "offset_bits = 0",
            "endianness = \"little\"",
            "length = \"packet\"",
        ] {
            assert!(
                from_str(&src.replace(
                    "expr = \"rate*2+mode\"",
                    &alloc::format!("expr = \"rate*2+mode\"\n  {bad}")
                ))
                .is_err(),
                "{bad}"
            );
        }
        // And `expr` is not an argument key.
        let cmd = r#"
[mission]
name = "T"
version = "0.1.0"

[[command]]
name = "C"
apid = 2
  [[command.arg]]
  name = "a"
  offset_bits = 0
  type = "u8"
  expr = "a + 1"
"#;
        assert!(from_str(cmd).is_err());
    }

    #[test]
    fn reformat_keeps_comments() {
        let src = r#"# Mission header comment.
# spans several lines.

[mission]
name = "M"            # the mission name
version = "1.0.0"
endianness = "big"
description = "a # not a comment"

# About EPS_HK.
[[packet]]
name = "EPS_HK"
apid = 0x064

  # field comment
  [[packet.field]]
  name = "v"
  offset_bits = 0
  type = "u16"
  calibration = { kind = "table", points = [
    [1.0, 2.0], # pair
    [3.0, 4.0],
  ] }
"#;
        let out = reformat(src).unwrap();
        let mpos = out.find("[mission]").unwrap();
        assert!(out[..mpos].contains("# Mission header comment."));
        assert!(out.contains("name = \"M\" # the mission name"));
        assert!(out.contains("description = \"a # not a comment\""));
        let i = out.find("# About EPS_HK.").unwrap();
        assert!(i < out.find("[[packet]]").unwrap());
        assert!(out.contains("  # field comment\n  [[packet.field]]"));
        assert!(out.contains("# pair"));
        assert_eq!(reformat(&out).unwrap(), out, "not a fixed point");
        // Comment-free input is byte-identical to plain canonical output.
        assert_eq!(reformat(SPEC).unwrap(), to_string(&from_str(SPEC).unwrap()));
    }

    #[test]
    fn extreme_enum_keys_roundtrip() {
        let src = SPEC.replace(
            "enum = { 0 = \"OFF\", 1 = \"ON\" }",
            "enum = { -9223372036854775808 = \"MIN\", 0x7F = \"HEX\", 9223372036854775807 = \"MAX\" }",
        );
        let d = from_str(&src).unwrap();
        let e = &d.packets[0].fields[1].enumeration;
        assert_eq!((e[0].raw, e[1].raw, e[2].raw), (i64::MIN, 0x7F, i64::MAX));
        assert_eq!(from_str(&to_string(&d)).unwrap(), d);
    }

    #[test]
    fn strict_errors() {
        let bad = SPEC.replace("unit = \"V\"", "unti = \"V\"");
        let e = from_str(&bad).unwrap_err();
        assert_eq!(e.path, "packet[EPS_HK].field[batt_voltage].unti");
        // A `[[type]]` reference is a name, not a builtin — `u99` parses as
        // one and lint's FZ024 names it unknown. Malformed references are
        // still load errors.
        let bad = SPEC.replace("\"u16\"", "\"Vec3[x]\"");
        assert!(from_str(&bad)
            .unwrap_err()
            .message
            .contains("invalid record count"));
        let bad = SPEC.replace("\"u16\"", "\"a.b\"");
        assert!(from_str(&bad).is_err());
        let bad = SPEC.replace("0x064", "0x800");
        assert!(from_str(&bad).is_err());
        let bad = SPEC.replace("1.4.0", "1.4");
        assert!(from_str(&bad).is_err());
    }

    // ---- composition: `import = [...]` ------------------------------------

    fn fs<'a>(files: &'a [(&'a str, &'a str)]) -> impl FnMut(&str) -> Result<String, String> + 'a {
        move |p| {
            files
                .iter()
                .find(|(n, _)| *n == p)
                .map(|(_, t)| t.to_string())
                .ok_or_else(|| format!("{p}: not found"))
        }
    }

    const CALS: &str = r#"
[mission]
name = "SHARED"
version = "1.0.0"
endianness = "big"

[[calibration]]
name = "volts"
kind = "poly"
coeffs = [0.0, 0.001]
"#;

    const BUS: &str = r#"
[mission]
name = "BUS"
version = "1.0.0"
endianness = "little"

[[packet]]
name = "BUS_HK"
apid = 0x050
  [[packet.field]]
  name = "counter"
  offset_bits = 0
  type = "u16"
  [[packet.field]]
  name = "raw"
  offset_bits = 16
  type = "u8"
"#;

    const SAT: &str = r#"
import = ["shared/cals.flightzen", "bus.flightzen"]

[mission]
name = "SAT"
version = "2.0.0"
endianness = "big"

[[packet]]
name = "SAT_HK"
apid = 0x060
  [[packet.field]]
  name = "voltage"
  offset_bits = 0
  type = "u16"
  calibration = "volts"
"#;

    #[test]
    fn import_parses_without_merging() {
        let d = from_str(SAT).unwrap();
        assert_eq!(d.imports, ["shared/cals.flightzen", "bus.flightzen"]);
        // from_str alone is file-local: the imported packet is not here.
        assert_eq!(d.packets.len(), 1);
        // Round-trips through canonical text.
        assert!(
            to_string(&d).starts_with("import = [\"shared/cals.flightzen\", \"bus.flightzen\"]")
        );
        assert_eq!(from_str(&to_string(&d)).unwrap(), d);
    }

    #[test]
    fn compose_merges_in_import_order() {
        let files = [
            ("shared/cals.flightzen", CALS),
            ("bus.flightzen", BUS),
            ("sat.flightzen", SAT),
        ];
        let d = compose(SAT, "sat.flightzen", &mut fs(&files)).unwrap();
        assert_eq!(d.mission.name, "SAT");
        assert_eq!(d.calibrations.len(), 1);
        assert_eq!(
            d.packets
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["BUS_HK", "SAT_HK"]
        );
        // The imported calibration is visible to the host's own fields.
        assert!(d.calibration("volts").is_some());
    }

    #[test]
    fn compose_keeps_fragment_endianness() {
        let files = [
            ("shared/cals.flightzen", CALS),
            ("bus.flightzen", BUS),
            ("sat.flightzen", SAT),
        ];
        let d = compose(SAT, "sat.flightzen", &mut fs(&files)).unwrap();
        let bus = &d.packets[0];
        assert_eq!(bus.name, "BUS_HK");
        // The little-endian fragment's multi-octet member is materialized;
        // the u8 member needs none.
        assert_eq!(bus.fields[0].endianness, Some(Endianness::Little));
        assert_eq!(bus.fields[1].endianness, None);
        // The host's own member stays untouched.
        assert_eq!(d.packets[1].fields[0].endianness, None);
    }

    #[test]
    fn compose_dedups_diamonds_and_reports_cycles() {
        let a = "import = [\"b\", \"c\"]\n[mission]\nname = \"A\"\nversion = \"1.0.0\"\nendianness = \"big\"\n";
        let d = "[mission]\nname = \"D\"\nversion = \"1.0.0\"\nendianness = \"big\"\n[[packet]]\nname = \"P\"\napid = 1\n";
        let b = "import = [\"d\"]\n[mission]\nname = \"B\"\nversion = \"1.0.0\"\nendianness = \"big\"\n";
        let c = "import = [\"d\"]\n[mission]\nname = \"C\"\nversion = \"1.0.0\"\nendianness = \"big\"\n";
        let files = [("a", a), ("b", b), ("c", c), ("d", d)];
        let d2 = compose(a, "a", &mut fs(&files)).unwrap();
        assert_eq!(d2.packets.len(), 1, "diamond import merged `d` twice");

        // Cycle: a -> b -> a.
        let b2 = b.replace("[\"d\"]", "[\"a\"]");
        let files = [("a", a), ("b", &b2), ("c", c), ("d", d)];
        let e = compose(a, "a", &mut fs(&files)).unwrap_err();
        assert!(e.message.contains("cycle"), "{e}");

        // Missing file names the import that failed.
        let e = compose(SAT, "sat.flightzen", &mut fs(&[])).unwrap_err();
        assert!(e.path.contains("import"), "{e}");
        assert!(e.message.contains("not found"), "{e}");
    }

    #[test]
    fn compose_resolves_windows_paths() {
        // `C:\dir\sat.flightzen` must not gain a stray `/` root when its
        // `import` list resolves — the resolved path goes to the reader
        // verbatim.
        let files = [
            ("C:/proj/shared/cals.flightzen", CALS),
            ("C:/proj/bus.flightzen", BUS),
            ("C:/proj/sat.flightzen", SAT),
        ];
        let mut seen = Vec::new();
        let d = compose(SAT, "C:\\proj\\sat.flightzen", &mut |p| {
            seen.push(p.to_string());
            files
                .iter()
                .find(|(k, _)| *k == p)
                .map(|(_, v)| v.to_string())
                .ok_or_else(|| format!("{p}: not found"))
        })
        .unwrap();
        assert_eq!(d.packets.len(), 2);
        assert!(
            seen.iter().any(|p| p == "C:/proj/bus.flightzen"),
            "{seen:?}"
        );

        // A `\\host\share` UNC import path stays absolute.
        let unc = "import = ['\\\\host\\share\\bus.flightzen']\n[mission]\nname = \"U\"\nversion = \"1.0.0\"\nendianness = \"big\"\n";
        let mut seen = Vec::new();
        let d = compose(unc, "D:\\proj\\u.flightzen", &mut |p| {
            seen.push(p.to_string());
            if p == "//host/share/bus.flightzen" {
                Ok(BUS.to_string())
            } else {
                Err(format!("{p}: not found"))
            }
        })
        .unwrap();
        assert_eq!(d.packets.len(), 1);
        assert_eq!(seen, ["//host/share/bus.flightzen"]);
    }

    #[test]
    fn signature_table_parses_and_validates() {
        let signer = "00".repeat(32);
        let value = "11".repeat(64);
        let src = format!(
            "[mission]\nname = \"S\"\nversion = \"1.0.0\"\nendianness = \"big\"\n\
             \n[signature]\nsigner = \"{signer}\"\nvalue = \"{value}\"\n"
        );
        let d = from_str(&src).unwrap();
        let s = d.signature.unwrap();
        assert_eq!(s.signer[0], 0);
        assert_eq!(s.value[63], 0x11);
        // the writer emits it last, exactly once
        let text = to_string(&d);
        assert_eq!(text.matches("[signature]").count(), 1);
        assert!(text.trim_end().ends_with(&format!("\"{value}\"")));

        // malformed pieces each fail to parse
        let cases = [
            src.replace(&signer, "zz"),
            src.replace(&value, "zz"),
            src.replace(&signer, &"00".repeat(31)),
            src.replace(&value, &"11".repeat(63)),
            format!("{src}\n[signature.extra]\nnope = 1\n"),
            src.replace("signer", "signer_extra"),
        ];
        for (i, c) in cases.iter().enumerate() {
            assert!(from_str(c).is_err(), "case {i} must fail");
        }
    }
}
