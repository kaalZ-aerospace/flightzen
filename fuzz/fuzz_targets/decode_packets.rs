//! Malformed packet streams must never panic the decoder.
#![no_main]

use flightzen_core::decode::Decoder;
use flightzen_core::{dict, Dictionary};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

fn kz() -> &'static Dictionary {
    static D: OnceLock<Dictionary> = OnceLock::new();
    D.get_or_init(|| dict::from_str(include_str!("../../fixtures/kz-sim-1.flightzen")).unwrap())
}

fuzz_target!(|data: &[u8]| {
    let mut dec = Decoder::new(kz());
    dec.keep_idle = true;
    let _ = dec.decode_packets(data);
    let _ = flightzen_core::explain::explain(data, Some(kz()), flightzen_core::explain::Mode::Auto)
        .to_text();
});
