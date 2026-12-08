//! Tiny JSON writer (keeps the CLI free of serde). Key order is insertion
//! order, so output is deterministic.

use std::fmt::{Display, Write as _};

/// Escapes a string as a JSON string literal.
pub fn string(s: &str) -> String {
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

/// Formats a float as JSON. Non-finite values become `null`. Uses Rust's
/// shortest round-trip representation, so the value parses back exactly.
pub fn float(f: f64) -> String {
    if f.is_finite() {
        format!("{f:?}")
    } else {
        "null".into()
    }
}

/// An object under construction.
pub struct Obj {
    buf: String,
    first: bool,
}

impl Obj {
    pub fn new() -> Self {
        Self {
            buf: String::from("{"),
            first: true,
        }
    }

    fn key(&mut self, k: &str) {
        if !self.first {
            self.buf.push(',');
        }
        self.first = false;
        self.buf.push_str(&string(k));
        self.buf.push(':');
    }

    /// Inserts pre-rendered JSON.
    pub fn raw(&mut self, k: &str, json: &str) {
        self.key(k);
        self.buf.push_str(json);
    }

    pub fn str(&mut self, k: &str, v: &str) {
        self.key(k);
        self.buf.push_str(&string(v));
    }

    pub fn num(&mut self, k: &str, v: impl Display) {
        self.key(k);
        let _ = write!(self.buf, "{v}");
    }

    pub fn finish(mut self) -> String {
        self.buf.push('}');
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_floats() {
        assert_eq!(string("a\"b\\\n\u{1}"), "\"a\\\"b\\\\\\n\\u0001\"");
        assert_eq!(float(79.0), "79.0");
        assert_eq!(float(1e-7), "1e-7");
        assert_eq!(float(f64::NAN), "null");
        let mut o = Obj::new();
        o.num("a", 1);
        o.str("b", "x");
        assert_eq!(o.finish(), "{\"a\":1,\"b\":\"x\"}");
    }
}
