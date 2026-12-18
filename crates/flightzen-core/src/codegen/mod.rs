//! Code and dictionary generation (`flightzen gen`).
//!
//! | Target | Output |
//! |---|---|
//! | [`c`] | One C99 header: APID and enum constants, a struct per packet and command, portable `decode` / `encode` functions (shifts and masks, no struct overlays, so any compiler and host byte order), and calibration functions |
//! | [`python`] | One Python 3.8+ module, standard library only: a dataclass per packet and command with `decode`, `encode`, `eng` and `states` |
//! | [`xtce`] | An XTCE `SpaceSystem` — 1.2 via [`xtce::generate`], 1.3 via [`xtce::generate_v13`] (native `DynamicValue`/`Variable` sizes for member-sourced variable tails): CCSDS and PUS header containers, a container per packet and a meta-command per command, with types, units, calibrators and alarms |
//!
//! Generated code works on application data: the octets after the primary
//! and secondary headers, which is where `offset_bits` counts from. It
//! applies calibrations with the same operations, in the same order, as the
//! FlightZen decoder, so results are bit-identical (C compilers must not
//! fuse multiply-adds: build with `-ffp-contract=off`).

pub mod c;
pub mod python;
pub mod xtce;

use crate::model::*;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;

/// One field or argument, uniformly.
pub(crate) struct Item<'d> {
    pub name: &'d str,
    pub offset_bits: u32,
    pub ty: DataType,
    /// The `[[type]]` this item is a record of (`ty == Record`).
    pub type_ref: Option<&'d TypeRef>,
    pub endianness: Endianness,
    pub length: Option<&'d LenSource>,
    /// Terminator octet of a `string[N]`/`bytes[N]` item (exclusive with
    /// `length`): the wire span ends at the first match, inclusive.
    pub terminator: Option<u8>,
    /// Presence condition (`if = "src op v"`), referencing an earlier item.
    pub cond: Option<&'d Cond>,
    /// Derived expression (`expr = "a * 2"`): the item has no wire span —
    /// the decoders compute it from earlier items' raws.
    pub expr: Option<&'d Expr>,
    /// Last member *on the wire* (derived items carry no span): a variable
    /// tail may end before its cap.
    pub tail: bool,
    pub calibration: Option<&'d Calibration>,
    pub calibration_name: Option<&'d str>,
    pub unit: Option<&'d str>,
    pub enumeration: &'d [EnumEntry],
    pub limits: Option<Limits>,
    pub range: Option<[f64; 2]>,
    pub default: Option<f64>,
    pub description: Option<&'d str>,
    /// Wire span in bits — `Dictionary::member_bits` (records resolve
    /// through `type_ref`).
    pub span_bits: u64,
    /// Sequence-unit width `length` counts in — elements for arrays,
    /// record span for records, octets for strings/bytes.
    pub seq_unit_bits: u64,
    /// Sequence-unit cap: element count for arrays/records, octets for
    /// strings/bytes, `None` for scalars.
    pub cap_units: Option<u32>,
}

/// Lets `Dictionary::resolve_path` treat codegen items like model fields —
/// record `if` operands may reference earlier packet/command members.
impl MemberLayout for Item<'_> {
    fn m_name(&self) -> &str {
        self.name
    }
    fn m_offset(&self) -> u32 {
        self.offset_bits
    }
    fn m_ty(&self) -> DataType {
        self.ty
    }
    fn m_type_ref(&self) -> Option<&TypeRef> {
        self.type_ref
    }
    fn m_endianness(&self) -> Option<Endianness> {
        Some(self.endianness)
    }
}

/// One packet or command, uniformly.
pub(crate) struct Def<'d> {
    pub name: &'d str,
    pub command: bool,
    pub apid: u16,
    pub service: Option<u8>,
    pub subservice: Option<u8>,
    pub secondary_header: SecondaryHeader,
    pub id: Option<&'d IdMatch>,
    pub description: Option<&'d str>,
    pub items: Vec<Item<'d>>,
}

impl Def<'_> {
    /// Application-data octets the items can occupy at their declared caps.
    pub fn data_bytes(&self) -> u32 {
        self.items
            .iter()
            .filter(|i| i.expr.is_none())
            .map(|i| i.offset_bits as u64 + i.span_bits)
            .max()
            .unwrap_or(0)
            .div_ceil(8) as u32
    }

    /// Smallest legal application-data length: a last variable member may
    /// carry zero octets and a last conditional member may be absent even
    /// though their types declare the cap.
    pub fn min_data_bytes(&self) -> u32 {
        self.items
            .iter()
            .filter(|i| i.expr.is_none())
            .map(|i| {
                if i.tail && (i.length.is_some() || i.cond.is_some() || i.terminator.is_some()) {
                    i.offset_bits as u64
                } else {
                    i.offset_bits as u64 + i.span_bits
                }
            })
            .max()
            .unwrap_or(0)
            .div_ceil(8) as u32
    }
}

fn cal_name(c: &Option<CalibrationRef>) -> Option<&str> {
    match c {
        Some(CalibrationRef::Named(n)) => Some(n),
        _ => None,
    }
}

/// Sequence-unit cap for an item: element count for arrays and records,
/// octets for strings/bytes.
fn cap_units(ty: DataType, tref: Option<&TypeRef>) -> Option<u32> {
    match ty {
        DataType::Record => tref.map(|t| t.count as u32),
        DataType::Array(_, n) => Some(n as u32),
        DataType::Text(n) | DataType::Bytes(n) => Some(n as u32),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn item<'d>(
    d: &'d Dictionary,
    name: &'d str,
    offset_bits: u32,
    ty: DataType,
    type_ref: Option<&'d TypeRef>,
    endianness: Option<Endianness>,
    length: Option<&'d LenSource>,
    terminator: Option<u8>,
    cond: Option<&'d Cond>,
    expr: Option<&'d Expr>,
    tail: bool,
    calibration: &'d Option<CalibrationRef>,
    unit: Option<&'d str>,
    enumeration: &'d [EnumEntry],
    limits: Option<Limits>,
    range: Option<[f64; 2]>,
    default: Option<f64>,
    description: Option<&'d str>,
) -> Item<'d> {
    Item {
        name,
        offset_bits,
        ty,
        type_ref,
        endianness: endianness.unwrap_or(d.mission.endianness),
        length,
        terminator,
        cond,
        expr,
        tail,
        calibration: calibration.as_ref().and_then(|c| d.resolve(c)),
        calibration_name: cal_name(calibration),
        unit,
        enumeration,
        limits,
        range,
        default,
        description,
        span_bits: d.member_bits(ty, type_ref),
        seq_unit_bits: d.member_seq_unit_bits(ty, type_ref),
        cap_units: cap_units(ty, type_ref),
    }
}

pub(crate) fn defs(d: &Dictionary) -> Vec<Def<'_>> {
    let mut out = Vec::new();
    for p in &d.packets {
        out.push(Def {
            name: &p.name,
            command: false,
            apid: p.apid,
            service: p.service,
            subservice: p.subservice,
            secondary_header: p.secondary_header,
            id: p.id.as_ref(),
            description: p.description.as_deref(),
            items: {
                let last_wire = p.fields.iter().rposition(|f| f.expr.is_none());
                p.fields
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        item(
                            d,
                            &f.name,
                            f.offset_bits,
                            f.ty,
                            f.type_ref.as_ref(),
                            f.endianness,
                            f.length.as_ref(),
                            f.terminator,
                            f.if_.as_ref(),
                            f.expr.as_ref(),
                            Some(i) == last_wire,
                            &f.calibration,
                            f.unit.as_deref(),
                            &f.enumeration,
                            f.limits,
                            None,
                            None,
                            f.description.as_deref(),
                        )
                    })
                    .collect()
            },
        });
    }
    for c in &d.commands {
        out.push(Def {
            name: &c.name,
            command: true,
            apid: c.apid,
            service: c.service,
            subservice: c.subservice,
            secondary_header: c.secondary_header,
            id: c.id.as_ref(),
            description: c.description.as_deref(),
            items: c
                .args
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    item(
                        d,
                        &a.name,
                        a.offset_bits,
                        a.ty,
                        a.type_ref.as_ref(),
                        a.endianness,
                        a.length.as_ref(),
                        a.terminator,
                        a.if_.as_ref(),
                        None,
                        i + 1 == c.args.len(),
                        &a.calibration,
                        a.unit.as_deref(),
                        &a.enumeration,
                        None,
                        a.range,
                        a.default,
                        a.description.as_deref(),
                    )
                })
                .collect(),
        });
    }
    out
}

/// The member-access suffix for decoded-key `path` inside a `[[type]]` —
/// `.x`, `.inner.y`, `.sensors[2].x` — relative to one record instance.
/// `None` when `path` does not resolve among `fields`.
pub(crate) fn leaf_access(d: &Dictionary, fields: &[Field], path: &str) -> Option<String> {
    d.resolve_path(fields, path)?;
    let mut out = String::new();
    for seg in path.split('.') {
        match seg.split_once('[') {
            Some((n, tail)) => {
                let i: u64 = tail.strip_suffix(']')?.parse().ok()?;
                let _ = write!(out, ".{n}[{i}]");
            }
            None => {
                let _ = write!(out, ".{seg}");
            }
        }
    }
    Some(out)
}

/// One engineering-value leaf of a record member, flattened for the
/// `_eng` helpers: `access` is an attribute path with `{iK}` slots, one
/// per array/record dimension (`v->history[{i0}].x`).
pub(crate) struct EngLeaf<'d> {
    /// Function-name suffix joined by `_` (`history_x`, `pos_inner_y`).
    pub suffix: String,
    /// Dotted decoded-key path (`history.x`, `pos.inner.y`) — array
    /// dimensions collapse, matching the flat eng map.
    pub dotted: String,
    /// Access template — generators prepend their receiver (`v->`).
    pub access: String,
    /// How many `{iK}` slots `access` carries (the eng fn's `size_t`
    /// parameters, `i0`…`i{n-1}`).
    pub indices: usize,
    pub calibration: Option<&'d Calibration>,
    pub calibration_name: Option<&'d str>,
    pub unit: Option<&'d str>,
    pub enumeration: &'d [EnumEntry],
    /// Access paths (same `{iK}` template space as `access`) that must each
    /// be non-`None` for the leaf to be present — every conditional record
    /// ancestor, outermost first, then the leaf's own member path when the
    /// leaf field itself carries `if`. Empty when unconditionally present.
    pub guards: Vec<String>,
}

/// Flattens a record member's eng surface: every scalar leaf that can
/// carry an engineering value. `base` is the member's access path —
/// `{f}` for a single record, `{f}[{i0}]` for an array member — `suffix`
/// and `dotted` its name forms, and `depth` the count of index variables
/// already in `base`. `f` is the type member being walked (`None` at the
/// top, where the packet member's own annotations are meaningless).
/// `names_of` maps each `[[type]]` to its members' generated identifiers
/// (the same sequence the type's struct/dataclass declaration used).
/// Returns the deepest index used.
#[allow(clippy::too_many_arguments)]
pub(crate) fn eng_leaves<'d>(
    d: &'d Dictionary,
    base: &str,
    suffix: &str,
    dotted: &str,
    f: Option<&'d Field>,
    ty: DataType,
    tref: Option<&'d TypeRef>,
    en: Endianness,
    depth: usize,
    names_of: &dyn Fn(&'d NamedType) -> Vec<String>,
    guards: &mut Vec<String>,
    out: &mut Vec<EngLeaf<'d>>,
) -> usize {
    if ty == DataType::Record {
        let Some(t) = tref else { return depth };
        let Some(nt) = d.named_type(&t.name) else {
            return depth;
        };
        let names = names_of(nt);
        let mut max = depth;
        for (i, lf) in nt.fields.iter().enumerate() {
            let fname = names.get(i).map_or(lf.name.as_str(), String::as_str);
            // The member's own path — for a record array this is the
            // container (`self.f.items`), which is what `if` makes
            // Optional; element paths get the `[{iK}]` slot below.
            let member_path = format!("{base}.{fname}");
            let mut sub = member_path.clone();
            let mut sub_depth = depth;
            if lf.ty == DataType::Record && lf.type_ref.as_ref().is_some_and(|t| t.count > 1) {
                sub = format!("{sub}[{{i{depth}}}]");
                sub_depth += 1;
            }
            // A conditional record member gates every leaf below it; the
            // guard is its member path. Scalar leaves carry their own
            // `if` at emission instead.
            let gated = lf.if_.is_some() && lf.ty == DataType::Record;
            if gated {
                guards.push(member_path);
            }
            max = max.max(eng_leaves(
                d,
                &sub,
                &format!("{suffix}_{}", lf.name),
                &format!("{dotted}.{}", lf.name),
                Some(lf),
                lf.ty,
                lf.type_ref.as_ref(),
                lf.endianness.unwrap_or(en),
                sub_depth,
                names_of,
                guards,
                out,
            ));
            if gated {
                guards.pop();
            }
        }
        return max;
    }
    if ty.is_text() || matches!(ty, DataType::Bytes(_)) {
        return depth;
    }
    let leaf_depth = match ty {
        DataType::Array(..) => depth + 1,
        _ => depth,
    };
    let access = match ty {
        DataType::Array(..) => format!("{base}[{{i{depth}}}]"),
        _ => base.to_string(),
    };
    let mut leaf_guards = guards.clone();
    if f.is_some_and(|f| f.if_.is_some()) {
        leaf_guards.push(base.to_string());
    }
    out.push(EngLeaf {
        suffix: suffix.to_string(),
        dotted: dotted.to_string(),
        access,
        indices: leaf_depth,
        calibration: f.and_then(|f| f.calibration.as_ref().and_then(|c| d.resolve(c))),
        calibration_name: f.and_then(|f| cal_name(&f.calibration)),
        unit: f.and_then(|f| f.unit.as_deref()),
        enumeration: f.map(|f| f.enumeration.as_slice()).unwrap_or(&[]),
        guards: leaf_guards,
    });
    leaf_depth
}

/// `s` as an identifier: ASCII letters, digits and `_`, not starting with a
/// digit, not in `reserved`, and not already in `taken` (then `_2`, `_3` …).
pub(crate) fn ident(s: &str, reserved: &[&str], taken: &mut BTreeSet<String>) -> String {
    let mut id: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if id.is_empty() || id.starts_with(|c: char| c.is_ascii_digit()) {
        id.insert(0, '_');
    }
    if reserved.contains(&id.as_str()) {
        id.push('_');
    }
    let mut out = id.clone();
    let mut n = 2;
    while taken.contains(&out) {
        out = format!("{id}_{n}");
        n += 1;
    }
    taken.insert(out.clone());
    out
}

/// A unit string as an identifier: `mV` stays `mV`, `A.m2` → `A_m2`,
/// `Wb/s` → `Wb_per_s`, `%` → `pct`, `s^-1` → `s_m1`, anything else →
/// `_x<codepoint>`. Deduplicated against `taken` case-insensitively (the
/// same letters also name `*_UNIT` constants), then `_2`, `_3` …
pub(crate) fn unit_ident(unit: &str, taken: &mut BTreeSet<String>) -> String {
    let mut id = String::new();
    for c in unit.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' => id.push(c),
            '.' | '*' | ' ' | '\t' | '_' | '·' => id.push('_'),
            '/' => id.push_str("_per_"),
            '%' => id.push_str("_pct"),
            '^' => {}
            '-' => id.push_str("_m_"),
            '+' => id.push_str("_p_"),
            c => {
                let _ = write!(id, "_x{:x}", c as u32);
            }
        }
    }
    while id.contains("__") {
        id = id.replace("__", "_");
    }
    let mut id = id.trim_matches('_').to_string();
    if id.is_empty() {
        id = "u".to_string();
    } else if id.starts_with(|c: char| c.is_ascii_digit()) {
        // `unit = "1"` (dimensionless) → `u_1`: identifiers can't open
        // with a digit.
        id = format!("u_{id}");
    }
    let mut out = id.clone();
    let mut n = 2;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&out)) {
        out = format!("{id}_{n}");
        n += 1;
    }
    taken.insert(out.clone());
    out
}

/// Shortest round-trip decimal form, valid in C, Python and XML.
pub(crate) fn num(f: f64) -> String {
    if f.is_finite() {
        format!("{f:?}")
    } else {
        // Not expected in a linted dictionary; keep output valid.
        "0.0".to_string()
    }
}

/// Text safe inside a C or Python comment line.
pub(crate) fn comment(s: &str) -> String {
    s.replace("*/", "* /").replace(['\n', '\r'], " ")
}

/// `[[type]]`s in dependency order — a type's record members first.
pub(crate) fn type_order(d: &Dictionary) -> Vec<&NamedType> {
    fn visit<'a>(
        d: &'a Dictionary,
        t: &'a NamedType,
        done: &mut BTreeSet<String>,
        out: &mut Vec<&'a NamedType>,
    ) {
        if !done.insert(t.name.clone()) {
            return;
        }
        for f in &t.fields {
            if f.ty == DataType::Record {
                if let Some(inner) = f.type_ref.as_ref().and_then(|r| d.named_type(&r.name)) {
                    visit(d, inner, done, out);
                }
            }
        }
        out.push(t);
    }
    let mut done = BTreeSet::new();
    let mut out = Vec::new();
    for t in &d.types {
        visit(d, t, &mut done, &mut out);
    }
    out
}
