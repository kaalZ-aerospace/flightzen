//! Output for CI systems: GitHub Actions workflow commands and GitLab Code
//! Quality reports, with diagnostic paths resolved to lines in the file.

use crate::json;

/// The 1-based line a diagnostic path such as `packet[EPS_HK].field[batt_soc]`
/// or `mission.tm_frame` refers to in a `.flightzen` file, if it can be found.
pub fn locate(text: &str, path: &str) -> Option<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let mut cur = 0usize;
    let mut found = None;
    for seg in split(path) {
        match seg.split_once('[') {
            Some((kind, rest)) => {
                let name = rest.strip_suffix(']')?;
                let want = format!("name = {}", quote(name));
                let mut header = "";
                let mut hit = None;
                for (i, l) in lines.iter().enumerate() {
                    let t = l.trim();
                    if t.starts_with('[') {
                        header = t;
                    }
                    if i >= cur && t == want && header.ends_with(&format!("{kind}]]")) {
                        hit = Some(i);
                        break;
                    }
                }
                let i = hit?;
                cur = i + 1;
                found = Some(i + 1);
            }
            None => {
                let header = format!("[{}]", prefix(path, seg));
                let key = format!("{seg} =");
                let i = lines.iter().enumerate().skip(cur).find_map(|(i, l)| {
                    let t = l.trim();
                    (t == header || t.starts_with(&key)).then_some(i)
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

fn gh_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn gh_prop(s: &str) -> String {
    gh_data(s).replace(':', "%3A").replace(',', "%2C")
}

/// A GitHub Actions workflow command (`::error file=…,line=…::message`).
pub fn github(level: &str, file: &str, line: Option<usize>, title: &str, msg: &str) -> String {
    let mut props = format!("file={}", gh_prop(file));
    if let Some(l) = line {
        props.push_str(&format!(",line={l}"));
    }
    props.push_str(&format!(",title={}", gh_prop(title)));
    format!("::{level} {props}::{}\n", gh_data(msg))
}

/// One issue of a GitLab Code Quality report.
pub fn gitlab(check: &str, severity: &str, file: &str, line: Option<usize>, desc: &str) -> String {
    let mut lines = json::Obj::new();
    lines.raw("begin", &line.unwrap_or(1).to_string());
    let mut loc = json::Obj::new();
    loc.str("path", file);
    loc.raw("lines", &lines.finish());
    let mut o = json::Obj::new();
    o.str("description", desc);
    o.str("check_name", check);
    o.str(
        "fingerprint",
        &format!("{:016x}", fnv1a(&[check, file, desc].join("\u{0}"))),
    );
    o.str("severity", severity);
    o.raw("location", &loc.finish());
    o.finish()
}

/// FNV-1a, 64-bit: stable across runs, which Code Quality fingerprints need.
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "[mission]\nname = \"m\"\nversion = \"1.0.0\"\n\n[mission.tm_frame]\nlength = 1\n\n[[packet]]\nname = \"A\"\napid = 1\n\n  [[packet.field]]\n  name = \"x\"\n\n[[packet]]\nname = \"B\"\n\n  [[packet.field]]\n  name = \"x\"\n\n[[command]]\nname = \"A\"\n\n  [[command.arg]]\n  name = \"x\"\n";

    #[test]
    fn paths_resolve_to_lines() {
        assert_eq!(locate(D, "mission"), Some(1));
        assert_eq!(locate(D, "mission.tm_frame"), Some(5));
        assert_eq!(locate(D, "packet[A]"), Some(9));
        assert_eq!(locate(D, "packet[B].field[x]"), Some(19));
        assert_eq!(locate(D, "packet[A].field[x]"), Some(13));
        assert_eq!(locate(D, "command[A].arg[x]"), Some(25));
        assert_eq!(locate(D, "packet[Z]"), None);
    }

    #[test]
    fn workflow_commands_are_escaped() {
        assert_eq!(
            github("error", "a,b:c.flightzen", Some(3), "FZ001", "50%\nx"),
            "::error file=a%2Cb%3Ac.flightzen,line=3,title=FZ001::50%25%0Ax\n"
        );
    }

    #[test]
    fn code_quality_issue_is_json() {
        let j = gitlab("FZ001", "major", "d.flightzen", Some(4), "say \"hi\"");
        assert!(j.contains("\"begin\":4"), "{j}");
        assert!(j.contains("\\\"hi\\\""), "{j}");
        assert_eq!(
            j,
            gitlab("FZ001", "major", "d.flightzen", Some(4), "say \"hi\"")
        );
    }
}
