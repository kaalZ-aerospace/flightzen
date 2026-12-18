//! Golden vectors: the Rust decoder against fixtures produced by an
//! independent Python encoder (`fixtures/tools/gen_fixtures.py`).

use flightzen_core::bits::Raw;
use flightzen_core::decode::{DecodedPacket, Decoder, Event};
use flightzen_core::{dict, hex, Dictionary};

const DICT: &str = include_str!("../../../fixtures/kz-sim-1.flightzen");

fn dictionary() -> Dictionary {
    dict::from_str(DICT).unwrap()
}

fn fixture(path: &str) -> String {
    let p = format!("{}/../../fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn rows(path: &str) -> Vec<Vec<String>> {
    fixture(path)
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

fn packets<'d>(events: Vec<Event<'d>>) -> Vec<DecodedPacket<'d>> {
    events
        .into_iter()
        .filter_map(|e| match e {
            Event::Packet(p) => Some(p),
            Event::Anomaly { .. } => None,
        })
        .collect()
}

fn raw_str(r: Raw) -> String {
    match r {
        Raw::Uint(u) => u.to_string(),
        Raw::Int(i) => i.to_string(),
        Raw::Float(f) => format!("{f:?}"),
        Raw::Text(s) => s,
        Raw::Bytes(h) => h,
    }
}

/// Checks every expected value row against decoded packets (bit-exact eng).
fn check_values(decoded: &[DecodedPacket<'_>], expected: &[Vec<String>]) {
    let mut n = 0;
    for r in expected {
        let idx: usize = r[0].parse().unwrap();
        let p = &decoded[idx];
        assert!(p.anomalies.is_empty(), "packet {idx}: {:?}", p.anomalies);
        assert_eq!(p.definition.unwrap().name(), r[1], "packet {idx}");
        assert_eq!(p.header.apid.to_string(), r[2]);
        assert_eq!(p.header.seq_count.to_string(), r[3]);
        assert_eq!(p.onboard_time.unwrap().tai_ns.to_string(), r[4]);
        let v = p
            .values
            .iter()
            .find(|v| v.name == r[5])
            .unwrap_or_else(|| panic!("packet {idx}: no value {}", r[5]));
        assert_eq!(raw_str(v.raw.clone()), r[6], "{} raw", r[5]);
        match v.eng {
            Some(e) => assert_eq!(e, r[7].parse::<f64>().unwrap(), "{} eng", r[5]),
            None => assert_eq!(r[7], "", "{} eng", r[5]),
        }
        assert_eq!(v.state.unwrap_or(""), r[8], "{} state", r[5]);
        assert_eq!(v.limit.map_or("", |l| l.as_str()), r[9], "{} limit", r[5]);
        n += 1;
    }
    assert!(n > 300, "only {n} values checked");
}

#[test]
fn nominal_packets() {
    let d = dictionary();
    let bytes = hex::decode(&fixture("packets/nominal.hex")).unwrap();
    let decoded = packets(Decoder::new(&d).decode_packets(&bytes));
    assert_eq!(decoded.len(), 16);
    let expected = rows("packets/nominal.expected.tsv");
    check_values(&decoded, &expected);
    // Every dictionary parameter appears in the golden set.
    let names: std::collections::BTreeSet<_> = expected.iter().map(|r| r[5].as_str()).collect();
    assert_eq!(names.len(), d.parameter_count());
}

#[test]
fn nominal_frames_match_packets() {
    let d = dictionary();
    let cfg = d.mission.frame.unwrap();
    let bytes = hex::decode(&fixture("frames/nominal.hex")).unwrap();
    let events = Decoder::new(&d).decode_frames(&bytes, &cfg);
    assert!(
        events.iter().all(|e| matches!(e, Event::Packet(_))),
        "{:?}",
        events
            .iter()
            .filter(|e| !matches!(e, Event::Packet(_)))
            .collect::<Vec<_>>()
    );
    let decoded = packets(events);
    assert_eq!(decoded.len(), 16);
    check_values(&decoded, &rows("packets/nominal.expected.tsv"));
}

#[test]
fn fault_packets() {
    let d = dictionary();
    let bytes = hex::decode(&fixture("packets/faults.hex")).unwrap();
    let decoded = packets(Decoder::new(&d).decode_packets(&bytes));
    let expected = rows("packets/faults.expected.tsv");
    assert_eq!(decoded.len(), expected.len());
    for (p, r) in decoded.iter().zip(&expected) {
        assert_eq!(p.header.apid.to_string(), r[1]);
        assert_eq!(p.header.seq_count.to_string(), r[2]);
        let mut got: Vec<&str> = p.anomalies.iter().map(|a| a.code()).collect();
        got.dedup();
        let want: Vec<&str> = r
            .get(3)
            .map_or(vec![], |s| s.split(',').filter(|s| !s.is_empty()).collect());
        assert_eq!(got, want, "packet {}", r[0]);
    }
}

#[test]
fn fault_frames() {
    let d = dictionary();
    let cfg = d.mission.frame.unwrap();
    let bytes = hex::decode(&fixture("frames/faults.hex")).unwrap();
    let events = Decoder::new(&d).decode_frames(&bytes, &cfg);
    for r in rows("frames/faults.expected.tsv") {
        let idx: usize = r[0].parse().unwrap();
        assert!(
            events.iter().any(|e| matches!(e,
                Event::Anomaly { position, anomaly } if *position == idx && anomaly.code() == r[1])),
            "missing {} at frame {idx}",
            r[1]
        );
    }
    // Packets that survive frame loss decode cleanly.
    let decoded = packets(events);
    assert!(!decoded.is_empty());
    assert!(decoded.iter().all(|p| p.anomalies.is_empty()));
}

#[test]
fn commands() {
    let d = dictionary();
    let bytes = hex::decode(&fixture("packets/commands.hex")).unwrap();
    let decoded = packets(Decoder::new(&d).decode_packets(&bytes));
    for r in rows("packets/commands.expected.tsv") {
        let idx: usize = r[0].parse().unwrap();
        let p = &decoded[idx];
        assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
        assert!(p.header.is_telecommand);
        assert_eq!(p.definition.unwrap().name(), r[1]);
        if r[2].is_empty() {
            assert!(p.values.is_empty());
            continue;
        }
        let v = p.values.iter().find(|v| v.name == r[2]).unwrap();
        assert_eq!(raw_str(v.raw.clone()), r[3]);
        match v.eng {
            Some(e) => assert_eq!(e, r[4].parse::<f64>().unwrap()),
            None => assert_eq!(r[4], ""),
        }
        assert_eq!(v.state.unwrap_or(""), r.get(5).map_or("", String::as_str));
    }
}

#[test]
fn decoding_is_deterministic() {
    let d = dictionary();
    let bytes = hex::decode(&fixture("packets/nominal.hex")).unwrap();
    let a = format!("{:?}", Decoder::new(&d).decode_packets(&bytes));
    let b = format!("{:?}", Decoder::new(&d).decode_packets(&bytes));
    assert_eq!(a, b);
}

/// A `length = "packet"` member whose remaining bits do not fill a whole
/// element drops the tail under `PARTIAL_TAIL`, never silently.
#[test]
fn partial_tail_anomaly() {
    let d = dict::from_str(
        r#"
[mission]
name = "PT"
version = "1.0.0"
endianness = "big"
[[packet]]
name = "P"
apid = 0x060
secondary_header = "none"
  [[packet.field]]
  name = "w"
  offset_bits = 0
  type = "u8"
  [[packet.field]]
  name = "quat"
  offset_bits = 8
  type = "f32[4]"
  length = "packet"
"#,
    )
    .unwrap();
    // 8-octet header + w + 9 octets: two whole elements, 8 bits of tail.
    let mut pkt = vec![0x00, 0x60, 0xC0, 0x00, 0x00, 0x09];
    pkt.extend_from_slice(&[0x01, 0x3F, 0x80, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0xFF]);
    let mut dec = Decoder::new(&d);
    let events = dec.decode_packets(&pkt);
    let ps = packets(events);
    assert_eq!(ps.len(), 1);
    let p = &ps[0];
    assert_eq!(
        p.anomalies.iter().map(|a| a.code()).collect::<Vec<_>>(),
        vec!["PARTIAL_TAIL"]
    );
    let quat: Vec<f64> = p
        .values
        .iter()
        .filter(|v| v.name == "quat")
        .map(|v| v.raw.as_f64())
        .collect();
    assert_eq!(quat, vec![1.0, 2.0]);
    // A u8[N] rest-of-packet member still absorbs its whole room.
    let d = dict::from_str(
        r#"
[mission]
name = "PT"
version = "1.0.0"
endianness = "big"
[[packet]]
name = "P"
apid = 0x060
secondary_header = "none"
  [[packet.field]]
  name = "blob"
  offset_bits = 0
  type = "u8[8]"
  length = "packet"
"#,
    )
    .unwrap();
    let mut pkt = vec![0x00, 0x60, 0xC0, 0x00, 0x00, 0x02];
    pkt.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
    let mut dec = Decoder::new(&d);
    let ps = packets(dec.decode_packets(&pkt));
    assert!(ps[0].anomalies.is_empty());
    assert_eq!(ps[0].values.len(), 3);
}
