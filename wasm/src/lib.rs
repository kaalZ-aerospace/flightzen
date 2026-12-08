//! WebAssembly build of `flightzen-core` for the browser playground.
//!
//! No wasm-bindgen and no `unsafe` blocks. The host (JavaScript) and this
//! module share buffers inside WASM memory:
//!
//! 1. `fz_input(slot, len)` sizes input slot 0 (hex text) or 1 (dictionary
//!    text) and returns a pointer; the host writes UTF-8 bytes there.
//! 2. `fz_explain(mode)`, `fz_lint()` or `fz_version()` run and return the
//!    length of a UTF-8 JSON result.
//! 3. `fz_output()` returns the pointer to that result.
//!
//! The JSON shapes are documented on [`explain_json`] and [`lint_json`].

use flightzen_core::explain::{self, Mode};
use flightzen_core::{dict, hex, lint, Dictionary};
use std::cell::RefCell;
use std::fmt::Write as _;

/// Escapes a string as a JSON string literal.
fn js(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn error(stage: &str, msg: &str) -> String {
    format!(
        "{{\"ok\":false,\"stage\":{},\"error\":{}}}",
        js(stage),
        js(msg)
    )
}

fn load(dict_text: &str) -> Result<Option<Dictionary>, String> {
    if dict_text.trim().is_empty() {
        return Ok(None);
    }
    dict::from_str(dict_text)
        .map(Some)
        .map_err(|e| error("dictionary", &e.to_string()))
}

/// Explains hex text against an optional dictionary.
///
/// `mode`: 0 auto, 1 packets, 2 frames. Returns
/// `{"ok":true,"octets":N,"text":"...","explanation":{sections,problems}}` or
/// `{"ok":false,"stage":"hex"|"dictionary","error":"..."}`.
pub fn explain_json(hex_text: &str, dict_text: &str, mode: u32) -> String {
    let d = match load(dict_text) {
        Ok(d) => d,
        Err(e) => return e,
    };
    let bytes = match hex::decode(hex_text) {
        Ok(b) => b,
        Err(e) => return error("hex", &e.to_string()),
    };
    let mode = match mode {
        1 => Mode::Packets,
        2 => Mode::Frames,
        _ => Mode::Auto,
    };
    let e = explain::explain(&bytes, d.as_ref(), mode);
    format!(
        "{{\"ok\":true,\"octets\":{},\"text\":{},\"explanation\":{}}}",
        bytes.len(),
        js(&e.to_text()),
        e.to_json()
    )
}

/// Lints a dictionary. Returns
/// `{"ok":true,"mission":..,"version":..,"packets":N,"parameters":N,"commands":N,"diagnostics":[{code,severity,path,message}]}`
/// or an error object.
pub fn lint_json(dict_text: &str) -> String {
    let d = match load(dict_text) {
        Ok(Some(d)) => d,
        Ok(None) => return error("dictionary", "empty dictionary"),
        Err(e) => return e,
    };
    let diags = lint::lint(&d);
    let mut list = String::from("[");
    for (i, x) in diags.iter().enumerate() {
        if i > 0 {
            list.push(',');
        }
        let _ = write!(
            list,
            "{{\"code\":{},\"severity\":{},\"path\":{},\"message\":{}}}",
            js(x.code),
            js(x.severity.as_str()),
            js(&x.path),
            js(&x.message)
        );
    }
    list.push(']');
    format!(
        "{{\"ok\":true,\"mission\":{},\"version\":{},\"packets\":{},\"parameters\":{},\"commands\":{},\"diagnostics\":{list}}}",
        js(&d.mission.name),
        js(&d.mission.version.to_string()),
        d.packets.len(),
        d.parameter_count(),
        d.commands.len()
    )
}

/// `{"flightzen":"<crate version>","model":"<model version>"}`
pub fn version_json() -> String {
    format!(
        "{{\"flightzen\":{},\"model\":{}}}",
        js(env!("CARGO_PKG_VERSION")),
        js(flightzen_core::MODEL_VERSION)
    )
}

#[derive(Default)]
struct State {
    slots: [Vec<u8>; 2],
    out: Vec<u8>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn slot_text(st: &State, i: usize) -> String {
    String::from_utf8_lossy(&st.slots[i]).into_owned()
}

fn set_output(s: String) -> u32 {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        st.out = s.into_bytes();
        st.out.len() as u32
    })
}

/// Sizes input slot `slot` (0 = hex, 1 = dictionary) to `len` zeroed octets
/// and returns where the host should write them. Returns null for a bad slot.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_input(slot: u32, len: u32) -> *mut u8 {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        match st.slots.get_mut(slot as usize) {
            Some(v) => {
                v.clear();
                v.resize(len as usize, 0);
                v.as_mut_ptr()
            }
            None => std::ptr::null_mut(),
        }
    })
}

/// Pointer to the last result (valid until the next call).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_output() -> *const u8 {
    STATE.with(|st| st.borrow().out.as_ptr())
}

/// Explains slot 0 (hex) with slot 1 (dictionary, may be empty).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_explain(mode: u32) -> u32 {
    let (h, d) = STATE.with(|st| {
        let st = st.borrow();
        (slot_text(&st, 0), slot_text(&st, 1))
    });
    set_output(explain_json(&h, &d, mode))
}

/// Lints slot 1 (dictionary).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_lint() -> u32 {
    let d = STATE.with(|st| slot_text(&st.borrow(), 1));
    set_output(lint_json(&d))
}

/// Version information.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_version() -> u32 {
    set_output(version_json())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DICT: &str = include_str!("../../fixtures/kz-sim-1.flightzen");

    #[test]
    fn explain_with_and_without_dictionary() {
        let ping = "18 c8 c0 00 00 04 2f 11 01 00 01";
        let j = explain_json(ping, DICT, 0);
        assert!(j.starts_with("{\"ok\":true,\"octets\":11,"), "{j}");
        assert!(j.contains("PING"));
        let j = explain_json(ping, "", 1);
        assert!(j.contains("\"ok\":true") && !j.contains("PING"));
        assert!(explain_json("zz", "", 0).starts_with("{\"ok\":false,\"stage\":\"hex\""));
        assert!(explain_json("00", "[mission", 0).contains("\"stage\":\"dictionary\""));
    }

    #[test]
    fn lint_reference() {
        let j = lint_json(DICT);
        assert!(
            j.contains("\"packets\":8,\"parameters\":201,\"commands\":30,\"diagnostics\":[]"),
            "{j}"
        );
        assert!(lint_json("").contains("\"ok\":false"));
    }

    #[test]
    fn exports_roundtrip_through_buffers() {
        let hex = b"18c8c00000042f11010001";
        let p = fz_input(0, hex.len() as u32);
        assert!(!p.is_null());
        // Natively we cannot write through the pointer without `unsafe`, so
        // fill the slot the way the host would see it: via the state.
        STATE.with(|st| st.borrow_mut().slots[0].copy_from_slice(hex));
        fz_input(1, 0);
        let n = fz_explain(0);
        let out = STATE.with(|st| String::from_utf8(st.borrow().out.clone()).unwrap());
        assert_eq!(n as usize, out.len());
        assert!(out.contains("\"ok\":true"));
        assert!(fz_input(7, 1).is_null());
        assert!(fz_version() > 10);
        assert!(!fz_output().is_null());
    }
}
