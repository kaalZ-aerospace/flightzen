//! Hex text helpers for fixtures and the `explain` playground.
//!
//! Format: hex digit pairs; whitespace, `:` and `_` separators are ignored;
//! `#` starts a comment that runs to the end of the line; an optional `0x`
//! prefix on a token is allowed.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexError {
    pub line: usize,
    pub message: &'static str,
}

impl fmt::Display for HexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Decodes hex text into bytes.
pub fn decode(text: &str) -> Result<Vec<u8>, HexError> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line_no = i + 1;
        let body = line.split('#').next().unwrap_or("");
        for token in body.split(|c: char| c.is_whitespace() || c == ':' || c == '_') {
            let t = token
                .strip_prefix("0x")
                .or_else(|| token.strip_prefix("0X"))
                .unwrap_or(token);
            let b = t.as_bytes();
            if b.len() % 2 != 0 {
                return Err(HexError {
                    line: line_no,
                    message: "odd number of hex digits in token",
                });
            }
            for pair in b.chunks(2) {
                match (nibble(pair[0]), nibble(pair[1])) {
                    (Some(h), Some(l)) => out.push(h << 4 | l),
                    _ => {
                        return Err(HexError {
                            line: line_no,
                            message: "invalid hex digit",
                        })
                    }
                }
            }
        }
    }
    Ok(out)
}

/// Encodes bytes as lowercase hex without separators.
pub fn encode(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 0xF) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_comments() {
        let b = decode("# header\n0x0864 C0:05 # count\n00_07\n").unwrap();
        assert_eq!(b, [0x08, 0x64, 0xC0, 0x05, 0x00, 0x07]);
        assert_eq!(encode(&b), "0864c0050007");
        assert_eq!(decode("abc").unwrap_err().line, 1);
        assert_eq!(decode("\nzz").unwrap_err().line, 2);
    }
}
