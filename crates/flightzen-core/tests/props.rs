//! Property tests: encode/decode symmetry and "never panics on any input".

use flightzen_core::bits::{self, Raw};
use flightzen_core::crc::crc16_ccitt;
use flightzen_core::decode::{Decoder, Event};
use flightzen_core::explain::{explain, Mode};
use flightzen_core::model::*;
use flightzen_core::spp::{PacketIter, PrimaryHeader, SpacePacket};
use flightzen_core::tm::{FrameHeader, PacketExtractor, TmFrame, VcEvent};
use flightzen_core::{dict, hex, icd, toml};
use proptest::prelude::*;
use std::sync::OnceLock;

fn kz() -> &'static Dictionary {
    static D: OnceLock<Dictionary> = OnceLock::new();
    D.get_or_init(|| dict::from_str(include_str!("../../../fixtures/kz-sim-1.flightzen")).unwrap())
}

fn data_type() -> impl Strategy<Value = DataType> {
    prop_oneof![
        (1u8..=64).prop_map(DataType::Uint),
        (2u8..=64).prop_map(DataType::Int),
        Just(DataType::F32),
        Just(DataType::F64),
    ]
}

fn raw_for(ty: DataType) -> BoxedStrategy<Raw> {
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
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn primary_header_roundtrip(tc: bool, sh: bool, apid in 0u16..0x800, flags in 0u8..4,
                                seq in 0u16..0x4000, len: u16) {
        let h = PrimaryHeader { version: 0, is_telecommand: tc, has_secondary_header: sh,
            apid, seq_flags: flags, seq_count: seq, data_length_field: len };
        prop_assert_eq!(PrimaryHeader::parse(&h.encode()), Ok(h));
    }

    #[test]
    fn frame_header_roundtrip(scid in 0u16..0x400, vcid in 0u8..8, ocf: bool, mc: u8, vc: u8,
                              shf: bool, sync: bool, order: bool, seg in 0u8..4, fhp in 0u16..0x800) {
        let h = FrameHeader { version: 0, spacecraft_id: scid, vcid, ocf_flag: ocf,
            mc_frame_count: mc, vc_frame_count: vc, secondary_header_flag: shf, sync_flag: sync,
            packet_order_flag: order, segment_length_id: seg, first_header_pointer: fhp };
        prop_assert_eq!(FrameHeader::parse(&h.encode()), Some(h));
    }

    #[test]
    fn bits_roundtrip((ty, raw) in data_type().prop_flat_map(|t| (Just(t), raw_for(t))),
                      offset in 0u64..40, little: bool, noise: [u8; 16]) {
        let endian = if little { Endianness::Little } else { Endianness::Big };
        let offset = if little && ty.bits() > 8 {
            if ty.bits() % 8 != 0 { return Ok(()); }
            offset / 8 * 8
        } else { offset };
        // Writing must not disturb neighbouring bits.
        let mut buf = noise;
        bits::write(&mut buf, offset, ty, endian, raw).unwrap();
        let back = bits::read(&buf, offset, ty, endian).unwrap();
        match (raw, back) {
            (Raw::Float(a), Raw::Float(b)) if ty == DataType::F32 => prop_assert_eq!((a as f32).to_bits(), (b as f32).to_bits()),
            (Raw::Float(a), Raw::Float(b)) => prop_assert_eq!(a.to_bits(), b.to_bits()),
            (a, b) => prop_assert_eq!(a, b),
        }
        for bit in (0..128u64).filter(|b| *b < offset || *b >= offset + ty.bits() as u64) {
            let mask = 0x80u8 >> (bit % 8);
            prop_assert_eq!(buf[(bit / 8) as usize] & mask, noise[(bit / 8) as usize] & mask);
        }
    }

    #[test]
    fn crc_residue(data in proptest::collection::vec(any::<u8>(), 0..300)) {
        let mut v = data;
        let c = crc16_ccitt(&v);
        v.extend_from_slice(&c.to_be_bytes());
        prop_assert_eq!(crc16_ccitt(&v), 0);
    }

    /// Encode random raw values for a KZ-SIM-1 packet, decode, get them back.
    #[test]
    fn kz_sim_1_encode_decode_symmetry(pick in 0usize..8, seed: u64, seq in 0u16..0x4000) {
        let d = kz();
        let pk = &d.packets[pick % d.packets.len()];
        let mut user = vec![0u8; pk.length_bytes.unwrap() as usize];
        let mut rng = seed;
        let mut raws = Vec::new();
        for f in &pk.fields {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let r = match f.ty {
                DataType::Uint(n) => Raw::Uint(if n == 64 { rng } else { rng & ((1 << n) - 1) }),
                DataType::Int(n) => Raw::Int(((rng << (64 - n)) as i64) >> (64 - n)),
                DataType::F32 => Raw::Float(((rng >> 40) as f32 / 1024.0) as f64),
                DataType::F64 => Raw::Float((rng >> 11) as f64 / 4096.0),
            };
            bits::write(&mut user, f.offset_bits as u64, f.ty, f.endianness.unwrap_or(d.mission.endianness), r).unwrap();
            raws.push(r);
        }
        let mut data = vec![0x20, pk.service.unwrap(), pk.subservice.unwrap(), 0, 0, 0, 0, 0, 0, 0, 1, 0, 0];
        data.extend_from_slice(&user);
        data.extend_from_slice(&[0, 0]);
        let h = PrimaryHeader { version: 0, is_telecommand: false, has_secondary_header: true,
            apid: pk.apid, seq_flags: 3, seq_count: seq, data_length_field: (data.len() - 1) as u16 };
        let mut pkt = h.encode().to_vec();
        pkt.extend_from_slice(&data);
        let n = pkt.len();
        let c = crc16_ccitt(&pkt[..n - 2]);
        pkt[n - 2..].copy_from_slice(&c.to_be_bytes());

        let (sp, rest) = SpacePacket::parse(&pkt).unwrap();
        prop_assert!(rest.is_empty());
        let out = Decoder::new(d).decode_packet(&sp, 0);
        prop_assert!(out.anomalies.is_empty(), "{:?}", out.anomalies);
        prop_assert_eq!(out.values.len(), raws.len());
        for ((v, r), f) in out.values.iter().zip(&raws).zip(&pk.fields) {
            prop_assert_eq!(v.raw, *r, "{}", f.name);
            if let Some(cal) = f.calibration.as_ref().and_then(|c| d.resolve(c)) {
                let e = cal.apply(r.as_f64());
                prop_assert!(v.eng.unwrap() == e || (e.is_nan() && v.eng.unwrap().is_nan()));
            }
        }
    }

    /// Pack random packets into TM frames; the extractor returns them all.
    #[test]
    fn frames_reassemble_packets(sizes in proptest::collection::vec((0u16..0x7FF, 1usize..300), 1..12),
                                 len in 40u16..300) {
        let cfg = TmFrameConfig { length: len, ocf: false, fecf: true, asm: false };
        let data_len = len as usize - 6 - 2;
        let mut stream = Vec::new();
        let mut starts = Vec::new();
        let mut pkts = Vec::new();
        for (i, (apid, n)) in sizes.iter().enumerate() {
            let h = PrimaryHeader { version: 0, is_telecommand: false, has_secondary_header: false,
                apid: *apid, seq_flags: 3, seq_count: i as u16, data_length_field: (*n - 1) as u16 };
            let mut p = h.encode().to_vec();
            p.extend((0..*n).map(|k| (k * 7 + i) as u8));
            starts.push(stream.len());
            stream.extend_from_slice(&p);
            pkts.push(p);
        }
        // Idle-fill to the end of the last frame with one idle packet.
        let rem = (data_len - stream.len() % data_len) % data_len;
        if rem > 0 {
            let fill = rem.max(7);
            let extra = if rem < 7 { data_len } else { 0 };
            let n = fill + extra;
            let h = PrimaryHeader { version: 0, is_telecommand: false, has_secondary_header: false,
                apid: 0x7FF, seq_flags: 3, seq_count: 0, data_length_field: (n - 7) as u16 };
            let mut p = h.encode().to_vec();
            p.resize(n, 0x55);
            starts.push(stream.len());
            stream.extend_from_slice(&p);
        }
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        for (k, chunk) in stream.chunks(data_len).enumerate() {
            let pos = k * data_len;
            let fhp = starts.iter().find(|s| **s >= pos && **s < pos + data_len)
                .map_or(0x7FF, |s| (s - pos) as u16);
            let h = FrameHeader { version: 0, spacecraft_id: 1, vcid: 0, ocf_flag: false,
                mc_frame_count: k as u8, vc_frame_count: k as u8, secondary_header_flag: false,
                sync_flag: false, packet_order_flag: false, segment_length_id: 3, first_header_pointer: fhp };
            let mut f = h.encode().to_vec();
            f.extend_from_slice(chunk);
            f.resize(6 + data_len, 0x55);
            let c = crc16_ccitt(&f);
            f.extend_from_slice(&c.to_be_bytes());
            let frame = TmFrame::parse(&f, &cfg).unwrap();
            prop_assert!(frame.crc_ok());
            ex.push(&frame, &mut ev);
        }
        let got: Vec<Vec<u8>> = ev.into_iter().filter_map(|e| match e {
            VcEvent::Packet(p) if PrimaryHeader::parse(&p).unwrap().apid != 0x7FF => Some(p),
            VcEvent::Packet(_) => None,
            other => panic!("unexpected {other:?}"),
        }).collect();
        prop_assert_eq!(got, pkts);
    }

    // ----- never panic on arbitrary input --------------------------------

    #[test]
    fn packet_parsers_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..700)) {
        for (_, r) in PacketIter::new(&bytes) { let _ = r; }
        let d = kz();
        let _ = Decoder::new(d).decode_packets(&bytes);
        let cfg = d.mission.tm_frame.unwrap();
        let _ = Decoder::new(d).decode_frames(&bytes, &cfg);
        for mode in [Mode::Auto, Mode::Packets, Mode::Frames] {
            let _ = explain(&bytes, Some(d), mode).to_text();
            let _ = explain(&bytes, None, mode).to_json();
        }
        for len in [7u16, 8, 13, 64] {
            for (ocf, fecf, asm) in [(false, false, false), (true, true, true), (false, true, false)] {
                let cfg = TmFrameConfig { length: len, ocf, fecf, asm };
                let _ = TmFrame::parse(&bytes, &cfg);
                let _ = Decoder::new(d).decode_frames(&bytes, &cfg);
            }
        }
    }

    #[test]
    fn mutated_fixtures_never_panic(flips in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..20),
                                    cut in any::<prop::sample::Index>()) {
        let d = kz();
        for (path, frames) in [("packets/nominal.hex", false), ("frames/nominal.hex", true)] {
            let p = format!("{}/../../fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
            let mut b = hex::decode(&std::fs::read_to_string(p).unwrap()).unwrap();
            for (i, x) in &flips {
                let i = i.index(b.len());
                b[i] ^= *x;
            }
            b.truncate(cut.index(b.len() + 1));
            let ev = if frames {
                Decoder::new(d).decode_frames(&b, &d.mission.tm_frame.unwrap())
            } else {
                Decoder::new(d).decode_packets(&b)
            };
            for e in ev { if let Event::Packet(p) = e { let _ = p.values.len(); } }
            let mode = if frames { Mode::Frames } else { Mode::Packets };
            let _ = explain(&b, Some(d), mode).to_text();
        }
    }

    #[test]
    fn text_parsers_never_panic(s in "\\PC{0,200}") {
        let _ = toml::parse(&s);
        let _ = dict::from_str(&s);
        let _ = hex::decode(&s);
        if let Ok(rows) = icd::parse_csv(&s) {
            let _ = icd::import_rows(&rows, icd::MissionInfo {
                name: "X".into(), version: Version::new(0, 1, 0),
                endianness: Endianness::Big, time_code: None });
        }
    }

    #[test]
    fn toml_shaped_input_never_panics(s in "(\\[{1,2}[a-z.]{0,6}\\]{0,2}\\n|[a-z_]{1,6} ?= ?(\"[a-z]*\"|[0-9x_.eE+-]{1,8}|\\[[0-9, ]{0,8}\\]|\\{[a-z0-9 =,]{0,12}\\}|true)\\n|#.*\\n){0,12}") {
        let _ = toml::parse(&s);
        let _ = dict::from_str(&s);
    }
}

// ----- dictionary text round-trip over generated dictionaries -------------

fn name() -> impl Strategy<Value = String> {
    "[A-Za-z][A-Za-z0-9_]{0,10}"
}

fn text() -> impl Strategy<Value = String> {
    "\\PC{0,24}"
}

fn finite() -> impl Strategy<Value = f64> {
    any::<f64>().prop_filter("finite", |f| f.is_finite())
}

fn calibration() -> impl Strategy<Value = Calibration> {
    prop_oneof![
        proptest::collection::vec(finite(), 1..5).prop_map(|coeffs| Calibration::Poly { coeffs }),
        proptest::collection::vec((finite(), finite()).prop_map(|(a, b)| [a, b]), 1..5)
            .prop_map(|points| Calibration::Table { points }),
    ]
}

fn pair() -> impl Strategy<Value = [f64; 2]> {
    (finite(), finite()).prop_map(|(a, b)| [a, b])
}

fn enums() -> impl Strategy<Value = Vec<EnumEntry>> {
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

fn field() -> impl Strategy<Value = Field> {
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
                calibration,
                unit,
                limits,
                enumeration,
                description,
            },
        )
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

fn packet() -> impl Strategy<Value = Packet> {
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
                fields,
                id,
            )| Packet {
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
            },
        )
}

fn argument() -> impl Strategy<Value = Argument> {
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
                calibration,
                unit,
                range,
                enumeration,
                default,
                description,
            },
        )
}

fn command() -> impl Strategy<Value = Command> {
    (
        name(),
        0u16..0x800,
        proptest::option::of(any::<u8>()),
        proptest::option::of(any::<u8>()),
        sec_hdr(),
        proptest::option::of(text()),
        proptest::collection::vec(argument(), 0..3),
        id_match(),
    )
        .prop_map(
            |(name, apid, service, subservice, secondary_header, description, args, id)| Command {
                name,
                apid,
                service,
                subservice,
                secondary_header,
                id,
                description,
                args,
            },
        )
}

fn dictionary() -> impl Strategy<Value = Dictionary> {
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
    let frame = proptest::option::of(
        (7u16..=2048, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(
            |(length, ocf, fecf, asm)| TmFrameConfig {
                length,
                ocf,
                fecf,
                asm,
            },
        ),
    );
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
    )
        .prop_map(
            |(
                mname,
                (ma, mi, pa),
                little,
                time_code,
                spacecraft_id,
                tm_frame,
                description,
                calibrations,
                packets,
                commands,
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
                    tm_frame,
                    description,
                },
                calibrations,
                packets,
                commands,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn dictionary_text_roundtrip(d in dictionary()) {
        let text = dict::to_string(&d);
        let back = dict::from_str(&text).map_err(|e| TestCaseError::fail(format!("{e}\n{text}")))?;
        prop_assert_eq!(&back, &d);
        prop_assert_eq!(dict::to_string(&back), text);
        // Lint never panics on arbitrary (often nonsensical) dictionaries.
        let _ = flightzen_core::lint::lint(&d);
    }
}
