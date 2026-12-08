//! The KZ-SIM-1 reference dictionary loads, lints clean and round-trips.

use flightzen_core::{dict, lint};

const SRC: &str = include_str!("../../../fixtures/kz-sim-1.flightzen");

#[test]
fn loads_with_expected_size() {
    let d = dict::from_str(SRC).unwrap();
    assert_eq!(d.mission.name, "KZ-SIM-1");
    assert!(
        (190..=220).contains(&d.parameter_count()),
        "{}",
        d.parameter_count()
    );
    assert_eq!(d.commands.len(), 30);
}

#[test]
fn lints_clean() {
    let d = dict::from_str(SRC).unwrap();
    let diags = lint::lint(&d);
    for x in &diags {
        eprintln!("{x}");
    }
    assert!(diags.is_empty());
}

#[test]
fn canonical_roundtrip() {
    let d = dict::from_str(SRC).unwrap();
    let text = dict::to_string(&d);
    assert_eq!(dict::from_str(&text).unwrap(), d);
}
