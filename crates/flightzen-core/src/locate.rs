//! Diagnostic path → source line: `packet[EPS_HK].field[batt_soc]` names a
//! line in the `.flightzen` file, and editors/CI need it to point at.
//!
//! Paths are structural (`packet[name]`, `mission.tm_frame`,
//! `command[X].arg[y]`); resolution scans the text for the section headers
//! and `name = "…"` lines that spell them, in order.

use alloc::string::String;
use alloc::vec::Vec;

/// The 1-based line a diagnostic path such as `packet[EPS_HK].field[batt_soc]`
/// or `mission.tm_frame` refers to in a `.flightzen` file, if it can be found.
pub fn line(text: &str, path: &str) -> Option<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let mut cur = 0usize;
    let mut found = None;
    for seg in split(path) {
        match seg.split_once('[') {
            Some((kind, rest)) => {
                let name = rest.strip_suffix(']')?;
                let want = quote(name);
                let mut header = "";
                let mut hit = None;
                for (i, l) in lines.iter().enumerate() {
                    let t = l.trim();
                    if t.starts_with('[') {
                        header = t;
                    }
                    // `name = "a"`, `name="a"`, tabs — whitespace around `=`
                    // is not significant.
                    let named = t
                        .split_once('=')
                        .is_some_and(|(k, v)| k.trim() == "name" && v.trim() == want);
                    if i >= cur && named && header.ends_with(&alloc::format!("{kind}]]")) {
                        hit = Some(i);
                        break;
                    }
                }
                let i = hit?;
                cur = i + 1;
                found = Some(i + 1);
            }
            None => {
                let header = alloc::format!("[{}]", prefix(path, seg));
                let i = lines.iter().enumerate().skip(cur).find_map(|(i, l)| {
                    let t = l.trim();
                    (t == header || t.split_once('=').is_some_and(|(k, _)| k.trim() == seg))
                        .then_some(i)
                })?;
                cur = i + 1;
                found = Some(i + 1);
            }
        }
    }
    found
}

/// Path segments, splitting on `.` outside brackets.
fn split(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in path.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            '.' if depth == 0 => {
                out.push(&path[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&path[start..]);
    out
}

/// The dotted path up to and including `seg` (for `[mission.tm_frame]`).
fn prefix<'a>(path: &'a str, seg: &str) -> &'a str {
    let end = path
        .find(seg)
        .map_or(path.len(), |i| i + seg.len())
        .min(path.len());
    &path[..end]
}

/// A TOML basic string, as `flightzen fmt` writes names.
fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "[mission]\nname = \"m\"\nversion = \"1.0.0\"\n\n[mission.tm_frame]\nlength = 1\n\n[[packet]]\nname = \"A\"\napid = 1\n\n  [[packet.field]]\n  name = \"x\"\n\n[[packet]]\nname = \"B\"\n\n  [[packet.field]]\n  name = \"x\"\n\n[[command]]\nname = \"A\"\n\n  [[command.arg]]\n  name = \"x\"\n";

    #[test]
    fn paths_resolve_to_lines() {
        assert_eq!(line(D, "mission"), Some(1));
        assert_eq!(line(D, "mission.tm_frame"), Some(5));
        assert_eq!(line(D, "packet[A]"), Some(9));
        assert_eq!(line(D, "packet[B].field[x]"), Some(19));
        assert_eq!(line(D, "packet[A].field[x]"), Some(13));
        assert_eq!(line(D, "command[A].arg[x]"), Some(25));
        assert_eq!(line(D, "packet[Z]"), None);
    }
}
