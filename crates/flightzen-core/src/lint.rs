//! Dictionary lint: semantic checks a TOML schema cannot express.
//!
//! Every finding has a stable code (`FZ0xx`), a severity, a logical path and a
//! message. Errors mean the dictionary will decode wrongly; warnings mean it
//! is probably a mistake.

use crate::model::*;
use crate::units;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

/// One lint finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub severity: Severity,
    pub path: String,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}[{}] {}: {}",
            self.severity.as_str(),
            self.code,
            self.path,
            self.message
        )
    }
}

/// The lint rules, for `--explain`-style docs and tests.
pub const RULES: &[(&str, &str)] = &[
    (
        "FZ001",
        "duplicate packet, command, field, argument or calibration name",
    ),
    (
        "FZ002",
        "APID collision: two definitions decode the same packets",
    ),
    ("FZ003", "overlapping bit fields"),
    (
        "FZ004",
        "impossible length: field past declared length or packet too long",
    ),
    ("FZ005", "endianness inconsistency"),
    (
        "FZ006",
        "missing unit on a calibrated or limited numeric value",
    ),
    ("FZ007", "non-monotonic calibration"),
    ("FZ008", "out-of-range or inverted limits / ranges"),
    ("FZ009", "unknown calibration reference"),
    (
        "FZ010",
        "enum value does not fit the field, or duplicate enum entry",
    ),
    ("FZ011", "reserved APID (0x7FF idle)"),
    (
        "FZ012",
        "secondary header inconsistent with mission time code or PUS ids",
    ),
    ("FZ013", "packet or command has no fields / arguments"),
    ("FZ014", "TM frame layout inconsistent"),
    ("FZ015", "named calibration is never used"),
    (
        "FZ016",
        "id does not name an unsigned integer field / argument, or its value does not fit",
    ),
    (
        "FZ017",
        "non-scalar member misused: calibration, enum, limits, range, default or endianness on an array or string member",
    ),
    (
        "FZ018",
        "invalid variable member: `length` needs `u8[N]`/`string[N]`/`bytes[N]` and `terminator` needs `string[N]`/`bytes[N]`, on an octet boundary, `\"packet\"` last, a unique earlier unsigned-integer source; `length` and `terminator` are exclusive",
    ),
    (
        "FZ023",
        "member or argument name uses a forbidden character (`.`, `[`, `]` are reserved for decoded keys)",
    ),
    (
        "FZ019",
        "invalid conditional member: `if` needs an earlier integer source, never on the id member, and a conditional tail precludes a declared packet length",
    ),
    (
        "FZ020",
        "invalid derived member: `expr` needs an integer type and earlier integer operands (u64 excluded), takes no wire keys, and the id member cannot be derived",
    ),
    (
        "FZ021",
        "dimensional warning: `unit` outside the vocabulary, a dimensioned `length` source, or `expr` units inconsistent with the declared member unit",
    ),
    (
        "FZ022",
        "invalid `[signature]`: the dictionary's canonical form does not verify under the embedded Ed25519 signature",
    ),
    (
        "FZ024",
        "invalid `[[type]]` or record member: unknown or missing type reference, a `length`/`expr`/`terminator`/unit/limits member inside a type, or an unreferenced type",
    ),
    (
        "FZ025",
        "padding inside a `[[type]]`: gaps between members or declared tail padding cannot be expressed in an XTCE aggregate — pad with an explicit member",
    ),
];

/// FZ016: `id` must name an unsigned integer field/argument of the same
/// definition, wide enough (at most 64 bits) to hold the value.
fn check_id<M: MemberLayout>(cx: &mut Ctx<'_>, path: &str, id: &IdMatch, members: &[M]) {
    match cx.d.resolve_path(members, &id.field) {
        None => cx.error(
            "FZ016",
            path,
            format!("id names `{}`, which is not defined here", id.field),
        ),
        Some(p) if matches!(p.ty, DataType::Uint(_)) => {
            let DataType::Uint(bits) = p.ty else {
                unreachable!()
            };
            if bits < 64 && id.value >> bits != 0 {
                cx.error(
                    "FZ016",
                    path,
                    format!(
                        "id value {} does not fit in u{bits} `{}`",
                        id.value, id.field
                    ),
                );
            }
        }
        Some(p) if p.ty == DataType::Record => cx.error(
            "FZ016",
            path,
            format!(
                "id field `{}` is a record; it must be an unsigned-integer leaf",
                id.field
            ),
        ),
        Some(p) => cx.error(
            "FZ016",
            path,
            format!(
                "id field `{}` is {}; it must be an unsigned integer",
                id.field, p.ty
            ),
        ),
    }
}

/// What tells definitions apart: APID, service, subservice and `id` value.
type IdentityKey = (u16, Option<u8>, Option<u8>, Option<u64>);

struct Ctx<'a> {
    d: &'a Dictionary,
    out: Vec<Diagnostic>,
}

impl Ctx<'_> {
    fn push(&mut self, code: &'static str, severity: Severity, path: &str, message: String) {
        self.out.push(Diagnostic {
            code,
            severity,
            path: path.into(),
            message,
        });
    }
    fn error(&mut self, code: &'static str, path: &str, message: String) {
        self.push(code, Severity::Error, path, message);
    }
    fn warn(&mut self, code: &'static str, path: &str, message: String) {
        self.push(code, Severity::Warning, path, message);
    }
}

/// Lints a dictionary. Findings are ordered errors-first, then by path, so the
/// output is deterministic.
pub fn lint(d: &Dictionary) -> Vec<Diagnostic> {
    let mut cx = Ctx { d, out: Vec::new() };
    signature(&mut cx);
    mission(&mut cx);
    calibrations(&mut cx);
    types(&mut cx);
    packets(&mut cx);
    commands(&mut cx);
    cx.out.sort_by(|a, b| {
        (a.severity, &a.path, a.code, &a.message).cmp(&(b.severity, &b.path, b.code, &b.message))
    });
    cx.out
}

/// FZ022: an embedded `[signature]` that does not verify means the file was
/// edited after signing — an error, not a warning.
fn signature(cx: &mut Ctx<'_>) {
    if cx.d.signature.is_some() {
        if let Err(msg) = crate::sig::verify_dictionary(cx.d) {
            cx.error("FZ022", "signature", msg.into());
        }
    }
}

fn mission(cx: &mut Ctx<'_>) {
    if let Some(f) = &cx.d.mission.frame {
        let (path, length, min) = match f {
            FrameConfig::Tm(t) => (
                "mission.tm_frame",
                t.length,
                crate::tm::FRAME_HEADER_LEN + crate::tm::trailer_len(t) + 1,
            ),
            FrameConfig::Aos(a) => ("mission.aos_frame", a.length, crate::aos::overhead(a) + 1),
            FrameConfig::Tc(t) => {
                let overhead = crate::tc::HEADER_LEN
                    + t.seg_hdr as usize * crate::tc::SEGMENT_HEADER_LEN
                    + t.fecf as usize * 2;
                ("mission.tc_frame", t.length, overhead + 1)
            }
            FrameConfig::Uslp(u) => {
                // Header: 4 fixed + 2 length + 1 flags + count + insert +
                // signaling (+2 FHP is not needed to carry one octet).
                let overhead =
                    7 + u.vc_count_octets as usize + u.insert_zone as usize + 1 + u.fecf.len();
                ("mission.uslp_frame", u.length, overhead + 1)
            }
        };
        if (length as usize) < min {
            cx.error(
                "FZ014",
                path,
                format!("frame length {length} leaves no data field (minimum {min})"),
            );
        }
    }
}

fn calibrations(cx: &mut Ctx<'_>) {
    let d = cx.d;
    let mut seen = BTreeMap::new();
    for c in &d.calibrations {
        let path = format!("calibration[{}]", c.name);
        if seen.insert(c.name.as_str(), ()).is_some() {
            cx.error(
                "FZ001",
                &path,
                format!("duplicate calibration name `{}`", c.name),
            );
        }
        calibration_shape(cx, &path, &c.calibration);
        let used = d
            .packets
            .iter()
            .flat_map(|p| p.fields.iter().map(|f| &f.calibration))
            .chain(
                d.commands
                    .iter()
                    .flat_map(|c| c.args.iter().map(|a| &a.calibration)),
            )
            .any(|r| matches!(r, Some(CalibrationRef::Named(n)) if *n == c.name));
        if !used {
            cx.warn(
                "FZ015",
                &path,
                format!("calibration `{}` is never used", c.name),
            );
        }
    }
}

/// Structural checks on a calibration independent of the field type.
fn calibration_shape(cx: &mut Ctx<'_>, path: &str, c: &Calibration) {
    match c {
        Calibration::Poly { coeffs } => {
            if coeffs.is_empty() {
                cx.error("FZ007", path, "polynomial has no coefficients".into());
            }
            if coeffs.iter().any(|c| !c.is_finite()) {
                cx.error("FZ007", path, "polynomial coefficient is not finite".into());
            }
        }
        Calibration::Table { points } => {
            if points.len() < 2 {
                cx.error(
                    "FZ007",
                    path,
                    "table calibration needs at least 2 points".into(),
                );
            }
            if points.windows(2).any(|w| w[1][0] <= w[0][0]) {
                cx.error(
                    "FZ007",
                    path,
                    "table raw values must be strictly increasing".into(),
                );
            }
        }
    }
}

/// Sample points across a raw range (inclusive of both ends).
fn samples(lo: f64, hi: f64) -> impl Iterator<Item = f64> {
    const N: u32 = 512;
    (0..=N).map(move |i| lo + (hi - lo) * (i as f64) / (N as f64))
}

/// Checks monotonicity over the raw range of `ty` and returns the reachable
/// engineering range.
fn calibration_over_type(
    cx: &mut Ctx<'_>,
    path: &str,
    cal: &Calibration,
    ty: DataType,
) -> Option<(f64, f64)> {
    if ty.is_float() {
        return None;
    }
    let (lo, hi) = ty.raw_range();
    let mut prev: Option<f64> = None;
    let mut dir = 0i8;
    let mut monotonic = true;
    let (mut emin, mut emax) = (f64::INFINITY, f64::NEG_INFINITY);
    let check = |x: f64, prev: &mut Option<f64>, dir: &mut i8, mono: &mut bool| {
        if let Some(p) = *prev {
            let d = if x > p {
                1
            } else if x < p {
                -1
            } else {
                0
            };
            if d != 0 {
                if *dir == 0 {
                    *dir = d;
                } else if *dir != d {
                    *mono = false;
                }
            }
        }
        *prev = Some(x);
    };
    let mut xs: Vec<f64> = samples(lo, hi).collect();
    if let Calibration::Table { points } = cal {
        xs.extend(points.iter().map(|p| p[0]).filter(|&x| x >= lo && x <= hi));
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    }
    for x in xs {
        let y = cal.apply(x);
        if !y.is_finite() {
            continue;
        }
        emin = emin.min(y);
        emax = emax.max(y);
        check(y, &mut prev, &mut dir, &mut monotonic);
    }
    if !monotonic {
        cx.warn(
            "FZ007",
            path,
            format!("calibration is not monotonic over the {ty} raw range"),
        );
    }
    if emin <= emax {
        Some((emin, emax))
    } else {
        None
    }
}

fn band_checks(cx: &mut Ctx<'_>, path: &str, what: &str, band: [f64; 2], eng: Option<(f64, f64)>) {
    let [lo, hi] = band;
    if !(lo.is_finite() && hi.is_finite()) {
        cx.error("FZ008", path, format!("{what} bounds must be finite"));
        return;
    }
    if lo > hi {
        cx.error("FZ008", path, format!("{what} low {lo} is above high {hi}"));
    }
    if let Some((emin, emax)) = eng {
        let tol = (emax - emin).abs() * 1e-9;
        if hi < emin - tol || lo > emax + tol {
            cx.error(
                "FZ008",
                path,
                format!("{what} [{lo}, {hi}] lies outside the reachable range [{emin}, {emax}]"),
            );
        }
    }
}

struct ValueSpec<'a> {
    path: String,
    name: &'a str,
    offset_bits: u32,
    ty: DataType,
    endianness: Option<Endianness>,
    calibration: &'a Option<CalibrationRef>,
    enumeration: &'a [EnumEntry],
}

/// Checks shared by fields and arguments; returns the reachable eng range.
fn value_checks(cx: &mut Ctx<'_>, v: &ValueSpec<'_>) -> Option<(f64, f64)> {
    let endian = v.endianness.unwrap_or(cx.d.mission.endianness);
    // FZ024: a record member has no wire value of its own — its leaves
    // carry the annotations.
    if v.ty == DataType::Record {
        if v.calibration.is_some() || !v.enumeration.is_empty() {
            cx.error(
                "FZ024",
                &v.path,
                "a record member takes no calibration or enumeration — annotate its leaves".into(),
            );
        }
        if v.endianness.is_some() {
            cx.warn(
                "FZ024",
                &v.path,
                "endianness on a record member has no effect — set it on the leaves".into(),
            );
        }
        return None;
    }
    // FZ017: what a non-scalar member may not carry.
    if v.ty.is_text() || matches!(v.ty, DataType::Bytes(_)) {
        let what = if v.ty.is_text() { "string" } else { "bytes" };
        if v.calibration.is_some() || !v.enumeration.is_empty() {
            cx.error(
                "FZ017",
                &v.path,
                format!("a {what} field takes no calibration or enumeration"),
            );
        }
        if v.endianness.is_some() {
            cx.warn(
                "FZ017",
                &v.path,
                format!("endianness has no effect on a {what} field"),
            );
        }
        if !v.offset_bits.is_multiple_of(8) {
            cx.error(
                "FZ017",
                &v.path,
                format!(
                    "a {what} field must start on an octet boundary (offset {})",
                    v.offset_bits
                ),
            );
        }
    } else if endian == Endianness::Little {
        // For arrays the element type is what endianness works on.
        let ebits = v.ty.elem_dtype().bits();
        if ebits <= 8 && v.endianness.is_some() {
            cx.warn(
                "FZ005",
                &v.path,
                format!("little-endian has no effect on a {ebits}-bit field"),
            );
        } else if ebits > 8 && (!v.offset_bits.is_multiple_of(8) || !ebits.is_multiple_of(8)) {
            cx.error(
                "FZ005",
                &v.path,
                format!(
                    "little-endian field must be octet-aligned and whole octets (offset {}, {ebits}-bit elements)",
                    v.offset_bits
                ),
            );
        }
    }
    if v.ty.elem_dtype().is_float() && !v.offset_bits.is_multiple_of(8) {
        cx.warn(
            "FZ005",
            &v.path,
            "floating-point field is not octet-aligned".into(),
        );
    }

    let cal = match v.calibration {
        None => None,
        Some(CalibrationRef::Named(n)) => match cx.d.calibration(n) {
            Some(c) => Some(c),
            None => {
                cx.error("FZ009", &v.path, format!("unknown calibration `{n}`"));
                None
            }
        },
        Some(CalibrationRef::Inline(c)) => {
            calibration_shape(cx, &v.path, c);
            Some(c)
        }
    };
    let eng = match cal {
        Some(c) => calibration_over_type(cx, &v.path, c, v.ty.elem_dtype()),
        None if !v.ty.is_float() => Some(v.ty.raw_range()),
        None => None,
    };

    // Enumerations.
    let (rlo, rhi) = v.ty.raw_range();
    let mut raws = BTreeMap::new();
    let mut labels = BTreeMap::new();
    for e in v.enumeration {
        if v.ty.elem_dtype().is_float() {
            cx.error("FZ010", &v.path, "enumerations need an integer type".into());
            break;
        }
        if (e.raw as f64) < rlo || (e.raw as f64) > rhi {
            cx.error(
                "FZ010",
                &v.path,
                format!("enum value {} (`{}`) does not fit {}", e.raw, e.label, v.ty),
            );
        }
        if raws.insert(e.raw, ()).is_some() {
            cx.error("FZ010", &v.path, format!("duplicate enum value {}", e.raw));
        }
        if labels.insert(e.label.as_str(), ()).is_some() {
            cx.warn(
                "FZ010",
                &v.path,
                format!("duplicate enum label `{}`", e.label),
            );
        }
    }

    let _ = v.name;
    eng
}

fn needs_unit(cal: &Option<CalibrationRef>, has_limits: bool, enumeration: &[EnumEntry]) -> bool {
    enumeration.is_empty() && (cal.is_some() || has_limits)
}

fn overlap_checks<'a>(
    cx: &mut Ctx<'_>,
    owner: &str,
    kind: &str,
    items: impl Iterator<Item = (&'a str, u32, u64)>,
) {
    let mut spans: Vec<(u64, u64, &str)> = items
        .map(|(n, off, bits)| (off as u64, off as u64 + bits, n))
        .collect();
    spans.sort();
    for i in 0..spans.len() {
        for j in i + 1..spans.len() {
            let (a0, a1, an) = spans[i];
            let (b0, _, bn) = spans[j];
            if b0 >= a1 {
                break;
            }
            let _ = a0;
            cx.error(
                "FZ003",
                &format!("{owner}.{kind}[{bn}]"),
                format!("bits overlap {kind} `{an}` (bit {b0} is already used)"),
            );
        }
    }
}

struct MemberSpec<'a> {
    name: &'a str,
    offset_bits: u32,
    ty: DataType,
    type_ref: Option<&'a TypeRef>,
    endianness: Option<Endianness>,
    length: Option<&'a LenSource>,
    terminator: Option<u8>,
    if_: Option<&'a Cond>,
    expr: Option<&'a Expr>,
    unit: Option<&'a str>,
}

impl MemberLayout for MemberSpec<'_> {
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
        self.endianness
    }
}

/// Whether member `i` always produces a value: unconditional, and either a
/// wire member or a derived one whose expression divides by nothing and
/// whose operands are all always-present themselves.
fn always_present(d: &Dictionary, items: &[MemberSpec<'_>], i: usize) -> bool {
    let m = &items[i];
    if m.if_.is_some() {
        return false;
    }
    match m.expr {
        None => true,
        Some(e) => {
            !e.has_div()
                && e.members().iter().all(|n| {
                    operand_place(d, items, i, n)
                        .is_some_and(|p| p != usize::MAX && always_present(d, items, p))
                })
        }
    }
}

/// The wire position of operand `n` within `items[..limit]` — the member's
/// own index for a plain name, or the index of the record member a dotted
/// key descends from. `usize::MAX` when `n` resolves to a *conditional*
/// `[[type]]` leaf — present in the slice but never always-produced.
/// `None` when `n` does not name an earlier member or leaf.
fn operand_place(d: &Dictionary, items: &[MemberSpec<'_>], limit: usize, n: &str) -> Option<usize> {
    let top = n.split(['.', '[']).next().unwrap_or(n);
    let j = items[..limit].iter().position(|m| m.name == top)?;
    if n != top {
        let place = d.resolve_path(&items[..limit], n)?;
        if place.leaf.and_then(|l| l.if_.as_ref()).is_some() {
            return Some(usize::MAX);
        }
    }
    Some(j)
}

/// FZ018: capped variable members (`u8[N]`/`string[N]`/`bytes[N]` plus
/// `length`, or `string[N]`/`bytes[N]` plus `terminator`) have to resolve
/// their runtime span before they are read; packet-rest members must be
/// the physical tail; a member carries at most one length rule.
fn length_checks(cx: &mut Ctx<'_>, owner: &str, kind: &str, items: &[MemberSpec<'_>]) {
    let mut used_sources = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        let path = format!("{owner}.{kind}[{}]", item.name);
        if let Some(t) = item.terminator {
            if !matches!(item.ty, DataType::Text(_) | DataType::Bytes(_)) {
                cx.error(
                    "FZ018",
                    &path,
                    format!(
                        "terminator applies only to `string[N]` or `bytes[N]`, not `{}`",
                        item.ty
                    ),
                );
            } else {
                if item.length.is_some() {
                    cx.error(
                        "FZ018",
                        &path,
                        "a member carries one length rule — `length` or `terminator`, not both"
                            .into(),
                    );
                }
                if !item.offset_bits.is_multiple_of(8) {
                    cx.error(
                        "FZ018",
                        &path,
                        "a variable-length member must start on an octet boundary".into(),
                    );
                }
                let _ = t;
            }
        }
        let Some(length) = item.length else { continue };
        if !item.ty.is_capped_seq() {
            cx.error(
                "FZ018",
                &path,
                "length applies only to a capped sequence — `scalar[N]`, `string[N]` or `bytes[N]`"
                    .into(),
            );
            continue;
        }
        if !item.offset_bits.is_multiple_of(8) {
            cx.error(
                "FZ018",
                &path,
                "a variable-length member must start on an octet boundary".into(),
            );
        }
        match length {
            LenSource::RestOfPacket => {
                if items[i + 1..].iter().any(|m| m.expr.is_none())
                    || items[..i].iter().any(|m| {
                        m.expr.is_none()
                            && m.offset_bits as u64 + cx.d.member_bits(m.ty, m.type_ref)
                                > item.offset_bits as u64
                    })
                {
                    cx.error(
                        "FZ018",
                        &path,
                        "length = \"packet\" must be the last member on the wire".into(),
                    );
                }
            }
            LenSource::Member(name) => {
                let src = items[..i].iter().find(|m| m.name == name.as_str());
                match src {
                    Some(src)
                        if matches!(src.ty, DataType::Uint(_))
                            && src.length.is_none()
                            && src.if_.is_none()
                            && src.expr.is_none()
                            && src.offset_bits as u64 + cx.d.member_bits(src.ty, src.type_ref)
                                <= item.offset_bits as u64 => {}
                    Some(_) => cx.error(
                        "FZ018",
                        &path,
                        format!(
                            "length source `{name}` must be an earlier unsigned-integer member before this field on the wire"
                        ),
                    ),
                    None => cx.error(
                        "FZ018",
                        &path,
                        format!("length source `{name}` is not an earlier member"),
                    ),
                }
                if used_sources.insert(name.as_str(), item.name).is_some() {
                    cx.error(
                        "FZ018",
                        &path,
                        format!("length source `{name}` is used by another member"),
                    );
                }
            }
        }
    }
}

/// FZ019: a conditional member (`if = "src op value"`) reads an earlier
/// member's raw value, so the source must be decoded before it — an
/// always-present integer member earlier on the wire. The dispatch `id`
/// member can never be conditional, and a conditional last member can
/// genuinely shorten the packet, which `length_bytes` then contradicts.
fn cond_checks(
    cx: &mut Ctx<'_>,
    owner: &str,
    kind: &str,
    items: &[MemberSpec<'_>],
    id: Option<&IdMatch>,
    length_bytes: Option<u32>,
) {
    let end = |m: &MemberSpec<'_>| m.offset_bits as u64 + cx.d.member_bits(m.ty, m.type_ref);
    // Derived members have no wire end — only wire members close the span.
    let wire_end = items
        .iter()
        .filter(|m| m.expr.is_none())
        .map(&end)
        .max()
        .unwrap_or(0);
    for (i, item) in items.iter().enumerate() {
        let Some(cond) = item.if_ else { continue };
        let path = format!("{owner}.{kind}[{}]", item.name);
        if id.is_some_and(|id| id.field == item.name) {
            cx.error("FZ019", &path, "the id member cannot be conditional".into());
        }
        if length_bytes.is_some() && item.expr.is_none() && end(item) == wire_end {
            cx.error(
                "FZ019",
                &path,
                "the last member is conditional but length_bytes declares a fixed packet length"
                    .into(),
            );
        }
        // The source may be a plain member or a `[[type]]` leaf reached by
        // a dotted/indexed key (`pos.x`, `history[2].z`).
        let top_name = cond
            .member
            .split(['.', '['])
            .next()
            .unwrap_or(cond.member.as_str());
        let top = items[..i]
            .iter()
            .enumerate()
            .find(|(_, m)| m.name == top_name);
        let place = cx.d.resolve_path(&items[..i], &cond.member);
        match (top, place) {
            // The source's span must end before a *wire* member's span; a
            // derived member has no wire position — declaration order is
            // its ordering, which `items[..i]` already enforced.
            (Some((_, src)), Some(place))
                if item.expr.is_none()
                    && src.expr.is_none()
                    && place.offset_bits as u64
                        + cx.d.member_bits(place.ty, place.type_ref.as_ref())
                        > item.offset_bits as u64 =>
            {
                cx.error(
                    "FZ019",
                    &path,
                    format!(
                        "condition source `{}` must end before this member on the wire",
                        cond.member
                    ),
                );
            }
            (Some((j, src)), Some(place)) => {
                if !matches!(place.ty, DataType::Uint(_) | DataType::Int(_)) {
                    cx.error(
                        "FZ019",
                        &path,
                        format!(
                            "condition source `{}` is {}; it must be an integer{}",
                            cond.member,
                            place.ty,
                            if place.leaf.is_some() {
                                " leaf"
                            } else {
                                " member"
                            }
                        ),
                    );
                } else if place.leaf.and_then(|l| l.if_.as_ref()).is_some() || src.if_.is_some() {
                    cx.error(
                        "FZ019",
                        &path,
                        format!("condition source `{}` is itself conditional", cond.member),
                    );
                } else if !always_present(cx.d, items, j) {
                    cx.error(
                        "FZ019",
                        &path,
                        format!(
                            "condition source `{}` is derived and can be absent",
                            cond.member
                        ),
                    );
                } else {
                    let (lo, hi) = place.ty.raw_range();
                    let v = cond.value as f64;
                    if v < lo || v > hi {
                        cx.warn(
                            "FZ019",
                            &path,
                            format!("condition `{}` can never hold on {ty}", cond, ty = place.ty),
                        );
                    }
                }
            }
            _ => cx.error(
                "FZ019",
                &path,
                format!(
                    "condition source `{}` is not an earlier member",
                    cond.member
                ),
            ),
        }
    }
}

/// FZ020: a derived member (`expr = "rate * count"`) computes an integer
/// from earlier members' raws — its own type is integer (the result
/// saturates into it), every operand names an earlier integer member
/// (`u64` excluded — its domain overflows the i64 arithmetic), and the
/// dispatch `id` member cannot be derived.
fn expr_checks(
    cx: &mut Ctx<'_>,
    owner: &str,
    kind: &str,
    items: &[MemberSpec<'_>],
    id: Option<&IdMatch>,
) {
    for (i, item) in items.iter().enumerate() {
        let Some(e) = item.expr else { continue };
        let path = format!("{owner}.{kind}[{}]", item.name);
        if !matches!(item.ty, DataType::Uint(_) | DataType::Int(_)) {
            cx.error(
                "FZ020",
                &path,
                format!(
                    "a derived member's type must be an integer; found {}",
                    item.ty
                ),
            );
        }
        if item.length.is_some() {
            cx.error(
                "FZ020",
                &path,
                "a derived member takes no `length` — it is not on the wire".into(),
            );
        }
        if id.is_some_and(|id| id.field == item.name) {
            cx.error("FZ020", &path, "the id member cannot be derived".into());
        }
        for n in e.members() {
            match cx.d.resolve_path(&items[..i], n) {
                Some(place) => match place.ty {
                    DataType::Uint(64) => cx.error(
                        "FZ020",
                        &path,
                        format!(
                            "operand `{n}` is u64 — its domain exceeds the i64 derived arithmetic"
                        ),
                    ),
                    DataType::Uint(_) | DataType::Int(_) => {}
                    DataType::Record => cx.error(
                        "FZ020",
                        &path,
                        format!("operand `{n}` is a record; it must be an integer leaf"),
                    ),
                    ty => cx.error(
                        "FZ020",
                        &path,
                        format!("operand `{n}` is {ty}; it must be an integer member"),
                    ),
                },
                None => cx.error(
                    "FZ020",
                    &path,
                    format!("operand `{n}` is not an earlier member"),
                ),
            }
        }
    }
}

/// FZ021: dimensional consistency, warning only — `unit` strings must
/// belong to the vocabulary (a typo like `degs` would otherwise silently
/// mean nothing), a `length` source is a dimensionless count, and a
/// derived member's expression must agree dimensionally with the unit it
/// declares. Members without a unit count as dimensionless raws.
/// The `unit` of the member or `[[type]]` leaf `n` names within
/// `items[..limit]` — a dotted key (`pos.x`) takes the leaf's unit.
fn operand_unit<'a>(
    d: &'a Dictionary,
    items: &[MemberSpec<'a>],
    limit: usize,
    n: &str,
) -> Option<&'a str> {
    d.resolve_path(&items[..limit], n).and_then(|p| {
        p.leaf.and_then(|l| l.unit.as_deref()).or_else(|| {
            items[..limit]
                .iter()
                .find(|m| m.name == n)
                .and_then(|m| m.unit)
        })
    })
}

fn unit_checks(cx: &mut Ctx<'_>, owner: &str, kind: &str, items: &[MemberSpec<'_>]) {
    let d = cx.d;
    let dims_of = |limit: usize, n: &str| -> units::Dims {
        operand_unit(d, items, limit, n)
            .and_then(units::parse)
            .unwrap_or(units::Dims::DIMLESS)
    };
    for (i, item) in items.iter().enumerate() {
        let path = format!("{owner}.{kind}[{}]", item.name);
        if let Some(u) = item.unit {
            if units::parse(u).is_none() {
                cx.warn(
                    "FZ021",
                    &path,
                    format!("unit `{u}` is not in the unit vocabulary"),
                );
            }
        }
        // A count feeding `length` measures elements, not a physical
        // quantity — `unit = "B"` (it counts octets) is fine, `unit =
        // "s"` is suspect.
        if let Some(LenSource::Member(src)) = item.length {
            if let Some(u) = operand_unit(d, items, items.len(), src) {
                if let Some(dd) = units::parse(u) {
                    if dd.0[..7].iter().any(|e| *e != 0) || dd.0[7].abs() > 1 {
                        cx.warn(
                            "FZ021",
                            &path,
                            format!(
                                "length source `{src}` has unit `{u}` ({dd}); a count is dimensionless"
                            ),
                        );
                    }
                }
            }
        }
        if let Some(e) = item.expr {
            match units::eval_dims(e, &mut |n| dims_of(i, n)) {
                Ok(d) => {
                    if let Some(ud) = item.unit.and_then(units::parse) {
                        if ud != d {
                            cx.warn(
                                "FZ021",
                                &path,
                                format!(
                                    "derived member `{}` declares `{}` ({ud}) but its expression yields {d}",
                                    item.name,
                                    item.unit.unwrap_or_default()
                                ),
                            );
                        }
                    }
                }
                Err((op, a, b)) => cx.warn(
                    "FZ021",
                    &path,
                    format!(
                        "`{e}` {} {a} and {b} — `{op}` needs equal dimensions",
                        if op == ArithOp::Add {
                            "adds"
                        } else {
                            "subtracts"
                        },
                        op = op.as_str()
                    ),
                ),
            }
        }
    }
}

/// FZ023: `.`, `[` and `]` are reserved for decoded dotted/indexed keys —
/// a member name containing one would collide with `position.x`/`a[2]`.
fn name_charset(cx: &mut Ctx<'_>, path: &str, name: &str) {
    if let Some(c) = name.chars().find(|c| matches!(c, '.' | '[' | ']')) {
        cx.error(
            "FZ023",
            path,
            format!("`{c}` is not allowed in member names — reserved for decoded keys"),
        );
    }
}

fn packets(cx: &mut Ctx<'_>) {
    let d = cx.d;
    let mut names = BTreeMap::new();
    let mut keys: BTreeMap<IdentityKey, &str> = BTreeMap::new();
    for p in &d.packets {
        let path = format!("packet[{}]", p.name);
        if names.insert(p.name.as_str(), ()).is_some() {
            cx.error(
                "FZ001",
                &path,
                format!("duplicate packet name `{}`", p.name),
            );
        }
        if p.apid == crate::spp::IDLE_APID {
            cx.error(
                "FZ011",
                &path,
                "APID 0x7FF is reserved for idle packets".into(),
            );
        }
        if let Some(id) = &p.id {
            check_id(cx, &path, id, &p.fields);
        }
        let key = (
            p.apid,
            p.service,
            p.subservice,
            p.id.as_ref().map(|i| i.value),
        );
        if let Some(other) = keys.insert(key, &p.name) {
            cx.error(
                "FZ002",
                &path,
                format!(
                    "APID 0x{:03X}{} collides with packet `{other}`",
                    p.apid,
                    match (p.service, p.subservice) {
                        (Some(s), Some(ss)) => format!(" ({s},{ss})"),
                        _ => String::new(),
                    }
                ),
            );
        }
        match p.secondary_header {
            SecondaryHeader::PusTmV2 => {
                if d.mission.time_code.is_none() {
                    cx.error(
                        "FZ012",
                        &path,
                        "pus_tm_v2 needs [mission].time_code for the onboard time field".into(),
                    );
                }
            }
            SecondaryHeader::PusTcV2 => cx.error(
                "FZ012",
                &path,
                "telemetry packet uses the telecommand secondary header pus_tc_v2".into(),
            ),
            SecondaryHeader::None | SecondaryHeader::Custom => {
                if p.service.is_some() || p.subservice.is_some() {
                    cx.error(
                        "FZ012",
                        &path,
                        "service/subservice need a PUS secondary header to be identified".into(),
                    );
                }
            }
        }
        if p.service.is_some() != p.subservice.is_some() {
            cx.warn(
                "FZ012",
                &path,
                "set both service and subservice, or neither".into(),
            );
        }
        if p.fields.is_empty() {
            cx.warn("FZ013", &path, "packet has no fields".into());
        }

        let mut fnames = BTreeMap::new();
        let mut max_end: u64 = 0;
        for f in &p.fields {
            let fpath = format!("{path}.field[{}]", f.name);
            name_charset(cx, &fpath, &f.name);
            if fnames.insert(f.name.as_str(), ()).is_some() {
                cx.error(
                    "FZ001",
                    &fpath,
                    format!("duplicate field name `{}`", f.name),
                );
            }
            let end = f.offset_bits as u64 + cx.d.member_bits(f.ty, f.type_ref.as_ref());
            // A derived member carries no wire span.
            if f.expr.is_none() {
                max_end = max_end.max(end);
            }
            if let (Some(len), true) = (p.length_bytes, f.expr.is_none()) {
                if end > len as u64 * 8 {
                    cx.error(
                        "FZ004",
                        &fpath,
                        format!(
                            "ends at bit {end}, past the declared length of {len} octets ({} bits)",
                            len as u64 * 8
                        ),
                    );
                }
            }
            check_type_ref(cx, &fpath, f.ty, f.type_ref.as_ref());
            let eng = value_checks(
                cx,
                &ValueSpec {
                    path: fpath.clone(),
                    name: &f.name,
                    offset_bits: f.offset_bits,
                    ty: f.ty,
                    endianness: f.endianness,
                    calibration: &f.calibration,
                    enumeration: &f.enumeration,
                },
            );
            if f.ty.is_text() {
                if f.limits.is_some() {
                    cx.error("FZ017", &fpath, "a string field takes no limits".into());
                }
            } else if matches!(f.ty, DataType::Bytes(_)) {
                if f.limits.is_some() {
                    cx.error("FZ017", &fpath, "a bytes field takes no limits".into());
                }
            } else if f.ty == DataType::Record {
                if f.unit.is_some() || f.limits.is_some() {
                    cx.error(
                        "FZ024",
                        &fpath,
                        "a record member takes no unit or limits — annotate its leaves".into(),
                    );
                }
            } else if needs_unit(&f.calibration, f.limits.is_some(), &f.enumeration)
                && f.unit.is_none()
            {
                cx.warn(
                    "FZ006",
                    &fpath,
                    "calibrated or limited value has no unit".into(),
                );
            }
            if let Some(l) = &f.limits {
                if f.ty != DataType::Record {
                    limits_checks(cx, &fpath, l, &f.enumeration, &f.calibration, eng);
                }
            }
        }
        // Total packet length: header + secondary header + user data + CRC.
        let user_bytes = p.length_bytes.map_or(max_end.div_ceil(8), |l| l as u64);
        let total = 6
            + p.secondary_header.len(d.mission.time_code.as_ref()) as u64
            + user_bytes
            + if p.crc { 2 } else { 0 };
        if total > crate::spp::MAX_PACKET_LEN as u64 {
            cx.error(
                "FZ004",
                &path,
                format!("packet would be {total} octets; the CCSDS maximum is 65542"),
            );
        }
        if total == 6 {
            cx.error(
                "FZ004",
                &path,
                "packet data field would be empty; CCSDS requires at least 1 octet".into(),
            );
        }
        let specs: Vec<MemberSpec<'_>> = p
            .fields
            .iter()
            .map(|f| MemberSpec {
                name: f.name.as_str(),
                offset_bits: f.offset_bits,
                ty: f.ty,
                type_ref: f.type_ref.as_ref(),
                endianness: f.endianness,
                length: f.length.as_ref(),
                terminator: f.terminator,
                if_: f.if_.as_ref(),
                expr: f.expr.as_ref(),
                unit: f.unit.as_deref(),
            })
            .collect();
        length_checks(cx, &path, "field", &specs);
        cond_checks(cx, &path, "field", &specs, p.id.as_ref(), p.length_bytes);
        expr_checks(cx, &path, "field", &specs, p.id.as_ref());
        unit_checks(cx, &path, "field", &specs);
        overlap_checks(
            cx,
            &path,
            "field",
            p.fields.iter().filter(|f| f.expr.is_none()).map(|f| {
                (
                    f.name.as_str(),
                    f.offset_bits,
                    cx.d.member_bits(f.ty, f.type_ref.as_ref()),
                )
            }),
        );
    }
}

fn commands(cx: &mut Ctx<'_>) {
    let d = cx.d;
    let mut names = BTreeMap::new();
    let mut keys: BTreeMap<IdentityKey, &str> = BTreeMap::new();
    for c in &d.commands {
        let path = format!("command[{}]", c.name);
        if names.insert(c.name.as_str(), ()).is_some() {
            cx.error(
                "FZ001",
                &path,
                format!("duplicate command name `{}`", c.name),
            );
        }
        if c.apid == crate::spp::IDLE_APID {
            cx.error(
                "FZ011",
                &path,
                "APID 0x7FF is reserved for idle packets".into(),
            );
        }
        if let Some(id) = &c.id {
            check_id(cx, &path, id, &c.args);
        }
        let key = (
            c.apid,
            c.service,
            c.subservice,
            c.id.as_ref().map(|i| i.value),
        );
        if let Some(other) = keys.insert(key, &c.name) {
            cx.error(
                "FZ002",
                &path,
                format!("APID/service/subservice collides with command `{other}`"),
            );
        }
        match c.secondary_header {
            SecondaryHeader::PusTmV2 => cx.error(
                "FZ012",
                &path,
                "command uses the telemetry secondary header pus_tm_v2".into(),
            ),
            SecondaryHeader::None | SecondaryHeader::Custom
                if c.service.is_some() || c.subservice.is_some() =>
            {
                cx.error(
                    "FZ012",
                    &path,
                    "service/subservice need a PUS secondary header to be identified".into(),
                )
            }
            _ => {}
        }
        if c.service.is_some() != c.subservice.is_some() {
            cx.warn(
                "FZ012",
                &path,
                "set both service and subservice, or neither".into(),
            );
        }
        let mut anames = BTreeMap::new();
        for a in &c.args {
            let apath = format!("{path}.arg[{}]", a.name);
            name_charset(cx, &apath, &a.name);
            if anames.insert(a.name.as_str(), ()).is_some() {
                cx.error(
                    "FZ001",
                    &apath,
                    format!("duplicate argument name `{}`", a.name),
                );
            }
            check_type_ref(cx, &apath, a.ty, a.type_ref.as_ref());
            let eng = value_checks(
                cx,
                &ValueSpec {
                    path: apath.clone(),
                    name: &a.name,
                    offset_bits: a.offset_bits,
                    ty: a.ty,
                    endianness: a.endianness,
                    calibration: &a.calibration,
                    enumeration: &a.enumeration,
                },
            );
            if a.ty == DataType::Record {
                if a.range.is_some() || a.default.is_some() || a.unit.is_some() {
                    cx.error(
                        "FZ024",
                        &apath,
                        "a record argument takes no range, default or unit — annotate its leaves"
                            .into(),
                    );
                }
            } else if a.ty.is_text() || matches!(a.ty, DataType::Bytes(_)) {
                if a.range.is_some() || a.default.is_some() {
                    cx.error(
                        "FZ017",
                        &apath,
                        "a string or bytes argument takes no range or default".into(),
                    );
                }
            } else if a.ty.count().is_some() && a.default.is_some() {
                cx.error("FZ017", &apath, "an array argument takes no default".into());
            }
            if a.ty != DataType::Record
                && needs_unit(&a.calibration, a.range.is_some(), &a.enumeration)
                && a.unit.is_none()
            {
                cx.warn(
                    "FZ006",
                    &apath,
                    "calibrated or ranged argument has no unit".into(),
                );
            }
            if let Some(r) = a.range {
                band_checks(cx, &apath, "range", r, eng);
                if let Some(def) = a.default {
                    if def < r[0] || def > r[1] {
                        cx.error(
                            "FZ008",
                            &apath,
                            format!("default {def} is outside range [{}, {}]", r[0], r[1]),
                        );
                    }
                }
            }
        }
        let specs: Vec<MemberSpec<'_>> = c
            .args
            .iter()
            .map(|a| MemberSpec {
                name: a.name.as_str(),
                offset_bits: a.offset_bits,
                ty: a.ty,
                type_ref: a.type_ref.as_ref(),
                endianness: a.endianness,
                length: a.length.as_ref(),
                terminator: a.terminator,
                if_: a.if_.as_ref(),
                expr: None,
                unit: a.unit.as_deref(),
            })
            .collect();
        length_checks(cx, &path, "arg", &specs);
        // A command declares no fixed length, so a conditional tail is fine.
        cond_checks(cx, &path, "arg", &specs, c.id.as_ref(), None);
        unit_checks(cx, &path, "arg", &specs);
        overlap_checks(
            cx,
            &path,
            "arg",
            c.args.iter().map(|a| {
                (
                    a.name.as_str(),
                    a.offset_bits,
                    cx.d.member_bits(a.ty, a.type_ref.as_ref()),
                )
            }),
        );
    }
}

/// FZ008: a `limits` table's internal consistency — bands ordered,
/// warn inside alarm, and meaningful on an enum.
fn limits_checks(
    cx: &mut Ctx<'_>,
    path: &str,
    l: &crate::model::Limits,
    enumeration: &[EnumEntry],
    calibration: &Option<CalibrationRef>,
    eng: Option<(f64, f64)>,
) {
    if l.warn.is_none() && l.alarm.is_none() {
        cx.warn(
            "FZ008",
            path,
            "limits table sets neither warn nor alarm".into(),
        );
    }
    if let Some(w) = l.warn {
        band_checks(cx, path, "warn", w, eng);
    }
    if let Some(a) = l.alarm {
        band_checks(cx, path, "alarm", a, eng);
    }
    if let (Some([wl, wh]), Some([al, ah])) = (l.warn, l.alarm) {
        if wl < al || wh > ah {
            cx.error(
                "FZ008",
                path,
                format!("warn band [{wl}, {wh}] is not inside alarm band [{al}, {ah}]"),
            );
        }
    }
    if !enumeration.is_empty() && calibration.is_none() {
        cx.warn(
            "FZ008",
            path,
            "limits on an uncalibrated enum compare raw values".into(),
        );
    }
}

/// FZ024: a `Record` member must name a `[[type]]` that exists; every
/// other member type takes no `type` reference.
fn check_type_ref(cx: &mut Ctx<'_>, path: &str, ty: DataType, tref: Option<&TypeRef>) {
    if ty == DataType::Record {
        match tref {
            Some(t) if cx.d.named_type(&t.name).is_some() => {}
            Some(t) => cx.error("FZ024", path, format!("unknown `[[type]]` `{}`", t.name)),
            None => cx.error(
                "FZ024",
                path,
                "a record member needs `type = \"Name\"` naming a `[[type]]`".into(),
            ),
        }
    } else if tref.is_some() {
        cx.error(
            "FZ024",
            path,
            "only a record member takes a `type` reference".into(),
        );
    }
}

/// FZ024/FZ001: `[[type]]` records — unique names, fixed-width members
/// (no `length`/`expr`/`terminator` inside a type), leaf members checked
/// like packet fields, and every record reference resolvable.
fn types(cx: &mut Ctx<'_>) {
    let d = cx.d;
    let mut names = BTreeMap::new();
    for t in &d.types {
        let path = format!("type[{}]", t.name);
        name_charset(cx, &path, &t.name);
        if names.insert(t.name.as_str(), ()).is_some() {
            cx.error(
                "FZ001",
                &path,
                format!("duplicate `[[type]]` name `{}`", t.name),
            );
        }
        if t.fields.is_empty() {
            cx.warn("FZ013", &path, "`[[type]]` has no members".into());
        }
        let mut fnames = BTreeMap::new();
        for f in &t.fields {
            let fpath = format!("{path}.field[{}]", f.name);
            name_charset(cx, &fpath, &f.name);
            if fnames.insert(f.name.as_str(), ()).is_some() {
                cx.error(
                    "FZ001",
                    &fpath,
                    format!("duplicate member name `{}`", f.name),
                );
            }
            // A `[[type]]` member is fixed-width — variable members live
            // on the containing packet/command.
            if f.length.is_some() || f.expr.is_some() || f.terminator.is_some() {
                cx.error(
                    "FZ024",
                    &fpath,
                    "a `[[type]]` member is fixed-width — it takes no `length`, `expr` or `terminator`"
                        .into(),
                );
            }
            check_type_ref(cx, &fpath, f.ty, f.type_ref.as_ref());
            let eng = value_checks(
                cx,
                &ValueSpec {
                    path: fpath.clone(),
                    name: &f.name,
                    offset_bits: f.offset_bits,
                    ty: f.ty,
                    endianness: f.endianness,
                    calibration: &f.calibration,
                    enumeration: &f.enumeration,
                },
            );
            if f.ty == DataType::Record {
                if f.unit.is_some() || f.limits.is_some() {
                    cx.error(
                        "FZ024",
                        &fpath,
                        "a record member takes no unit or limits — annotate its leaves".into(),
                    );
                }
            } else if needs_unit(&f.calibration, f.limits.is_some(), &f.enumeration)
                && f.unit.is_none()
            {
                cx.warn(
                    "FZ006",
                    &fpath,
                    "calibrated or limited value has no unit".into(),
                );
            }
            if let Some(l) = &f.limits {
                if f.ty != DataType::Record {
                    limits_checks(cx, &fpath, l, &f.enumeration, &f.calibration, eng);
                }
            }
        }
        let specs: Vec<MemberSpec<'_>> = t
            .fields
            .iter()
            .map(|f| MemberSpec {
                name: f.name.as_str(),
                offset_bits: f.offset_bits,
                ty: f.ty,
                type_ref: f.type_ref.as_ref(),
                endianness: f.endianness,
                length: f.length.as_ref(),
                terminator: f.terminator,
                if_: f.if_.as_ref(),
                expr: f.expr.as_ref(),
                unit: f.unit.as_deref(),
            })
            .collect();
        cond_checks(cx, &path, "field", &specs, None, None);
        unit_checks(cx, &path, "field", &specs);
        overlap_checks(
            cx,
            &path,
            "field",
            t.fields.iter().map(|f| {
                (
                    f.name.as_str(),
                    f.offset_bits,
                    cx.d.member_bits(f.ty, f.type_ref.as_ref()),
                )
            }),
        );
        // FZ025: gaps between members (and `size_bits` tail padding) are
        // legal wire layout but cannot survive XTCE — aggregate members
        // are sequential and carry no location. Warn so a dictionary
        // headed for export pads with an explicit member instead.
        let mut order: Vec<&Field> = t.fields.iter().collect();
        order.sort_by_key(|f| f.offset_bits);
        let mut cursor = 0u64;
        let mut end = 0u64;
        for f in order {
            if u64::from(f.offset_bits) > cursor {
                cx.warn(
                    "FZ025",
                    &format!("{path}.field[{}]", f.name),
                    format!(
                        "member starts at bit {}, leaving a {}-bit gap — XTCE aggregates are sequential and lose it; pad with an explicit member",
                        f.offset_bits,
                        u64::from(f.offset_bits) - cursor
                    ),
                );
            }
            let e = u64::from(f.offset_bits) + cx.d.member_bits(f.ty, f.type_ref.as_ref());
            cursor = cursor.max(e);
            end = end.max(e);
        }
        if let Some(sb) = t.size_bits {
            if sb > end {
                cx.warn(
                    "FZ025",
                    &path,
                    format!(
                        "`size_bits` {sb} pads {} bit(s) past the last member — XTCE aggregates are sequential and lose it; pad with an explicit member",
                        sb - end
                    ),
                );
            }
        }
    }
    // A `[[type]]` nothing references is dead weight — warn, don't error.
    let mut used = BTreeMap::new();
    for p in &d.packets {
        mark_used(&mut used, &p.fields);
    }
    for c in &d.commands {
        mark_used(&mut used, &c.args);
    }
    for t in &d.types {
        mark_used(&mut used, &t.fields);
    }
    for t in &d.types {
        if !used.contains_key(t.name.as_str()) {
            cx.warn(
                "FZ024",
                &format!("type[{}]", t.name),
                format!("`[[type]]` `{}` is never referenced", t.name),
            );
        }
    }
}

/// Records every `type` reference in `members` as used.
fn mark_used<'a, M: MemberLayout>(used: &mut BTreeMap<&'a str, ()>, members: &'a [M]) {
    for m in members {
        if let Some(t) = m.m_type_ref() {
            used.insert(t.name.as_str(), ());
        }
    }
}

/// Number of findings at `Error` severity.
pub fn error_count(diags: &[Diagnostic]) -> usize {
    diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::from_str;
    use alloc::string::ToString as _;

    fn codes(src: &str) -> Vec<(&'static str, Severity, String)> {
        let d = from_str(src).unwrap();
        lint(&d)
            .into_iter()
            .map(|x| (x.code, x.severity, x.path))
            .collect()
    }

    const HEAD: &str = r#"
[mission]
name = "T"
version = "0.1.0"
time_code = { kind = "CUC", coarse_octets = 4, fine_octets = 2, epoch = "2000-01-01T00:00:00 TAI" }
"#;

    #[test]
    fn clean_dictionary() {
        let src = alloc::format!(
            "{HEAD}
[[packet]]
name = \"A\"
apid = 0x10
secondary_header = \"pus_tm_v2\"
service = 3
subservice = 25
  [[packet.field]]
  name = \"v\"
  offset_bits = 0
  type = \"u16\"
  calibration = {{ kind = \"poly\", coeffs = [0.0, 0.001] }}
  unit = \"V\"
  limits = {{ warn = [6.8, 8.4], alarm = [6.4, 8.6] }}
"
        );
        assert_eq!(codes(&src), []);
    }

    #[test]
    fn conditional_members() {
        let pkt = |fields: &str| {
            alloc::format!(
                "{HEAD}
[[packet]]
name = \"P\"
apid = 0x30
{fields}"
            )
        };
        // Interior + tail conditions on an earlier u8 source: clean.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "mode"
  offset_bits = 0
  type = "u2"
  [[packet.field]]
  name = "sci"
  offset_bits = 8
  type = "u16"
  if = "mode == 2"
  [[packet.field]]
  name = "tail"
  offset_bits = 24
  type = "u8[8]"
  length = "mode"
  if = "mode != 0"
"#));
        assert!(!got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");

        let bad = |fields: &str| codes(&pkt(fields));
        // Source must exist and be an earlier member.
        let got = bad(r#"  [[packet.field]]
  name = "x"
  offset_bits = 0
  type = "u8"
  if = "x == 0"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // …and an integer one.
        let got = bad(r#"  [[packet.field]]
  name = "s"
  offset_bits = 0
  type = "f32"
  [[packet.field]]
  name = "x"
  offset_bits = 32
  type = "u8"
  if = "s == 0"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // …and unconditionally on the wire.
        let got = bad(r#"  [[packet.field]]
  name = "a"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "b"
  offset_bits = 8
  type = "u8"
  if = "a == 1"
  [[packet.field]]
  name = "c"
  offset_bits = 16
  type = "u8"
  if = "b == 1"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // …and end before the gated member on the wire.
        let got = bad(r#"  [[packet.field]]
  name = "x"
  offset_bits = 16
  type = "u8"
  if = "s == 0"
  [[packet.field]]
  name = "s"
  offset_bits = 0
  type = "u8"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // A conditional id member cannot dispatch.
        let got = codes(&alloc::format!(
            "{HEAD}
[[packet]]
name = \"P\"
apid = 0x31
id = {{ field = \"x\", value = 1 }}
  [[packet.field]]
  name = \"s\"
  offset_bits = 0
  type = \"u8\"
  [[packet.field]]
  name = \"x\"
  offset_bits = 8
  type = \"u8\"
  if = \"s == 0\"
"
        ));
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // A conditional last member contradicts a declared packet length.
        let got = codes(&alloc::format!(
            "{HEAD}
[[packet]]
name = \"P\"
apid = 0x32
length_bytes = 3
  [[packet.field]]
  name = \"s\"
  offset_bits = 0
  type = \"u8\"
  [[packet.field]]
  name = \"x\"
  offset_bits = 8
  type = \"u16\"
  if = \"s == 0\"
"
        ));
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // A can-never-hold condition is a warning, not an error.
        let got = bad(r#"  [[packet.field]]
  name = "s"
  offset_bits = 0
  type = "u2"
  [[packet.field]]
  name = "x"
  offset_bits = 8
  type = "u8"
  if = "s == 9"
"#);
        assert!(
            got.iter()
                .any(|(c, sev, _)| *c == "FZ019" && *sev == Severity::Warning),
            "{got:?}"
        );
    }

    #[test]
    fn derived_members() {
        let pkt = |fields: &str| {
            alloc::format!(
                "{HEAD}
[[packet]]
name = \"P\"
apid = 0x40
{fields}"
            )
        };
        // Derived members over earlier integer members — incl. a chain and
        // a derived condition source — are clean.
        let got = codes(&pkt(r#"  [[packet.field]]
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
  expr = "rate * 2 + mode"
  [[packet.field]]
  name = "half"
  type = "i16"
  expr = "(rate - mode) / 2"
  [[packet.field]]
  name = "double"
  type = "u16"
  expr = "volume - rate"
  [[packet.field]]
  name = "tail"
  offset_bits = 24
  type = "u8"
  if = "volume > 0"
"#));
        assert_eq!(got, [], "{got:?}");

        let bad = |fields: &str| codes(&pkt(fields));
        // A float member cannot be derived.
        let got = bad(r#"  [[packet.field]]
  name = "a"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "x"
  type = "f32"
  expr = "a * 2"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ020"), "{got:?}");
        // Operands must be earlier members.
        let got = bad(r#"  [[packet.field]]
  name = "x"
  type = "u16"
  expr = "later * 2"
  [[packet.field]]
  name = "later"
  offset_bits = 0
  type = "u8"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ020"), "{got:?}");
        // …integer members.
        let got = bad(r#"  [[packet.field]]
  name = "s"
  offset_bits = 0
  type = "f32"
  [[packet.field]]
  name = "x"
  type = "u16"
  expr = "s * 2"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ020"), "{got:?}");
        // …and within the i64 domain (u64 is excluded).
        let got = bad(r#"  [[packet.field]]
  name = "wide"
  offset_bits = 0
  type = "u64"
  [[packet.field]]
  name = "x"
  type = "u16"
  expr = "wide + 1"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ020"), "{got:?}");
        // The id member cannot be derived.
        let got = codes(&alloc::format!(
            "{HEAD}
[[packet]]
name = \"P\"
apid = 0x41
id = {{ field = \"x\", value = 1 }}
  [[packet.field]]
  name = \"s\"
  offset_bits = 0
  type = \"u8\"
  [[packet.field]]
  name = \"x\"
  type = \"u8\"
  expr = \"s + 1\"
"
        ));
        assert!(got.iter().any(|(c, _, _)| *c == "FZ020"), "{got:?}");
        // A maybe-absent derived member cannot source a condition.
        let got = bad(r#"  [[packet.field]]
  name = "a"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "d"
  type = "u8"
  expr = "a / a"
  [[packet.field]]
  name = "x"
  offset_bits = 8
  type = "u8"
  if = "d == 1"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ019"), "{got:?}");
        // A conditional derived member is legal; its condition still
        // validates (FZ019 covers the source).
        let got = bad(r#"  [[packet.field]]
  name = "a"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "d"
  type = "i16"
  expr = "a - 4"
  if = "a != 0"
"#);
        assert!(
            !got.iter().any(|(c, _, _)| *c == "FZ019" || *c == "FZ020"),
            "{got:?}"
        );
    }

    #[test]
    fn dimensional_warnings() {
        let pkt = |fields: &str| {
            alloc::format!(
                "{HEAD}
[[packet]]
name = \"P\"
apid = 0x50
{fields}"
            )
        };
        // Consistent units and dimensioned derived members: clean.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "rate"
  offset_bits = 0
  type = "u16"
  unit = "Hz"
  [[packet.field]]
  name = "volts"
  offset_bits = 16
  type = "u16"
  unit = "mV"
  [[packet.field]]
  name = "n"
  offset_bits = 32
  type = "u8"
  unit = "B"
  [[packet.field]]
  name = "flux"
  type = "u32"
  expr = "rate * volts"
  unit = "V/s"
  [[packet.field]]
  name = "sum_ok"
  type = "u16"
  expr = "rate + 5"
  unit = "Hz"
  [[packet.field]]
  name = "data"
  offset_bits = 40
  type = "u8[16]"
  length = "n"
"#));
        assert_eq!(got, [], "{got:?}");

        let bad = |fields: &str| codes(&pkt(fields));
        // A unit outside the vocabulary warns.
        let got = bad(r#"  [[packet.field]]
  name = "q"
  offset_bits = 0
  type = "f32"
  unit = "quat"
"#);
        assert!(
            got.iter()
                .any(|(c, sev, _)| *c == "FZ021" && *sev == Severity::Warning),
            "{got:?}"
        );
        // A `length` count with a physical unit warns.
        let got = bad(r#"  [[packet.field]]
  name = "n"
  offset_bits = 0
  type = "u8"
  unit = "s"
  [[packet.field]]
  name = "data"
  offset_bits = 8
  type = "u8[16]"
  length = "n"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ021"), "{got:?}");
        // `+` on mismatched operand dimensions warns.
        let got = bad(r#"  [[packet.field]]
  name = "rate"
  offset_bits = 0
  type = "u16"
  unit = "Hz"
  [[packet.field]]
  name = "volts"
  offset_bits = 16
  type = "u16"
  unit = "V"
  [[packet.field]]
  name = "x"
  type = "u16"
  expr = "rate + volts"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ021"), "{got:?}");
        // A declared unit that disagrees with the expression warns.
        let got = bad(r#"  [[packet.field]]
  name = "rate"
  offset_bits = 0
  type = "u16"
  unit = "Hz"
  [[packet.field]]
  name = "x"
  type = "u16"
  expr = "rate * 2"
  unit = "V"
"#);
        assert!(got.iter().any(|(c, _, _)| *c == "FZ021"), "{got:?}");
    }

    #[test]
    fn id_tells_packets_apart_and_is_checked() {
        let pkt = |name: &str, id: &str, field: &str, ty: &str| {
            alloc::format!(
                "
[[packet]]
name = \"{name}\"
apid = 0x20
id = {id}
  [[packet.field]]
  name = \"{field}\"
  offset_bits = 0
  type = \"{ty}\"
"
            )
        };
        let ok = alloc::format!(
            "{HEAD}{}{}",
            pkt("P1", "{ field = \"pid\", value = 1 }", "pid", "u16"),
            pkt("P2", "{ field = \"pid\", value = 2 }", "pid", "u16"),
        );
        let got = codes(&ok);
        assert!(
            !got.iter().any(|(c, _, _)| *c == "FZ002" || *c == "FZ016"),
            "{got:?}"
        );
        let bad = alloc::format!(
            "{HEAD}{}{}{}{}",
            pkt("A", "{ field = \"pid\", value = 1 }", "pid", "u16"),
            pkt("B", "{ field = \"pid\", value = 1 }", "pid", "u16"),
            pkt("C", "{ field = \"nope\", value = 3 }", "pid", "u16"),
            pkt("D", "{ field = \"pid\", value = 300 }", "pid", "u8"),
        );
        let got = codes(&bad);
        let has = |c: &str, p: &str| got.iter().any(|(code, _, path)| *code == c && path == p);
        assert!(has("FZ002", "packet[B]"), "{got:?}");
        assert!(has("FZ016", "packet[C]"), "{got:?}");
        assert!(has("FZ016", "packet[D]"), "{got:?}");
        let float = alloc::format!(
            "{HEAD}{}",
            pkt("E", "{ field = \"pid\", value = 1 }", "pid", "f32")
        );
        assert!(codes(&float).iter().any(|(c, _, _)| *c == "FZ016"));
    }

    #[test]
    fn finds_problems() {
        let src = alloc::format!(
            "{HEAD}
[[calibration]]
name = \"unused\"
kind = \"poly\"
coeffs = [1.0]

[[packet]]
name = \"A\"
apid = 0x10
length_bytes = 2
  [[packet.field]]
  name = \"a\"
  offset_bits = 0
  type = \"u16\"
  calibration = {{ kind = \"poly\", coeffs = [0.0, 0.0, -1.0, 0.0001] }}
  limits = {{ warn = [5.0, 1.0] }}
  [[packet.field]]
  name = \"b\"
  offset_bits = 8
  type = \"u12\"
  endianness = \"little\"
  [[packet.field]]
  name = \"c\"
  offset_bits = 16
  type = \"u2\"
  enum = {{ 0 = \"X\", 4 = \"Y\" }}
  calibration = \"missing\"

[[packet]]
name = \"B\"
apid = 0x10
  [[packet.field]]
  name = \"x\"
  offset_bits = 0
  type = \"u8\"
"
        );
        let got = codes(&src);
        let has = |c: &str, p: &str| got.iter().any(|(code, _, path)| *code == c && path == p);
        assert!(has("FZ002", "packet[B]"), "{got:?}");
        assert!(has("FZ003", "packet[A].field[b]"), "{got:?}");
        assert!(has("FZ004", "packet[A].field[b]"), "{got:?}");
        assert!(has("FZ004", "packet[A].field[c]"), "{got:?}");
        assert!(has("FZ005", "packet[A].field[b]"), "{got:?}");
        assert!(has("FZ006", "packet[A].field[a]"), "{got:?}");
        assert!(has("FZ007", "packet[A].field[a]"), "{got:?}");
        assert!(has("FZ008", "packet[A].field[a]"), "{got:?}");
        assert!(has("FZ009", "packet[A].field[c]"), "{got:?}");
        assert!(has("FZ010", "packet[A].field[c]"), "{got:?}");
        assert!(has("FZ015", "calibration[unused]"), "{got:?}");
        // Errors sort before warnings.
        let first_warn = got.iter().position(|x| x.1 == Severity::Warning).unwrap();
        assert!(got[first_warn..].iter().all(|x| x.1 == Severity::Warning));
    }

    #[test]
    fn signature_findings() {
        let src = alloc::format!(
            "{HEAD}
[[packet]]
name = \"A\"
apid = 0x10
  [[packet.field]]
  name = \"v\"
  offset_bits = 0
  type = \"u8\"
"
        );
        let mut d = from_str(&src).unwrap();
        crate::sig::sign_dictionary(&mut d, &[9u8; 32]);
        // a valid signature is silent
        assert_eq!(lint(&d), []);
        // any semantic edit after signing is an FZ022 error
        d.packets[0].fields[0].offset_bits = 8;
        let got: Vec<(&'static str, Severity, String)> = lint(&d)
            .into_iter()
            .map(|x| (x.code, x.severity, x.path))
            .collect();
        assert_eq!(got, [("FZ022", Severity::Error, "signature".to_string())]);
    }

    #[test]
    fn terminator_members() {
        let pkt = |fields: &str| {
            alloc::format!(
                "{HEAD}
[[packet]]
name = \"P\"
apid = 0x50
{fields}"
            )
        };
        // Terminated string and byte block on octet boundaries: clean.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "s"
  offset_bits = 0
  type = "string[16]"
  terminator = 0
  [[packet.field]]
  name = "b"
  offset_bits = 128
  type = "bytes[32]"
  terminator = 255
"#));
        assert_eq!(got, [], "{got:?}");
        // `terminator` is one length rule: it excludes `length`.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "n"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "s"
  offset_bits = 8
  type = "string[16]"
  terminator = 0
  length = "n"
"#));
        assert!(
            got.iter()
                .any(|(c, _, p)| *c == "FZ018" && p.ends_with("[s]")),
            "{got:?}"
        );
        // …and applies only to `string[N]`/`bytes[N]`.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "s"
  offset_bits = 0
  type = "u8"
  terminator = 0
"#));
        assert!(got.iter().any(|(c, _, _)| *c == "FZ018"), "{got:?}");
        // …and starts on an octet boundary.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "s"
  offset_bits = 4
  type = "string[16]"
  terminator = 0
"#));
        assert!(got.iter().any(|(c, _, _)| *c == "FZ018"), "{got:?}");
    }

    #[test]
    fn name_charset() {
        // `.`, `[` and `]` are reserved for decoded keys (FZ023).
        for bad in ["a.b", "a[2]", "a]"] {
            let src = alloc::format!(
                "{HEAD}
[[packet]]
name = \"P\"
apid = 0x51
  [[packet.field]]
  name = \"{bad}\"
  offset_bits = 0
  type = \"u8\"
"
            );
            let err = from_str(&src).map(|_| ()).unwrap_err();
            assert!(
                err.message.contains("not allowed in member names"),
                "{bad}: {err}"
            );
        }
        // The lint path reports the same shape for programmatically built
        // dictionaries (e.g. an importer that forgot to sanitize).
        let src = alloc::format!(
            "{HEAD}
[[packet]]
name = \"P\"
apid = 0x51
  [[packet.field]]
  name = \"ok\"
  offset_bits = 0
  type = \"u8\"
"
        );
        let mut d = from_str(&src).unwrap();
        d.packets[0].fields[0].name = "a.b".to_string();
        let got = lint(&d);
        assert!(
            got.iter()
                .any(|x| x.code == "FZ023" && x.severity == Severity::Error),
            "{got:?}"
        );
    }

    #[test]
    fn wide_length_members() {
        let pkt = |fields: &str| {
            alloc::format!(
                "{HEAD}
[[packet]]
name = \"P\"
apid = 0x50
{fields}"
            )
        };
        // `length` counts elements on `scalar[N]` of any width.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "n"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "volts"
  offset_bits = 8
  type = "u16[8]"
  length = "n"
  [[packet.field]]
  name = "quat"
  offset_bits = 136
  type = "f32[4]"
  length = "packet"
"#));
        assert_eq!(got, [], "{got:?}");
        // A sub-octet element array is a capped sequence too.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "n"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "code"
  offset_bits = 8
  type = "u12[4]"
  length = "n"
"#));
        assert_eq!(got, [], "{got:?}");
        // Scalars still cannot carry `length`.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "n"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "x"
  offset_bits = 8
  type = "u16"
  length = "n"
"#));
        assert!(
            got.iter()
                .any(|(c, _, p)| *c == "FZ018" && p.ends_with("[x]")),
            "{got:?}"
        );
        // …and a `length` member still starts on an octet boundary.
        let got = codes(&pkt(r#"  [[packet.field]]
  name = "n"
  offset_bits = 0
  type = "u4"
  [[packet.field]]
  name = "v"
  offset_bits = 4
  type = "u16[8]"
  length = "n"
"#));
        assert!(
            got.iter()
                .any(|(c, _, p)| *c == "FZ018" && p.ends_with("[v]")),
            "{got:?}"
        );
    }

    #[test]
    fn type_member_gaps_warn_for_xtce() {
        // A gap inside `[[type]]` is legal wire layout but cannot be
        // expressed in an XTCE aggregate — warn (not error).
        let case = |type_block: &str| {
            alloc::format!(
                "{HEAD}
{type_block}

[[packet]]
name = \"P\"
apid = 0x60
secondary_header = \"none\"
  [[packet.field]]
  name = \"s\"
  offset_bits = 0
  type = \"S\"
"
            )
        };
        let got = codes(&case(
            r#"[[type]]
name = "S"
  [[type.field]]
  name = "mode"
  offset_bits = 0
  type = "u2"
  [[type.field]]
  name = "v"
  offset_bits = 8
  type = "u16"
"#,
        ));
        assert_eq!(
            got,
            [(
                "FZ025",
                Severity::Warning,
                "type[S].field[v]".to_string()
            )],
            "{got:?}"
        );
        // An explicit pad member is the fix — no finding.
        let got = codes(&case(
            r#"[[type]]
name = "S"
  [[type.field]]
  name = "mode"
  offset_bits = 0
  type = "u2"
  [[type.field]]
  name = "pad"
  offset_bits = 2
  type = "u6"
  [[type.field]]
  name = "v"
  offset_bits = 8
  type = "u16"
"#,
        ));
        assert_eq!(got, [], "{got:?}");
        // Declared tail padding warns the same way.
        let got = codes(&case(
            r#"[[type]]
name = "S"
size_bits = 32
  [[type.field]]
  name = "v"
  offset_bits = 0
  type = "u16"
"#,
        ));
        assert!(
            got.iter()
                .any(|(c, _, p)| *c == "FZ025" && *p == "type[S]"),
            "{got:?}"
        );
    }
}
