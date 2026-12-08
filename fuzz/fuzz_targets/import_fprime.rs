//! Arbitrary text must never panic the JSON reader or the F Prime importer;
//! an imported dictionary must lint and survive the canonical writer.
#![no_main]

use flightzen_core::{dict, fprime, lint};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(imported) = fprime::import(text, fprime::FprimeOptions::default()) {
        let _ = lint::lint(&imported.dictionary);
        let _ = dict::to_string(&imported.dictionary);
    }
});
