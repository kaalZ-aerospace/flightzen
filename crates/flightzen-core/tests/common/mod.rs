//! Shared proptest generators for dictionary-shaped test input.
//!
//! `dictionary()` produces arbitrary — usually lint-failing — dictionaries;
//! every strategy is `pub` so test files can compose their own shapes.

#![allow(dead_code)]

use flightzen_core::bits::Raw;
use flightzen_core::model::*;
use proptest::prelude::*;
use std::path::PathBuf;

/// A fresh scratch directory for one test.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("flightzen-gen-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Is `tool` runnable?
pub fn have(tool: &str, arg: &str) -> bool {
    std::process::Command::new(tool)
        .arg(arg)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A CamelCase class name, as the Python generator spells it.
pub fn camel(s: &str) -> String {
    s.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let w = w.to_ascii_lowercase();
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn scalar_type() -> impl Strategy<Value = DataType> {
    prop_oneof![
        (1u8..=64).prop_map(DataType::Uint),
        (2u8..=64).prop_map(DataType::Int),
        Just(DataType::F32),
        Just(DataType::F64),
    ]
}

pub fn data_type() -> impl Strategy<Value = DataType> {
    prop_oneof![
        6 => scalar_type(),
        2 => (scalar_type(), 1u16..=17)
            .prop_map(|(t, n)| DataType::Array(t.scalar().unwrap(), n)),
        1 => (1u16..=33).prop_map(DataType::Text),
        1 => (1u16..=33).prop_map(DataType::Bytes),
    ]
}

pub fn raw_for(ty: DataType) -> BoxedStrategy<Raw> {
    match ty {
        DataType::Uint(n) => {
            let max = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
            (0..=max).prop_map(Raw::Uint).boxed()
        }
        DataType::Int(n) => {
            let half = 1i128 << (n - 1);
            ((-half) as i64..=(half - 1) as i64)
                .prop_map(Raw::Int)
                .boxed()
        }
        DataType::F32 => any::<f32>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(|f| Raw::Float(f as f64))
            .boxed(),
        DataType::F64 => any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(Raw::Float)
            .boxed(),
        DataType::Text(o) => proptest::collection::vec("[A-Z0-9-]", 0..=(o as usize))
            .prop_map(|v| Raw::Text(v.into_iter().collect()))
            .boxed(),
        DataType::Bytes(o) => proptest::collection::vec(any::<u8>(), o as usize)
            .prop_map(|v| {
                Raw::Bytes(format!(
                    "0x{}",
                    v.iter().map(|b| format!("{b:02x}")).collect::<String>()
                ))
            })
            .boxed(),
        DataType::Array(..) => unreachable!("arrays are decomposed elementwise"),
        DataType::Record => unreachable!("records decompose per leaf"),
    }
}

pub fn name() -> impl Strategy<Value = String> {
    "[A-Za-z][A-Za-z0-9_]{0,10}"
}

pub fn text() -> impl Strategy<Value = String> {
    "\\PC{0,24}"
}

pub fn finite() -> impl Strategy<Value = f64> {
    any::<f64>().prop_filter("finite", |f| f.is_finite())
}

pub fn calibration() -> impl Strategy<Value = Calibration> {
    prop_oneof![
        proptest::collection::vec(finite(), 1..5).prop_map(|coeffs| Calibration::Poly { coeffs }),
        proptest::collection::vec((finite(), finite()).prop_map(|(a, b)| [a, b]), 1..5)
            .prop_map(|points| Calibration::Table { points }),
    ]
}

fn pair() -> impl Strategy<Value = [f64; 2]> {
    (finite(), finite()).prop_map(|(a, b)| [a, b])
}

pub fn enums() -> impl Strategy<Value = Vec<EnumEntry>> {
    proptest::collection::btree_map(any::<i64>(), text(), 0..4).prop_map(|m| {
        m.into_iter()
            .map(|(raw, label)| EnumEntry { raw, label })
            .collect()
    })
}

fn cal_ref() -> impl Strategy<Value = Option<CalibrationRef>> {
    proptest::option::of(prop_oneof![
        calibration().prop_map(CalibrationRef::Inline),
        name().prop_map(CalibrationRef::Named),
    ])
}

pub fn field() -> impl Strategy<Value = Field> {
    (
        name(),
        any::<u32>(),
        data_type(),
        proptest::option::of(prop_oneof![Just(Endianness::Big), Just(Endianness::Little)]),
        cal_ref(),
        proptest::option::of(text()),
        proptest::option::of(
            (proptest::option::of(pair()), proptest::option::of(pair()))
                .prop_map(|(warn, alarm)| Limits { warn, alarm }),
        ),
        enums(),
        proptest::option::of(text()),
    )
        .prop_map(
            |(
                name,
                offset_bits,
                ty,
                endianness,
                calibration,
                unit,
                limits,
                enumeration,
                description,
            )| Field {
                name,
                offset_bits,
                ty,
                endianness,
                length: None,
                terminator: None,
                if_: None,
                expr: None,
                type_ref: None,
                calibration,
                unit,
                limits,
                enumeration,
                description,
            },
        )
}

/// `if` injection for generated members — Field and Argument both carry it.
trait CondMember {
    fn m_name(&self) -> &str;
    fn m_ty(&mut self) -> &mut DataType;
    fn m_if(&mut self) -> &mut Option<Cond>;
}

impl CondMember for Field {
    fn m_name(&self) -> &str {
        &self.name
    }
    fn m_ty(&mut self) -> &mut DataType {
        &mut self.ty
    }
    fn m_if(&mut self) -> &mut Option<Cond> {
        &mut self.if_
    }
}

impl CondMember for Argument {
    fn m_name(&self) -> &str {
        &self.name
    }
    fn m_ty(&mut self) -> &mut DataType {
        &mut self.ty
    }
    fn m_if(&mut self) -> &mut Option<Cond> {
        &mut self.if_
    }
}

/// Wires `mode` 1..=3 onto `members`: member 0 is forced to a u8 source, and
/// member 1 (interior, or the tail with two members), the last member, or
/// both carry `if = "src <op> value"`.
fn apply_cond<T: CondMember>(members: &mut [T], mode: u8, op_idx: u8, value: i64) {
    if mode == 0 || members.len() < 2 {
        return;
    }
    *members[0].m_ty() = DataType::Uint(8);
    let src = members[0].m_name().to_string();
    let op = [
        CmpOp::Eq,
        CmpOp::Ne,
        CmpOp::Lt,
        CmpOp::Le,
        CmpOp::Gt,
        CmpOp::Ge,
    ][op_idx as usize % 6];
    if mode == 1 || mode == 3 {
        *members[1].m_if() = Some(Cond {
            member: src.clone(),
            op,
            value,
        });
    }
    if mode >= 2 {
        *members.last_mut().unwrap().m_if() = Some(Cond {
            member: src,
            op,
            value,
        });
    }
}

/// `expr` injection for generated fields — packets only (arguments are
/// never derived). Member 0 becomes the u8 operand source; the mode picks
/// the expression shape, covering add/mul/div, a derived-from-derived
/// chain and the absent path.
fn apply_expr(fields: &mut [Field], mode: u8, cval: i64) {
    if mode == 0 || fields.len() < 2 {
        return;
    }
    fields[0].ty = DataType::Uint(8);
    let src = fields[0].name.clone();
    let parse = |s: String| Expr::parse(&s).unwrap();
    fn derive(f: &mut Field, e: Expr) {
        f.ty = DataType::Uint(12);
        f.offset_bits = 0;
        f.endianness = None;
        f.length = None;
        f.expr = Some(e);
    }
    match mode {
        1 => derive(fields.last_mut().unwrap(), parse(format!("{src} + {cval}"))),
        2 => derive(fields.last_mut().unwrap(), parse(format!("{src} / {src}"))),
        _ => {
            // Chain: member 1 derives `src * src` (saturates into u12);
            // the last member derives from member 1, so an absent operand
            // (member 1 is often conditional) propagates.
            let mid = fields[1].name.clone();
            derive(&mut fields[1], parse(format!("{src} * {src}")));
            if fields.len() >= 3 {
                derive(fields.last_mut().unwrap(), parse(format!("{mid} - {src}")));
            }
        }
    }
}

fn id_match() -> impl Strategy<Value = Option<IdMatch>> {
    proptest::option::of(
        (name(), 0u64..=i64::MAX as u64).prop_map(|(field, value)| IdMatch { field, value }),
    )
}

fn sec_hdr() -> impl Strategy<Value = SecondaryHeader> {
    prop_oneof![
        Just(SecondaryHeader::None),
        Just(SecondaryHeader::PusTmV2),
        Just(SecondaryHeader::PusTcV2),
        Just(SecondaryHeader::Custom)
    ]
}

pub fn packet() -> impl Strategy<Value = Packet> {
    (
        name(),
        0u16..0x800,
        sec_hdr(),
        proptest::option::of(any::<u8>()),
        proptest::option::of(any::<u8>()),
        proptest::option::of(finite()),
        proptest::option::of(0u32..65_537),
        any::<bool>(),
        proptest::option::of(text()),
        proptest::collection::vec(field(), 0..4),
        id_match(),
        (0u8..=5, 0u8..4, 0u8..6, -2i64..4, 0u8..=3),
    )
        .prop_map(
            |(
                name,
                apid,
                secondary_header,
                service,
                subservice,
                rate_hz,
                length_bytes,
                crc,
                description,
                mut fields,
                id,
                (varlen, cond, cop, cval, expr),
            )| {
                // Variable members: member-sourced counts on octet and
                // wider elements, and rest-of-packet tails.
                if (1..=3).contains(&varlen) && fields.len() >= 2 {
                    let source = fields[0].name.clone();
                    fields[0].ty = DataType::Uint(8);
                    let last = fields.last_mut().unwrap();
                    last.ty = match varlen {
                        1 => DataType::Array(Scalar::Uint(8), 8),
                        2 => DataType::Array(Scalar::Uint(16), 8),
                        _ => DataType::Array(Scalar::F32, 4),
                    };
                    last.length = Some(LenSource::Member(source));
                } else if varlen >= 4 {
                    if let Some(last) = fields.last_mut() {
                        last.ty = if varlen == 4 {
                            DataType::Text(8)
                        } else {
                            DataType::Array(Scalar::Uint(16), 8)
                        };
                        last.length = Some(LenSource::RestOfPacket);
                    }
                }
                apply_cond(&mut fields, cond, cop, cval);
                apply_expr(&mut fields, expr, cval);
                Packet {
                    name,
                    apid,
                    secondary_header,
                    service,
                    subservice,
                    id,
                    rate_hz,
                    length_bytes,
                    crc,
                    description,
                    fields,
                }
            },
        )
}

pub fn argument() -> impl Strategy<Value = Argument> {
    (
        name(),
        any::<u32>(),
        data_type(),
        cal_ref(),
        proptest::option::of(text()),
        proptest::option::of(pair()),
        enums(),
        proptest::option::of(finite()),
        proptest::option::of(text()),
    )
        .prop_map(
            |(
                name,
                offset_bits,
                ty,
                calibration,
                unit,
                range,
                enumeration,
                default,
                description,
            )| Argument {
                name,
                offset_bits,
                ty,
                endianness: None,
                length: None,
                terminator: None,
                if_: None,
                type_ref: None,
                calibration,
                unit,
                range,
                enumeration,
                default,
                description,
            },
        )
}

pub fn command() -> impl Strategy<Value = Command> {
    (
        name(),
        0u16..0x800,
        proptest::option::of(any::<u8>()),
        proptest::option::of(any::<u8>()),
        sec_hdr(),
        proptest::option::of(text()),
        proptest::collection::vec(argument(), 0..3),
        id_match(),
        (0u8..=5, 0u8..4, 0u8..6, -2i64..4),
    )
        .prop_map(
            |(
                name,
                apid,
                service,
                subservice,
                secondary_header,
                description,
                mut args,
                id,
                (varlen, cond, cop, cval),
            )| {
                if (1..=3).contains(&varlen) && args.len() >= 2 {
                    let source = args[0].name.clone();
                    args[0].ty = DataType::Uint(8);
                    let last = args.last_mut().unwrap();
                    last.ty = match varlen {
                        1 => DataType::Array(Scalar::Uint(8), 8),
                        2 => DataType::Array(Scalar::Uint(16), 8),
                        _ => DataType::Array(Scalar::F32, 4),
                    };
                    last.length = Some(LenSource::Member(source));
                } else if varlen >= 4 {
                    if let Some(last) = args.last_mut() {
                        last.ty = if varlen == 4 {
                            DataType::Text(8)
                        } else {
                            DataType::Array(Scalar::Uint(16), 8)
                        };
                        last.length = Some(LenSource::RestOfPacket);
                    }
                }
                apply_cond(&mut args, cond, cop, cval);
                Command {
                    name,
                    apid,
                    service,
                    subservice,
                    secondary_header,
                    id,
                    description,
                    args,
                }
            },
        )
}

pub fn dictionary() -> impl Strategy<Value = Dictionary> {
    let epoch = flightzen_core::time::parse_epoch("2000-01-01T00:00:00 TAI").unwrap();
    let tc = prop_oneof![
        Just(None),
        (1u8..=7, 0u8..=10).prop_map({
            let e = epoch.clone();
            move |(c, f)| {
                Some(TimeCode::Cuc {
                    coarse_octets: c,
                    fine_octets: f,
                    epoch: e.clone(),
                })
            }
        }),
        (2u8..=3, prop_oneof![Just(0u8), Just(2), Just(4)]).prop_map(move |(d, s)| Some(
            TimeCode::Cds {
                day_octets: d,
                submillis_octets: s,
                epoch: epoch.clone()
            }
        )),
    ];
    let frame = proptest::option::of(prop_oneof![
        (7u16..=2048, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
            |(length, ocf, fecf, asm)| FrameConfig::Tm(TmFrameConfig {
                length,
                ocf,
                fecf,
                asm,
            }),
        ),
        (
            9u16..=2048,
            0u8..=8,
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            any::<bool>()
        )
            .prop_map(
                |(length, insert_zone, fhec, ocf, fecf, asm)| FrameConfig::Aos(AosFrameConfig {
                    length,
                    insert_zone,
                    fhec,
                    ocf,
                    fecf,
                    asm,
                }),
            ),
        (7u16..=1024, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
            |(length, fecf, asm, seg_hdr)| FrameConfig::Tc(TcFrameConfig {
                length,
                fecf,
                asm,
                seg_hdr,
            }),
        ),
        (
            9u16..=4096,
            0u16..=16,
            0u8..=7,
            0u8..=15,
            any::<bool>(),
            0u8..=2,
            proptest::option::of(6u16..=64),
            any::<bool>()
        )
            .prop_map(
                |(
                    length,
                    insert_zone,
                    vc_count_octets,
                    map_id,
                    uplink,
                    fecf,
                    truncated_length,
                    asm,
                )| {
                    FrameConfig::Uslp(UslpFrameConfig {
                        length,
                        insert_zone,
                        vc_count_octets,
                        map_id,
                        uplink,
                        fecf: match fecf {
                            0 => UslpFecf::None,
                            1 => UslpFecf::Crc16,
                            _ => UslpFecf::Crc32,
                        },
                        truncated_length,
                        asm,
                    })
                },
            ),
    ]);
    (
        name(),
        (0u64..1000, 0u64..1000, 0u64..1000),
        any::<bool>(),
        tc,
        proptest::option::of(0u16..1024),
        frame,
        proptest::option::of(text()),
        proptest::collection::vec(
            (name(), calibration(), proptest::option::of(text())).prop_map(
                |(name, calibration, description)| NamedCalibration {
                    name,
                    calibration,
                    description,
                },
            ),
            0..3,
        ),
        proptest::collection::vec(packet(), 0..4),
        proptest::collection::vec(command(), 0..3),
        proptest::collection::vec("[a-z0-9_./-]{1,20}", 0..3),
    )
        .prop_map(
            |(
                mname,
                (ma, mi, pa),
                little,
                time_code,
                spacecraft_id,
                frame,
                description,
                calibrations,
                packets,
                commands,
                imports,
            )| Dictionary {
                mission: Mission {
                    name: mname,
                    version: Version::new(ma, mi, pa),
                    endianness: if little {
                        Endianness::Little
                    } else {
                        Endianness::Big
                    },
                    time_code,
                    spacecraft_id,
                    frame,
                    description,
                },
                calibrations,
                types: Vec::new(),
                packets,
                commands,
                imports,
                signature: None,
            },
        )
}
