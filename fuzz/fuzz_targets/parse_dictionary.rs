//! Arbitrary text must never panic the TOML reader, dictionary loader, lint
//! or canonical writer; a loaded dictionary must round-trip.
#![no_main]

use flightzen_core::{dict, lint};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(d) = dict::from_str(text) {
        let _ = lint::lint(&d);
        let canonical = dict::to_string(&d);
        let back = dict::from_str(&canonical).expect("canonical form must load");
        // NaN never equals itself, so compare the canonical text instead.
        assert_eq!(dict::to_string(&back), canonical);
    }
});
