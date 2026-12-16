//! F Prime JSON dictionary import against a hand-written v4-style deployment
//! (`fixtures/fprime/kz-mini.json`) and a reference dictionary from NASA's
//! FPP test suite (`fixtures/fprime/fpp/`, Apache-2.0).

use flightzen_core::bits::Raw;
use flightzen_core::decode::{Decoder, Event};
use flightzen_core::fprime::{import, FprimeOptions};
use flightzen_core::{
    dict, lint, DataType, Dictionary, IdMatch, LenSource, Limits, Scalar, Version,
};

const MINI: &str = include_str!("../../../fixtures/fprime/kz-mini.json");
const FPP: &str = include_str!("../../../fixtures/fprime/fpp/FirstTopTopologyDictionary.json");

fn mini() -> (Dictionary, Vec<String>) {
    let r = import(MINI, FprimeOptions::default()).unwrap();
    (r.dictionary, r.notes)
}

fn at(d: &Dictionary, packet: &str, field: &str) -> (u32, DataType) {
    let p = d.packets.iter().find(|p| p.name == packet).unwrap();
    let f = p
        .fields
        .iter()
        .find(|f| f.name == field)
        .unwrap_or_else(|| panic!("{packet}.{field}"));
    (f.offset_bits, f.ty)
}

#[test]
fn imports_packets_events_and_commands() {
    let (d, notes) = mini();
    assert_eq!(d.mission.name, "Kz.Mini");
    assert_eq!(d.mission.version, Version::new(0, 3, 0));
    let got: Vec<_> = d
        .packets
        .iter()
        .map(|p| (p.name.as_str(), p.apid, p.id.as_ref().map(|i| i.value)))
        .collect();
    assert_eq!(
        got,
        [
            ("EpsHk", 4, Some(1)),
            ("AdcsHk", 4, Some(2)),
            ("Kz.eps.LowBatt", 2, Some(256)),
            ("Kz.eps.Msg", 2, Some(257)),
        ]
    );
    assert_eq!(d.commands.len(), 2);
    for want in [
        "orange limits of `Kz.eps.Temp`",
        "one-sided limits of `Kz.eps.Count`",
        "1 telemetry channel(s) outside packet sets",
        "1 parameter(s) not imported",
        "event `Kz.eps.Msg`: member(s) after `text` skipped",
        "command `Kz.eps.SEND`: member(s) after `label` skipped",
    ] {
        assert!(notes.iter().any(|n| n.contains(want)), "{want}: {notes:?}");
    }
    let diags = lint::lint(&d);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
    let text = dict::to_string(&d);
    assert!(text.contains("id = { field = \"packet_id\", value = 1 }"));
    assert_eq!(dict::to_string(&dict::from_str(&text).unwrap()), text);
}

#[test]
fn layout_follows_the_fprime_header() {
    let (d, _) = mini();
    // Descriptor u16, packet ID u16, time: base u16, context u8, seconds, useconds.
    assert_eq!(
        at(&d, "EpsHk", "packet_descriptor"),
        (0, DataType::Uint(16))
    );
    assert_eq!(at(&d, "EpsHk", "packet_id"), (16, DataType::Uint(16)));
    assert_eq!(at(&d, "EpsHk", "time_context"), (48, DataType::Uint(8)));
    assert_eq!(at(&d, "EpsHk", "time_useconds"), (88, DataType::Uint(32)));
    assert_eq!(at(&d, "EpsHk", "Kz.eps.Mode"), (120, DataType::Int(8)));
    // Struct members by index, member arrays as one `scalar[N]`, bool as u8.
    assert_eq!(at(&d, "EpsHk", "Kz.eps.Batt.voltage"), (128, DataType::F32));
    assert_eq!(
        at(&d, "EpsHk", "Kz.eps.Batt.cells"),
        (160, DataType::Array(Scalar::Uint(16), 4))
    );
    assert_eq!(
        at(&d, "EpsHk", "Kz.eps.Batt.healthy"),
        (224, DataType::Uint(8))
    );
    assert_eq!(at(&d, "EpsHk", "Kz.eps.Temp"), (232, DataType::F64));
    assert_eq!(at(&d, "EpsHk", "Kz.eps.Count"), (296, DataType::Uint(32)));
    // The string channel is `u16` count + `string[8]` counting from it.
    assert_eq!(
        at(&d, "EpsHk", "Kz.eps.Label_len"),
        (328, DataType::Uint(16))
    );
    assert_eq!(at(&d, "EpsHk", "Kz.eps.Label"), (344, DataType::Text(8)));
    assert_eq!(
        d.packets[0]
            .fields
            .iter()
            .find(|f| f.name == "Kz.eps.Label")
            .unwrap()
            .length,
        Some(LenSource::Member("Kz.eps.Label_len".into()))
    );
    let eps = &d.packets[0];
    let f = |n: &str| eps.fields.iter().find(|f| f.name == n).unwrap();
    assert_eq!(
        f("Kz.eps.Temp").limits,
        Some(Limits {
            warn: Some([-10.0, 40.0]),
            alarm: Some([-20.0, 60.0]),
        })
    );
    assert_eq!(f("Kz.eps.Count").limits, None);
    assert_eq!(f("Kz.eps.Mode").enumeration[0].raw, -1);
    assert_eq!(f("Kz.eps.Batt.healthy").enumeration[1].raw, 255);
    assert_eq!(
        f("Kz.eps.Temp").description.as_deref(),
        Some("Board temperature")
    );
    // `Rate` (f32[3]) and `Dump` (u8[100]) are single array fields.
    assert_eq!(
        at(&d, "AdcsHk", "Kz.adcs.Rate"),
        (120, DataType::Array(Scalar::F32, 3))
    );
    assert_eq!(
        at(&d, "AdcsHk", "Kz.adcs.Dump"),
        (216, DataType::Array(Scalar::Uint(8), 100))
    );
    // Events: 32-bit event ID; the member after a string cannot be placed.
    assert_eq!(at(&d, "Kz.eps.LowBatt", "voltage"), (136, DataType::F32));
    let msg = d.packets.iter().find(|p| p.name == "Kz.eps.Msg").unwrap();
    assert_eq!(msg.fields.last().unwrap().name, "text");
    assert!(msg.fields.iter().all(|f| f.name != "after"));
    // Commands: descriptor, 32-bit opcode (alias of an alias), then arguments.
    let set = &d.commands[0];
    assert_eq!(
        set.id,
        Some(IdMatch {
            field: "opcode".into(),
            value: 512
        })
    );
    let arg = |n: &str| set.args.iter().find(|a| a.name == n).unwrap();
    assert_eq!(
        (arg("opcode").offset_bits, arg("opcode").ty),
        (16, DataType::Uint(32))
    );
    assert_eq!(arg("opcode").default, Some(512.0));
    assert_eq!(arg("packet_descriptor").default, Some(0.0));
    assert_eq!(
        (arg("mode").offset_bits, arg("mode").ty),
        (48, DataType::Int(8))
    );
    // `label` imports as `label_len` + `string[16]`; `count` after it drops.
    let send = &d.commands[1];
    assert_eq!(send.args.len(), 4);
    let last = send.args.last().unwrap();
    assert_eq!((last.name.as_str(), last.ty), ("label", DataType::Text(16)));
    assert_eq!(last.length, Some(LenSource::Member("label_len".into())));
}

/// One unsegmented CCSDS telemetry space packet with no secondary header.
fn spp(apid: u16, count: u16, data: &[u8]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&apid.to_be_bytes());
    p.extend_from_slice(&(0xC000 | count).to_be_bytes());
    p.extend_from_slice(&((data.len() - 1) as u16).to_be_bytes());
    p.extend_from_slice(data);
    p
}

fn time() -> Vec<u8> {
    let mut t = vec![0, 2, 0]; // time base 2, context 0
    t.extend_from_slice(&1000u32.to_be_bytes());
    t.extend_from_slice(&500u32.to_be_bytes());
    t
}

#[test]
fn decodes_packets_told_apart_by_id() {
    let (d, _) = mini();
    let mut eps = vec![0, 4, 0, 1];
    eps.extend(time());
    eps.push(0xFF); // Mode = SAFE (-1)
    eps.extend_from_slice(&7.5f32.to_be_bytes());
    for c in [3300u16, 3301, 3302, 3303] {
        eps.extend_from_slice(&c.to_be_bytes());
    }
    eps.push(0xFF); // healthy
    eps.extend_from_slice(&45.0f64.to_be_bytes());
    eps.extend_from_slice(&7u32.to_be_bytes());
    // Label: a u16 character count, then that many octets.
    eps.extend_from_slice(&4u16.to_be_bytes());
    eps.extend_from_slice(b"ok!!");

    let mut adcs = vec![0, 4, 0, 2];
    adcs.extend(time());
    for r in [0.5f32, -0.25, 1.0] {
        adcs.extend_from_slice(&r.to_be_bytes());
    }
    adcs.extend_from_slice(&[0u8; 100]);

    let mut ev = vec![0, 2];
    ev.extend_from_slice(&256u32.to_be_bytes());
    ev.extend(time());
    ev.extend_from_slice(&6.0f32.to_be_bytes());

    let mut stream = spp(4, 0, &eps);
    stream.extend(spp(4, 1, &adcs));
    stream.extend(spp(2, 0, &ev));
    let mut dec = Decoder::new(&d);
    let pkts: Vec<_> = dec
        .decode_packets(&stream)
        .into_iter()
        .filter_map(|e| match e {
            Event::Packet(p) => Some(p),
            _ => None,
        })
        .collect();
    let names: Vec<String> = pkts
        .iter()
        .map(|p| p.definition.unwrap().name().to_string())
        .collect();
    assert_eq!(names, ["EpsHk", "AdcsHk", "Kz.eps.LowBatt"]);
    for p in &pkts {
        assert!(
            p.anomalies.is_empty(),
            "{}: {:?}",
            p.definition.unwrap().name(),
            p.anomalies
        );
    }
    let v = |i: usize, n: &str| pkts[i].values.iter().find(|v| v.name == n).unwrap().clone();
    let elem = |i: usize, n: &str, ix: u16| {
        pkts[i]
            .values
            .iter()
            .find(|v| v.name == n && v.index == Some(ix))
            .unwrap()
            .clone()
    };
    assert_eq!(v(0, "Kz.eps.Mode").state, Some("SAFE"));
    assert_eq!(elem(0, "Kz.eps.Batt.cells", 3).raw, Raw::Uint(3303));
    assert_eq!(v(0, "Kz.eps.Batt.healthy").state, Some("TRUE"));
    assert_eq!(v(0, "Kz.eps.Temp").eng, Some(45.0));
    assert!(v(0, "Kz.eps.Temp").limit.is_some());
    assert_eq!(v(0, "Kz.eps.Count").raw, Raw::Uint(7));
    assert_eq!(v(0, "Kz.eps.Label").raw, Raw::Text("ok!!".into()));
    assert_eq!(v(0, "time_seconds").raw, Raw::Uint(1000));
    assert_eq!(elem(1, "Kz.adcs.Rate", 1).eng, Some(-0.25));
    assert_eq!(v(2, "voltage").eng, Some(6.0));
}

#[test]
fn reads_the_fpp_reference_dictionary() {
    let r = import(FPP, FprimeOptions::default()).unwrap();
    let d = &r.dictionary;
    assert_eq!(d.mission.name, "Module1.FirstTop");
    // This configuration has a 32-bit packet descriptor (FwPacketDescriptorType = BaseIdType).
    assert_eq!(
        at(d, "MyTlmPacket1", "packet_descriptor"),
        (0, DataType::Uint(32))
    );
    assert_eq!(
        at(d, "MyTlmPacket1", "Module1.myFirstC1.TlmChannel1"),
        (136, DataType::F64)
    );
    assert_eq!(
        at(d, "MyTlmPacket1", "Module1.myFirstC1.TlmChannel2"),
        (200, DataType::F32)
    );
    let p = &d.packets[0];
    assert_eq!(p.apid, 4);
    assert_eq!(
        p.fields[6].limits,
        Some(Limits {
            warn: Some([-1.1, 1.1]),
            alarm: Some([-3.3, 3.3]),
        })
    );
    assert_eq!(d.packets.iter().filter(|p| p.apid == 2).count(), 6);
    assert_eq!(d.commands.len(), 17);
    // No ComCfg.Apid enum in this dictionary: the v4 defaults are used and said so.
    assert!(r
        .notes
        .iter()
        .any(|n| n.contains("ComCfg.Apid.FW_PACKET_PACKETIZED_TLM")));
    let diags = lint::lint(d);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
}

#[test]
fn options_and_errors() {
    let opts = FprimeOptions {
        name: Some("OTHER".into()),
        version: Some(Version::new(2, 0, 0)),
    };
    let d = import(MINI, opts).unwrap().dictionary;
    assert_eq!(
        (d.mission.name.as_str(), d.mission.version.major),
        ("OTHER", 2)
    );
    let e = import("{\"a\": 1}", FprimeOptions::default()).unwrap_err();
    assert!(e.message.contains("expected an F Prime"), "{e}");
    let e = import("{\n\"metadata\": {},\n}", FprimeOptions::default()).unwrap_err();
    assert_eq!(e.line, 3, "{e}");
    let undefined = MINI.replace(
        "\"Kz.Batt\", \"kind\": \"qualifiedIdentifier\"",
        "\"Kz.Nope\", \"kind\": \"qualifiedIdentifier\"",
    );
    let e = import(&undefined, FprimeOptions::default()).unwrap_err();
    assert!(e.message.contains("`Kz.Nope` is not defined"), "{e}");
}
