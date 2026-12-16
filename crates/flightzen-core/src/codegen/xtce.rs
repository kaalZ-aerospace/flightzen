//! XTCE export. See the [module docs](super).
//!
//! [`generate`] emits XTCE 1.2 (`gen --target xtce`); [`generate_v13`] emits
//! XTCE 1.3 (`gen --target xtce13`). The 1.3 document differs only where the
//! schema changed: the namespace, `TerminationChar` as an element rather than
//! a `terminationChar` attribute, and native dynamic sizes — a member-sourced
//! variable member that is last on the wire becomes a `DynamicValue` array
//! bound or a `Variable` string encoding instead of a fixed cap plus the
//! `FlightZen:length` ancillary. Interior variable members and
//! `length = "packet"` have no XTCE equivalent and stay at their fixed cap
//! either way.
//!
//! Layout: an abstract `CCSDSPacket` container holds the primary header;
//! `PusTmHeader` (PUS-C TM, with the mission's onboard time code) extends it
//! for `pus_tm_v2` packets. Each packet is a container restricted by APID
//! (and service, subservice and `id` when set), with entries placed by
//! `previousEntry` offsets, so the layout does not depend on how a reader
//! interprets `containerStart`. Commands extend an abstract `CCSDSCommand`
//! (or `PusTcCommand`) with the APID and PUS ids as argument assignments.
//!
//! XTCE names may not contain `.`, `/`, `:`, `[`, `]` or spaces; such
//! characters become `_`. Parameter names shared by several packets get the
//! packet name as a prefix. Argument names are scoped to their command and
//! kept as written; their types get the command name as a prefix when shared.

use super::{defs, num, type_order, Def, Item};
use crate::model::*;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;

fn esc(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\n' => o.push_str("&#10;"),
            c if (c as u32) < 0x20 && c != '\t' => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

/// A valid XTCE name.
fn xname(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| {
            if matches!(c, '.' | '/' | ':' | '[' | ']' | ' ') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    if n.is_empty() {
        "_".into()
    } else {
        n
    }
}

struct Header {
    name: &'static str,
    bits: u8,
}

const PRIMARY: &[Header] = &[
    Header {
        name: "ccsds_version",
        bits: 3,
    },
    Header {
        name: "ccsds_type",
        bits: 1,
    },
    Header {
        name: "ccsds_sec_hdr_flag",
        bits: 1,
    },
    Header {
        name: "ccsds_apid",
        bits: 11,
    },
    Header {
        name: "ccsds_seq_flags",
        bits: 2,
    },
    Header {
        name: "ccsds_seq_count",
        bits: 14,
    },
    Header {
        name: "ccsds_length",
        bits: 16,
    },
];

fn pus_tm(tc: Option<&TimeCode>) -> Vec<(String, u8)> {
    let mut v: Vec<(String, u8)> = [
        ("pus_version_time_status", 8u8),
        ("pus_service", 8),
        ("pus_subservice", 8),
        ("pus_msg_counter", 16),
        ("pus_destination", 16),
    ]
    .iter()
    .map(|(n, b)| (n.to_string(), *b))
    .collect();
    match tc {
        Some(TimeCode::Cuc {
            coarse_octets,
            fine_octets,
            ..
        }) => {
            v.push(("obt_coarse".into(), coarse_octets * 8));
            if *fine_octets > 0 {
                v.push(("obt_fine".into(), fine_octets * 8));
            }
        }
        Some(TimeCode::Cds {
            day_octets,
            submillis_octets,
            ..
        }) => {
            v.push(("obt_day".into(), day_octets * 8));
            v.push(("obt_ms_of_day".into(), 32));
            if *submillis_octets > 0 {
                v.push(("obt_submillis".into(), submillis_octets * 8));
            }
        }
        None => {}
    }
    v
}

const PUS_TC: &[Header] = &[
    Header {
        name: "pus_ack_version",
        bits: 8,
    },
    Header {
        name: "pus_service",
        bits: 8,
    },
    Header {
        name: "pus_subservice",
        bits: 8,
    },
    Header {
        name: "pus_source_id",
        bits: 16,
    },
];

/// `FlightZen:enum` ancillary payload: `raw\t"label"` lines, with `\\`,
/// `\"`, `\n`, `\r` and `\t` escaped — XTCE 1.2 cannot attach an
/// `EnumerationList` to a calibrated or float type, so labels ride as
/// ancillary data instead. The label is quoted so a line can never begin or
/// end in whitespace: element text trimming must not eat the delimiters.
/// Ancillary data preserving dictionary semantics XTCE cannot express on a
/// fixed-cap entry: the original member name and its runtime length source.
fn item_ancillary(xtce_name: &str, it: &Item<'_>, cap: Option<u16>, v13: bool) -> Option<String> {
    let mut s = String::new();
    if xtce_name != it.name {
        let _ = write!(
            s,
            "<xtce:AncillaryData name=\"FlightZen:name\">{}</xtce:AncillaryData>",
            esc(it.name)
        );
    }
    match it.length {
        Some(LenSource::Member(n)) => {
            let _ = write!(
                s,
                "<xtce:AncillaryData name=\"FlightZen:length\">{}</xtce:AncillaryData>",
                esc(n)
            );
        }
        Some(LenSource::RestOfPacket) => {
            s.push_str("<xtce:AncillaryData name=\"FlightZen:length\">packet</xtce:AncillaryData>");
        }
        None => {}
    }
    if let Some(c) = it.cond {
        let _ = write!(
            s,
            "<xtce:AncillaryData name=\"FlightZen:if\">{}</xtce:AncillaryData>",
            esc(&c.to_string())
        );
    }
    // XTCE has no derived-parameter concept — the expression rides as
    // ancillary data on the parameter, and the container carries no entry.
    if let Some(e) = it.expr {
        let _ = write!(
            s,
            "<xtce:AncillaryData name=\"FlightZen:expr\">{}</xtce:AncillaryData>",
            esc(&e.to_string())
        );
    }
    // A native `DynamicValue` array bound carries no maximum, so the cap
    // needs its own ancillary for the round-trip back to `u8[N]`-style types.
    if let Some(c) = cap {
        let _ = write!(
            s,
            "<xtce:AncillaryData name=\"FlightZen:cap\">{c}</xtce:AncillaryData>"
        );
    }
    // XTCE 1.2 BinaryDataEncoding has no terminator attribute; the octet
    // rides as ancillary there. Strings carry it natively in both schema
    // versions, and Binary does in 1.3.
    if !v13 && matches!(it.ty, DataType::Bytes(_)) {
        if let Some(t) = it.terminator {
            let _ = write!(
                s,
                "<xtce:AncillaryData name=\"FlightZen:terminator\">{t:02X}</xtce:AncillaryData>"
            );
        }
    }
    (!s.is_empty()).then(|| format!("<xtce:AncillaryDataSet>{s}</xtce:AncillaryDataSet>"))
}

fn enum_ancillary(enumeration: &[EnumEntry]) -> String {
    let mut s = String::from("<xtce:AncillaryDataSet><xtce:AncillaryData name=\"FlightZen:enum\">");
    for e in enumeration {
        let label = e
            .label
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t");
        let _ = writeln!(s, "{}\t\"{}\"", e.raw, esc(&label));
    }
    s.push_str("</xtce:AncillaryData></xtce:AncillaryDataSet>");
    s
}

/// The data-type body (encoding, calibrator, units) shared by parameter and
/// argument types. Returns (XTCE kind, inner XML, extra attributes).
fn type_xml(
    it: &Item<'_>,
    ty: DataType,
    v13: bool,
    dyn_ref: Option<&str>,
) -> (&'static str, String, String) {
    let mut inner = String::new();
    // AncillaryDataSet must precede UnitSet and the encoding in the schema.
    if !it.enumeration.is_empty() && (it.calibration.is_some() || ty.is_float()) {
        inner.push_str(&enum_ancillary(it.enumeration));
    }
    if let Some(u) = it.unit {
        let _ = write!(
            inner,
            "<xtce:UnitSet><xtce:Unit>{}</xtce:Unit></xtce:UnitSet>",
            esc(u)
        );
    }
    // Emit byteOrder even when the XTCE default would match: importers that
    // assume little-endian otherwise drift on `big` dictionaries, and for
    // fields <= 8 bits it still records the declared endianness.
    let order = match it.endianness {
        Endianness::Little => " byteOrder=\"leastSignificantByteFirst\"",
        Endianness::Big => " byteOrder=\"mostSignificantByteFirst\"",
    };
    let cal = it.calibration.map(|c| match c {
        Calibration::Poly { coeffs } => {
            let terms: String = coeffs
                .iter()
                .enumerate()
                .filter(|(_, k)| **k != 0.0)
                .map(|(e, k)| format!("<xtce:Term coefficient=\"{}\" exponent=\"{e}\"/>", num(*k)))
                .collect();
            let terms = if terms.is_empty() {
                "<xtce:Term coefficient=\"0.0\" exponent=\"0\"/>".into()
            } else {
                terms
            };
            format!("<xtce:DefaultCalibrator><xtce:PolynomialCalibrator>{terms}</xtce:PolynomialCalibrator></xtce:DefaultCalibrator>")
        }
        Calibration::Table { points } => {
            let pts: String = points
                .iter()
                .map(|[r, c]| format!("<xtce:SplinePoint raw=\"{}\" calibrated=\"{}\"/>", num(*r), num(*c)))
                .collect();
            format!("<xtce:DefaultCalibrator><xtce:SplineCalibrator order=\"1\">{pts}</xtce:SplineCalibrator></xtce:DefaultCalibrator>")
        }
    });
    let bits = ty.bits();
    let term_xml = |inner_is_v13: bool| {
        if inner_is_v13 {
            it.terminator
                .map(|t| format!("<xtce:TerminationChar>{t:02X}</xtce:TerminationChar>"))
                .unwrap_or_default()
        } else {
            String::new()
        }
    };
    if let DataType::Text(_) = ty {
        // 1.3 drops the `terminationChar` attribute for the element form and
        // adds `Variable`: a buffer whose size (in bits) a DynamicValue gives.
        // Our count source is octets, so slope = 8. `maxSizeInBits` is the cap.
        let enc = match (v13, dyn_ref) {
            (true, Some(r)) => format!(
                "<xtce:Variable maxSizeInBits=\"{bits}\"><xtce:DynamicValue>{r}<xtce:LinearAdjustment slope=\"8\"/></xtce:DynamicValue>{}</xtce:Variable>",
                term_xml(true)
            ),
            (true, None) => format!(
                "<xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>{bits}</xtce:FixedValue></xtce:Fixed>{}</xtce:SizeInBits>",
                term_xml(true)
            ),
            (false, _) => format!(
                "<xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>{bits}</xtce:FixedValue></xtce:Fixed></xtce:SizeInBits>"
            ),
        };
        let term = it
            .terminator
            .filter(|_| !v13)
            .map(|t| format!(" terminationChar=\"{t:02X}\""))
            .unwrap_or_default();
        let _ = write!(
            inner,
            "<xtce:StringDataEncoding encoding=\"UTF-8\"{term}>{enc}</xtce:StringDataEncoding>"
        );
        return ("String", inner, String::new());
    }
    if let DataType::Bytes(_) = ty {
        // BinaryDataEncoding: fixed bits, or (1.3) a Variable buffer whose
        // octet count a DynamicValue gives. The terminator is an element in
        // 1.3; for 1.2 it rides as `FlightZen:terminator` ancillary data.
        let enc = match (v13, dyn_ref) {
            (true, Some(r)) => format!(
                "<xtce:Variable maxSizeInBits=\"{bits}\"><xtce:DynamicValue>{r}<xtce:LinearAdjustment slope=\"8\"/></xtce:DynamicValue>{}</xtce:Variable>",
                term_xml(true)
            ),
            (true, None) => format!(
                "<xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>{bits}</xtce:FixedValue></xtce:Fixed>{}</xtce:SizeInBits>",
                term_xml(true)
            ),
            (false, _) => format!(
                "<xtce:SizeInBits><xtce:Fixed><xtce:FixedValue>{bits}</xtce:FixedValue></xtce:Fixed></xtce:SizeInBits>"
            ),
        };
        let _ = write!(
            inner,
            "<xtce:BinaryDataEncoding>{enc}</xtce:BinaryDataEncoding>"
        );
        return ("Binary", inner, String::new());
    }
    let int_enc = |signed: bool, cal: &str| {
        format!(
            "<xtce:IntegerDataEncoding sizeInBits=\"{bits}\" encoding=\"{}\"{order}>{cal}</xtce:IntegerDataEncoding>",
            if signed { "twosComplement" } else { "unsigned" }
        )
    };
    let signed = matches!(ty, DataType::Int(_));
    match ty {
        DataType::F32 | DataType::F64 => {
            let _ = write!(
                inner,
                "<xtce:FloatDataEncoding sizeInBits=\"{bits}\"{order}>{}</xtce:FloatDataEncoding>",
                cal.unwrap_or_default()
            );
            (
                "Float",
                inner,
                format!(" sizeInBits=\"{}\"", if bits == 32 { 32 } else { 64 }),
            )
        }
        _ if !it.enumeration.is_empty() && cal.is_none() => {
            inner.push_str(&int_enc(signed, ""));
            inner.push_str("<xtce:EnumerationList>");
            for e in it.enumeration {
                let _ = write!(
                    inner,
                    "<xtce:Enumeration value=\"{}\" label=\"{}\"/>",
                    e.raw,
                    esc(&e.label)
                );
            }
            inner.push_str("</xtce:EnumerationList>");
            ("Enumerated", inner, String::new())
        }
        _ => match cal {
            Some(c) => {
                inner.push_str(&int_enc(signed, &c));
                ("Float", inner, " sizeInBits=\"64\"".into())
            }
            None => {
                inner.push_str(&int_enc(signed, ""));
                (
                    "Integer",
                    inner,
                    format!(
                        " signed=\"{signed}\" sizeInBits=\"{}\"",
                        bits.max(8).next_power_of_two().min(64)
                    ),
                )
            }
        },
    }
}

/// The `<xtce:*Type>` element(s) for one item — two for an array (the scalar
/// element type `{n}_E`, which carries calibrators/alarms/units per element,
/// then the `{n}_T` array type referencing it), one otherwise. `k` is
/// `Parameter` or `Argument`; `extra` is alarm/valid-range XML appended to
/// the value-carrying type.
fn type_elems(
    n: &str,
    it: &Item<'_>,
    k: &str,
    extra: &str,
    v13: bool,
    dyn_ref: Option<&str>,
) -> (String, String) {
    let mut o = String::new();
    match it.ty {
        DataType::Record => {
            let tref = it.type_ref.expect("Record item without type_ref");
            let agg = agg_name(&tref.name);
            // A single fixed record needs no array wrapper: the Parameter's
            // typeRef names the aggregate directly.
            if tref.count <= 1 && it.length.is_none() {
                return (String::new(), agg);
            }
            // `Vec3[4]` / variable `Vec3`: an ArrayType whose element is the
            // shared aggregate (XTCE aggregates cannot be array members).
            let end = match dyn_ref {
                Some(r) => format!(
                    "<xtce:DynamicValue>{r}<xtce:LinearAdjustment intercept=\"-1\"/></xtce:DynamicValue>"
                ),
                None => format!("<xtce:FixedValue>{}</xtce:FixedValue>", tref.count - 1),
            };
            let _ = writeln!(
                o,
                "      <xtce:Array{k}Type name=\"{n}_T\" numberOfDimensions=\"1\" arrayTypeRef=\"{agg}\"><xtce:DimensionList><xtce:Dimension><xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex><xtce:EndingIndex>{end}</xtce:EndingIndex></xtce:Dimension></xtce:DimensionList></xtce:Array{k}Type>"
            );
            (o, format!("{n}_T"))
        }
        DataType::Array(elem, cnt) => {
            let eit = Item {
                name: it.name,
                offset_bits: it.offset_bits,
                ty: elem.dtype(),
                type_ref: None,
                endianness: it.endianness,
                length: None,
                terminator: None,
                cond: None,
                expr: None,
                tail: false,
                calibration: it.calibration,
                calibration_name: it.calibration_name,
                unit: it.unit,
                enumeration: it.enumeration,
                limits: it.limits,
                range: it.range,
                default: it.default,
                description: it.description,
                span_bits: elem.dtype().bits() as u64,
                seq_unit_bits: elem.dtype().seq_unit_bits(),
                cap_units: None,
            };
            let (ek, ei, ea) = type_xml(&eit, elem.dtype(), v13, None);
            let _ = writeln!(
                o,
                "      <xtce:{ek}{k}Type name=\"{n}_E\"{ea}>{ei}{extra}</xtce:{ek}{k}Type>"
            );
            // A dynamic ending index is a count, so intercept -1: the last
            // element index is count - 1. `FlightZen:cap` on the item carries
            // the maximum XTCE cannot express here.
            let end = match dyn_ref {
                Some(r) => format!(
                    "<xtce:DynamicValue>{r}<xtce:LinearAdjustment intercept=\"-1\"/></xtce:DynamicValue>"
                ),
                None => format!("<xtce:FixedValue>{}</xtce:FixedValue>", cnt - 1),
            };
            let _ = writeln!(
                o,
                "      <xtce:Array{k}Type name=\"{n}_T\" numberOfDimensions=\"1\" arrayTypeRef=\"{n}_E\"><xtce:DimensionList><xtce:Dimension><xtce:StartingIndex><xtce:FixedValue>0</xtce:FixedValue></xtce:StartingIndex><xtce:EndingIndex>{end}</xtce:EndingIndex></xtce:Dimension></xtce:DimensionList></xtce:Array{k}Type>"
            );
            (o, format!("{n}_T"))
        }
        _ => {
            let (kind, inner, attrs) = type_xml(it, it.ty, v13, dyn_ref);
            let _ = writeln!(
                o,
                "      <xtce:{kind}{k}Type name=\"{n}_T\"{attrs}>{inner}{extra}</xtce:{kind}{k}Type>"
            );
            (o, format!("{n}_T"))
        }
    }
}

/// XTCE name of the aggregate type element for a `[[type]]` — `fz_` keeps
/// it clear of member-derived type names.
fn agg_name(name: &str) -> String {
    format!("fz_Agg_{}", xname(name))
}

/// An `Item` view of a `[[type]]` leaf `Field` for `type_xml` /
/// `type_elems`: the leaf's own annotations (cal/unit/enum/limits) ride
/// the named type so the aggregate's `Member typeRef` stays bare.
fn leaf_item<'d>(d: &'d Dictionary, f: &'d Field) -> Item<'d> {
    let en = f.endianness.unwrap_or(d.mission.endianness);
    Item {
        name: "",
        offset_bits: 0,
        ty: f.ty,
        type_ref: f.type_ref.as_ref(),
        endianness: en,
        length: None,
        terminator: None,
        cond: None,
        expr: None,
        tail: false,
        calibration: f.calibration.as_ref().and_then(|c| d.resolve(c)),
        calibration_name: None,
        unit: f.unit.as_deref(),
        enumeration: &f.enumeration,
        limits: f.limits,
        range: None,
        default: None,
        description: None,
        span_bits: d.member_bits(f.ty, f.type_ref.as_ref()),
        seq_unit_bits: d.member_seq_unit_bits(f.ty, f.type_ref.as_ref()),
        cap_units: None,
    }
}

/// The `*Type` elements `[[type]]` records need in one type set: named leaf
/// types first (each aggregate `Member` `typeRef`s one), then the
/// aggregates themselves in dependency order. Only types reachable from
/// `defs_`'s record items — plus the record types those types nest — are
/// emitted, so an unused `[[type]]` stays out of the document.
fn record_type_set(d: &Dictionary, defs_: &[&Def<'_>], arg: bool, v13: bool) -> String {
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = defs_
        .iter()
        .flat_map(|p| p.items.iter())
        .filter(|it| it.ty == DataType::Record)
        .filter_map(|it| it.type_ref.map(|t| t.name.clone()))
        .collect();
    while let Some(n) = stack.pop() {
        if !used.insert(n.clone()) {
            continue;
        }
        if let Some(t) = d.named_type(&n) {
            for f in &t.fields {
                if f.ty == DataType::Record {
                    if let Some(r) = &f.type_ref {
                        stack.push(r.name.clone());
                    }
                }
            }
        }
    }
    if used.is_empty() {
        return String::new();
    }
    // Leaf wire types keyed by everything `type_xml` emits — type,
    // endianness and the cal/unit/enum/limits annotations a `[[type]]`
    // leaf may carry — so two `f32` leaves with different units get
    // different types.
    let mut leaves: BTreeMap<String, &Field> = BTreeMap::new();
    for name in &used {
        if let Some(t) = d.named_type(name) {
            for f in &t.fields {
                if f.ty == DataType::Record {
                    continue;
                }
                let en = f.endianness.unwrap_or(d.mission.endianness);
                leaves
                    .entry(format!(
                        "{}|{en:?}|{:?}|{:?}|{:?}|{:?}",
                        f.ty, f.calibration, f.unit, f.enumeration, f.limits
                    ))
                    .or_insert(f);
            }
        }
    }
    let leaf_names: BTreeMap<String, String> = leaves
        .keys()
        .enumerate()
        .map(|(i, k)| (k.clone(), format!("fz_L{i}")))
        .collect();
    let k = if arg { "Argument" } else { "Parameter" };
    let mut o = String::new();
    for (key, f) in &leaves {
        let ln = &leaf_names[key];
        let extra = f.limits.as_ref().map(alarm_xml).unwrap_or_default();
        o.push_str(&type_elems(ln, &leaf_item(d, f), k, &extra, v13, None).0);
    }
    for t in type_order(d) {
        if !used.contains(&t.name) {
            continue;
        }
        let desc = t
            .description
            .as_ref()
            .map(|s| format!(" shortDescription=\"{}\"", esc(s)))
            .unwrap_or_default();
        let _ = writeln!(
            o,
            "      <xtce:Aggregate{k}Type name=\"{}\"{desc}>",
            esc(&agg_name(&t.name))
        );
        o.push_str("        <xtce:MemberList>\n");
        for f in &t.fields {
            let tref = if f.ty == DataType::Record {
                f.type_ref.as_ref().map(|r| agg_name(&r.name))
            } else {
                let en = f.endianness.unwrap_or(d.mission.endianness);
                leaf_names
                    .get(&format!(
                        "{}|{en:?}|{:?}|{:?}|{:?}|{:?}",
                        f.ty, f.calibration, f.unit, f.enumeration, f.limits
                    ))
                    .map(|l| format!("{l}_T"))
            };
            let Some(r) = tref else { continue };
            let anc = f
                .if_
                .as_ref()
                .map(|c| {
                    format!(
                        "<xtce:AncillaryDataSet><xtce:AncillaryData name=\"FlightZen:if\">{}</xtce:AncillaryData></xtce:AncillaryDataSet>",
                        esc(&c.to_string())
                    )
                })
                .unwrap_or_default();
            let _ = writeln!(
                o,
                "          <xtce:Member name=\"{}\" typeRef=\"{r}\">{anc}</xtce:Member>",
                esc(&xname(&f.name))
            );
        }
        o.push_str("        </xtce:MemberList>\n      </xtce:Aggregate");
        o.push_str(&format!("{k}Type>\n"));
    }
    o
}

/// Whether the item needs an `Array*RefEntry` rather than a plain
/// `*RefEntry`: any `scalar[N]` array, plus record arrays (`Vec3[4]`,
/// variable `Vec3`). A single fixed record is scalar-shaped on the wire.
fn array_entry(it: &Item<'_>) -> bool {
    it.ty.count().is_some()
        || (it.ty == DataType::Record
            && it
                .type_ref
                .is_some_and(|t| t.count > 1 || it.length.is_some()))
}

/// The `*TypeRef` name an item's Parameter/Argument should carry: the
/// aggregate for a bare record, `{n}_T` for everything else.
fn type_ref_name(n: &str, it: &Item<'_>) -> String {
    match it.ty {
        DataType::Record if it.type_ref.is_some_and(|t| t.count <= 1) && it.length.is_none() => {
            agg_name(&it.type_ref.unwrap().name)
        }
        _ => format!("{n}_T"),
    }
}

fn alarm_xml(l: &Limits) -> String {
    let mut s = String::from("<xtce:DefaultAlarm><xtce:StaticAlarmRanges>");
    if let Some([a, b]) = l.warn {
        let _ = write!(
            s,
            "<xtce:WarningRange minInclusive=\"{}\" maxInclusive=\"{}\"/>",
            num(a),
            num(b)
        );
    }
    if let Some([a, b]) = l.alarm {
        let _ = write!(
            s,
            "<xtce:CriticalRange minInclusive=\"{}\" maxInclusive=\"{}\"/>",
            num(a),
            num(b)
        );
    }
    s.push_str("</xtce:StaticAlarmRanges></xtce:DefaultAlarm>");
    s
}

fn int_type(name: &str, bits: u8, arg: bool) -> String {
    let k = if arg { "Argument" } else { "Parameter" };
    format!(
        "      <xtce:Integer{k}Type name=\"{name}\" signed=\"false\"><xtce:IntegerDataEncoding sizeInBits=\"{bits}\"/></xtce:Integer{k}Type>\n"
    )
}

/// Unique XTCE names for every item, keyed by (definition index, item index).
fn item_names(ds: &[Def<'_>], reserved: &BTreeSet<String>) -> BTreeMap<(usize, usize), String> {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for d in ds {
        for it in &d.items {
            *count.entry(xname(it.name)).or_default() += 1;
        }
    }
    let mut taken = reserved.clone();
    let mut out = BTreeMap::new();
    for (di, d) in ds.iter().enumerate() {
        for (ii, it) in d.items.iter().enumerate() {
            let base = xname(it.name);
            let mut n = if count[&base] > 1 || reserved.contains(&base) {
                format!("{}_{base}", xname(d.name))
            } else {
                base
            };
            let stem = n.clone();
            let mut k = 2;
            while taken.contains(&n) {
                n = format!("{stem}_{k}");
                k += 1;
            }
            taken.insert(n.clone());
            out.insert((di, ii), n);
        }
    }
    out
}

/// The XTCE 1.2 document for a dictionary (`gen --target xtce`).
pub fn generate(d: &Dictionary) -> String {
    gen(d, false)
}

/// The XTCE 1.3 document for a dictionary (`gen --target xtce13`).
pub fn generate_v13(d: &Dictionary) -> String {
    gen(d, true)
}

/// Index of the member a variable `it` counts — when `it` is the last member
/// on the wire and the only form XTCE's dynamic sizes can express truthfully
/// (an interior variable member still occupies its cap, which `FixedValue`
/// states better than `DynamicValue` would).
fn native_tail(d: &Def<'_>, it: &Item<'_>) -> Option<usize> {
    if !it.tail {
        return None;
    }
    let LenSource::Member(src) = it.length? else {
        return None;
    };
    d.items.iter().position(|x| x.name == src.as_str())
}

/// The `<xtce:*InstanceRef>` element a `DynamicValue` refers to: the count
/// member's emitted name, flagged raw (counts are never calibrated).
fn inst_ref(arg: bool, name: &str) -> String {
    let (el, attr) = if arg {
        ("ArgumentInstanceRef", "argumentRef")
    } else {
        ("ParameterInstanceRef", "parameterRef")
    };
    format!(
        "<xtce:{el} {attr}=\"{}\" useCalibratedValue=\"false\"/>",
        esc(name)
    )
}

/// `<xtce:IncludeCondition>` for an entry gated by `cond`: a single raw-value
/// `Comparison` on the source member's emitted name. TM entries hold the
/// `parameterRef` form; the TC `Comparison` takes an `ArgumentInstanceRef`
/// child instead. Valid on an entry that is last on the wire only — an
/// interior conditional member keeps its wire span, which no XTCE form
/// states, so interior members carry `FlightZen:if` ancillary only.
fn include_cond(arg: bool, src: &str, cond: &Cond) -> String {
    let op = match cond.op {
        CmpOp::Eq => String::new(),
        op => format!(" comparisonOperator=\"{}\"", esc(op.as_str())),
    };
    if arg {
        format!(
            "<xtce:IncludeCondition><xtce:MatchCriteria><xtce:Comparison{op} value=\"{}\">{}</xtce:Comparison></xtce:MatchCriteria></xtce:IncludeCondition>",
            cond.value,
            inst_ref(true, src)
        )
    } else {
        format!(
            "<xtce:IncludeCondition><xtce:MatchCriteria><xtce:Comparison parameterRef=\"{}\"{op} value=\"{}\" useCalibratedValue=\"false\"/></xtce:MatchCriteria></xtce:IncludeCondition>",
            esc(src),
            cond.value
        )
    }
}

/// The XTCE document for a dictionary.
fn gen(d: &Dictionary, v13: bool) -> String {
    let all = defs(d);
    let tm: Vec<&Def<'_>> = all.iter().filter(|x| !x.command).collect();
    let tc: Vec<&Def<'_>> = all.iter().filter(|x| x.command).collect();
    let tm_owned: Vec<Def<'_>> = defs(d).into_iter().filter(|x| !x.command).collect();
    let tc_owned: Vec<Def<'_>> = defs(d).into_iter().filter(|x| x.command).collect();
    let pus = pus_tm(d.mission.time_code.as_ref());
    let mut reserved: BTreeSet<String> = PRIMARY.iter().map(|h| h.name.to_string()).collect();
    reserved.extend(pus.iter().map(|(n, _)| n.clone()));
    let pnames = item_names(&tm_owned, &reserved);
    let mut creserved: BTreeSet<String> = PRIMARY.iter().map(|h| h.name.to_string()).collect();
    creserved.extend(PUS_TC.iter().map(|h| h.name.to_string()));
    let anames = item_names(&tc_owned, &creserved);

    let mut o = String::new();
    let _ = writeln!(o, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        o,
        "<!-- Generated by `flightzen gen` (XTCE target) from {} v{}. -->",
        esc(&d.mission.name).replace("--", "- -"),
        d.mission.version
    );
    let sys = xname(&d.mission.name);
    let ns = if v13 {
        "http://www.omg.org/spec/XTCE/20250214"
    } else {
        "http://www.omg.org/spec/XTCE/20180204"
    };
    let _ = writeln!(
        o,
        "<xtce:SpaceSystem xmlns:xtce=\"{ns}\" name=\"{}\">",
        esc(&sys)
    );
    let _ = writeln!(
        o,
        "  <xtce:Header version=\"{}\" validationStatus=\"Working\"/>",
        d.mission.version
    );
    if let Some(desc) = &d.mission.description {
        let _ = writeln!(
            o,
            "  <xtce:LongDescription>{}</xtce:LongDescription>",
            esc(desc)
        );
    }

    // ---- Telemetry
    o.push_str("  <xtce:TelemetryMetaData>\n    <xtce:ParameterTypeSet>\n");
    let mut hdr_bits: BTreeSet<u8> = PRIMARY.iter().map(|h| h.bits).collect();
    if tm
        .iter()
        .any(|p| p.secondary_header == SecondaryHeader::PusTmV2)
    {
        hdr_bits.extend(pus.iter().map(|(_, b)| *b));
    }
    for b in &hdr_bits {
        o.push_str(&int_type(&format!("fz_U{b}"), *b, false));
    }
    o.push_str(&record_type_set(d, &tm, false, v13));
    for (di, p) in tm.iter().enumerate() {
        for (ii, it) in p.items.iter().enumerate() {
            let n = &pnames[&(di, ii)];
            let alarm = it.limits.as_ref().map(alarm_xml).unwrap_or_default();
            let dyn_ref = v13
                .then(|| native_tail(p, it))
                .flatten()
                .map(|si| inst_ref(false, &pnames[&(di, si)]));
            let (xml, _) = type_elems(&esc(n), it, "Parameter", &alarm, v13, dyn_ref.as_deref());
            o.push_str(&xml);
        }
    }
    o.push_str("    </xtce:ParameterTypeSet>\n    <xtce:ParameterSet>\n");
    for h in PRIMARY {
        let _ = writeln!(
            o,
            "      <xtce:Parameter name=\"{}\" parameterTypeRef=\"fz_U{}\"/>",
            h.name, h.bits
        );
    }
    if hdr_bits.len() > PRIMARY.len()
        || tm
            .iter()
            .any(|p| p.secondary_header == SecondaryHeader::PusTmV2)
    {
        for (n, b) in &pus {
            let _ = writeln!(
                o,
                "      <xtce:Parameter name=\"{n}\" parameterTypeRef=\"fz_U{b}\"/>"
            );
        }
    }
    for (di, p) in tm.iter().enumerate() {
        for (ii, it) in p.items.iter().enumerate() {
            let n = esc(&pnames[&(di, ii)]);
            let desc = it
                .description
                .map(|s| format!(" shortDescription=\"{}\"", esc(s)))
                .unwrap_or_default();
            // XTCE parameter names are global; dictionary names and runtime
            // length sources ride as ancillary data so import restores them.
            // A natively-dynamic array leaves its cap in `FlightZen:cap`.
            let cap = match (v13 && native_tail(p, it).is_some(), it.ty) {
                (true, DataType::Array(_, c)) => Some(c),
                (true, DataType::Record) => it.type_ref.map(|t| t.count),
                _ => None,
            };
            match item_ancillary(&pnames[&(di, ii)], it, cap, v13) {
                Some(a) => {
                    let _ = writeln!(
                        o,
                        "      <xtce:Parameter name=\"{n}\" parameterTypeRef=\"{}\"{desc}>{a}</xtce:Parameter>",
                        type_ref_name(&n, it)
                    );
                }
                None => {
                    let _ = writeln!(
                        o,
                        "      <xtce:Parameter name=\"{n}\" parameterTypeRef=\"{}\"{desc}/>",
                        type_ref_name(&n, it)
                    );
                }
            }
        }
    }
    o.push_str("    </xtce:ParameterSet>\n    <xtce:ContainerSet>\n");
    o.push_str("      <xtce:SequenceContainer name=\"CCSDSPacket\" abstract=\"true\">\n        <xtce:EntryList>\n");
    for h in PRIMARY {
        let _ = writeln!(
            o,
            "          <xtce:ParameterRefEntry parameterRef=\"{}\"/>",
            h.name
        );
    }
    o.push_str("        </xtce:EntryList>\n      </xtce:SequenceContainer>\n");
    let any_pus = tm
        .iter()
        .any(|p| p.secondary_header == SecondaryHeader::PusTmV2);
    if any_pus {
        o.push_str("      <xtce:SequenceContainer name=\"PusTmHeader\" abstract=\"true\">\n        <xtce:EntryList>\n");
        for (n, _) in &pus {
            let _ = writeln!(
                o,
                "          <xtce:ParameterRefEntry parameterRef=\"{n}\"/>"
            );
        }
        o.push_str("        </xtce:EntryList>\n        <xtce:BaseContainer containerRef=\"CCSDSPacket\"/>\n      </xtce:SequenceContainer>\n");
    }
    let mut cnames = BTreeSet::new();
    cnames.insert("CCSDSPacket".to_string());
    cnames.insert("PusTmHeader".to_string());
    for (di, p) in tm.iter().enumerate() {
        let cname = unique(&xname(p.name), &mut cnames);
        let _ = writeln!(o, "      <xtce:SequenceContainer name=\"{}\">", esc(&cname));
        if let Some(desc) = p.description {
            let _ = writeln!(
                o,
                "        <xtce:LongDescription>{}</xtce:LongDescription>",
                esc(desc)
            );
        }
        // Derived members have no entry, so the container records their
        // declaration positions for the importer to splice back.
        let derived: Vec<String> = p
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.expr.is_some())
            .map(|(i, _)| format!("{i}\t{}", pnames[&(di, i)]))
            .collect();
        if !derived.is_empty() {
            let _ = writeln!(
                o,
                "        <xtce:AncillaryDataSet><xtce:AncillaryData name=\"FlightZen:derived\">{}</xtce:AncillaryData></xtce:AncillaryDataSet>",
                esc(&derived.join("\n"))
            );
        }
        o.push_str("        <xtce:EntryList>\n");
        // Derived members produce no entry — their value is computed, not
        // on the wire (`FlightZen:expr` ancillary records how).
        let mut order: Vec<usize> = (0..p.items.len())
            .filter(|&i| p.items[i].expr.is_none())
            .collect();
        order.sort_by_key(|&i| (p.items[i].offset_bits, i));
        let wire_last = order.last().copied().unwrap_or(usize::MAX);
        let mut cursor = 0u32;
        for i in order {
            let it = &p.items[i];
            let n = esc(&pnames[&(di, i)]);
            let entry = if array_entry(it) {
                "ArrayParameterRefEntry"
            } else {
                "ParameterRefEntry"
            };
            // A conditional member that is last on the wire is XTCE's
            // IncludeCondition: absent, its span is not in the container.
            let inc = (i == wire_last).then(|| {
                it.cond.and_then(|c| {
                    p.items
                        .iter()
                        .position(|x| x.name == c.member)
                        .map(|si| include_cond(false, &pnames[&(di, si)], c))
                })
            });
            let gap = i64::from(it.offset_bits) - i64::from(cursor);
            match (gap == 0, inc.flatten()) {
                (true, None) => {
                    let _ = writeln!(o, "          <xtce:{entry} parameterRef=\"{n}\"/>");
                }
                (g, inc) => {
                    let loc = if !g {
                        format!("<xtce:LocationInContainerInBits referenceLocation=\"previousEntry\"><xtce:FixedValue>{gap}</xtce:FixedValue></xtce:LocationInContainerInBits>")
                    } else {
                        String::new()
                    };
                    let _ = writeln!(
                        o,
                        "          <xtce:{entry} parameterRef=\"{n}\">{loc}{}</xtce:{entry}>",
                        inc.unwrap_or_default()
                    );
                }
            }
            cursor = u32::try_from(u64::from(it.offset_bits) + it.span_bits).unwrap_or(u32::MAX);
        }
        o.push_str("        </xtce:EntryList>\n");
        let base = if p.secondary_header == SecondaryHeader::PusTmV2 {
            "PusTmHeader"
        } else {
            "CCSDSPacket"
        };
        let mut cmp = vec_cmp("ccsds_apid", u64::from(p.apid));
        // The primary-header flag must match on the wire: a `custom` header
        // has no other XTCE representation, and `none` means flag = 0.
        cmp.push(cmp_xml(
            "ccsds_sec_hdr_flag",
            u64::from(p.secondary_header != SecondaryHeader::None),
        ));
        if p.secondary_header == SecondaryHeader::PusTmV2 {
            if let Some(s) = p.service {
                cmp.push(cmp_xml("pus_service", u64::from(s)));
            }
            if let Some(s) = p.subservice {
                cmp.push(cmp_xml("pus_subservice", u64::from(s)));
            }
        }
        if let Some(id) = p.id {
            if let Some(ii) = p.items.iter().position(|it| it.name == id.field) {
                cmp.push(cmp_xml(&pnames[&(di, ii)], id.value));
            }
        }
        let _ = writeln!(
            o,
            "        <xtce:BaseContainer containerRef=\"{base}\">\n          <xtce:RestrictionCriteria>{}</xtce:RestrictionCriteria>\n        </xtce:BaseContainer>",
            if cmp.len() == 1 { cmp.concat() } else { format!("<xtce:ComparisonList>{}</xtce:ComparisonList>", cmp.concat()) }
        );
        o.push_str("      </xtce:SequenceContainer>\n");
    }
    o.push_str("    </xtce:ContainerSet>\n  </xtce:TelemetryMetaData>\n");

    // ---- Commands
    if !tc.is_empty() {
        o.push_str("  <xtce:CommandMetaData>\n    <xtce:ArgumentTypeSet>\n");
        let mut abits: BTreeSet<u8> = PRIMARY.iter().map(|h| h.bits).collect();
        abits.extend(PUS_TC.iter().map(|h| h.bits));
        for b in &abits {
            o.push_str(&int_type(&format!("fz_U{b}a"), *b, true));
        }
        o.push_str(&record_type_set(d, &tc, true, v13));
        // Argument names are scoped to their meta-command's ArgumentList —
        // resolve them up front: a dynamic size inside a type refers to its
        // count argument by that local name.
        let lnames: Vec<Vec<String>> = tc
            .iter()
            .map(|c| {
                let mut local = creserved.clone();
                c.items
                    .iter()
                    .map(|it| unique(&xname(it.name), &mut local))
                    .collect()
            })
            .collect();
        for (di, c) in tc.iter().enumerate() {
            for (ii, it) in c.items.iter().enumerate() {
                let n = &anames[&(di, ii)];
                let range = it
                    .range
                    .map(|[a, b]| format!("<xtce:ValidRangeSet><xtce:ValidRange minInclusive=\"{}\" maxInclusive=\"{}\"/></xtce:ValidRangeSet>", num(a), num(b)))
                    .unwrap_or_default();
                let dyn_ref = v13
                    .then(|| native_tail(c, it))
                    .flatten()
                    .map(|si| inst_ref(true, &lnames[di][si]));
                let (xml, _) = type_elems(&esc(n), it, "Argument", &range, v13, dyn_ref.as_deref());
                o.push_str(&xml);
            }
        }
        o.push_str("    </xtce:ArgumentTypeSet>\n    <xtce:MetaCommandSet>\n");
        for (abs, pus) in [("CCSDSCommand", false), ("PusTcCommand", true)] {
            if !tc
                .iter()
                .any(|c| (c.secondary_header == SecondaryHeader::PusTcV2) == pus)
            {
                continue;
            }
            let _ = writeln!(o, "      <xtce:MetaCommand name=\"{abs}\" abstract=\"true\">\n        <xtce:ArgumentList>");
            let hdr: Vec<&Header> = PRIMARY
                .iter()
                .chain(if pus { PUS_TC } else { &[] })
                .collect();
            for h in &hdr {
                let _ = writeln!(
                    o,
                    "          <xtce:Argument name=\"{}\" argumentTypeRef=\"fz_U{}a\"/>",
                    h.name, h.bits
                );
            }
            let _ = writeln!(o, "        </xtce:ArgumentList>\n        <xtce:CommandContainer name=\"{abs}Container\">\n          <xtce:EntryList>");
            for h in &hdr {
                let _ = writeln!(
                    o,
                    "            <xtce:ArgumentRefEntry argumentRef=\"{}\"/>",
                    h.name
                );
            }
            o.push_str("          </xtce:EntryList>\n        </xtce:CommandContainer>\n      </xtce:MetaCommand>\n");
        }
        let mut mnames: BTreeSet<String> =
            ["CCSDSCommand".to_string(), "PusTcCommand".to_string()].into();
        for (di, c) in tc.iter().enumerate() {
            let pus = c.secondary_header == SecondaryHeader::PusTcV2;
            let name = unique(&xname(c.name), &mut mnames);
            let _ = writeln!(o, "      <xtce:MetaCommand name=\"{}\">", esc(&name));
            if let Some(desc) = c.description {
                let _ = writeln!(
                    o,
                    "        <xtce:LongDescription>{}</xtce:LongDescription>",
                    esc(desc)
                );
            }
            let base = if pus { "PusTcCommand" } else { "CCSDSCommand" };
            let lnames = &lnames[di];
            let mut asg = format!(
                "<xtce:ArgumentAssignment argumentName=\"ccsds_apid\" argumentValue=\"{}\"/>",
                c.apid
            );
            // Same wire truth as the TM side: the flag is 1 iff the command
            // carries a secondary header.
            let _ = write!(
                asg,
                "<xtce:ArgumentAssignment argumentName=\"ccsds_sec_hdr_flag\" argumentValue=\"{}\"/>",
                u8::from(c.secondary_header != SecondaryHeader::None)
            );
            if let Some(id) = &c.id {
                if let Some(ii) = c.items.iter().position(|it| it.name == id.field) {
                    let _ = write!(
                        asg,
                        "<xtce:ArgumentAssignment argumentName=\"{}\" argumentValue=\"{}\"/>",
                        esc(&lnames[ii]),
                        id.value
                    );
                }
            }
            if pus {
                if let Some(s) = c.service {
                    let _ = write!(asg, "<xtce:ArgumentAssignment argumentName=\"pus_service\" argumentValue=\"{s}\"/>");
                }
                if let Some(s) = c.subservice {
                    let _ = write!(asg, "<xtce:ArgumentAssignment argumentName=\"pus_subservice\" argumentValue=\"{s}\"/>");
                }
            }
            let _ = writeln!(
                o,
                "        <xtce:BaseMetaCommand metaCommandRef=\"{base}\">\n          <xtce:ArgumentAssignmentList>{asg}</xtce:ArgumentAssignmentList>\n        </xtce:BaseMetaCommand>"
            );
            if !c.items.is_empty() {
                o.push_str("        <xtce:ArgumentList>\n");
                for (ii, it) in c.items.iter().enumerate() {
                    let n = esc(&lnames[ii]);
                    let t = esc(&anames[&(di, ii)]);
                    let mut attrs = String::new();
                    if let Some(v) = it.default {
                        let _ = write!(attrs, " initialValue=\"{}\"", num(v));
                    }
                    if let Some(desc) = it.description {
                        let _ = write!(attrs, " shortDescription=\"{}\"", esc(desc));
                    }
                    let cap = match (v13 && native_tail(c, it).is_some(), it.ty) {
                        (true, DataType::Array(_, c)) => Some(c),
                        (true, DataType::Record) => it.type_ref.map(|t| t.count),
                        _ => None,
                    };
                    match item_ancillary(&lnames[ii], it, cap, v13) {
                        Some(a) => {
                            let _ = writeln!(
                                o,
                                "          <xtce:Argument name=\"{n}\" argumentTypeRef=\"{}\"{attrs}>{a}</xtce:Argument>",
                                type_ref_name(&t, it)
                            );
                        }
                        None => {
                            let _ = writeln!(
                                o,
                                "          <xtce:Argument name=\"{n}\" argumentTypeRef=\"{}\"{attrs}/>",
                                type_ref_name(&t, it)
                            );
                        }
                    }
                }
                o.push_str("        </xtce:ArgumentList>\n");
            }
            let _ = writeln!(
                o,
                "        <xtce:CommandContainer name=\"{}Container\">\n          <xtce:EntryList>",
                esc(&name)
            );
            let mut order: Vec<usize> = (0..c.items.len()).collect();
            order.sort_by_key(|&i| (c.items[i].offset_bits, i));
            let wire_last = order.last().copied().unwrap_or(usize::MAX);
            let mut cursor = 0u32;
            for i in order {
                let it = &c.items[i];
                let n = esc(&lnames[i]);
                let entry = if array_entry(it) {
                    "ArrayArgumentRefEntry"
                } else {
                    "ArgumentRefEntry"
                };
                let inc = (i == wire_last).then(|| {
                    it.cond.and_then(|cond| {
                        c.items
                            .iter()
                            .position(|x| x.name == cond.member)
                            .map(|si| include_cond(true, &lnames[si], cond))
                    })
                });
                let gap = i64::from(it.offset_bits) - i64::from(cursor);
                match (gap == 0, inc.flatten()) {
                    (true, None) => {
                        let _ = writeln!(o, "            <xtce:{entry} argumentRef=\"{n}\"/>");
                    }
                    (g, inc) => {
                        let loc = if !g {
                            format!("<xtce:LocationInContainerInBits referenceLocation=\"previousEntry\"><xtce:FixedValue>{gap}</xtce:FixedValue></xtce:LocationInContainerInBits>")
                        } else {
                            String::new()
                        };
                        let _ = writeln!(
                            o,
                            "            <xtce:{entry} argumentRef=\"{n}\">{loc}{}</xtce:{entry}>",
                            inc.unwrap_or_default()
                        );
                    }
                }
                cursor =
                    u32::try_from(u64::from(it.offset_bits) + it.span_bits).unwrap_or(u32::MAX);
            }
            let _ = writeln!(
                o,
                "          </xtce:EntryList>\n          <xtce:BaseContainer containerRef=\"{base}Container\"/>\n        </xtce:CommandContainer>\n      </xtce:MetaCommand>"
            );
        }
        o.push_str("    </xtce:MetaCommandSet>\n  </xtce:CommandMetaData>\n");
    }
    o.push_str("</xtce:SpaceSystem>\n");
    o
}

fn cmp_xml(param: &str, value: u64) -> String {
    format!(
        "<xtce:Comparison parameterRef=\"{}\" value=\"{value}\"/>",
        esc(param)
    )
}

fn vec_cmp(param: &str, value: u64) -> Vec<String> {
    alloc::vec![cmp_xml(param, value)]
}

fn unique(base: &str, taken: &mut BTreeSet<String>) -> String {
    let mut n = base.to_string();
    let mut k = 2;
    while taken.contains(&n) {
        n = format!("{base}_{k}");
        k += 1;
    }
    taken.insert(n.clone());
    n
}
