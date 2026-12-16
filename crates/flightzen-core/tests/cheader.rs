//! C header import: the KZ-SIM-1 EPS packet written as flight-software C
//! structs (`fixtures/c/kz-sim-1-eps.h`) must decode the KZ-SIM-1 packet
//! fixtures to the same raw values and states as the reference dictionary;
//! `fixtures/c/kz-mini.h` covers alignment and little-endian edge cases.

use flightzen_core::cheader::{import, CHeaderOptions};
use flightzen_core::decode::{Decoder, Event};
use flightzen_core::eds::Source;
use flightzen_core::{dict, hex, lint, DataType, Dictionary, Endianness, Scalar, SecondaryHeader};
use std::collections::BTreeMap;

const EPS_H: &str = include_str!("../../../fixtures/c/kz-sim-1-eps.h");
const MINI_H: &str = include_str!("../../../fixtures/c/kz-mini.h");
const DICT: &str = include_str!("../../../fixtures/kz-sim-1.flightzen");
const NOMINAL: &str = include_str!("../../../fixtures/packets/nominal.hex");

fn src<'a>(label: &'a str, text: &'a str) -> Source<'a> {
    Source { label, text }
}

fn kz_opts() -> CHeaderOptions {
    let reference = dict::from_str(DICT).unwrap();
    CHeaderOptions {
        name: "KZ-SIM-1".into(),
        endianness: Some(Endianness::Big),
        time_code: reference.mission.time_code,
        ..CHeaderOptions::default()
    }
}

fn eps() -> (Dictionary, Vec<String>) {
    let r = import(&[src("kz-sim-1-eps.h", EPS_H)], kz_opts()).unwrap();
    (r.dictionary, r.notes)
}

#[test]
fn imports_the_annotated_structs() {
    let (d, notes) = eps();
    assert_eq!(d.packets.len(), 1);
    let p = &d.packets[0];
    assert_eq!((p.name.as_str(), p.apid), ("EPS_HK", 0x064));
    assert_eq!((p.service, p.subservice), (Some(3), Some(25)));
    assert_eq!(p.secondary_header, SecondaryHeader::PusTmV2);
    assert_eq!(
        p.description.as_deref(),
        Some("Electrical power system housekeeping.")
    );
    let c = &d.commands[0];
    assert_eq!(
        (c.name.as_str(), c.apid, c.subservice),
        ("EPS_SWITCH_ON", 0xC8, Some(1))
    );
    assert_eq!(c.secondary_header, SecondaryHeader::PusTcV2);
    let ch = &c.args[0];
    assert_eq!((ch.offset_bits, ch.ty), (0, DataType::Uint(8)));
    assert_eq!(ch.enumeration[3].label, "CH_PAYLOAD");
    assert_eq!(ch.description.as_deref(), Some("Power channel"));
    assert!(
        notes
            .iter()
            .any(|n| n.contains("used only as member types")),
        "{notes:?}"
    );
    let f = |n: &str| p.fields.iter().find(|f| f.name == n).unwrap();
    assert_eq!(f("batt_voltage").unit.as_deref(), Some("mV"));
    assert_eq!(
        f("batt_voltage").description.as_deref(),
        Some("battery voltage")
    );
    assert_eq!(
        f("batt_temp").description.as_deref(),
        Some("raw thermistor count")
    );
    assert_eq!(f("sa_7_current").unit.as_deref(), Some("mA"));
    let diags = lint::lint(&d);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
    let text = dict::to_string(&d);
    assert_eq!(dict::to_string(&dict::from_str(&text).unwrap()), text);
}

/// Every field as (offset, type, enum labels), in offset order.
fn layout(d: &Dictionary) -> Vec<(u32, DataType, Vec<String>)> {
    let p = d.packets.iter().find(|p| p.name == "EPS_HK").unwrap();
    let mut v: Vec<_> = p
        .fields
        .iter()
        .map(|f| {
            (
                f.offset_bits,
                f.ty,
                f.enumeration.iter().map(|e| e.label.clone()).collect(),
            )
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v
}

#[test]
fn eps_layout_matches_the_reference_bit_for_bit() {
    let (d, _) = eps();
    let reference = dict::from_str(DICT).unwrap();
    assert_eq!(layout(&d), layout(&reference));
}

/// Raw values and states of EPS_HK packets, keyed by field offset.
fn eps_values(d: &Dictionary) -> Vec<BTreeMap<u32, String>> {
    let p = d.packets.iter().find(|p| p.name == "EPS_HK").unwrap();
    let offset: BTreeMap<&str, u32> = p
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.offset_bits))
        .collect();
    let bytes = hex::decode(NOMINAL).unwrap();
    let mut dec = Decoder::new(d);
    dec.decode_packets(&bytes)
        .into_iter()
        .filter_map(|e| match e {
            Event::Packet(p) if p.definition.is_some_and(|d| d.name() == "EPS_HK") => Some(p),
            _ => None,
        })
        .map(|pk| {
            pk.values
                .iter()
                .filter_map(|v| {
                    let o = offset.get(v.name.as_ref())?;
                    Some((*o, format!("{:?}", (&v.raw, v.state))))
                })
                .collect()
        })
        .collect()
}

#[test]
fn decodes_nominal_packets_to_the_same_raw_values() {
    let (d, _) = eps();
    let reference = dict::from_str(DICT).unwrap();
    let want = eps_values(&reference);
    let got = eps_values(&d);
    assert!(!want.is_empty());
    assert_eq!(got[0].len(), 48);
    assert_eq!(got, want);
}

#[test]
fn natural_alignment_and_little_endian_bit_fields() {
    let opts = CHeaderOptions {
        endianness: Some(Endianness::Little),
        ..CHeaderOptions::default()
    };
    let r = import(&[src("kz-mini.h", MINI_H)], opts).unwrap();
    let p = &r.dictionary.packets[0];
    assert_eq!((p.name.as_str(), p.apid), ("MiniHk_t", 0x42));
    assert_eq!(p.secondary_header, SecondaryHeader::Custom);
    assert_eq!(p.id.as_ref().map(|i| i.value), Some(7));
    let at = |n: &str| {
        let f = p
            .fields
            .iter()
            .find(|f| f.name == n)
            .unwrap_or_else(|| panic!("{n}"));
        (f.offset_bits, f.ty)
    };
    // Primary header dropped; offsets rebased by 48 bits.
    assert!(p.fields.iter().all(|f| !f.name.starts_with("hdr")));
    assert_eq!(at("seconds"), (16, DataType::Uint(32)));
    assert_eq!(at("kind"), (48, DataType::Uint(8)));
    // Little-endian bit-fields fill from the least significant bit.
    assert_eq!(at("flags_a"), (61, DataType::Uint(3)));
    assert_eq!(at("flags_b"), (57, DataType::Uint(4)));
    assert_eq!(at("temp"), (64, DataType::Int(16)));
    // `cell_t cells[4]` folds into one `u16[4]` array.
    assert_eq!(at("cells"), (80, DataType::Array(Scalar::Uint(16), 4)));
    assert_eq!(at("rate_z"), (208, DataType::F32));
    assert_eq!(at("mode"), (240, DataType::Int(32)));
    // `char label[8]` is a fixed string; `big` is a `u8[100]` array.
    assert_eq!(at("label"), (272, DataType::Text(8)));
    assert_eq!(at("big"), (464, DataType::Array(Scalar::Uint(8), 100)));
    assert_eq!(at("t"), (400, DataType::F64));
    assert_eq!(at("last"), (1264, DataType::Uint(8)));
    let mode = p.fields.iter().find(|f| f.name == "mode").unwrap();
    assert_eq!(mode.enumeration[1].label, "MODE_B");
    assert!(
        r.notes.iter().any(|n| n.contains("union `raw`")),
        "{:?}",
        r.notes
    );
    let diags = lint::lint(&r.dictionary);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
}

#[test]
fn packets_chosen_from_options() {
    let mut opts = CHeaderOptions::default();
    opts.packets.insert("plain".into(), 0x10);
    let r = import(&[src("kz-mini.h", MINI_H)], opts).unwrap();
    let names: Vec<_> = r
        .dictionary
        .packets
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["MiniHk_t", "plain"]);
    let plain = &r.dictionary.packets[1];
    // Natural alignment: three octets of padding before the u32.
    assert_eq!(plain.fields[1].offset_bits, 32);
    assert!(r.notes.iter().any(|n| n.contains("big-endian assumed")));
}

#[test]
fn errors_name_the_file_and_line() {
    let cases = [
        (
            "struct a { long x; };\n/** @flightzen packet apid=1 */\nstruct b { long y; };",
            "`long` has no fixed size",
        ),
        (
            "/** @flightzen packet apid=1 */\nstruct b { uint8_t *p; };",
            "pointer",
        ),
        (
            "/** @flightzen packet apid=1 */\nstruct b { uint8_t v[N]; };",
            "cannot evaluate `N`",
        ),
        (
            "/** @flightzen packet apid=1 */\nstruct b { unknown_t v; };",
            "`unknown_t` is not defined",
        ),
        (
            "/** @flightzen packet */\nstruct b { uint8_t v; };",
            "needs apid",
        ),
        ("struct b { uint8_t v; };", "no struct is marked"),
        ("/* open", "unterminated comment"),
    ];
    for (text, want) in cases {
        let e = import(&[src("x.h", text)], CHeaderOptions::default()).unwrap_err();
        assert!(e.to_string().contains(want), "{text}: {e}");
        if want != "no struct is marked" {
            assert!(e.to_string().starts_with("x.h"), "{e}");
        }
    }
    let spans = "/** @flightzen packet apid=1 */\nstruct b { uint16_t a : 4; uint16_t b : 8; };";
    let le = CHeaderOptions {
        endianness: Some(Endianness::Little),
        ..CHeaderOptions::default()
    };
    let e = import(&[src("x.h", spans)], le).unwrap_err();
    assert!(e.message.contains("spans octets"), "{e}");
    let mut missing = CHeaderOptions::default();
    missing.packets.insert("nope".into(), 1);
    let e = import(&[src("x.h", MINI_H)], missing).unwrap_err();
    assert!(e.message.contains("`nope` not found"), "{e}");
}

#[test]
fn truncated_headers_never_panic() {
    for text in [EPS_H, MINI_H] {
        for end in (0..text.len()).filter(|&i| text.is_char_boundary(i)) {
            for endianness in [Endianness::Big, Endianness::Little] {
                let opts = CHeaderOptions {
                    endianness: Some(endianness),
                    ..CHeaderOptions::default()
                };
                let _ = import(&[src("t.h", &text[..end])], opts);
            }
        }
    }
}
