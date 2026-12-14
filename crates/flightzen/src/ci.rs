//! Output for CI systems: GitHub Actions workflow commands and GitLab Code
//! Quality reports, with diagnostic paths resolved to lines in the file.

use crate::json;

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
