//! Arbitrary text must never panic the C header importer; an imported
//! dictionary must lint and survive the canonical writer.
#![no_main]

use flightzen_core::cheader::{import, CHeaderOptions};
use flightzen_core::eds::Source;
use flightzen_core::{dict, lint, Endianness};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&flag, rest)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return;
    };
    let opts = CHeaderOptions {
        endianness: Some(if flag & 1 == 0 { Endianness::Big } else { Endianness::Little }),
        ..CHeaderOptions::default()
    };
    if let Ok(imported) = import(&[Source { label: "fuzz.h", text }], opts) {
        let _ = lint::lint(&imported.dictionary);
        let _ = dict::to_string(&imported.dictionary);
    }
});
