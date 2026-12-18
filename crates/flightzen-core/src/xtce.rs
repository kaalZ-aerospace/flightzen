//! XTCE 1.2/1.3 import (OMG / CCSDS 660.1-G): turns an XTCE `SpaceSystem`
//! into a [`Dictionary`].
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
//! | `byteOrder` (`least`/`mostSignificantByteFirst`) | `endianness` |
//! | `PolynomialCalibrator` / linear `SplineCalibrator` | `poly` / `table` calibration |
//! | `UnitSet/Unit` | `unit` |
//! | `StaticAlarmRanges` `WarningRange` / `CriticalRange` (both bounds) | `limits.warn` / `limits.alarm` |
//! | `EnumerationList`, `Boolean@zero/oneStringValue`, `FlightZen:enum` ancillary | `enum` |
//! | `ValidRange` on argument types | argument `range` |
//! | `SequenceContainer` + `BaseContainer` with an APID restriction | one packet per concrete container |
//! | `MetaCommand` + `BaseMetaCommand` with an APID assignment | one command per concrete meta-command |
//! | 1.3: `DynamicValue` array bound `count - 1`, `Variable` string sized `8 * count` bits | `length = "<member>"`, with `FlightZen:cap` bounding dynamic arrays |
//! | `FlightZen:name` / `FlightZen:length` ancillaries | member names and `length` sources that XTCE cannot state |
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
//! * A restriction on the flag bit (offset 4, value 1) also marks `custom`.
//! * A restriction on a field of the data becomes the packet's `id`; the
//!   first argument assignment on command data likewise.
//!
//! ## Not read (reported as notes)
//!
//! Binary and aggregate parameters, entries after a dynamically-sized
//! member, calibrated size sources and discrete-lookup sizes, leading-size
//! strings, include conditions, context calibrators and alarms, non-linear
//! splines, one-sided alarm ranges, and restrictions that are neither APID,
//! PUS service and subservice, nor a single data field.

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
    /// Raw encoding; `None` = unsupported type (reason in `unsupported`) or
    /// an array (resolved lazily via `array`, since element types may be
    /// declared after the array that references them).
    raw: Option<DataType>,
    /// Array element: `(arrayTypeRef, count)` for a 1-D fixed array.
    array: Option<(String, u16)>,
    /// Array element type ref when the bound is a `DynamicValue` (XTCE 1.3);
    /// the cap comes from the item's `FlightZen:cap` ancillary.
    array_dyn: Option<String>,
    /// Count member for a `DynamicValue`/`Variable` dynamic size (XTCE 1.3).
    dyn_src: Option<String>,
    /// Terminator octet from `terminationChar` / `<TerminationChar>`.
    terminator: Option<u8>,
    /// `LeadingSize` tag width in bits (becomes a `<name>_len` member).
    leading: Option<u8>,
    /// Size in bits even when the type is unsupported, if XTCE gives it.
    bits: Option<u32>,
    /// `Aggregate*Type` members — a record `[[type]]` on import.
    record: Option<Vec<RecMember>>,
    /// The type's own XTCE name (needed to resolve record spans lazily).
    name: String,
    /// `shortDescription` on the type element.
    desc: Option<String>,
    unsupported: Option<String>,
    endianness: Option<Endianness>,
    calibration: Option<Calibration>,
    unit: Option<String>,
    limits: Option<Limits>,
    range: Option<[f64; 2]>,
    enumeration: Vec<EnumEntry>,
}

/// One `<Member>` of an `Aggregate*Type`: a record field whose wire type is
/// another named type (`tref`), with an optional `FlightZen:if` gate.
#[derive(Debug, Clone)]
struct RecMember {
    name: String,
    tref: String,
    if_: Option<Cond>,
}

/// A named item (parameter or argument) with its type name.
#[derive(Debug, Clone)]
struct Item {
    ty: String,
    description: Option<String>,
    initial: Option<f64>,
    /// Dictionary name from `FlightZen:name` ancillary, when the XTCE name
    /// had to be mangled or prefixed.
    fz_name: Option<String>,
    /// Runtime length source from `FlightZen:length` ancillary.
    length: Option<LenSource>,
    /// Byte/element bound from `FlightZen:cap` ancillary, needed when a
    /// native `DynamicValue` carries no maximum.
    cap: Option<u16>,
    /// Presence condition from `FlightZen:if` ancillary (authoritative over
    /// an entry's `IncludeCondition`, which carries XTCE names).
    fz_cond: Option<Cond>,
    /// Derived expression from `FlightZen:expr` ancillary (dictionary-name
    /// space — the ancillary carries member names as written).
    fz_expr: Option<Expr>,
    /// Terminator octet from `FlightZen:terminator` ancillary (what 1.2
    /// `BinaryDataEncoding` cannot carry natively).
    terminator: Option<u8>,
}

/// The `FlightZen:name` ancillary payload on a parameter or argument.
fn fz_name(e: &Element) -> Option<String> {
    e.child("AncillaryDataSet")?
        .children_named("AncillaryData")
        .find(|a| a.attr("name") == Some("FlightZen:name"))
        .map(|a| a.text.clone())
        .filter(|t| !t.is_empty())
}

/// The `FlightZen:length` ancillary payload on a parameter or argument.
fn fz_length(e: &Element) -> Option<LenSource> {
    let s = e
        .child("AncillaryDataSet")?
        .children_named("AncillaryData")
        .find(|a| a.attr("name") == Some("FlightZen:length"))?
        .text
        .trim()
        .to_string();
    (!s.is_empty()).then(|| {
        if s == "packet" {
            LenSource::RestOfPacket
        } else {
            LenSource::Member(s)
        }
    })
}

/// A `DynamicValue` size we can map to a member count — or one we can't.
enum Dyn {
    /// The referenced member's raw value, after the expected adjustment.
    Count(String),
    /// A dynamic size of some other form (calibrated value, lookup list,
    /// or a linear adjustment that is not a plain member count).
    Other,
}

/// Reads a `<DynamicValue>`/`ArgumentDynamicValue` element: the referenced
/// parameter/argument name when the size is `slope * ref + intercept` of a
/// raw integer member — the two adjustments FlightZen emits (element index =
/// count - 1, string buffer bits = 8 * octets) — `Other` otherwise.
fn dyn_value(d: &Element, slope: f64, intercept: f64) -> Option<Dyn> {
    let r = d
        .child("ParameterInstanceRef")
        .and_then(|r| Some((r.attr("useCalibratedValue"), r.attr("parameterRef")?)))
        .or_else(|| {
            d.child("ArgumentInstanceRef")
                .and_then(|r| Some((r.attr("useCalibratedValue"), r.attr("argumentRef")?)))
        })?;
    if r.0 == Some("true") {
        return Some(Dyn::Other);
    }
    let adj = d.child("LinearAdjustment");
    let s = adj
        .and_then(|l| l.attr("slope"))
        .and_then(num)
        .unwrap_or(1.0);
    let i = adj
        .and_then(|l| l.attr("intercept"))
        .and_then(num)
        .unwrap_or(0.0);
    Some(if s == slope && i == intercept {
        Dyn::Count(short(r.1).to_string())
    } else {
        Dyn::Other
    })
}

/// The text of one `FlightZen:*` ancillary on a parameter or argument.
fn fz_payload<'a>(e: &'a Element, name: &str) -> Option<&'a str> {
    let s = e
        .child("AncillaryDataSet")?
        .children_named("AncillaryData")
        .find(|a| a.attr("name") == Some(name))?
        .text
        .trim();
    (!s.is_empty()).then_some(s)
}

/// The `FlightZen:if` ancillary payload on a parameter or argument —
/// noted and dropped when it does not parse, never silently ignored.
fn fz_cond(e: &Element, cx: &mut Ctx, what: &str) -> Option<Cond> {
    let s = fz_payload(e, "FlightZen:if")?;
    match Cond::parse(s) {
        Some(c) => Some(c),
        None => {
            cx.note(format!("{what}: malformed `FlightZen:if` `{s}` dropped"));
            None
        }
    }
}

/// The `FlightZen:expr` ancillary payload on a parameter or argument —
/// noted and dropped when it does not parse.
fn fz_expr(e: &Element, cx: &mut Ctx, what: &str) -> Option<Expr> {
    let s = fz_payload(e, "FlightZen:expr")?;
    match Expr::parse(s) {
        Some(x) => Some(x),
        None => {
            cx.note(format!("{what}: malformed `FlightZen:expr` `{s}` dropped"));
            None
        }
    }
}

/// The `FlightZen:cap` ancillary payload on a parameter or argument —
/// noted and dropped when it is not a positive integer.
fn fz_cap(e: &Element, cx: &mut Ctx, what: &str) -> Option<u16> {
    let s = fz_payload(e, "FlightZen:cap")?;
    match s.parse::<u16>().ok().filter(|&c| c > 0) {
        Some(c) => Some(c),
        None => {
            cx.note(format!("{what}: malformed `FlightZen:cap` `{s}` dropped"));
            None
        }
    }
}

/// The `FlightZen:terminator` ancillary payload — a hex octet.
fn fz_terminator(e: &Element, cx: &mut Ctx, what: &str) -> Option<u8> {
    let s = fz_payload(e, "FlightZen:terminator")?;
    match u8::from_str_radix(s, 16) {
        Ok(t) => Some(t),
        Err(_) => {
            cx.note(format!(
                "{what}: malformed `FlightZen:terminator` `{s}` dropped"
            ));
            None
        }
    }
}

/// One laid-out entry of a container chain.
#[derive(Debug, Clone)]
struct Placed {
    name: String,
    start: u32,
    bits: u32,
    /// Fixed value assigned by a restriction or argument assignment.
    fixed: Option<f64>,
    /// `IncludeCondition` presence gate; `member` is the XTCE reference name,
    /// resolved to a dictionary name where the field is built. Only legal on
    /// the last entry of a container — anything after it cannot be placed.
    cond: Option<Cond>,
}

/// Parses an entry's `<IncludeCondition>`: a single `Comparison` on a raw
/// member value — the only form a `Cond` expresses. `member` keeps the XTCE
/// reference name; callers resolve it to the dictionary name.
fn include_cond(e: &Element, what: &str) -> Result<Option<Cond>, XtceError> {
    let Some(inc) = e.child("IncludeCondition") else {
        return Ok(None);
    };
    // The criteria sit in `MatchCriteria` per the schema; a bare
    // `Comparison` is accepted too — earlier FlightZen exports wrote it.
    let cmp = inc.child("Comparison").or_else(|| {
        inc.child("MatchCriteria").and_then(|m| {
            (m.children.len() == 1)
                .then(|| m.child("Comparison"))
                .flatten()
        })
    });
    let Some(cmp) = cmp else {
        return Err(err(
            e.line,
            format!("{what}: only a single `Comparison` include condition is supported"),
        ));
    };
    if cmp.attr("useCalibratedValue") == Some("true") {
        return Err(err(
            e.line,
            format!("{what}: calibrated include conditions are not supported"),
        ));
    }
    let op = match cmp.attr("comparisonOperator") {
        None | Some("==") => CmpOp::Eq,
        Some("!=") => CmpOp::Ne,
        Some("<") => CmpOp::Lt,
        Some("<=") => CmpOp::Le,
        Some(">") => CmpOp::Gt,
        Some(">=") => CmpOp::Ge,
        Some(o) => {
            return Err(err(
                e.line,
                format!("{what}: include condition operator `{o}` is not supported"),
            ))
        }
    };
    // The compared member: `parameterRef` on a TM `Comparison`, or an
    // `*InstanceRef` child on a command-side one.
    let member = cmp
        .attr("parameterRef")
        .or_else(|| cmp.attr("argumentRef"))
        .or_else(|| {
            cmp.child("ParameterInstanceRef")
                .and_then(|r| r.attr("parameterRef"))
        })
        .or_else(|| {
            cmp.child("ArgumentInstanceRef")
                .and_then(|r| r.attr("argumentRef"))
        })
        .ok_or_else(|| {
            err(
                e.line,
                format!("{what}: include condition references nothing"),
            )
        })?;
    if cmp
        .child("ParameterInstanceRef")
        .or_else(|| cmp.child("ArgumentInstanceRef"))
        .and_then(|r| r.attr("useCalibratedValue"))
        == Some("true")
    {
        return Err(err(
            e.line,
            format!("{what}: calibrated include conditions are not supported"),
        ));
    }
    let value = cmp.attr("value").and_then(int_value).ok_or_else(|| {
        err(
            e.line,
            format!("{what}: include condition value must be an integer"),
        )
    })?;
    Ok(Some(Cond {
        member: short(member).to_string(),
        op,
        value,
    }))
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

/// Exact integer value, in decimal or `0x` hex. Integers past `2^53` lose
/// precision through `f64`, so values whose semantics are integer (enum
/// raws, `==` restrictions, assignments) go through this first.
fn int_value(s: &str) -> Option<i64> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok().map(|u| u as i64)
    } else {
        t.parse::<i64>().ok()
    }
}

/// Exact integer if the text is one, else the `f64` parse.
fn num_or_int(s: &str) -> Option<f64> {
    int_value(s).map(|v| v as f64).or_else(|| num(s))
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

/// The wire type a [`Ty`] describes: for arrays the element type is looked up
/// (calibration/unit/limits/enum live on it, so it is also the attribute
/// source); for scalars `ty` itself carries them.
fn resolved<'a>(ty: &'a Ty, item: &Item, d: &'a Defs<'a>) -> Option<(DataType, &'a Ty)> {
    let elem = ty
        .array
        .as_ref()
        .map(|(e, c)| (e.clone(), Some(*c)))
        .or_else(|| ty.array_dyn.clone().map(|e| (e, item.cap)));
    match elem {
        Some((elem, Some(count))) => {
            let e = d.arg_types.get(&elem).or_else(|| d.types.get(&elem))?;
            e.raw
                .and_then(DataType::scalar)
                .map(|s| (DataType::Array(s, count), e))
        }
        Some((_, None)) => None,
        None => ty.raw.map(|r| (r, ty)),
    }
}

/// Fixed size in bits, resolving arrays through their element type.
fn fixed_bits(ty: &Ty, item: &Item, d: &Defs<'_>) -> Option<u32> {
    resolved(ty, item, d)
        .map(|(t, _)| t.bits())
        .or(ty.bits)
        .or_else(|| named_ty_bits(d, &ty.name, 0))
}

/// Bit span of a named type, resolving aggregates member-by-member and
/// arrays through their element — the lazy counterpart of `Ty::bits` for
/// the shapes that have no single encoding element.
fn named_ty_bits(d: &Defs<'_>, name: &str, depth: u32) -> Option<u32> {
    if depth > 32 {
        return None;
    }
    let t = d.types.get(name).or_else(|| d.arg_types.get(name))?;
    if let Some(members) = &t.record {
        let mut sum = 0u64;
        for m in members {
            sum = sum.checked_add(u64::from(named_ty_bits(d, &m.tref, depth + 1)?))?;
        }
        return u32::try_from(sum).ok();
    }
    if let Some((elem, cnt)) = &t.array {
        let e = d.types.get(elem).or_else(|| d.arg_types.get(elem))?;
        if e.record.is_some() {
            return named_ty_bits(d, elem, depth + 1).and_then(|b| b.checked_mul(u32::from(*cnt)));
        }
        return e.raw.map(|r| r.bits().saturating_mul(u32::from(*cnt)));
    }
    t.raw.map(|r| r.bits()).or(t.bits)
}

/// The dictionary `[[type]]` name an `Aggregate*Type` maps to: our exports
/// prefix with `fz_Agg_`; foreign aggregates keep their (sanitized) name.
fn agg_dict_name(xtce_name: &str) -> String {
    sanitize_name(xtce_name.strip_prefix("fz_Agg_").unwrap_or(xtce_name))
}

/// `(type name, count)` when `ty_name` resolves to a record — directly or
/// as a fixed/dynamic array of one — for a parameter/argument item.
fn record_shape(d: &Defs<'_>, ty_name: &str, item: &Item) -> Option<(String, u16)> {
    let t = d.types.get(ty_name).or_else(|| d.arg_types.get(ty_name))?;
    let is_rec = |n: &str| {
        d.types
            .get(n)
            .or_else(|| d.arg_types.get(n))
            .is_some_and(|e| e.record.is_some())
    };
    if t.record.is_some() {
        return Some((agg_dict_name(ty_name), 1));
    }
    if let Some((elem, cnt)) = &t.array {
        if is_rec(elem) {
            return Some((agg_dict_name(elem), *cnt));
        }
    }
    if let Some(elem) = &t.array_dyn {
        if is_rec(elem) {
            return item.cap.map(|c| (agg_dict_name(elem), c));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Types

fn byte_order(enc: &Element) -> Option<Endianness> {
    match enc.attr("byteOrder") {
        Some("leastSignificantByteFirst") => Some(Endianness::Little),
        // Explicit is explicit: on a little-endian mission an absent
        // attribute would silently resolve to little.
        Some("mostSignificantByteFirst") => Some(Endianness::Big),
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

/// `terminationChar` (XTCE 1.2 attribute) or `<TerminationChar>` (1.3
/// element inside `SizeInBits`/`Variable`) as an octet value.
fn termination_char(enc: Option<&Element>) -> Option<u8> {
    let text = enc.and_then(|e| {
        e.attr("terminationChar")
            .map(|t| t.to_string())
            .or_else(|| {
                e.children
                    .iter()
                    .find(|c| c.name == "TerminationChar" || c.name == "SizeInBits")
                    .and_then(|c| {
                        if c.name == "TerminationChar" {
                            Some(c.text.clone())
                        } else {
                            c.child("TerminationChar").map(|t| t.text.clone())
                        }
                    })
            })
    })?;
    u8::from_str_radix(text.trim(), 16).ok()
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
        array: None,
        array_dyn: None,
        dyn_src: None,
        terminator: None,
        leading: None,
        bits: None,
        record: None,
        name: name.to_string(),
        desc: t.attr("shortDescription").map(str::to_string),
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
    if kind == "Array" {
        // Resolved lazily — the element type may be declared after this one.
        let elem = t
            .attr("arrayTypeRef")
            .map(|r| short(r).to_string())
            .unwrap_or_default();
        let dim = t.child("DimensionList").and_then(|l| l.child("Dimension"));
        let fixed = |path: &[&str]| {
            dim.and_then(|d| d.path(path))
                .and_then(|v| int_value(&v.text))
        };
        let dims = t.attr("numberOfDimensions").unwrap_or("1");
        match (
            dims,
            fixed(&["StartingIndex", "FixedValue"]),
            fixed(&["EndingIndex", "FixedValue"]),
        ) {
            ("1", Some(a), Some(b)) if b >= a && b - a < i64::from(u16::MAX) => {
                ty.array = Some((elem, (b - a + 1) as u16));
            }
            ("1", Some(0), None) => {
                // XTCE 1.3: an `EndingIndex/DynamicValue` counts elements —
                // last index = count - 1 (slope 1, intercept -1).
                let dv = dim.and_then(|d| d.path(&["EndingIndex", "DynamicValue"]));
                match dv.and_then(|d| dyn_value(d, 1.0, -1.0)) {
                    Some(Dyn::Count(r)) => {
                        ty.array_dyn = Some(elem);
                        ty.dyn_src = Some(r);
                    }
                    Some(Dyn::Other) => {
                        ty.unsupported = Some(format!(
                            "{what}: dynamic array bound must be `count - 1` of an integer member"
                        ));
                    }
                    None => {
                        ty.unsupported =
                            Some(format!("{what}: array needs fixed start/end indexes"));
                    }
                }
            }
            ("1", _, _) => {
                ty.unsupported = Some(format!("{what}: array needs fixed start/end indexes"))
            }
            _ => ty.unsupported = Some(format!("{what}: {dims}-dimensional arrays unsupported")),
        }
        return ty;
    }
    if kind == "Aggregate" {
        let mut members = Vec::new();
        if let Some(ml) = t.child("MemberList") {
            for m in ml.children_named("Member") {
                let (Some(mn), Some(tr)) = (m.attr("name"), m.attr("typeRef")) else {
                    cx.note(format!("{what}: member without name/typeRef ignored"));
                    continue;
                };
                let if_ = m
                    .child("AncillaryDataSet")
                    .and_then(|s| {
                        s.children_named("AncillaryData")
                            .find(|a| a.attr("name") == Some("FlightZen:if"))
                    })
                    .map(|a| a.text.trim().to_string())
                    .and_then(|s| match Cond::parse(&s) {
                        Some(c) => Some(c),
                        None => {
                            cx.note(format!(
                                "{what}: member `{mn}`: malformed `FlightZen:if` `{s}` dropped"
                            ));
                            None
                        }
                    });
                members.push(RecMember {
                    name: mn.to_string(),
                    tref: short(tr).to_string(),
                    if_,
                });
            }
        }
        ty.record = Some(members);
        return ty;
    }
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
        ("String", _, _) => {
            let e = t.child("StringDataEncoding");
            ty.terminator = termination_char(e).or_else(|| {
                e.and_then(|e| {
                    e.children.iter().find_map(|c| {
                        if c.name == "Variable" || c.name == "SizeInBits" {
                            c.child("TerminationChar")
                                .and_then(|tc| u8::from_str_radix(tc.text.trim(), 16).ok())
                        } else {
                            None
                        }
                    })
                })
            });
            // XTCE 1.3 `<Variable>`: `maxSizeInBits` is the cap, the buffer's
            // size in bits comes from a DynamicValue (slope 8 = our octet
            // count). LeadingSize/DiscreteLookupList can't map to a member
            // count.
            if let Some(v) = e.and_then(|e| e.child("Variable")) {
                let cap = v
                    .attr("maxSizeInBits")
                    .and_then(num)
                    .filter(|b| *b > 0.0 && is_int(*b) && (*b as u64).is_multiple_of(8));
                ty.leading = v.child("LeadingSize").and_then(|ls| {
                    ls.attr("sizeInBitsOfSizeTag")
                        .and_then(num)
                        .filter(|b| is_int(*b) && *b >= 1.0 && *b <= 64.0)
                        .map(|b| b as u8)
                });
                match (cap, v.child("DynamicValue"), ty.leading) {
                    (Some(b), Some(dv), _) => match dyn_value(dv, 8.0, 0.0) {
                        Some(Dyn::Count(r)) if b / 8.0 <= u16::MAX as f64 => {
                            ty.dyn_src = Some(r);
                            Ok(DataType::Text((b / 8.0) as u16))
                        }
                        Some(_) => Err(format!(
                            "{what}: variable string bound must be `8 * count` of an integer member"
                        )),
                        None => Err(format!("{what}: variable string size has no member source")),
                    },
                    (Some(b), None, Some(_)) => {
                        // A leading size tag IS the count member — the
                        // `length` gets wired at field assembly time.
                        if b / 8.0 <= u16::MAX as f64 {
                            Ok(DataType::Text((b / 8.0) as u16))
                        } else {
                            Err(format!(
                                "{what}: string cap {b} bits exceeds the model bound"
                            ))
                        }
                    }
                    (Some(_), None, _) => Err(format!(
                        "{what}: variable string needs a member-sized buffer"
                    )),
                    (None, _, _) => Err(format!(
                        "{what}: variable string needs a fixed maxSizeInBits"
                    )),
                }
            } else {
                let bits = e
                    .and_then(|e| {
                        e.path(&["SizeInBits", "Fixed", "FixedValue"])
                            .and_then(|v| num(&v.text))
                    })
                    .or_else(|| e.and_then(|e| e.attr("sizeInBits").and_then(num)));
                match bits {
                    Some(b)
                        if b > 0.0
                            && is_int(b)
                            && (b as u64).is_multiple_of(8)
                            && b / 8.0 <= u16::MAX as f64 =>
                    {
                        ty.leading = e.and_then(|e| e.child("LeadingSize")).and_then(|ls| {
                            ls.attr("sizeInBitsOfSizeTag")
                                .and_then(num)
                                .filter(|b| is_int(*b) && *b >= 1.0 && *b <= 64.0)
                                .map(|b| b as u8)
                        });
                        Ok(DataType::Text((b / 8.0) as u16))
                    }
                    Some(b) => Err(format!("{what}: string size {b} bits unsupported")),
                    None => Err(format!("{what}: string size is not fixed")),
                }
            }
        }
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
        ("Binary", _, _) => {
            let e = t.child("BinaryDataEncoding");
            ty.terminator = termination_char(e).or_else(|| {
                e.and_then(|e| {
                    e.children.iter().find_map(|c| {
                        if c.name == "Variable" || c.name == "SizeInBits" {
                            c.child("TerminationChar")
                                .and_then(|tc| u8::from_str_radix(tc.text.trim(), 16).ok())
                        } else {
                            None
                        }
                    })
                })
            });
            if let Some(v) = e.and_then(|e| e.child("Variable")) {
                let cap = v
                    .attr("maxSizeInBits")
                    .and_then(num)
                    .filter(|b| *b > 0.0 && is_int(*b) && (*b as u64).is_multiple_of(8));
                ty.leading = v.child("LeadingSize").and_then(|ls| {
                    ls.attr("sizeInBitsOfSizeTag")
                        .and_then(num)
                        .filter(|b| is_int(*b) && *b >= 1.0 && *b <= 64.0)
                        .map(|b| b as u8)
                });
                match (cap, v.child("DynamicValue"), ty.leading) {
                    (Some(b), Some(dv), _) => match dyn_value(dv, 8.0, 0.0) {
                        Some(Dyn::Count(r)) if b / 8.0 <= u16::MAX as f64 => {
                            ty.dyn_src = Some(r);
                            Ok(DataType::Bytes((b / 8.0) as u16))
                        }
                        Some(_) => Err(format!(
                            "{what}: variable binary bound must be `8 * count` of an integer member"
                        )),
                        None => Err(format!("{what}: variable binary size has no member source")),
                    },
                    (Some(b), None, Some(_)) => {
                        if b / 8.0 <= u16::MAX as f64 {
                            Ok(DataType::Bytes((b / 8.0) as u16))
                        } else {
                            Err(format!(
                                "{what}: binary cap {b} bits exceeds the model bound"
                            ))
                        }
                    }
                    (Some(_), None, _) => Err(format!(
                        "{what}: variable binary needs a member-sized buffer"
                    )),
                    (None, _, _) => Err(format!(
                        "{what}: variable binary needs a fixed maxSizeInBits"
                    )),
                }
            } else {
                let bits = e.and_then(|e| {
                    e.path(&["SizeInBits", "Fixed", "FixedValue"])
                        .and_then(|v| num(&v.text))
                });
                match bits {
                    Some(b)
                        if b > 0.0
                            && is_int(b)
                            && (b as u64).is_multiple_of(8)
                            && b / 8.0 <= u16::MAX as f64 =>
                    {
                        ty.leading = e.and_then(|e| e.child("LeadingSize")).and_then(|ls| {
                            ls.attr("sizeInBitsOfSizeTag")
                                .and_then(num)
                                .filter(|b| is_int(*b) && *b >= 1.0 && *b <= 64.0)
                                .map(|b| b as u8)
                        });
                        Ok(DataType::Bytes((b / 8.0) as u16))
                    }
                    Some(b) => Err(format!("{what}: binary size {b} bits unsupported")),
                    None => Err(format!("{what}: binary size is not fixed")),
                }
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
        Err(why) => {
            ty.unsupported = Some(why);
            // A declared bit size places the member even when its kind is
            // unsupported — the span is kept, the member is skipped with
            // a note rather than the whole container failing.
            if ty.bits.is_none() {
                ty.bits = t
                    .children
                    .iter()
                    .find(|c| c.name.ends_with("DataEncoding"))
                    .and_then(|e| {
                        e.attr("sizeInBits")
                            .and_then(num)
                            .or_else(|| {
                                e.path(&["SizeInBits", "Fixed", "FixedValue"])
                                    .or_else(|| e.path(&["SizeInBits", "FixedValue"]))
                                    .and_then(|v| num(&v.text))
                            })
                            .filter(|b| is_int(*b) && *b > 0.0 && *b <= u32::MAX as f64)
                    })
                    .map(|b| b as u32);
            }
        }
    }
    if kind == "Enumerated" {
        if let Some(list) = t.child("EnumerationList") {
            for e in list.children_named("Enumeration") {
                if e.attr("maxValue").is_some() {
                    cx.note(format!(
                        "{what}: enumeration ranges (maxValue) imported as single values"
                    ));
                }
                match (e.attr("value"), e.attr("label")) {
                    (Some(v), Some(l)) => match int_value(v) {
                        Some(raw) => ty.enumeration.push(EnumEntry {
                            raw,
                            label: l.to_string(),
                        }),
                        None => cx.note(format!(
                            "{what}: enumeration value `{v}` is not an integer; ignored"
                        )),
                    },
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
    // `FlightZen:enum` ancillary: labels a calibrated or float type could not
    // carry as an EnumerationList (see codegen/xtce.rs).
    if ty.enumeration.is_empty() {
        if let Some(a) = t.child("AncillaryDataSet").and_then(|s| {
            s.children_named("AncillaryData")
                .find(|a| a.attr("name") == Some("FlightZen:enum"))
        }) {
            for line in a.text.lines() {
                if line.is_empty() {
                    continue;
                }
                match line.split_once('\t') {
                    // `{raw}\t"{label}"` — see enum_ancillary in codegen/xtce.
                    Some((v, l)) if l.starts_with('"') && l.ends_with('"') => {
                        match v.parse::<i64>() {
                            Ok(raw) => ty.enumeration.push(EnumEntry {
                                raw,
                                label: unesc_label(&l[1..l.len() - 1]),
                            }),
                            Err(_) => {
                                cx.note(format!("{what}: FlightZen:enum value `{v}` ignored"))
                            }
                        }
                    }
                    _ => cx.note(format!("{what}: FlightZen:enum line ignored")),
                }
            }
        }
    }
    ty
}

/// Reverses the label escaping written by `enum_ancillary` in codegen/xtce.
fn unesc_label(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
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
                    fz_name: fz_name(p),
                    length: fz_length(p),
                    cap: fz_cap(p, cx, &format!("parameter `{n}`")),
                    terminator: fz_terminator(p, cx, &format!("parameter `{n}`")),
                    fz_cond: fz_cond(p, cx, &format!("parameter `{n}`")),
                    fz_expr: fz_expr(p, cx, &format!("parameter `{n}`")),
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
/// Restrictions are kept as `i64`: APIDs, flags, octets and `id` values are
/// all integer, and `f64` cannot carry every `i64` exactly.
type Chain<'a> = (Vec<&'a Element>, Vec<(String, i64)>);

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
                    if let Some(v) = int_value(v) {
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
    let mut after_dynamic = false;
    let last = list.children.len().saturating_sub(1);
    for (ei, e) in list.children.iter().enumerate() {
        let what = format!("container `{cname}`");
        let cond = include_cond(e, &what)?;
        if after_dynamic || (cond.is_some() && ei != last) {
            return Err(err(
                e.line,
                format!("{what}: entries after a dynamically-sized or conditional member cannot be placed"),
            ));
        }
        match e.name.as_str() {
            "ParameterRefEntry" | "ArrayParameterRefEntry" => {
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
                let bits = match fixed_bits(ty, item, d) {
                    Some(b) => b,
                    // A dynamic array with no declared bound cannot be
                    // sized — placed at zero bits so a following entry
                    // still errors, and field build reports it skipped.
                    None if ty.array_dyn.is_some() => 0,
                    None => {
                        let why = ty.unsupported.clone().unwrap_or_else(|| {
                            format!("parameter `{p}` has no fixed size, so later fields cannot be placed")
                        });
                        return Err(err(e.line, format!("{what}: {why}")));
                    }
                };
                let start = locate(e, *cursor, origin, &what)?;
                out.push(Placed {
                    name: p.to_string(),
                    start,
                    bits,
                    fixed: None,
                    cond,
                });
                after_dynamic = ty.array_dyn.is_some() || ty.dyn_src.is_some();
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
    restrictions: &'a [(String, i64)],
    start: u32,
) -> Option<(&'a str, u8)> {
    restrictions.iter().find_map(|(n, v)| {
        let p = placed.iter().find(|p| &p.name == n)?;
        (p.start == start && p.bits == 8 && (0..=255).contains(v)).then_some((n.as_str(), *v as u8))
    })
}

/// Resolves one aggregate `Member` to a record `Field` plus its bit span.
/// `mission_en` drops a leaf endianness that merely restates the mission
/// default, so a round-trip does not sprout explicit `endianness` keys.
fn member_field(
    d: &Defs<'_>,
    m: &RecMember,
    offset: u32,
    depth: u32,
    mission_en: Endianness,
    cx: &mut Ctx,
    what: &str,
) -> Option<(Field, u32)> {
    let t = d.types.get(&m.tref).or_else(|| d.arg_types.get(&m.tref))?;
    let base = Field {
        name: sanitize_name(&m.name),
        offset_bits: offset,
        ty: DataType::Uint(1),
        type_ref: None,
        endianness: None,
        length: None,
        terminator: None,
        if_: m.if_.clone(),
        expr: None,
        calibration: None,
        unit: None,
        limits: None,
        enumeration: Vec::new(),
        description: None,
    };
    if t.record.is_some() {
        let span = named_ty_bits(d, &m.tref, depth + 1)?;
        return Some((
            Field {
                ty: DataType::Record,
                type_ref: Some(TypeRef {
                    name: agg_dict_name(&m.tref),
                    count: 1,
                }),
                ..base
            },
            span,
        ));
    }
    if let Some((elem, cnt)) = &t.array {
        let e = d.types.get(elem).or_else(|| d.arg_types.get(elem))?;
        if e.record.is_some() {
            let span = named_ty_bits(d, &m.tref, depth + 1)?;
            return Some((
                Field {
                    ty: DataType::Record,
                    type_ref: Some(TypeRef {
                        name: agg_dict_name(elem),
                        count: *cnt,
                    }),
                    ..base
                },
                span,
            ));
        }
        let s = e.raw.and_then(DataType::scalar)?;
        let span = s.dtype().bits().saturating_mul(u32::from(*cnt));
        return Some((
            Field {
                ty: DataType::Array(s, *cnt),
                endianness: e.endianness.filter(|en| *en != mission_en),
                calibration: e.calibration.clone().map(CalibrationRef::Inline),
                unit: e.unit.clone(),
                limits: e.limits,
                enumeration: e.enumeration.clone(),
                ..base
            },
            span,
        ));
    }
    if t.array_dyn.is_some() {
        cx.note(format!(
            "{what}: member `{}` has a dynamic array bound; `[[type]]` members must be fixed-width",
            m.name
        ));
        return None;
    }
    let raw = t.raw?;
    Some((
        Field {
            ty: raw,
            endianness: t.endianness.filter(|en| *en != mission_en),
            calibration: t.calibration.clone().map(CalibrationRef::Inline),
            unit: t.unit.clone(),
            limits: t.limits,
            enumeration: t.enumeration.clone(),
            ..base
        },
        raw.bits(),
    ))
}

/// The `[[type]]` records an XTCE document declares: every `Aggregate*Type`
/// in either type set, parameter-side first so a shared name keeps its
/// first definition (matching `insert_unique`).
fn build_types(d: &Defs<'_>, mission_en: Endianness, cx: &mut Ctx) -> Vec<NamedType> {
    let mut aggs: Vec<(&String, &Ty)> = d
        .types
        .iter()
        .chain(d.arg_types.iter())
        .filter(|(_, t)| t.record.is_some())
        .collect();
    aggs.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = Vec::new();
    let mut seen: BTreeMap<String, Vec<Field>> = BTreeMap::new();
    for (xtce_name, ty) in aggs {
        let dict_name = agg_dict_name(xtce_name);
        let members = ty.record.clone().unwrap_or_default();
        let what = format!("type `{xtce_name}`");
        let mut fields = Vec::new();
        let mut off = 0u32;
        for m in &members {
            match member_field(d, m, off, 0, mission_en, cx, &what) {
                Some((f, span)) => {
                    off += span;
                    fields.push(f);
                }
                None => cx.note(format!(
                    "{what}: member `{}` skipped (type `{}` unresolved)",
                    m.name, m.tref
                )),
            }
        }
        // A shared name across the parameter and argument type sets (our
        // own export emits `fz_Agg_*` on both sides) is unambiguous when
        // the members agree — keep the first silently, note only a real
        // conflict.
        if let Some(first) = seen.get(&dict_name) {
            if *first != fields {
                cx.note(format!(
                    "type `{dict_name}` is defined by more than one aggregate; the first is used"
                ));
            }
            continue;
        }
        seen.insert(dict_name.clone(), fields.clone());
        out.push(NamedType {
            name: dict_name,
            fields,
            description: ty.desc.clone(),
            size_bits: None,
        });
    }
    out
}

fn field_from(p: &Placed, origin: u32, item: &Item, raw: DataType, ty: &Ty) -> Field {
    Field {
        name: item
            .fz_name
            .clone()
            .unwrap_or_else(|| sanitize_name(&p.name)),
        offset_bits: p.start - origin,
        ty: raw,
        type_ref: None,
        endianness: ty.endianness,
        length: item.length.clone(),
        terminator: item.terminator.or(ty.terminator),
        if_: None,
        expr: None,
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
            // A container is also "used as base" when it bases on itself —
            // which is a cycle, not a base.
            if c.child("BaseContainer")
                .and_then(|b| b.attr("containerRef"))
                .map(short)
                == Some(name.as_str())
            {
                return Err(err(
                    c.line,
                    format!("container `{name}`: inheritance loops or is too deep"),
                ));
            }
            continue;
        }
        let (chain, restrictions) = container_chain(c, d)?;
        let Some((apid_name, apid)) = restrictions.iter().find(|(p, _)| is_apid(p)).cloned() else {
            cx.note(format!(
                "container `{name}` has no APID restriction; skipped"
            ));
            continue;
        };
        if !(0..=2047).contains(&apid) {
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
        // A conditional entry must be the container's last: anything after
        // it sits at an offset that depends on whether it was present.
        if let Some(i) = placed.iter().position(|p| p.cond.is_some()) {
            if i + 1 != placed.len() {
                return Err(err(
                    c.line,
                    format!("container `{name}`: a conditional entry is not the last entry"),
                ));
            }
        }
        let mut origin = data_origin(&placed, &apid_name);
        // Base containers that reach past the primary header describe a
        // secondary header: its parameters become fields, and the packet is
        // marked `custom` so the header flag is expected. A restriction on
        // the flag bit itself (offset 4, 1 bit) says the same when the
        // header fields are described as ordinary entries instead.
        let flag_param = restrictions.iter().find(|(n, _)| {
            placed
                .iter()
                .any(|p| &p.name == n && p.start == 4 && p.bits == 1)
        });
        let flag_set = flag_param.is_some_and(|(_, v)| *v == 1);
        let mut secondary_header = if origin == 48 && (base_end > 48 || flag_set) {
            SecondaryHeader::Custom
        } else {
            SecondaryHeader::None
        };
        // ...unless it is a PUS-C TM header (service and subservice octets at
        // bits 56 and 64, 7 octets plus the onboard time code), which becomes
        // `pus_tm_v2` with service and subservice taken from the restrictions.
        let mut used: Vec<&str> = vec![apid_name.as_str()];
        used.extend(flag_param.map(|(n, _)| n.as_str()));
        let (mut service, mut subservice) = (None, None);
        // Only a header described in the base chain can be a PUS header; a
        // flag-triggered `custom` has no parameters there to inspect.
        if secondary_header == SecondaryHeader::Custom && base_end > 48 {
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
            if in_data && id.is_none() && *v >= 0 {
                id = Some(IdMatch {
                    field: d
                        .params
                        .get(p)
                        .and_then(|it| it.fz_name.clone())
                        .unwrap_or_else(|| sanitize_name(p)),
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
            if ty.array_dyn.is_some() && item.cap.is_none() {
                cx.note(format!(
                    "packet `{name}`: field `{}` skipped (dynamic array has no declared bound; needs FlightZen:cap)",
                    p.name
                ));
                continue;
            }
            if let Some((tname, count)) = record_shape(d, &item.ty, item) {
                fields.push(Field {
                    name: item
                        .fz_name
                        .clone()
                        .unwrap_or_else(|| sanitize_name(&p.name)),
                    offset_bits: p.start - origin,
                    ty: DataType::Record,
                    type_ref: Some(TypeRef { name: tname, count }),
                    endianness: None,
                    length: item.length.clone().or_else(|| {
                        ty.dyn_src.clone().map(|s| {
                            let n = d
                                .params
                                .get(&s)
                                .and_then(|i| i.fz_name.clone())
                                .unwrap_or(s);
                            LenSource::Member(sanitize_name(&n))
                        })
                    }),
                    terminator: None,
                    if_: item.fz_cond.clone().or_else(|| {
                        p.cond.as_ref().map(|c| Cond {
                            member: d
                                .params
                                .get(&c.member)
                                .and_then(|i| i.fz_name.clone())
                                .unwrap_or_else(|| sanitize_name(&c.member)),
                            op: c.op,
                            value: c.value,
                        })
                    }),
                    expr: None,
                    calibration: None,
                    unit: None,
                    limits: None,
                    enumeration: Vec::new(),
                    description: item.description.clone(),
                });
                continue;
            }
            match resolved(ty, item, d) {
                Some((raw, atty)) => {
                    let mut f = field_from(p, origin, item, raw, atty);
                    if f.length.is_none() {
                        f.length = ty.dyn_src.clone().map(|s| {
                            // The source is an XTCE name; a `FlightZen:name`
                            // on it restores the dictionary-side name.
                            let n = d
                                .params
                                .get(&s)
                                .and_then(|i| i.fz_name.clone())
                                .unwrap_or(s);
                            LenSource::Member(sanitize_name(&n))
                        });
                    }
                    if let Some(lbits) = ty.leading {
                        // The size tag is a wire member before the value —
                        // same shape the F Prime importer emits.
                        let lname = format!("{}_len", f.name);
                        fields.push(Field {
                            name: lname.clone(),
                            offset_bits: f.offset_bits,
                            ty: DataType::Uint(lbits),
                            type_ref: None,
                            endianness: None,
                            length: None,
                            terminator: None,
                            if_: None,
                            expr: None,
                            calibration: None,
                            unit: None,
                            limits: None,
                            enumeration: Vec::new(),
                            description: None,
                        });
                        f.offset_bits += lbits as u32;
                        f.length = Some(LenSource::Member(lname));
                    }
                    if f.if_.is_none() {
                        f.if_ = item.fz_cond.clone().or_else(|| {
                            // The `IncludeCondition` source is an XTCE name;
                            // `FlightZen:name` restores the dictionary name.
                            p.cond.as_ref().map(|c| Cond {
                                member: d
                                    .params
                                    .get(&c.member)
                                    .and_then(|i| i.fz_name.clone())
                                    .unwrap_or_else(|| sanitize_name(&c.member)),
                                op: c.op,
                                value: c.value,
                            })
                        });
                    }
                    fields.push(f);
                }
                None => cx.note(format!(
                    "packet `{name}`: field `{}` skipped (array element type unresolved)",
                    p.name
                )),
            }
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
        // Derived members have no entries — the container's
        // `FlightZen:derived` ancillary lists them as
        // `{declaration index}\t{parameter name}` lines.
        if let Some(list) = c
            .child("AncillaryDataSet")
            .and_then(|s| {
                s.children_named("AncillaryData")
                    .find(|a| a.attr("name") == Some("FlightZen:derived"))
            })
            .map(|a| a.text.clone())
        {
            for line in list.lines() {
                let Some((idx, pname)) = line.split_once('\t') else {
                    continue;
                };
                let (Ok(idx), Some(item)) =
                    (idx.trim().parse::<usize>(), d.params.get(pname.trim()))
                else {
                    cx.note(format!(
                        "container `{name}`: `FlightZen:derived` line `{line}` dropped (bad index or unknown parameter)"
                    ));
                    continue;
                };
                let (Some(e), Some(ty)) = (item.fz_expr.clone(), d.types.get(&item.ty)) else {
                    cx.note(format!(
                        "container `{name}`: `FlightZen:derived` parameter `{pname}` dropped (no expression or type)"
                    ));
                    continue;
                };
                let Some((raw, atty)) = resolved(ty, item, d) else {
                    continue;
                };
                fields.insert(
                    idx.min(fields.len()),
                    Field {
                        name: item
                            .fz_name
                            .clone()
                            .unwrap_or_else(|| pname.trim().to_string()),
                        offset_bits: 0,
                        ty: raw,
                        type_ref: None,
                        endianness: None,
                        length: None,
                        terminator: None,
                        if_: item.fz_cond.clone(),
                        expr: Some(e),
                        calibration: atty.calibration.clone().map(CalibrationRef::Inline),
                        unit: atty.unit.clone(),
                        limits: atty.limits,
                        enumeration: atty.enumeration.clone(),
                        description: item.description.clone(),
                    },
                );
            }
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
            // A meta-command basing on itself is a cycle, not a base.
            if c.child("BaseMetaCommand")
                .and_then(|b| b.attr("metaCommandRef"))
                .map(short)
                == Some(name.as_str())
            {
                return Err(err(
                    c.line,
                    format!("meta-command `{name}`: inheritance loops or is too deep"),
                ));
            }
            continue;
        }
        // Chain root-first; assignments from every level.
        let mut chain = vec![*c];
        let mut assigned: BTreeMap<String, f64> = BTreeMap::new();
        let mut assigned_int: BTreeMap<String, i64> = BTreeMap::new();
        let mut cur = *c;
        while let Some(b) = cur.child("BaseMetaCommand") {
            if let Some(list) = b.child("ArgumentAssignmentList") {
                for a in list.children_named("ArgumentAssignment") {
                    if let (Some(n), Some(v)) = (a.attr("argumentName"), a.attr("argumentValue")) {
                        match num_or_int(v) {
                            Some(v) => {
                                assigned.entry(n.to_string()).or_insert(v);
                            }
                            None => cx.note(format!(
                                "command `{name}`: assignment `{n} = {v}` is not numeric; ignored"
                            )),
                        }
                        if let Some(i) = int_value(v) {
                            assigned_int.entry(n.to_string()).or_insert(i);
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
                                fz_name: fz_name(a),
                                length: fz_length(a),
                                cap: fz_cap(a, cx, &format!("argument `{n}`")),
                                fz_cond: fz_cond(a, cx, &format!("argument `{n}`")),
                                fz_expr: None,
                                terminator: fz_terminator(a, cx, &format!("argument `{n}`")),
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
        if !(0.0..=2047.0).contains(&apid) || !is_int(apid) || apid < 0.0 {
            return Err(err(
                c.line,
                format!("command `{name}`: APID {apid} out of range"),
            ));
        }
        // Lay out command containers, remembering where the base chain ends.
        let mut placed: Vec<Placed> = Vec::new();
        let mut cursor = 0u32;
        let mut base_end = 0u32;
        let mut after_dynamic = false;
        for (i, m) in chain.iter().enumerate() {
            let Some(list) = m.path(&["CommandContainer", "EntryList"]) else {
                continue;
            };
            for e in &list.children {
                let what = format!("command `{name}`");
                match e.name.as_str() {
                    "ArgumentRefEntry" | "ArrayArgumentRefEntry" => {
                        if after_dynamic {
                            return Err(err(
                                e.line,
                                format!("{what}: entries after a dynamically-sized or conditional member cannot be placed"),
                            ));
                        }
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
                        let bits = match fixed_bits(ty, item, d) {
                            Some(b) => b,
                            // As on the TM side: an unbound dynamic array
                            // gets zero bits so field build reports it
                            // skipped instead of guessing a span.
                            None if ty.array_dyn.is_some() => 0,
                            None => {
                                let why = ty
                                    .unsupported
                                    .clone()
                                    .unwrap_or_else(|| format!("argument `{a}` has no fixed size"));
                                return Err(err(e.line, format!("{what}: {why}")));
                            }
                        };
                        let start = locate(e, cursor, 0, &what)?;
                        let cond = include_cond(e, &what)?;
                        placed.push(Placed {
                            name: a.to_string(),
                            start,
                            bits,
                            fixed: assigned.get(a).copied(),
                            cond: cond.clone(),
                        });
                        after_dynamic =
                            ty.array_dyn.is_some() || ty.dyn_src.is_some() || cond.is_some();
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
                    "ParameterRefEntry" | "ContainerRefEntry" => {
                        return Err(err(
                            e.line,
                            format!("{what}: `{}` entries are not supported", e.name),
                        ));
                    }
                    _ => {}
                }
            }
            if i + 1 < chain.len() {
                base_end = placed.iter().map(|p| p.start + p.bits).max().unwrap_or(0);
            }
        }
        let mut origin = data_origin(&placed, &apid_name);
        // As on the TM side: an assignment on the flag bit says "custom" even
        // when no header arguments sit in the base chain.
        let flag_set = placed
            .iter()
            .any(|p| p.start == 4 && p.bits == 1 && p.fixed == Some(1.0));
        let fixed_octet = |at: u32| {
            placed.iter().find_map(|p| {
                let v = p.fixed?;
                (p.start == at && p.bits == 8 && is_int(v) && (0.0..=255.0).contains(&v))
                    .then_some(v as u8)
            })
        };
        let pus_end = 48 + 8 * SecondaryHeader::PusTcV2.len(None) as u32;
        let (mut secondary_header, mut service, mut subservice) =
            (SecondaryHeader::None, None, None);
        // A PUS-C TC header (5 octets, service and subservice assigned at bits
        // 56 and 64) becomes `pus_tc_v2`; other base-chain header arguments
        // make the header `custom`, as does a flag assignment alone.
        if origin == 48 && base_end > 48 {
            let (svc, sub) = (fixed_octet(56), fixed_octet(64));
            if svc.is_some() || sub.is_some() || flag_set {
                if base_end == pus_end {
                    secondary_header = SecondaryHeader::PusTcV2;
                    service = svc;
                    subservice = sub;
                    origin = pus_end;
                } else {
                    cx.note(format!(
                        "command `{name}`: the header before the data is {} octets, not the {} of a PUS-C TC header; kept as arguments",
                        (base_end - 48) / 8,
                        (pus_end - 48) / 8
                    ));
                    secondary_header = SecondaryHeader::Custom;
                }
            } else {
                secondary_header = SecondaryHeader::Custom;
            }
        } else if flag_set {
            secondary_header = SecondaryHeader::Custom;
        }
        // Same placement rule as the TM side: a conditional entry is last.
        if let Some(i) = placed.iter().position(|p| p.cond.is_some()) {
            if i + 1 != placed.len() {
                return Err(err(
                    c.line,
                    format!("command `{name}`: a conditional entry is not the last entry"),
                ));
            }
        }
        // The first assigned argument of the data selects among commands that
        // share an APID: the command's `id`. Further assignments stay defaults.
        let mut id = None;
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
            if ty.array_dyn.is_some() && item.cap.is_none() {
                cx.note(format!(
                    "command `{name}`: argument `{}` skipped (dynamic array has no declared bound; needs FlightZen:cap)",
                    p.name
                ));
                continue;
            }
            if let Some((tname, count)) = record_shape(d, &item.ty, item) {
                args.push(Argument {
                    name: item
                        .fz_name
                        .clone()
                        .unwrap_or_else(|| sanitize_name(&p.name)),
                    offset_bits: p.start - origin,
                    ty: DataType::Record,
                    type_ref: Some(TypeRef { name: tname, count }),
                    endianness: None,
                    length: item.length.clone().or_else(|| {
                        ty.dyn_src.clone().map(|s| {
                            let n = args_decl
                                .get(&s)
                                .and_then(|(i, _)| i.fz_name.clone())
                                .unwrap_or(s);
                            LenSource::Member(sanitize_name(&n))
                        })
                    }),
                    terminator: None,
                    if_: item.fz_cond.clone().or_else(|| {
                        p.cond.as_ref().map(|c| Cond {
                            member: args_decl
                                .get(&c.member)
                                .and_then(|(i, _)| i.fz_name.clone())
                                .unwrap_or_else(|| sanitize_name(&c.member)),
                            op: c.op,
                            value: c.value,
                        })
                    }),
                    calibration: None,
                    unit: None,
                    range: None,
                    enumeration: Vec::new(),
                    default: None,
                    description: item.description.clone(),
                });
                continue;
            }
            let Some((raw, atty)) = resolved(&ty, item, d) else {
                cx.note(format!(
                    "command `{name}`: argument `{}` skipped (array element type unresolved)",
                    p.name
                ));
                continue;
            };
            let fixed = p.fixed;
            // `id` takes the integer-exact assignment; fractional assignments
            // can only be defaults, never a dispatch value.
            let idv = assigned_int.get(&p.name).copied();
            let is_id = idv.is_some_and(|v| v >= 0) && id.is_none();
            let arg_name = item
                .fz_name
                .clone()
                .unwrap_or_else(|| sanitize_name(&p.name));
            if is_id {
                id = Some(IdMatch {
                    field: arg_name.clone(),
                    value: idv.unwrap() as u64,
                });
            }
            let arg_offset = p.start - origin;
            // A `LeadingSize` tag is a wire member before the value — the
            // same shape the F Prime importer emits for length-prefixed
            // strings.
            let lname = atty.leading.map(|lbits| {
                let lname = format!("{arg_name}_len");
                args.push(Argument {
                    name: lname.clone(),
                    offset_bits: arg_offset,
                    ty: DataType::Uint(lbits),
                    type_ref: None,
                    endianness: None,
                    length: None,
                    terminator: None,
                    if_: None,
                    calibration: None,
                    unit: None,
                    range: None,
                    enumeration: Vec::new(),
                    default: None,
                    description: None,
                });
                lname
            });
            args.push(Argument {
                name: arg_name,
                offset_bits: arg_offset + atty.leading.map_or(0, |l| l as u32),
                ty: raw,
                type_ref: None,
                endianness: atty.endianness,
                length: item
                    .length
                    .clone()
                    .or_else(|| {
                        ty.dyn_src.clone().map(|s| {
                            let n = args_decl
                                .get(&s)
                                .and_then(|(i, _)| i.fz_name.clone())
                                .unwrap_or(s);
                            LenSource::Member(sanitize_name(&n))
                        })
                    })
                    .or_else(|| lname.map(LenSource::Member)),
                terminator: item.terminator.or(atty.terminator),
                if_: item.fz_cond.clone().or_else(|| {
                    p.cond.as_ref().map(|c| Cond {
                        member: args_decl
                            .get(&c.member)
                            .and_then(|(i, _)| i.fz_name.clone())
                            .unwrap_or_else(|| sanitize_name(&c.member)),
                        op: c.op,
                        value: c.value,
                    })
                }),
                calibration: atty.calibration.clone().map(CalibrationRef::Inline),
                unit: atty.unit.clone(),
                range: atty.range,
                enumeration: atty.enumeration.clone(),
                default: if is_id {
                    item.initial
                } else {
                    fixed.or(item.initial)
                },
                description: match fixed {
                    Some(v) if !is_id => {
                        Some(format!("Fixed to {v} by an XTCE argument assignment"))
                    }
                    _ => item.description.clone(),
                },
            });
        }
        commands.push(Command {
            name: name.clone(),
            apid: apid as u16,
            service,
            subservice,
            id,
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
    let mission_en = opts.endianness.unwrap_or(Endianness::Big);
    let types = build_types(&d, mission_en, &mut cx);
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
            imports: Vec::new(),
            mission: Mission {
                name,
                version,
                endianness: mission_en,
                time_code: opts.time_code,
                spacecraft_id: None,
                frame: None,
                description: description(&root),
            },
            calibrations: Vec::new(),
            types,
            packets,
            commands,
            signature: None,
        },
        notes: cx.notes,
        markers: Vec::new(),
    })
}
