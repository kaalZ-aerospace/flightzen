//! `explain` against the golden fixtures.

use flightzen_core::explain::{explain, Mode};
use flightzen_core::{dict, hex};

fn fixture(path: &str) -> Vec<u8> {
    let p = format!("{}/../../fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
    hex::decode(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn kz() -> flightzen_core::Dictionary {
    dict::from_str(include_str!("../../../fixtures/kz-sim-1.flightzen")).unwrap()
}

#[test]
fn every_parameter_is_explained() {
    let d = kz();
    let e = explain(&fixture("packets/nominal.hex"), Some(&d), Mode::Auto);
    assert!(e.problems.is_empty(), "{:?}", e.problems);
    for p in &d.packets {
        for f in &p.fields {
            let n = e
                .sections
                .iter()
                .flat_map(|s| &s.rows)
                .filter(|r| r.name == f.name)
                .count();
            assert_eq!(n, 2, "{} appears {n} times (two cycles expected)", f.name);
        }
    }
    let crc_rows: Vec<_> = e
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter(|r| r.name == "CRC-16-CCITT")
        .collect();
    assert_eq!(crc_rows.len(), 16);
    assert!(crc_rows.iter().all(|r| r.value == "matches"));
}

#[test]
fn rows_tile_the_application_data() {
    // Fields plus spare rows cover every bit exactly once, in order.
    let d = kz();
    let e = explain(&fixture("packets/nominal.hex"), Some(&d), Mode::Packets);
    for s in e
        .sections
        .iter()
        .filter(|s| s.title.starts_with("application data"))
    {
        let mut next = 0;
        for r in &s.rows {
            assert_eq!(r.bit, next, "{}: {}", s.title, r.name);
            next = r.bit + r.width as u64;
        }
        let octets: u64 = s.title["application data (".len()..]
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(next, octets * 8);
    }
}

#[test]
fn frames_match_packets() {
    let d = kz();
    let f = explain(&fixture("frames/nominal.hex"), Some(&d), Mode::Auto);
    assert!(f.problems.is_empty(), "{:?}", f.problems);
    let titles = |e: &flightzen_core::explain::Explanation| -> usize {
        e.sections
            .iter()
            .filter(|s| s.title.ends_with("primary header"))
            .count()
    };
    assert_eq!(titles(&f), 16);
    assert_eq!(
        f.sections
            .iter()
            .filter(|s| s.title.contains("TM transfer frame"))
            .count(),
        5
    );
}

#[test]
fn faults_are_reported() {
    let d = kz();
    let e = explain(&fixture("packets/faults.hex"), Some(&d), Mode::Packets);
    let all = e.problems.join("\n");
    for code in ["CRC_FAIL", "SEQ_GAP", "LEN_MISMATCH", "UNKNOWN_PACKET"] {
        assert!(all.contains(code), "missing {code} in\n{all}");
    }
    let e = explain(&fixture("frames/faults.hex"), Some(&d), Mode::Frames);
    let all = e.problems.join("\n");
    assert!(all.contains("frame 1: CRC_FAIL"), "{all}");
    assert!(all.contains("VC_FRAME_GAP"), "{all}");
}

#[test]
fn json_is_well_formed_enough() {
    let d = kz();
    let j = explain(&fixture("packets/commands.hex"), Some(&d), Mode::Auto).to_json();
    assert!(j.starts_with("{\"sections\":[{\"title\":\"packet 0 @ octet 0: PING"));
    assert!(j.ends_with("\"problems\":[]}"));
    assert_eq!(j.matches('{').count(), j.matches('}').count());
}
