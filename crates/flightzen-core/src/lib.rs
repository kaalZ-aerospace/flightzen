//! # flightzen-core
//!
//! *FlightZen: spacecraft packet dictionaries as code.*
//!
//! The grammar of spacecraft packets, with no runtime dependencies and no
//! `std`: the `.flightzen` dictionary model, a TOML reader/writer for it, a
//! bit codec, CCSDS Space Packet and TM Transfer Frame parsers, CRC-16-CCITT,
//! CCSDS time codes, dictionary lint and packet decoding.
//!
//! Design invariants (see `CLAUDE.md`):
//!
//! * `no_std` + `alloc`, zero dependencies: it can run onboard and in WASM.
//! * Deterministic: same bytes + same dictionary gives the same output on any
//!   machine. Time is never read from a clock; it comes from packet bytes.
//! * Raw values are always kept next to engineering values.
//! * Parsers never panic on malformed input (fuzzed).

#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

extern crate alloc;

pub mod bits;
pub mod crc;
pub mod decode;
pub mod dict;
pub mod diff;
pub mod explain;
pub mod hex;
pub mod icd;
pub mod lint;
pub mod model;
pub mod spp;
pub mod time;
pub mod tm;
pub mod toml;

pub use dict::{from_str as load_dictionary, to_string as dictionary_to_string, DictError};
pub use model::*;
