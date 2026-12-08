//! XTCE import against the hand-written KZ-SIM-1 EPS subset
//! (`fixtures/xtce/kz-sim-1-eps.xml`): the imported dictionary must decode
//! the KZ-SIM-1 packet fixtures to exactly the same values as the reference
//! `.flightzen` dictionary.

use flightzen_core::decode::{Decoder, Event, Value};
use flightzen_core::xtce::{import, XtceOptions};
use flightzen_core::{dict, hex, lint, DataType, Dictionary, SecondaryHeader, Version};

const XTCE: &str = include_str!("../../../fixtures/xtce/kz-sim-1-eps.xml");
const DICT: &str = include_str!("../../../fixtures/kz-sim-1.flightzen");
const NOMINAL: &str = include_str!("../../../fixtures/packets/nominal.hex");

/// PUS-C TM secondary header with CUC 4+2: 13 octets.
const PUS_TM_BITS: u32 = 104;

fn imported() -> Dictionary {
    import(XTCE, XtceOptions::default()).unwrap().dictionary
}

#[test]
fn imports_mission_packets_and_commands() {
    let r = import(XTCE, XtceOptions::default()).unwrap();
    let d = &r.dictionary;
    assert_eq!(d.mission.name, "KZ-SIM-1");
    assert_eq!(d.mission.version, Version::new(1, 0, 0));
    let names: Vec<_> = d
        .packets
        .iter()
        .map(|p| (p.name.as_str(), p.apid))
        .collect();
    assert_eq!(names, [("EPS_HK", 0x064), ("DEBUG_DUMP", 0x1F0)]);
    // EPS_HK's base containers include the PUS header; DEBUG_DUMP's do not.
    assert_eq!(d.packets[0].secondary_header, SecondaryHeader::Custom);
    assert_eq!(d.packets[1].secondary_header, SecondaryHeader::None);
    assert_eq!(d.commands.len(), 1);
    assert!(r.notes.iter().any(|n| n.contains("StringParameterType")));
    assert!(r.notes.iter().any(|n| n.contains("pus_service")));
    // The skipped 32-bit string still moves later fields along.
    let dbg = &d.packets[1];
    assert_eq!(dbg.fields.len(), 1);
    assert_eq!(dbg.fields[0].offset_bits, 32);
    let diags = lint::lint(d);
    assert_eq!(lint::error_count(&diags), 0, "{diags:?}");
    // Canonical writer round-trips the imported dictionary.
    let text = dict::to_string(d);
    assert_eq!(dict::to_string(&dict::from_str(&text).unwrap()), text);
}

#[test]
fn eps_fields_match_the_reference_dictionary() {
    let x = imported();
    let reference = dict::from_str(DICT).unwrap();
    let want = reference
        .packets
        .iter()
        .find(|p| p.name == "EPS_HK")
        .unwrap();
    let got = x.packets.iter().find(|p| p.name == "EPS_HK").unwrap();
    let mut checked = 0;
    for g in got.fields.iter().filter(|f| f.offset_bits >= PUS_TM_BITS) {
        let w = want.fields.iter().find(|f| f.name == g.name).unwrap();
        assert_eq!(g.offset_bits - PUS_TM_BITS, w.offset_bits, "{}", g.name);
        assert_eq!(g.ty, w.ty, "{}", g.name);
        assert_eq!(g.unit, w.unit, "{}", g.name);
        assert_eq!(g.limits, w.limits, "{}", g.name);
        assert_eq!(g.enumeration, w.enumeration, "{}", g.name);
        let (gc, wc) = (
            g.calibration.as_ref().and_then(|c| x.resolve(c)),
            w.calibration.as_ref().and_then(|c| reference.resolve(c)),
        );
        assert_eq!(gc, wc, "{}", g.name);
        checked += 1;
    }
    assert_eq!(checked, 10);
}

fn eps_values(d: &Dictionary) -> Vec<Vec<(String, String)>> {
    let bytes = hex::decode(NOMINAL).unwrap();
    let mut dec = Decoder::new(d);
    dec.decode_packets(&bytes)
        .into_iter()
        .filter_map(|e| match e {
            Event::Packet(p) if p.definition.is_some_and(|d| d.name() == "EPS_HK") => {
                assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
                Some(p)
            }
            _ => None,
        })
        .map(|p| {
            p.values
                .iter()
                .filter(|v| !v.name.starts_with("pus_") && !v.name.starts_with("obt_"))
                .filter(|v| d_has(v))
                .map(|v| {
                    (
                        v.name.to_string(),
                        format!("{:?}", (v.raw, v.eng, v.state, v.limit)),
                    )
                })
                .collect()
        })
        .collect()
}

/// Fields present in the XTCE subset.
fn d_has(v: &Value<'_>) -> bool {
    [
        "batt_voltage",
        "batt_current",
        "batt_temp",
        "batt_soc",
        "batt_charge_state",
        "eps_mode",
        "batt_heater_on",
        "batt_balancing",
        "sa_px_voltage",
        "sa_px_current",
    ]
    .contains(&v.name)
}

#[test]
fn decodes_nominal_packets_to_the_same_values() {
    let reference = dict::from_str(DICT).unwrap();
    let want = eps_values(&reference);
    let got = eps_values(&imported());
    assert!(!want.is_empty(), "fixture has EPS_HK packets");
    assert_eq!(want[0].len(), 10);
    assert_eq!(got, want);
}

#[test]
fn command_arguments_follow_the_header() {
    let x = imported();
    let c = &x.commands[0];
    assert_eq!((c.name.as_str(), c.apid), ("EPS_SET_BATT_HEATER", 200));
    let arg = |n: &str| c.args.iter().find(|a| a.name == n).unwrap();
    // 5-octet PUS-C TC secondary header comes first.
    assert_eq!(arg("pus_service").default, Some(130.0));
    assert_eq!(arg("state").offset_bits, 40);
    let sp = arg("setpoint");
    assert_eq!((sp.offset_bits, sp.ty), (48, DataType::Int(16)));
    assert_eq!(sp.range, Some([-10.0, 20.0]));
    assert_eq!(sp.default, Some(5.0));
    assert_eq!(sp.unit.as_deref(), Some("degC"));
}

#[test]
fn options_override_the_file() {
    let opts = XtceOptions {
        name: Some("OTHER".into()),
        version: Some(Version::new(2, 0, 0)),
        ..XtceOptions::default()
    };
    let d = import(XTCE, opts).unwrap().dictionary;
    assert_eq!(
        (d.mission.name.as_str(), d.mission.version.major),
        ("OTHER", 2)
    );
}

#[test]
fn reports_errors_with_lines() {
    let cases = [
        ("<Other/>", "expected XTCE"),
        ("<SpaceSystem name=\"x\"", "XML"),
        (
            r#"<SpaceSystem name="x"><TelemetryMetaData><ContainerSet>
<SequenceContainer name="A"><BaseContainer containerRef="Missing"/></SequenceContainer>
</ContainerSet></TelemetryMetaData></SpaceSystem>"#,
            "not found",
        ),
        (
            r#"<SpaceSystem name="x"><TelemetryMetaData><ContainerSet>
<SequenceContainer name="A"><BaseContainer containerRef="B"/></SequenceContainer>
<SequenceContainer name="B"><BaseContainer containerRef="A"/></SequenceContainer>
<SequenceContainer name="C"><BaseContainer containerRef="A"><RestrictionCriteria><Comparison parameterRef="apid" value="1"/></RestrictionCriteria></BaseContainer></SequenceContainer>
</ContainerSet></TelemetryMetaData></SpaceSystem>"#,
            "loops",
        ),
    ];
    for (doc, want) in cases {
        let e = import(doc, XtceOptions::default()).unwrap_err();
        assert!(e.to_string().contains(want), "{doc}: {e}");
    }
    let e = import("<SpaceSystem>\n<x>", XtceOptions::default()).unwrap_err();
    assert!(e.line >= 1);
}
