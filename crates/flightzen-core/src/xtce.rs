//! XTCE 1.2 import (OMG / CCSDS 660.1-G): turns an XTCE `SpaceSystem` into a
//! [`Dictionary`].
//!
//! XTCE can describe far more than the v0 model holds, so this importer takes
//! the common, fixed-layout subset that CCSDS missions use and reports
//! everything else as a note instead of guessing.
//!
//! ## What is read
//!
//! | XTCE | FlightZen |
//! | :--- | :--- |
//! | `SpaceSystem@name`, `Header@version` | `[mission]` name and version (version only if it is `MAJOR.MINOR.PATCH`) |
//! | `Integer`/`Float`/`Enumerated`/`Boolean` parameter and argument types | `u*` / `i*` / `f32` / `f64`, from the *data encoding* |
//! | `IntegerDataEncoding@encoding` | `unsigned` → `u*`, `twosComplement` → `i*` |
//! | `byteOrder="leastSignificantByteFirst"` | `endianness = "little"` |
//! | `PolynomialCalibrator` / linear `SplineCalibrator` | `poly` / `table` calibration |
//! | `UnitSet/Unit` | `unit` |
//! | `StaticAlarmRanges` `WarningRange` / `CriticalRange` (both bounds) | `limits.warn` / `limits.alarm` |
//! | `EnumerationList`, `Boolean@zero/oneStringValue` | `enum` |
//! | `ValidRange` on argument types | argument `range` |
//! | `SequenceContainer` + `BaseContainer` with an APID restriction | one packet per concrete container |
//! | `MetaCommand` + `BaseMetaCommand` with an APID assignment | one command per concrete meta-command |
//!
//! ## Layout rules
//!
//! * A packet's layout is the concatenation of its container chain, root
//!   first. Entries default to `previousEntry` with offset 0;
//!   `LocationInContainerInBits` with `previousEntry` or `containerStart` is
//!   honoured. `containerStart` is taken as the start of the packet.
//! * If the APID parameter sits at bits 5–15 of the chain, the chain includes
//!   the 6-octet CCSDS primary header: entries inside it are dropped and the
//!   rest get `offset_bits = position - 48`. Otherwise the containers are taken
//!   to describe application data only, and positions are used as they are.
//! * Base containers holding a PUS-C TM header (service and subservice
//!   restricted at bits 56 and 64, 7 octets plus the time code given in
//!   [`XtceOptions::time_code`]) give `secondary_header = "pus_tm_v2"` with
//!   that service and subservice. A PUS-C TC header (5 octets, service and
//!   subservice assigned at bits 56 and 64) gives `"pus_tc_v2"` likewise.
//! * Other secondary-header parameters become ordinary fields, so decoding
//!   stays exact: the packet gets `secondary_header = "custom"` (flag set,
//!   header described by its fields); otherwise `"none"`.
//! * A restriction on a field of the data becomes the packet's `id`.
//!
//! ## Not read (reported as notes)
//!
//! String, binary, array and aggregate parameters, dynamic sizes, include
//! conditions, context calibrators and alarms, non-linear splines, one-sided
//! alarm ranges, and restrictions that are neither APID, PUS service and
//! subservice, nor a single data field.

use crate::icd::Imported;
use crate::model::*;
use crate::xml::{self, Element};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// An import error, with the 1-based line in the XTCE file (0 if unknown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XtceError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for XtceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

impl From<xml::XmlError> for XtceError {
    fn from(e: xml::XmlError) -> Self {
        Self {
            line: e.line,
            message: format!("XML: {}", e.message),
        }
    }
}

/// Mission settings to use instead of (or where XTCE lacks) its own.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct XtceOptions {
    /// Overrides `SpaceSystem@name`.
    pub name: Option<String>,
    /// Overrides `Header@version`; the default is 0.1.0 if XTCE has no semver.
    pub version: Option<Version>,
    /// Mission default byte order (XTCE's default is big-endian).
    pub endianness: Option<Endianness>,
    pub time_code: Option<TimeCode>,
}

/// A resolved parameter or argument type.
#[derive(Debug, Clone)]
struct Ty {
    /// Raw encoding; `None` = unsupported type (reason in `unsupported`).
    raw: Option<DataType>,
    /// Size in bits even when the type is unsupported, if XTCE gives it.
    bits: Option<u32>,
    unsupported: Option<String>,
    endianness: Option<Endianness>,
    calibration: Option<Calibration>,
    unit: Option<String>,
    limits: Option<Limits>,
    range: Option<[f64; 2]>,
    enumeration: Vec<EnumEntry>,
}

/// A named item (parameter or argument) with its type name.
#[derive(Debug, Clone)]
struct Item {
    ty: String,
    description: Option<String>,
    initial: Option<f64>,
}

/// One laid-out entry of a container chain.
#[derive(Debug, Clone)]
struct Placed {
    name: String,
    start: u32,
    bits: u32,
    /// Fixed value assigned by a restriction or argument assignment.
    fixed: Option<f64>,
}

struct Ctx {
    notes: Vec<String>,
}

impl Ctx {
    fn note(&mut self, s: String) {
        if !self.notes.contains(&s) {
            self.notes.push(s);
        }
    }
}

/// Last segment of an XTCE reference path (`/KZ/HK/batt_v` → `batt_v`).
fn short(r: &str) -> &str {
    r.rsplit('/').next().unwrap_or(r)
}

fn num(s: &str) -> Option<f64> {
    let s = s.trim();
    let v = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()? as f64
    } else {
        s.parse::<f64>().ok()?
    };
    v.is_finite().then_some(v)
}

/// Whole number check without `f64::fract` (not in `core`).
fn is_int(v: f64) -> bool {
    v.abs() < 9.0e15 && v == (v as i64) as f64
}

fn err(line: usize, message: impl Into<String>) -> XtceError {
    XtceError {
        line,
        message: message.into(),
    }
}

fn description(e: &Element) -> Option<String> {
    e.child("LongDescription")
        .map(|d| d.text.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| e.attr("shortDescription").map(str::to_string))
        .filter(|t| !t.is_empty())
}

fn is_apid(name: &str) -> bool {
    name.to_ascii_lowercase().contains("apid")
}

// ---------------------------------------------------------------------------
// Types

fn byte_order(enc: &Element) -> Option<Endianness> {
    match enc.attr("byteOrder") {
        // Big-endian is XTCE's default and the mission default: leave it implicit.
        Some("leastSignificantByteFirst") => Some(Endianness::Little),
        _ => None,
    }
}

fn calibrator(enc: &Element, cx: &mut Ctx, what: &str) -> Option<Calibration> {
    if enc.child("ContextCalibratorList").is_some() {
        cx.note(format!(
            "{what}: context calibrators ignored; default calibrator used"
        ));
    }
    let cal = enc.child("DefaultCalibrator")?;
    if let Some(p) = cal.child("PolynomialCalibrator") {
        let mut coeffs: Vec<f64> = Vec::new();
        for t in p.children_named("Term") {
            let (Some(c), Some(e)) = (
                t.attr("coefficient").and_then(num),
                t.attr("exponent").and_then(num),
            ) else {
                cx.note(format!(
                    "{what}: polynomial term without coefficient/exponent ignored"
                ));
                continue;
            };
            if !(0.0..=16.0).contains(&e) || !is_int(e) {
                cx.note(format!(
                    "{what}: polynomial exponent {e} unsupported; calibration dropped"
                ));
                return None;
            }
            let e = e as usize;
            if coeffs.len() <= e {
                coeffs.resize(e + 1, 0.0);
            }
            coeffs[e] += c;
        }
        return (!coeffs.is_empty()).then_some(Calibration::Poly { coeffs });
    }
    if let Some(sp) = cal.child("SplineCalibrator") {
        let order = sp.attr("order").and_then(num).unwrap_or(1.0);
        if order != 1.0 {
            cx.note(format!(
                "{what}: spline of order {order} unsupported; calibration dropped"
            ));
            return None;
        }
        let mut points = Vec::new();
        for p in sp.children_named("SplinePoint") {
            match (
                p.attr("raw").and_then(num),
                p.attr("calibrated").and_then(num),
            ) {
                (Some(r), Some(c)) => points.push([r, c]),
                _ => cx.note(format!(
                    "{what}: spline point without raw/calibrated ignored"
                )),
            }
        }
        return (!points.is_empty()).then_some(Calibration::Table { points });
    }
    cx.note(format!(
        "{what}: calibrator kind not supported; calibration dropped"
    ));
    None
}

fn range_of(r: &Element) -> Option<[f64; 2]> {
    let lo = r
        .attr("minInclusive")
        .or(r.attr("minExclusive"))
        .and_then(num);
    let hi = r
        .attr("maxInclusive")
        .or(r.attr("maxExclusive"))
        .and_then(num);
    Some([lo?, hi?])
}

fn alarms(t: &Element, cx: &mut Ctx, what: &str) -> Option<Limits> {
    if t.child("ContextAlarmList").is_some() {
        cx.note(format!("{what}: context alarms ignored"));
    }
    let ranges = t.path(&["DefaultAlarm", "StaticAlarmRanges"])?;
    let mut lim = Limits {
        warn: None,
        alarm: None,
    };
    for r in &ranges.children {
        let slot = match r.name.as_str() {
            "WarningRange" | "WatchRange" => &mut lim.warn,
            "CriticalRange" | "SevereRange" | "DistressRange" => &mut lim.alarm,
            _ => continue,
        };
        match range_of(r) {
            Some(v) if slot.is_none() => *slot = Some(v),
            Some(_) => {}
            None => cx.note(format!("{what}: one-sided {} ignored", r.name)),
        }
    }
    (lim.warn.is_some() || lim.alarm.is_some()).then_some(lim)
}

fn int_encoding(enc: &Element, what: &str) -> Result<DataType, String> {
    let bits = enc.attr("sizeInBits").and_then(num).unwrap_or(8.0);
    if !(1.0..=64.0).contains(&bits) || !is_int(bits) {
        return Err(format!("{what}: integer size {bits} bits unsupported"));
    }
    let b = bits as u8;
    match enc.attr("encoding").unwrap_or("unsigned") {
        "unsigned" => Ok(DataType::Uint(b)),
        "twosComplement" | "twosCompliment" if b >= 2 => Ok(DataType::Int(b)),
        other => Err(format!(
            "{what}: integer encoding `{other}` ({b} bits) unsupported"
        )),
    }
}

fn parse_type(t: &Element, cx: &mut Ctx) -> Ty {
    let name = t.attr("name").unwrap_or("?");
    let what = format!("type `{name}`");
    let mut ty = Ty {
        raw: None,
        bits: None,
        unsupported: None,
        endianness: None,
        calibration: None,
        unit: None,
        limits: alarms(t, cx, &what),
        range: None,
        enumeration: Vec::new(),
    };
    ty.unit = t
        .path(&["UnitSet", "Unit"])
        .map(|u| u.text.clone())
        .filter(|u| !u.is_empty());
    for vr in [
        t.child("ValidRange"),
        t.path(&["ValidRangeSet", "ValidRange"]),
    ]
    .into_iter()
    .flatten()
    {
        ty.range = ty.range.or_else(|| range_of(vr));
    }
    let kind = t
        .name
        .trim_end_matches("ParameterType")
        .trim_end_matches("ArgumentType");
    let int_enc = t.child("IntegerDataEncoding");
    let float_enc = t.child("FloatDataEncoding");
    let result: Result<DataType, String> = match (kind, int_enc, float_enc) {
        ("Integer" | "Enumerated" | "Boolean" | "Float", Some(e), _) => {
            ty.endianness = byte_order(e);
            ty.calibration = calibrator(e, cx, &what);
            int_encoding(e, &what)
        }
        ("Float" | "Integer", None, Some(e)) => {
            ty.endianness = byte_order(e);
            ty.calibration = calibrator(e, cx, &what);
            match (
                e.attr("sizeInBits").and_then(num).unwrap_or(32.0) as u32,
                e.attr("encoding").unwrap_or("IEEE754_1985"),
            ) {
                (32, "IEEE754_1985" | "IEEE754") => Ok(DataType::F32),
                (64, "IEEE754_1985" | "IEEE754") => Ok(DataType::F64),
                (b, enc) => Err(format!(
                    "{what}: float encoding `{enc}` ({b} bits) unsupported"
                )),
            }
        }
        ("Boolean", None, None) => Ok(DataType::Uint(8)),
        ("Integer" | "Enumerated", None, None) => {
            let bits = t.attr("sizeInBits").and_then(num).unwrap_or(32.0);
            let signed = t.attr("signed") != Some("false") && kind == "Integer";
            if (2.0..=64.0).contains(&bits) && is_int(bits) {
                Ok(if signed {
                    DataType::Int(bits as u8)
                } else {
                    DataType::Uint(bits as u8)
                })
            } else {
                Err(format!("{what}: integer size {bits} unsupported"))
            }
        }
        _ => {
            // String, Binary, Array, Aggregate, AbsoluteTime, ...: note the size if fixed.
            let fixed = t
                .children
                .iter()
                .find(|c| c.name.ends_with("DataEncoding"))
                .and_then(|e| {
                    e.attr("sizeInBits").and_then(num).or_else(|| {
                        e.path(&["SizeInBits", "Fixed", "FixedValue"])
                            .or_else(|| e.path(&["SizeInBits", "FixedValue"]))
                            .and_then(|v| num(&v.text))
                    })
                });
            ty.bits = fixed.map(|b| b as u32);
            Err(format!("{what}: {} types are not supported", t.name))
        }
    };
    match result {
        Ok(raw) => {
            ty.bits = Some(raw.bits());
            ty.raw = Some(raw);
        }
        Err(why) => ty.unsupported = Some(why),
    }
    if kind == "Enumerated" {
        if let Some(list) = t.child("EnumerationList") {
            for e in list.children_named("Enumeration") {
                if e.attr("maxValue").is_some() {
                    cx.note(format!(
                        "{what}: enumeration ranges (maxValue) imported as single values"
                    ));
                }
                match (e.attr("value").and_then(num), e.attr("label")) {
                    (Some(v), Some(l)) if is_int(v) => ty.enumeration.push(EnumEntry {
                        raw: v as i64,
                        label: l.to_string(),
                    }),
                    _ => cx.note(format!(
                        "{what}: enumeration entry without value/label ignored"
                    )),
                }
            }
        }
    }
    if kind == "Boolean" {
        ty.enumeration = vec![
            EnumEntry {
                raw: 0,
                label: t.attr("zeroStringValue").unwrap_or("False").to_string(),
            },
            EnumEntry {
                raw: 1,
                label: t.attr("oneStringValue").unwrap_or("True").to_string(),
            },
        ];
    }
    ty
}

// ---------------------------------------------------------------------------
// Collection across nested SpaceSystems

#[derive(Default)]
struct Defs<'a> {
    types: BTreeMap<String, Ty>,
    params: BTreeMap<String, Item>,
    arg_types: BTreeMap<String, Ty>,
    containers: BTreeMap<String, &'a Element>,
    commands: BTreeMap<String, &'a Element>,
    /// Container names that some other container uses as its base.
    used_as_base: Vec<String>,
}

fn insert_unique<V>(map: &mut BTreeMap<String, V>, name: &str, v: V, kind: &str, cx: &mut Ctx) {
    if map.contains_key(name) {
        cx.note(format!(
            "{kind} `{name}` is defined in more than one SpaceSystem; the first is used"
        ));
    } else {
        map.insert(name.to_string(), v);
    }
}

fn collect<'a>(ss: &'a Element, d: &mut Defs<'a>, cx: &mut Ctx) {
    if let Some(tm) = ss.child("TelemetryMetaData") {
        if let Some(set) = tm.child("ParameterTypeSet") {
            for t in &set.children {
                let Some(n) = t.attr("name") else { continue };
                let ty = parse_type(t, cx);
                insert_unique(&mut d.types, n, ty, "parameter type", cx);
            }
        }
        if let Some(set) = tm.child("ParameterSet") {
            for p in set.children_named("Parameter") {
                let (Some(n), Some(t)) = (p.attr("name"), p.attr("parameterTypeRef")) else {
                    continue;
                };
                let item = Item {
                    ty: short(t).to_string(),
                    description: description(p),
                    initial: p.attr("initialValue").and_then(num),
                };
                insert_unique(&mut d.params, n, item, "parameter", cx);
            }
        }
        if let Some(set) = tm.child("ContainerSet") {
            for c in set.children_named("SequenceContainer") {
                let Some(n) = c.attr("name") else { continue };
                if let Some(b) = c
                    .child("BaseContainer")
                    .and_then(|b| b.attr("containerRef"))
                {
                    d.used_as_base.push(short(b).to_string());
                }
                insert_unique(&mut d.containers, n, c, "container", cx);
            }
        }
    }
    if let Some(cm) = ss.child("CommandMetaData") {
        if let Some(set) = cm.child("ParameterTypeSet") {
            for t in &set.children {
                let Some(n) = t.attr("name") else { continue };
                let ty = parse_type(t, cx);
                insert_unique(&mut d.types, n, ty, "parameter type", cx);
            }
        }
        if let Some(set) = cm.child("ArgumentTypeSet") {
            for t in &set.children {
                let Some(n) = t.attr("name") else { continue };
                let ty = parse_type(t, cx);
                insert_unique(&mut d.arg_types, n, ty, "argument type", cx);
            }
        }
        if let Some(set) = cm.child("MetaCommandSet") {
            for c in set.children_named("MetaCommand") {
                let Some(n) = c.attr("name") else { continue };
                insert_unique(&mut d.commands, n, c, "meta-command", cx);
            }
        }
    }
    if let Some(subs) = ss.child("SpaceSystemList") {
        for s in subs.children_named("SpaceSystem") {
            collect(s, d, cx);
        }
    }
    for s in ss.children_named("SpaceSystem") {
        collect(s, d, cx);
    }
}

// ---------------------------------------------------------------------------
// Layout

/// Places one entry after `cursor`, honouring `LocationInContainerInBits`.
fn locate(e: &Element, cursor: u32, origin: u32, what: &str) -> Result<u32, XtceError> {
    let Some(loc) = e.child("LocationInContainerInBits") else {
        return Ok(cursor);
    };
    let off = loc
        .child("FixedValue")
        .and_then(|v| num(&v.text))
        .ok_or_else(|| {
            err(
                loc.line,
                format!("{what}: only fixed-value locations are supported"),
            )
        })?;
    let base = match loc.attr("referenceLocation").unwrap_or("previousEntry") {
        "previousEntry" => cursor,
        "containerStart" => origin,
        other => {
            return Err(err(
                loc.line,
                format!("{what}: referenceLocation `{other}` is not supported"),
            ))
        }
    };
    let pos = base as f64 + off;
    if pos < 0.0 || pos > u32::MAX as f64 {
        return Err(err(loc.line, format!("{what}: location out of range")));
    }
    Ok(pos as u32)
}

/// A container chain (root first) and the `==` restrictions along it.
type Chain<'a> = (Vec<&'a Element>, Vec<(String, f64)>);

/// The container chain from root to `leaf`, with the restrictions on the way.
fn container_chain<'a>(leaf: &'a Element, d: &Defs<'a>) -> Result<Chain<'a>, XtceError> {
    let mut chain = vec![leaf];
    let mut restrictions = Vec::new();
    let mut cur = leaf;
    while let Some(b) = cur.child("BaseContainer") {
        if let Some(rc) = b.child("RestrictionCriteria") {
            let mut comps = Vec::new();
            rc.descendants_named("Comparison", &mut comps);
            for c in comps {
                let op = c.attr("comparisonOperator").unwrap_or("==");
                if let (Some(p), Some(v), "==") = (c.attr("parameterRef"), c.attr("value"), op) {
                    if let Some(v) = num(v) {
                        restrictions.push((short(p).to_string(), v));
                    }
                }
            }
        }
        let name = b.attr("containerRef").map(short).unwrap_or("");
        let next = *d
            .containers
            .get(name)
            .ok_or_else(|| err(b.line, format!("base container `{name}` not found")))?;
        if chain.len() > 64 || chain.iter().any(|c| core::ptr::eq(*c, next)) {
            return Err(err(b.line, "container inheritance loops or is too deep"));
        }
        chain.push(next);
        cur = next;
    }
    chain.reverse();
    Ok((chain, restrictions))
}

/// Lays out a container's entries (expanding `ContainerRefEntry`).
fn layout_entries(
    c: &Element,
    d: &Defs<'_>,
    cursor: &mut u32,
    origin: u32,
    out: &mut Vec<Placed>,
    depth: usize,
) -> Result<(), XtceError> {
    let cname = c.attr("name").unwrap_or("?");
    if depth > 32 {
        return Err(err(
            c.line,
            format!("container `{cname}`: nested too deeply"),
        ));
    }
    let Some(list) = c.child("EntryList") else {
        return Ok(());
    };
    for e in &list.children {
        let what = format!("container `{cname}`");
        if e.child("IncludeCondition").is_some() {
            return Err(err(
                e.line,
                format!("{what}: include conditions are not supported"),
            ));
        }
        match e.name.as_str() {
            "ParameterRefEntry" => {
                let p = e.attr("parameterRef").map(short).unwrap_or("");
                let item = d
                    .params
                    .get(p)
                    .ok_or_else(|| err(e.line, format!("{what}: parameter `{p}` not found")))?;
                let ty = d.types.get(&item.ty).ok_or_else(|| {
                    err(
                        e.line,
                        format!("parameter `{p}`: type `{}` not found", item.ty),
                    )
                })?;
                let bits = ty.bits.ok_or_else(|| {
                    err(
                        e.line,
                        format!("{what}: parameter `{p}` has no fixed size, so later fields cannot be placed"),
                    )
                })?;
                let start = locate(e, *cursor, origin, &what)?;
                out.push(Placed {
                    name: p.to_string(),
                    start,
                    bits,
                    fixed: None,
                });
                *cursor = start.saturating_add(bits);
            }
            "ContainerRefEntry" => {
                let r = e.attr("containerRef").map(short).unwrap_or("");
                let inner = *d
                    .containers
                    .get(r)
                    .ok_or_else(|| err(e.line, format!("{what}: container `{r}` not found")))?;
                *cursor = locate(e, *cursor, origin, &what)?;
                layout_entries(inner, d, cursor, origin, out, depth + 1)?;
            }
            other => {
                return Err(err(
                    e.line,
                    format!("{what}: `{other}` entries are not supported"),
                ));
            }
        }
    }
    Ok(())
}

/// Splits a laid-out chain into primary-header and data parts. Returns the
/// bit position that data offsets are measured from.
fn data_origin(placed: &[Placed], apid_name: &str) -> u32 {
    match placed.iter().find(|p| p.name == apid_name) {
        Some(p) if p.start == 5 && p.bits == 11 => 48,
        _ => 0,
    }
}

/// The restricted parameter that is the octet at `start`, with its value.
fn restricted_octet<'a>(
    placed: &[Placed],
    restrictions: &'a [(String, f64)],
    start: u32,
) -> Option<(&'a str, u8)> {
    restrictions.iter().find_map(|(n, v)| {
        let p = placed.iter().find(|p| &p.name == n)?;
        (p.start == start && p.bits == 8 && is_int(*v) && (0.0..=255.0).contains(v))
            .then_some((n.as_str(), *v as u8))
    })
}

fn field_from(p: &Placed, origin: u32, item: &Item, ty: &Ty) -> Field {
    Field {
        name: p.name.clone(),
        offset_bits: p.start - origin,
        ty: ty.raw.unwrap_or(DataType::Uint(8)),
        endianness: ty.endianness,
        calibration: ty.calibration.clone().map(CalibrationRef::Inline),
        unit: ty.unit.clone(),
        limits: ty.limits,
        enumeration: ty.enumeration.clone(),
        description: item.description.clone(),
    }
}

fn import_packets(
    d: &Defs<'_>,
    time_code: Option<&TimeCode>,
    cx: &mut Ctx,
) -> Result<Vec<Packet>, XtceError> {
    let mut packets = Vec::new();
    for (name, c) in &d.containers {
        if c.attr("abstract") == Some("true") || d.used_as_base.iter().any(|b| b == name) {
            continue;
        }
        let (chain, restrictions) = container_chain(c, d)?;
        let Some((apid_name, apid)) = restrictions.iter().find(|(p, _)| is_apid(p)).cloned() else {
            cx.note(format!(
                "container `{name}` has no APID restriction; skipped"
            ));
            continue;
        };
        if !(0.0..=2047.0).contains(&apid) || !is_int(apid) {
            return Err(err(
                c.line,
                format!("container `{name}`: APID {apid} out of range"),
            ));
        }
        let mut placed = Vec::new();
        let mut cursor = 0;
        let mut base_end = 0;
        for (i, link) in chain.iter().enumerate() {
            layout_entries(link, d, &mut cursor, 0, &mut placed, 0)?;
            if i + 1 < chain.len() {
                base_end = placed.iter().map(|p| p.start + p.bits).max().unwrap_or(0);
            }
        }
        let mut origin = data_origin(&placed, &apid_name);
        // Base containers that reach past the primary header describe a
        // secondary header: its parameters become fields, and the packet is
        // marked `custom` so the header flag is expected...
        let mut secondary_header = if origin == 48 && base_end > 48 {
            SecondaryHeader::Custom
        } else {
            SecondaryHeader::None
        };
        // ...unless it is a PUS-C TM header (service and subservice octets at
        // bits 56 and 64, 7 octets plus the onboard time code), which becomes
        // `pus_tm_v2` with service and subservice taken from the restrictions.
        let mut used: Vec<&str> = vec![apid_name.as_str()];
        let (mut service, mut subservice) = (None, None);
        if secondary_header == SecondaryHeader::Custom {
            let svc = restricted_octet(&placed, &restrictions, 56);
            let sub = restricted_octet(&placed, &restrictions, 64);
            if svc.is_some() || sub.is_some() {
                let pus_end =
                    time_code.map(|tc| 48 + 8 * SecondaryHeader::PusTmV2.len(Some(tc)) as u32);
                match pus_end {
                    Some(end) if end == base_end => {
                        secondary_header = SecondaryHeader::PusTmV2;
                        origin = end;
                        used.extend([svc, sub].into_iter().flatten().map(|x| x.0));
                        service = svc.map(|x| x.1);
                        subservice = sub.map(|x| x.1);
                    }
                    Some(end) => cx.note(format!(
                        "container `{name}`: the header before the data is {} octets, not the {} of a PUS-C TM header with this time code; kept as fields",
                        (base_end - 48) / 8,
                        (end - 48) / 8
                    )),
                    None => cx.note(format!(
                        "container `{name}`: looks like a PUS-C TM header; pass the onboard time code (--cuc/--epoch) to read it as pus_tm_v2 with its service and subservice"
                    )),
                }
            }
        }
        // A restriction on a field of the data becomes the packet's `id`.
        let mut id = None;
        for (p, v) in &restrictions {
            if used.contains(&p.as_str()) {
                continue;
            }
            let in_data = placed.iter().any(|x| &x.name == p && x.start >= origin);
            if in_data && id.is_none() && is_int(*v) && *v >= 0.0 {
                id = Some(IdMatch {
                    field: p.clone(),
                    value: *v as u64,
                });
            } else {
                cx.note(format!(
                    "container `{name}`: restriction `{p} == {v}` dropped; packets sharing an APID may need service, subservice or id added by hand"
                ));
            }
        }
        let mut fields = Vec::new();
        for p in placed.iter().filter(|p| p.start >= origin) {
            let item = &d.params[&p.name];
            let ty = &d.types[&item.ty];
            if let Some(why) = &ty.unsupported {
                cx.note(format!(
                    "packet `{name}`: field `{}` skipped ({why})",
                    p.name
                ));
                continue;
            }
            fields.push(field_from(p, origin, item, ty));
        }
        if placed
            .iter()
            .any(|p| p.start < origin && p.start + p.bits > origin)
        {
            return Err(err(
                c.line,
                format!("container `{name}`: an entry straddles the primary header"),
            ));
        }
        packets.push(Packet {
            name: name.clone(),
            apid: apid as u16,
            secondary_header,
            service,
            subservice,
            id,
            rate_hz: None,
            length_bytes: None,
            crc: false,
            description: description(c),
            fields,
        });
    }
    packets.sort_by(|a, b| (a.apid, &a.name).cmp(&(b.apid, &b.name)));
    Ok(packets)
}

// ---------------------------------------------------------------------------
// Commands

fn import_commands(d: &Defs<'_>, cx: &mut Ctx) -> Result<Vec<Command>, XtceError> {
    let mut used_as_base = Vec::new();
    for c in d.commands.values() {
        if let Some(b) = c
            .child("BaseMetaCommand")
            .and_then(|b| b.attr("metaCommandRef"))
        {
            used_as_base.push(short(b).to_string());
        }
    }
    let mut commands = Vec::new();
    for (name, c) in &d.commands {
        if c.attr("abstract") == Some("true") || used_as_base.iter().any(|b| b == name) {
            continue;
        }
        // Chain root-first; assignments from every level.
        let mut chain = vec![*c];
        let mut assigned: BTreeMap<String, f64> = BTreeMap::new();
        let mut cur = *c;
        while let Some(b) = cur.child("BaseMetaCommand") {
            if let Some(list) = b.child("ArgumentAssignmentList") {
                for a in list.children_named("ArgumentAssignment") {
                    if let (Some(n), Some(v)) = (a.attr("argumentName"), a.attr("argumentValue")) {
                        match num(v) {
                            Some(v) => {
                                assigned.entry(n.to_string()).or_insert(v);
                            }
                            None => cx.note(format!(
                                "command `{name}`: assignment `{n} = {v}` is not numeric; ignored"
                            )),
                        }
                    }
                }
            }
            let r = b.attr("metaCommandRef").map(short).unwrap_or("");
            let next = *d
                .commands
                .get(r)
                .ok_or_else(|| err(b.line, format!("base meta-command `{r}` not found")))?;
            if chain.len() > 64 || chain.iter().any(|x| core::ptr::eq(*x, next)) {
                return Err(err(b.line, "meta-command inheritance loops or is too deep"));
            }
            chain.push(next);
            cur = next;
        }
        chain.reverse();
        // Arguments declared anywhere in the chain.
        let mut args_decl: BTreeMap<String, (Item, usize)> = BTreeMap::new();
        for m in &chain {
            if let Some(list) = m.child("ArgumentList") {
                for a in list.children_named("Argument") {
                    if let (Some(n), Some(t)) = (a.attr("name"), a.attr("argumentTypeRef")) {
                        args_decl.entry(n.to_string()).or_insert((
                            Item {
                                ty: short(t).to_string(),
                                description: description(a),
                                initial: a.attr("initialValue").and_then(num),
                            },
                            a.line,
                        ));
                    }
                }
            }
        }
        let Some((apid_name, apid)) = assigned
            .iter()
            .find(|(n, _)| is_apid(n))
            .map(|(n, v)| (n.clone(), *v))
        else {
            cx.note(format!("command `{name}` has no APID assignment; skipped"));
            continue;
        };
        if !(0.0..=2047.0).contains(&apid) || !is_int(apid) {
            return Err(err(
                c.line,
                format!("command `{name}`: APID {apid} out of range"),
            ));
        }
        // Lay out command containers.
        let mut placed: Vec<Placed> = Vec::new();
        let mut cursor = 0u32;
        for m in &chain {
            let Some(list) = m.path(&["CommandContainer", "EntryList"]) else {
                continue;
            };
            for e in &list.children {
                let what = format!("command `{name}`");
                match e.name.as_str() {
                    "ArgumentRefEntry" => {
                        let a = e.attr("argumentRef").map(short).unwrap_or("");
                        let (item, _) = args_decl.get(a).ok_or_else(|| {
                            err(e.line, format!("{what}: argument `{a}` not declared"))
                        })?;
                        let ty = d
                            .arg_types
                            .get(&item.ty)
                            .or_else(|| d.types.get(&item.ty))
                            .ok_or_else(|| {
                                err(
                                    e.line,
                                    format!("argument `{a}`: type `{}` not found", item.ty),
                                )
                            })?;
                        let bits = ty.bits.ok_or_else(|| {
                            err(e.line, format!("{what}: argument `{a}` has no fixed size"))
                        })?;
                        let start = locate(e, cursor, 0, &what)?;
                        placed.push(Placed {
                            name: a.to_string(),
                            start,
                            bits,
                            fixed: assigned.get(a).copied(),
                        });
                        cursor = start.saturating_add(bits);
                    }
                    "FixedValueEntry" => {
                        let bits = e.attr("sizeInBits").and_then(num).ok_or_else(|| {
                            err(e.line, format!("{what}: fixed value without sizeInBits"))
                        })?;
                        let start = locate(e, cursor, 0, &what)?;
                        cursor = start.saturating_add(bits as u32);
                        if start >= 48 {
                            cx.note(format!(
                                "command `{name}`: fixed value `{}` at bit {start} is not modelled; set it by hand",
                                e.attr("name").unwrap_or("?")
                            ));
                        }
                    }
                    "ParameterRefEntry" | "ArrayArgumentRefEntry" | "ContainerRefEntry" => {
                        return Err(err(
                            e.line,
                            format!("{what}: `{}` entries are not supported", e.name),
                        ));
                    }
                    _ => {}
                }
            }
        }
        let mut origin = data_origin(&placed, &apid_name);
        // A PUS-C TC header (5 octets, service and subservice assigned at bits
        // 56 and 64) becomes `pus_tc_v2`.
        let (mut secondary_header, mut service, mut subservice) =
            (SecondaryHeader::None, None, None);
        let fixed_octet = |at: u32| {
            placed.iter().find_map(|p| {
                let v = p.fixed?;
                (p.start == at && p.bits == 8 && is_int(v) && (0.0..=255.0).contains(&v))
                    .then_some(v as u8)
            })
        };
        let pus_end = 48 + 8 * SecondaryHeader::PusTcV2.len(None) as u32;
        let header_bits: u32 = placed
            .iter()
            .filter(|p| p.start >= 48 && p.start + p.bits <= pus_end)
            .map(|p| p.bits)
            .sum();
        let straddles = placed
            .iter()
            .any(|p| p.start < pus_end && p.start + p.bits > pus_end);
        if origin == 48 && header_bits == pus_end - 48 && !straddles {
            if let (Some(svc), sub) = (fixed_octet(56), fixed_octet(64)) {
                secondary_header = SecondaryHeader::PusTcV2;
                service = Some(svc);
                subservice = sub;
                origin = pus_end;
            }
        }
        let mut args = Vec::new();
        for p in placed.iter().filter(|p| p.start >= origin) {
            let (item, _) = &args_decl[&p.name];
            let ty = d
                .arg_types
                .get(&item.ty)
                .or_else(|| d.types.get(&item.ty))
                .cloned();
            let Some(ty) = ty else { continue };
            if let Some(why) = &ty.unsupported {
                cx.note(format!(
                    "command `{name}`: argument `{}` skipped ({why})",
                    p.name
                ));
                continue;
            }
            let fixed = p.fixed;
            args.push(Argument {
                name: p.name.clone(),
                offset_bits: p.start - origin,
                ty: ty.raw.unwrap_or(DataType::Uint(8)),
                endianness: ty.endianness,
                calibration: ty.calibration.clone().map(CalibrationRef::Inline),
                unit: ty.unit.clone(),
                range: ty.range,
                enumeration: ty.enumeration.clone(),
                default: fixed.or(item.initial),
                description: match fixed {
                    Some(v) => Some(format!("Fixed to {v} by an XTCE argument assignment")),
                    None => item.description.clone(),
                },
            });
        }
        commands.push(Command {
            name: name.clone(),
            apid: apid as u16,
            service,
            subservice,
            id: None,
            secondary_header,
            description: description(c),
            args,
        });
    }
    commands.sort_by(|a, b| (a.apid, &a.name).cmp(&(b.apid, &b.name)));
    Ok(commands)
}

// ---------------------------------------------------------------------------

/// Imports an XTCE document.
pub fn import(text: &str, opts: XtceOptions) -> Result<Imported, XtceError> {
    let root = xml::parse(text)?;
    if root.name != "SpaceSystem" {
        return Err(err(
            root.line,
            format!(
                "root element is `{}`, expected XTCE `SpaceSystem`",
                root.name
            ),
        ));
    }
    let mut cx = Ctx { notes: Vec::new() };
    let mut d = Defs::default();
    collect(&root, &mut d, &mut cx);
    let packets = import_packets(&d, opts.time_code.as_ref(), &mut cx)?;
    let commands = import_commands(&d, &mut cx)?;
    let xtce_version = root.child("Header").and_then(|h| h.attr("version"));
    let version = match (opts.version, xtce_version) {
        (Some(v), _) => v,
        (None, Some(s)) => Version::parse(s).unwrap_or_else(|| {
            cx.note(format!(
                "Header version `{s}` is not MAJOR.MINOR.PATCH; using 0.1.0"
            ));
            Version::new(0, 1, 0)
        }),
        (None, None) => Version::new(0, 1, 0),
    };
    let name = opts
        .name
        .or_else(|| root.attr("name").map(str::to_string))
        .ok_or_else(|| err(root.line, "SpaceSystem has no name; pass one"))?;
    if packets.is_empty() && commands.is_empty() {
        cx.note("no packets or commands found (containers need an APID restriction)".into());
    }
    Ok(Imported {
        dictionary: Dictionary {
            mission: Mission {
                name,
                version,
                endianness: opts.endianness.unwrap_or(Endianness::Big),
                time_code: opts.time_code,
                spacecraft_id: None,
                tm_frame: None,
                description: description(&root),
            },
            calibrations: Vec::new(),
            packets,
            commands,
        },
        notes: cx.notes,
    })
}
