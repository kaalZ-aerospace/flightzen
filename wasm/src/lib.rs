//! WebAssembly build of `flightzen-core` — the browser playground and the
//! `flightzen` npm package.
//!
//! No wasm-bindgen and no `unsafe` blocks. The host (JavaScript) and this
//! module share buffers inside WASM memory:
//!
//! 1. `fz_input(slot, len)` sizes input slot 0 (hex text), 1 (dictionary
//!    text) or 2 (a second dictionary, for `diff`) and returns a pointer;
//!    the host writes UTF-8 bytes there.
//! 2. `fz_explain`, `fz_lint`, `fz_decode`, `fz_diff`, `fz_fmt`, `fz_gen`
//!    or `fz_version` run and return the length of a UTF-8 JSON result.
//! 3. `fz_output()` returns the pointer to that result.
//!
//! The JSON shapes are documented on the `*_json` functions.

use flightzen_core::decode::Decoder;
use flightzen_core::explain::{self, Mode};
use flightzen_core::{codegen, dict, diff, hex, lint, report, Dictionary};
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

/// Decodes hex text against a dictionary.
///
/// `mode`: 0/1 packets, 2 frames (needs `[mission] *_frame` in the
/// dictionary). Returns `{"ok":true,"jsonl":"<one JSON event per line>"}` or
/// an error object.
pub fn decode_json(hex_text: &str, dict_text: &str, mode: u32) -> String {
    let d = match load(dict_text) {
        Ok(Some(d)) => d,
        Ok(None) => return error("dictionary", "empty dictionary"),
        Err(e) => return e,
    };
    let bytes = match hex::decode(hex_text) {
        Ok(b) => b,
        Err(e) => return error("hex", &e.to_string()),
    };
    let mut dec = Decoder::new(&d);
    let events = if mode == 2 {
        match d.mission.frame.as_ref() {
            Some(cfg) => dec.decode_frames(&bytes, cfg),
            None => {
                return error(
                    "frames",
                    "the dictionary declares no frame layout ([mission] *_frame)",
                )
            }
        }
    } else {
        dec.decode_packets(&bytes)
    };
    format!(
        "{{\"ok\":true,\"jsonl\":{}}}",
        js(&report::events_jsonl(&events, &d, mode == 2))
    )
}

/// Diffs two dictionaries (slot 1 = old, slot 2 = new). Returns the
/// `diff --format json` object under `{"ok":true,"diff":{...}}`, or an error
/// object.
pub fn diff_json(old_text: &str, new_text: &str) -> String {
    let old = match load(old_text) {
        Ok(Some(d)) => d,
        Ok(None) => return error("dictionary", "empty old dictionary"),
        Err(e) => return e,
    };
    let new = match load(new_text) {
        Ok(Some(d)) => d,
        Ok(None) => return error("dictionary", "empty new dictionary"),
        Err(e) => return e,
    };
    let r = diff::diff(&old, &new);
    format!(
        "{{\"ok\":true,\"diff\":{}}}",
        report::diff_json(&r, report::diff_fails(&r, false, false))
    )
}

/// Canonical `fmt` output. Returns `{"ok":true,"text":"..."}` or an error.
pub fn fmt_json(dict_text: &str) -> String {
    let d = match load(dict_text) {
        Ok(Some(d)) => d,
        Ok(None) => return error("dictionary", "empty dictionary"),
        Err(e) => return e,
    };
    format!("{{\"ok\":true,\"text\":{}}}", js(&dict::to_string(&d)))
}

/// Generated code for a dictionary.
///
/// `target`: 0 C, 1 Python, 2 XTCE 1.2, 3 XTCE 1.3. Returns
/// `{"ok":true,"target":"...","text":"..."}` or an error object; a dictionary
/// with lint errors is refused (like `gen` on the CLI).
pub fn gen_json(dict_text: &str, target: u32) -> String {
    let d = match load(dict_text) {
        Ok(Some(d)) => d,
        Ok(None) => return error("dictionary", "empty dictionary"),
        Err(e) => return e,
    };
    let (gen, name): (fn(&Dictionary) -> String, &str) = match target {
        0 => (codegen::c::generate, "c"),
        1 => (codegen::python::generate, "python"),
        2 => (codegen::xtce::generate, "xtce"),
        3 => (codegen::xtce::generate_v13, "xtce13"),
        _ => return error("target", "unknown target (0 c, 1 python, 2 xtce, 3 xtce13)"),
    };
    let errors = lint::error_count(&lint::lint(&d));
    if errors > 0 {
        return error(
            "lint",
            &format!("{errors} lint error(s); fix the dictionary first"),
        );
    }
    format!(
        "{{\"ok\":true,\"target\":{},\"text\":{}}}",
        js(name),
        js(&gen(&d))
    )
}

#[derive(Default)]
struct State {
    slots: [Vec<u8>; 3],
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

/// Sizes input slot `slot` (0 = hex, 1 = dictionary, 2 = second dictionary)
/// to `len` zeroed octets and returns where the host should write them.
/// Returns null for a bad slot.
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

/// Decodes slot 0 (hex) with slot 1 (dictionary). `mode`: 0/1 packets, 2 frames.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_decode(mode: u32) -> u32 {
    let (h, d) = STATE.with(|st| {
        let st = st.borrow();
        (slot_text(&st, 0), slot_text(&st, 1))
    });
    set_output(decode_json(&h, &d, mode))
}

/// Diffs slot 1 (old dictionary) against slot 2 (new dictionary).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_diff() -> u32 {
    let (old, new) = STATE.with(|st| {
        let st = st.borrow();
        (slot_text(&st, 1), slot_text(&st, 2))
    });
    set_output(diff_json(&old, &new))
}

/// Canonical form of slot 1 (dictionary).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_fmt() -> u32 {
    let d = STATE.with(|st| slot_text(&st.borrow(), 1));
    set_output(fmt_json(&d))
}

/// Generated code for slot 1 (dictionary): `target` 0 c, 1 python, 2 xtce, 3 xtce13.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn fz_gen(target: u32) -> u32 {
    let d = STATE.with(|st| slot_text(&st.borrow(), 1));
    set_output(gen_json(&d, target))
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
    fn decode_packets_and_frames() {
        let ping = "18c8c00000042f11010001";
        let j = decode_json(ping, DICT, 0);
        assert!(j.starts_with("{\"ok\":true,\"jsonl\":\""), "{j}");
        assert!(j.contains("PING"), "{j}");
        assert!(decode_json("zz", DICT, 0).contains("\"stage\":\"hex\""));
        assert!(decode_json(ping, "", 0).contains("\"ok\":false"));
        // The reference dict has a TM frame layout: a stream too short for
        // one frame decodes to a Truncated event, not a crash.
        let j = decode_json("4a 4a", DICT, 2);
        assert!(j.contains("\"ok\":true"), "{j}");
        // A dictionary without a frame layout says so.
        let bare = DICT.replace(
            "tm_frame = { length = 256, ocf = true, fecf = true, asm = true }",
            "",
        );
        assert!(decode_json("00", &bare, 2).contains("\"stage\":\"frames\""));
    }

    #[test]
    fn diff_fmt_and_gen() {
        let bumped = DICT.replace("version = \"1.0.0\"", "version = \"1.1.0\"");
        let j = diff_json(DICT, &bumped);
        assert!(j.contains("\"ok\":true"), "{j}");
        assert!(j.contains("\"required_bump\":\"no bump\""), "{j}");
        assert!(diff_json("", DICT).contains("\"ok\":false"));

        let j = fmt_json(DICT);
        assert!(j.contains("\"ok\":true") && j.contains("name ="), "{j}");

        for (t, want) in [
            (0u32, "kz_sim_1_get"),
            (1, "class "),
            (2, "<xtce"),
            (3, "<xtce"),
        ] {
            let j = gen_json(DICT, t);
            assert!(j.contains("\"ok\":true"), "{j}");
            assert!(j.contains(want), "target {t}: {j}");
        }
        assert!(gen_json(DICT, 9).contains("\"stage\":\"target\""));
        let bad = format!("{DICT}\n[[packet]]\nname = \"BROKEN\"\napid = 0x7FF\n  [[packet.field]]\n  name = \"x\"\n  offset_bits = 0\n  type = \"u8[4]\"\n  length = \"missing\"\n");
        assert!(gen_json(&bad, 0).contains("\"stage\":\"lint\""));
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
