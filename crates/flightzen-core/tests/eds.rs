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
    // 6-octet secondary header: Seconds u32, Subseconds u16; then the payload
    // as one `HousekeepingTlm_Payload` record.
    assert_eq!(at("Seconds"), (0, DataType::Uint(32)));
    assert_eq!(at("Subseconds"), (32, DataType::Uint(16)));
    let payload = hk.fields.iter().find(|f| f.name == "Payload").unwrap();
    assert_eq!(payload.offset_bits, 48);
    assert_eq!(payload.ty, DataType::Record);
    assert_eq!(
        payload.type_ref.as_ref().map(|t| t.name.as_str()),
        Some("HousekeepingTlm_Payload")
    );
    // The record's members keep their cFE offsets, relative to the payload.
    let ty = d
        .types
        .iter()
        .find(|t| t.name == "HousekeepingTlm_Payload")
        .unwrap();
    let tat = |n: &str| {
        let f = ty.fields.iter().find(|f| f.name == n).unwrap();
        (f.offset_bits, f.ty)
    };
    assert_eq!(tat("CommandCounter"), (0, DataType::Uint(8)));
    assert_eq!(tat("CommandErrorCounter"), (8, DataType::Uint(8)));
    assert_eq!(tat("CFECoreChecksum"), (16, DataType::Uint(16)));
    assert_eq!(tat("CFEMajorVersion"), (32, DataType::Uint(8)));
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
        .map(|f| (f.offset_bits as u64 + d.member_bits(f.ty, f.type_ref.as_ref())) as usize)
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
    assert_eq!(raw("Payload.CommandCounter"), Raw::Uint(7));
    assert_eq!(raw("Payload.CommandErrorCounter"), Raw::Uint(1));
    assert_eq!(raw("Payload.CFECoreChecksum"), Raw::Uint(0xBEEF));
    assert_eq!(raw("Payload.CFEMajorVersion"), Raw::Uint(7));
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
    let d = &r.dictionary;
    let p = &d.packets[0];
    assert_eq!((p.name.as_str(), p.apid), ("KZ_MINI_HK_TLM", 0x42));
    // The cFE header inlines; `Hk_Payload` becomes the `Payload` record.
    let payload = p.fields.iter().find(|f| f.name == "Payload").unwrap();
    assert_eq!(payload.offset_bits, 48);
    assert_eq!(payload.ty, DataType::Record);
    let hk = d
        .types
        .iter()
        .find(|t| t.name == "Hk_Payload")
        .expect("Hk_Payload type");
    let tf = |n: &str| hk.fields.iter().find(|f| f.name == n).unwrap();
    // `Status` is itself a record member of `Hk_Payload`.
    let status = tf("Status");
    assert_eq!(status.offset_bits, 0);
    assert_eq!(status.ty, DataType::Record);
    assert_eq!(
        status.type_ref.as_ref().map(|t| t.name.as_str()),
        Some("Status")
    );
    let st = d.types.iter().find(|t| t.name == "Status").unwrap();
    let sf = |n: &str| st.fields.iter().find(|f| f.name == n).unwrap();
    assert_eq!(sf("Mode").offset_bits, 0);
    assert_eq!(sf("Mode").enumeration.len(), 2);
    assert_eq!(sf("Heater").offset_bits, 3);
    // 4 bits of padding inside `Status`, then the 4-cell little-endian
    // array (alias of i16le) as one `i16[4]` field.
    assert_eq!(tf("Cells").offset_bits, 8);
    assert_eq!(tf("Cells").ty, DataType::Array(Scalar::Int(16), 4));
    assert_eq!(tf("Cells").endianness, Some(Endianness::Little));
    assert_eq!((tf("Temp").offset_bits, tf("Temp").ty), (72, DataType::F64));
    assert_eq!(tf("Temp").description.as_deref(), Some("Board temperature"));
    assert_eq!(tf("Count").offset_bits, 136);
    // Decoded keys are dotted leaf paths.
    let dec = {
        // APID 0x42 in the primary header's low 11 bits.
        let mut pkt = vec![0x08u8, 0x42, 0xC0, 0x01, 0x00, 0x00];
        // Primary header (6) + field offsets are relative to what follows;
        // the `Payload` record sits at bit 48 and spans `Hk_Payload`.
        let span = (payload.offset_bits as u64
            + d.member_bits(DataType::Record, payload.type_ref.as_ref()))
            as usize
            / 8;
        pkt.resize(6 + span, 0);
        let len = (pkt.len() - 7) as u16;
        pkt[4..6].copy_from_slice(&len.to_be_bytes());
        let mut dec = Decoder::new(d);
        dec.decode_packets(&pkt)
            .into_iter()
            .find_map(|e| match e {
                Event::Packet(p) => Some(p),
                _ => None,
            })
            .unwrap()
    };
    assert!(dec.values.iter().any(|v| v.name == "Payload.Status.Mode"));
    assert!(dec
        .values
        .iter()
        .any(|v| v.name == "Payload.Cells" && v.index == Some(0)));
    assert!(dec.values.iter().any(|v| v.name == "Payload.Temp"));
}

#[test]
fn flatten_keeps_joined_names() {
    let opts = EdsOptions {
        flatten: true,
        ..EdsOptions::default()
    };
    let r = import(&[fixture!("kz-mini.xml")], opts).unwrap();
    let d = &r.dictionary;
    assert!(d.types.is_empty());
    let p = &d.packets[0];
    let f = |n: &str| p.fields.iter().find(|f| f.name == n).unwrap();
    // The v0.3 `_`-joined names, exactly as before `[[type]]`.
    assert_eq!(f("Status_Mode").offset_bits, 48);
    assert_eq!(f("Status_Mode").enumeration.len(), 2);
    assert_eq!(f("Status_Heater").offset_bits, 51);
    assert_eq!(f("Cells").offset_bits, 56);
    assert_eq!(f("Cells").ty, DataType::Array(Scalar::Int(16), 4));
    assert_eq!(f("Cells").endianness, Some(Endianness::Little));
    assert_eq!((f("Temp").offset_bits, f("Temp").ty), (120, DataType::F64));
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
