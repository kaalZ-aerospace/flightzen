//! Every curated dictionary in `dictionaries/` parses, writes back
//! byte-identically (canonical form) and lints without errors. Warnings are
//! printed — they are source fidelity (documented in `dictionaries/README.md`),
//! not defects.

use flightzen_core::{dict, lint};

const DICTIONARIES: &[(&str, &str)] = &[
    (
        "cfe.flightzen",
        include_str!("../../../dictionaries/cfe.flightzen"),
    ),
    (
        "fprime-ref.flightzen",
        include_str!("../../../dictionaries/fprime-ref.flightzen"),
    ),
    (
        "pus-services.flightzen",
        include_str!("../../../dictionaries/pus-services.flightzen"),
    ),
];

#[test]
fn curated_dictionaries_parse_round_trip_and_lint() {
    for (name, text) in DICTIONARIES {
        let d = dict::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let canon = dict::to_string(&d);
        assert_eq!(
            dict::to_string(&dict::from_str(&canon).unwrap()),
            canon,
            "{name}: fmt is not stable"
        );
        let diags = lint::lint(&d);
        assert_eq!(lint::error_count(&diags), 0, "{name}: {diags:?}");
        for diag in &diags {
            eprintln!("{name}: {diag:?}");
        }
    }
}
