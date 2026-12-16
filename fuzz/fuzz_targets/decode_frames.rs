//! Malformed TM frame streams must never panic frame parsing, packet
//! extraction or decoding, for any frame layout.
#![no_main]

use flightzen_core::decode::Decoder;
use flightzen_core::{dict, Dictionary, FrameConfig, TmFrameConfig};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

fn kz() -> &'static Dictionary {
    static D: OnceLock<Dictionary> = OnceLock::new();
    D.get_or_init(|| dict::from_str(include_str!("../../fixtures/kz-sim-1.flightzen")).unwrap())
}

fuzz_target!(|data: &[u8]| {
    let d = kz();
    // The KZ-SIM-1 layout, then a layout chosen by the first input octets.
    let _ = Decoder::new(d).decode_frames(data, &d.mission.frame.unwrap());
    if data.len() >= 3 {
        let cfg = FrameConfig::Tm(TmFrameConfig {
            length: u16::from_be_bytes([data[0] & 0x07, data[1]]),
            ocf: data[2] & 1 != 0,
            fecf: data[2] & 2 != 0,
            asm: data[2] & 4 != 0,
        });
        let _ = Decoder::new(d).decode_frames(&data[3..], &cfg);
    }
});
