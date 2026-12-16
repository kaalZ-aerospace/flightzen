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
            .map(|i| i.offset_bits as u64 + i.ty.bits() as u64)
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
                    i.offset_bits as u64 + i.ty.bits() as u64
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
                    .map(|(i, f)| Item {
                        name: &f.name,
                        offset_bits: f.offset_bits,
                        ty: f.ty,
                        endianness: f.endianness.unwrap_or(d.mission.endianness),
                        length: f.length.as_ref(),
                        terminator: f.terminator,
                        cond: f.if_.as_ref(),
                        expr: f.expr.as_ref(),
                        tail: Some(i) == last_wire,
                        calibration: f.calibration.as_ref().and_then(|c| d.resolve(c)),
                        calibration_name: cal_name(&f.calibration),
                        unit: f.unit.as_deref(),
                        enumeration: &f.enumeration,
                        limits: f.limits,
                        range: None,
                        default: None,
                        description: f.description.as_deref(),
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
                .map(|(i, a)| Item {
                    name: &a.name,
                    offset_bits: a.offset_bits,
                    ty: a.ty,
                    endianness: a.endianness.unwrap_or(d.mission.endianness),
                    length: a.length.as_ref(),
                    terminator: a.terminator,
                    cond: a.if_.as_ref(),
                    expr: None,
                    tail: i + 1 == c.args.len(),
                    calibration: a.calibration.as_ref().and_then(|c| d.resolve(c)),
                    calibration_name: cal_name(&a.calibration),
                    unit: a.unit.as_deref(),
                    enumeration: &a.enumeration,
                    limits: None,
                    range: a.range,
                    default: a.default,
                    description: a.description.as_deref(),
                })
                .collect(),
        });
    }
    out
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
