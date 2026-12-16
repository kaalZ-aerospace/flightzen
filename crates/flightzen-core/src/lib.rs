//! # flightzen-core
//!
//! *FlightZen: spacecraft packet dictionaries as code.*
//!
//! The grammar of spacecraft packets, with no runtime dependencies and no
//! `std`: the `.flightzen` dictionary model, a TOML reader/writer for it, a
//! bit codec, XTCE and EDS import, CCSDS Space Packet and TM/AOS transfer
//! frame parsers, CRC-16-CCITT,
//! CCSDS time codes, dictionary lint and packet decoding.
//!
//! Design invariants (see `CONTRIBUTING.md`):
//!
//! * `no_std` + `alloc`, zero dependencies: it can run onboard and in WASM.
//! * Deterministic: same bytes + same dictionary gives the same output on any
//!   machine. Time is never read from a clock; it comes from packet bytes.
//! * Raw values are always kept next to engineering values.
//! * Parsers never panic on malformed input (fuzzed).

#![no_std]
#![doc(
    html_logo_url = "https://raw.githubusercontent.com/kaalZ-aerospace/flightzen/main/assets/brand/flightzen-crate-logo-light.svg",
    html_favicon_url = "https://raw.githubusercontent.com/kaalZ-aerospace/flightzen/main/assets/brand/flightzen-favicon.svg"
)]
#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

extern crate alloc;

pub mod aos;
pub mod bits;
pub mod book;
pub mod cheader;
pub mod codegen;
pub mod crc;
pub mod decode;
pub mod dict;
pub mod diff;
pub mod eds;
pub mod explain;
pub mod fprime;
pub mod hex;
pub mod icd;
pub mod json;
pub mod lint;
pub mod locate;
pub mod migrate;
pub mod model;
pub mod report;
pub mod sig;
pub mod sim;
pub mod spp;
pub mod tc;
pub mod time;
pub mod tm;
pub mod toml;
pub mod units;
pub mod uslp;
pub mod verify;
pub mod xml;
pub mod xtce;

pub use dict::{from_str as load_dictionary, to_string as dictionary_to_string, DictError};
pub use model::*;
