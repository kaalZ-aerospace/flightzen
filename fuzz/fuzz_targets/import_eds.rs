//! Arbitrary text must never panic the EDS importer (defines, arithmetic,
//! nested containers); an imported dictionary must lint and write out.
#![no_main]

use flightzen_core::eds::{import, EdsOptions, Source};
use flightzen_core::{dict, lint};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let src = [Source { label: "fuzz", text }];
    if let Ok(imported) = import(&src, EdsOptions::default()) {
        let _ = lint::lint(&imported.dictionary);
        let _ = dict::to_string(&imported.dictionary);
    }
});
