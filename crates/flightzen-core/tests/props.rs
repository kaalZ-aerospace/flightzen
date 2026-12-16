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

mod common;
use common::{data_type, dictionary, raw_for};

fn kz() -> &'static Dictionary {
    static D: OnceLock<Dictionary> = OnceLock::new();
    D.get_or_init(|| dict::from_str(include_str!("../../../fixtures/kz-sim-1.flightzen")).unwrap())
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
    fn bits_roundtrip((ty, raw) in data_type()
                          .prop_filter("one raw per member, fits the buffer",
                                       |t| t.count().is_none() && t.bits() <= 64)
                          .prop_flat_map(|t| (Just(t), raw_for(t))),
                      offset in 0u64..40, little: bool, noise: [u8; 16]) {
        let endian = if little { Endianness::Little } else { Endianness::Big };
        let octet_ty = ty.is_text() || matches!(ty, DataType::Bytes(_));
        let offset = if octet_ty || (little && ty.bits() > 8) {
            if !octet_ty && ty.bits() % 8 != 0 { return Ok(()); }
            offset / 8 * 8
        } else { offset };
        // Writing must not disturb neighbouring bits.
        let mut buf = noise;
        bits::write(&mut buf, offset, ty, endian, raw.clone()).unwrap();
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
                _ => continue,
            };
            bits::write(&mut user, f.offset_bits as u64, f.ty, f.endianness.unwrap_or(d.mission.endianness), r.clone()).unwrap();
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
            prop_assert_eq!(&v.raw, r, "{}", f.name);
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
            ex.push(&frame.view(), &mut ev);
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
        let cfg = d.mission.frame.unwrap();
        let _ = Decoder::new(d).decode_frames(&bytes, &cfg);
        for mode in [Mode::Auto, Mode::Packets, Mode::Frames] {
            let _ = explain(&bytes, Some(d), mode).to_text();
            let _ = explain(&bytes, None, mode).to_json();
        }
        for len in [7u16, 8, 13, 64] {
            for (ocf, fecf, asm) in [(false, false, false), (true, true, true), (false, true, false)] {
                let cfg = TmFrameConfig { length: len, ocf, fecf, asm };
                let _ = TmFrame::parse(&bytes, &cfg);
                let _ = Decoder::new(d).decode_frames(&bytes, &FrameConfig::Tm(cfg));
                for (insert_zone, fhec) in [(0u8, false), (7, true)] {
                    let acfg = AosFrameConfig { length: len, insert_zone, fhec, ocf, fecf, asm };
                    let _ = flightzen_core::aos::AosFrame::parse(&bytes, &acfg);
                    let _ = Decoder::new(d).decode_frames(&bytes, &FrameConfig::Aos(acfg));
                }
                for seg_hdr in [false, true] {
                    let tcfg = TcFrameConfig { length: len, fecf, asm, seg_hdr };
                    let _ = flightzen_core::tc::TcFrame::parse(&bytes, &tcfg);
                    let _ = Decoder::new(d).decode_frames(&bytes, &FrameConfig::Tc(tcfg));
                }
                for (vc_count_octets, uf) in [(0u8, flightzen_core::model::UslpFecf::None), (4, flightzen_core::model::UslpFecf::Crc16), (7, flightzen_core::model::UslpFecf::Crc32)] {
                    let ucfg = flightzen_core::model::UslpFrameConfig {
                        length: len.max(9), insert_zone: 0, vc_count_octets, map_id: 0,
                        uplink: false, fecf: uf, truncated_length: Some(8), asm,
                    };
                    let _ = flightzen_core::uslp::UslpFrame::parse(&bytes, &ucfg);
                    let _ = Decoder::new(d).decode_frames(&bytes, &FrameConfig::Uslp(ucfg));
                }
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
                Decoder::new(d).decode_frames(&b, &d.mission.frame.unwrap())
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
