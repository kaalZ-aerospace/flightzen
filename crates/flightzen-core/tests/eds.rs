//! EDS import against NASA cFE's own data sheets and sample mission
//! configuration (`fixtures/eds/cfe/`, Apache-2.0), plus a small synthetic
//! edge-case sheet.

use flightzen_core::decode::{Decoder, Event};
use flightzen_core::eds::{import, EdsOptions, Source};
use flightzen_core::{bits::Raw, lint, DataType, Dictionary, Endianness, Scalar};

macro_rules! fixture {
    ($p:literal) => {
        Source {
            label: $p,
            text: include_str!(concat!("../../../fixtures/eds/", $p)),
        }
    };
}

fn cfe_sources() -> Vec<Source<'static>> {
    vec![
        fixture!("cfe/cfe_es.xml"),
        fixture!("cfe/cfe_time.xml"),
        fixture!("cfe/base_types.xml"),
        fixture!("cfe/cfe_resourceid.xml"),
        fixture!("cfe/config.xml"),
        fixture!("cfe/cfe-topicids.xml"),
    ]
}

fn cfe() -> (Dictionary, Vec<String>) {
    let r = import(&cfe_sources(), EdsOptions::default()).unwrap();
    (r.dictionary, r.notes)
}

#[test]
fn imports_cfe_telemetry_with_topic_ids() {
    let (d, notes) = cfe();
    let got: Vec<_> = d
        .packets
        .iter()
        .map(|p| (p.name.as_str(), p.apid))
        .collect();
    // TELEMETRY_BASE_TOPICID = 1 + 4 + 4 + 256 = 265 (0x109) in cfe-topicids.xml.
    assert_eq!(
        got,
        [
            ("CFE_ES_HK_TLM", 0x109),
            ("CFE_TIME_HK_TLM", 0x10E),
            ("CFE_TIME_DIAG_TLM", 0x10F),
            ("CFE_ES_APP_TLM", 0x114),
            ("CFE_ES_MEMSTATS_TLM", 0x119),
        ]
    );
    assert_eq!(d.mission.name, "CFE_ES");
    assert_eq!(d.mission.spacecraft_id, Some(66));
    assert!(d.commands.is_empty());
    assert!(notes
        .iter()
        .any(|n| n.contains("telecommand interface(s) skipped")));
    assert!(notes.iter().any(|n| n.contains("TopicIds")));
    let diags = lint::lint(&d);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
}

#[test]
fn es_housekeeping_layout_follows_the_cfe_header() {
    let (d, _) = cfe();
    let hk = d
        .packets
        .iter()
        .find(|p| p.name == "CFE_ES_HK_TLM")
        .unwrap();
    let at = |n: &str| {
        let f = hk.fields.iter().find(|f| f.name == n).unwrap();
        (f.offset_bits, f.ty)
    };
    // 6-octet secondary header: Seconds u32, Subseconds u16; then the payload.
    assert_eq!(at("Seconds"), (0, DataType::Uint(32)));
    assert_eq!(at("Subseconds"), (32, DataType::Uint(16)));
    assert_eq!(at("CommandCounter"), (48, DataType::Uint(8)));
    assert_eq!(at("CommandErrorCounter"), (56, DataType::Uint(8)));
    assert_eq!(at("CFECoreChecksum"), (64, DataType::Uint(16)));
    assert_eq!(at("CFEMajorVersion"), (80, DataType::Uint(8)));
}

#[test]
fn decodes_a_built_es_housekeeping_packet() {
    let (d, _) = cfe();
    // Primary header: TM, secondary header flag, APID 0x109, unsegmented, count 1.
    let mut pkt = vec![0x09, 0x09, 0xC0, 0x01, 0x00, 0x00];
    pkt.extend_from_slice(&[0x00, 0x00, 0x01, 0x00]); // Seconds = 256
    pkt.extend_from_slice(&[0x80, 0x00]); // Subseconds
    pkt.extend_from_slice(&[7, 1, 0xBE, 0xEF, 7, 0]); // counters, checksum, cFE 7.0
    let hk = d
        .packets
        .iter()
        .find(|p| p.name == "CFE_ES_HK_TLM")
        .unwrap();
    let end = hk
        .fields
        .iter()
        .map(|f| (f.offset_bits + f.ty.bits()) as usize)
        .max()
        .unwrap()
        / 8;
    pkt.resize(6 + end, 0);
    let len = (pkt.len() - 7) as u16;
    pkt[4..6].copy_from_slice(&len.to_be_bytes());
    let mut dec = Decoder::new(&d);
    let events = dec.decode_packets(&pkt);
    let p = events
        .iter()
        .find_map(|e| match e {
            Event::Packet(p) => Some(p),
            _ => None,
        })
        .unwrap();
    assert_eq!(p.definition.unwrap().name(), "CFE_ES_HK_TLM");
    let raw = |n: &str| p.values.iter().find(|v| v.name == n).unwrap().raw.clone();
    assert_eq!(raw("Seconds"), Raw::Uint(256));
    assert_eq!(raw("CommandCounter"), Raw::Uint(7));
    assert_eq!(raw("CommandErrorCounter"), Raw::Uint(1));
    assert_eq!(raw("CFECoreChecksum"), Raw::Uint(0xBEEF));
    assert_eq!(raw("CFEMajorVersion"), Raw::Uint(7));
    assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
}

#[test]
fn defines_come_from_files_or_options() {
    // Without the topic ID file, packets are skipped with the missing define named.
    let mut partial = cfe_sources();
    partial.retain(|s| s.label != "cfe/cfe-topicids.xml");
    let r = import(&partial, EdsOptions::default()).unwrap();
    assert!(r.dictionary.packets.is_empty());
    assert!(
        r.notes
            .iter()
            .any(|n| n.contains("CFE_MISSION/ES_HK_TLM_TOPICID")),
        "{:?}",
        r.notes
    );
    // An option fills it in and wins over files.
    let mut opts = EdsOptions::default();
    opts.defines
        .insert("CFE_MISSION/ES_HK_TLM_TOPICID".into(), "0x20".into());
    let d = import(&partial, opts).unwrap().dictionary;
    assert_eq!(d.packets.len(), 1);
    assert_eq!(d.packets[0].apid, 0x20);
}

#[test]
fn edge_cases_padding_arrays_aliases_little_endian() {
    let r = import(&[fixture!("kz-mini.xml")], EdsOptions::default()).unwrap();
    let p = &r.dictionary.packets[0];
    assert_eq!((p.name.as_str(), p.apid), ("KZ_MINI_HK_TLM", 0x42));
    let f = |n: &str| p.fields.iter().find(|f| f.name == n).unwrap();
    assert_eq!(f("Status_Mode").offset_bits, 48);
    assert_eq!(f("Status_Mode").enumeration.len(), 2);
    assert_eq!(f("Status_Heater").offset_bits, 51);
    // 4 bits of padding, then the 4-cell little-endian array (alias of i16le)
    // as one `i16[4]` field.
    assert_eq!(f("Cells").offset_bits, 56);
    assert_eq!(f("Cells").ty, DataType::Array(Scalar::Int(16), 4));
    assert_eq!(f("Cells").endianness, Some(Endianness::Little));
    assert_eq!((f("Temp").offset_bits, f("Temp").ty), (120, DataType::F64));
    assert_eq!(f("Temp").description.as_deref(), Some("Board temperature"));
    assert_eq!(f("Count").offset_bits, 184);
}

#[test]
fn reports_errors_with_file_and_line() {
    let bad_root = Source {
        label: "a.xml",
        text: "<SpaceSystem/>",
    };
    let e = import(&[bad_root], EdsOptions::default()).unwrap_err();
    assert_eq!(e.file, "a.xml");
    assert!(e.message.contains("expected EDS"), "{e}");
    let broken = Source {
        label: "b.xml",
        text: "<PackageFile>\n<Package>",
    };
    let e = import(&[broken], EdsOptions::default()).unwrap_err();
    assert!(e.to_string().starts_with("b.xml:"), "{e}");
    let empty = Source {
        label: "c.xml",
        text: "<DesignParameters/>",
    };
    assert!(import(&[empty], EdsOptions::default()).is_err());
}
