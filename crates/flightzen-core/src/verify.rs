//! Golden-decode comparison: does this dictionary still decode the recorded
//! bytes to the recorded values?
//!
//! [`flightzen decode`](../report/fn.events_jsonl.html) output is the golden
//! format — one JSON object per event, committed next to the capture.
//! [`compare`] reads that file and the output of a fresh decode and reports
//! every value that moved. `diff` guards the *schema*; this guards the *data*.
//!
//! Comparison is semantic, not textual:
//!
//! * `dictionary_version` is ignored — a version bump alone changes no
//!   decoded value (`diff` already polices the bump).
//! * Numbers compare as exact integers first, so a `u64` raw above 2⁵³ is
//!   still checked to the last bit, then as `f64` (`-0.0` and `0.0` are the
//!   same engineering value).
//! * Objects compare member-wise regardless of order, so a hand-edited
//!   golden file still verifies.
//!
//! Everything else — packet names, sequence counts, onboard times, anomaly
//! sets, units, enum labels, limits — is part of the data product and
//! compared.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::json::{self, Value};

/// One place the decode output moved.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    /// Location inside the event stream, e.g. `event[2].values.temp.eng`.
    pub path: String,
    /// The recorded value as JSON text, `<absent>` when the key is new.
    pub expected: String,
    /// The decoded value as JSON text, `<absent>` when the key is gone.
    pub actual: String,
}

/// The golden file could not be read as decode JSONL.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    /// 1-based line in the golden file.
    pub line: usize,
    pub message: &'static str,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Top-level keys that do not take part in the comparison.
const IGNORED: &[&str] = &["dictionary_version"];

/// Compares golden JSONL (recorded output) with a fresh decode, event by
/// event. The returned list is empty when the two agree.
pub fn compare(golden: &str, actual: &str) -> Result<Vec<Difference>, Error> {
    let expected = parse_jsonl(golden).map_err(|(line, message)| Error {
        line,
        message,
    })?;
    // The fresh side always parses: it was serialized by this crate. A parse
    // error here means a caller passed text we did not write — report it the
    // same way, the message names the file at the call site.
    let decoded = parse_jsonl(actual).map_err(|(line, message)| Error {
        line,
        message,
    })?;
    let mut out = Vec::new();
    if expected.len() != decoded.len() {
        out.push(Difference {
            path: String::from("events"),
            expected: alloc::format!("{} event(s)", expected.len()),
            actual: alloc::format!("{} event(s)", decoded.len()),
        });
    }
    for (i, (g, a)) in expected.iter().zip(decoded.iter()).enumerate() {
        diff_value(&alloc::format!("event[{i}]"), g, a, &mut out);
    }
    Ok(out)
}

/// One JSON value per non-empty line.
fn parse_jsonl(text: &str) -> Result<Vec<Value>, (usize, &'static str)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let v = json::parse(line).map_err(|e| (i + 1, e.message))?;
        out.push(v);
    }
    Ok(out)
}

fn diff_value(path: &str, expected: &Value, actual: &Value, out: &mut Vec<Difference>) {
    match (expected, actual) {
        (Value::Obj(e), Value::Obj(a)) => diff_object(path, e, a, out),
        (Value::Arr(e), Value::Arr(a)) => {
            if e.len() != a.len() {
                out.push(Difference {
                    path: path.to_string(),
                    expected: alloc::format!("{} item(s)", e.len()),
                    actual: alloc::format!("{} item(s)", a.len()),
                });
            }
            for (i, (x, y)) in e.iter().zip(a.iter()).enumerate() {
                diff_value(&alloc::format!("{path}[{i}]"), x, y, out);
            }
        }
        (Value::Num(e), Value::Num(a)) => {
            if !num_eq(e, a) {
                out.push(Difference {
                    path: path.to_string(),
                    expected: e.clone(),
                    actual: a.clone(),
                });
            }
        }
        (e, a) if e == a => {}
        (e, a) => out.push(Difference {
            path: path.to_string(),
            expected: render(e),
            actual: render(a),
        }),
    }
}

/// Members of two objects, compared by key; member order is not significant.
fn diff_object(
    path: &str,
    expected: &[(String, Value)],
    actual: &[(String, Value)],
    out: &mut Vec<Difference>,
) {
    for (key, e) in expected {
        if IGNORED.contains(&key.as_str()) {
            continue;
        }
        let p = alloc::format!("{path}.{}", member(key));
        match actual.iter().find(|(k, _)| k == key) {
            Some((_, a)) => diff_value(&p, e, a, out),
            None => out.push(Difference {
                path: p,
                expected: render(e),
                actual: String::from("<absent>"),
            }),
        }
    }
    for (key, a) in actual {
        if IGNORED.contains(&key.as_str()) || expected.iter().any(|(k, _)| k == key) {
            continue;
        }
        out.push(Difference {
            path: alloc::format!("{path}.{}", member(key)),
            expected: String::from("<absent>"),
            actual: render(a),
        });
    }
}

/// `key` as a path segment: `.name` for identifiers, `["name"]` otherwise.
fn member(key: &str) -> String {
    if key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key.is_empty()
    {
        key.to_string()
    } else {
        alloc::format!("[{}]", json::string(key))
    }
}

/// Numbers: identical text is equal; integers compare exactly past 2⁵³;
/// otherwise the engineering semantics of `f64` apply (-0.0 == 0.0).
fn num_eq(expected: &str, actual: &str) -> bool {
    if expected == actual {
        return true;
    }
    match (expected.parse::<i128>(), actual.parse::<i128>()) {
        (Ok(e), Ok(a)) => return e == a,
        _ => {}
    }
    match (expected.parse::<f64>(), actual.parse::<f64>()) {
        (Ok(e), Ok(a)) => e == a,
        _ => false,
    }
}

/// A JSON value as canonical text for the report.
fn render(v: &Value) -> String {
    match v {
        Value::Null => String::from("null"),
        Value::Bool(b) => alloc::format!("{b}"),
        Value::Num(n) => n.clone(),
        Value::Str(s) => json::string(s),
        Value::Arr(items) => alloc::format!(
            "[{}]",
            items.iter().map(render).collect::<Vec<_>>().join(",")
        ),
        Value::Obj(members) => alloc::format!(
            "{{{}}}",
            members
                .iter()
                .map(|(k, v)| alloc::format!("{}:{}", json::string(k), render(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_output_verifies() {
        let g = "{\"offset\":0,\"apid\":4,\"name\":\"HK\",\"dictionary_version\":\"1.0.0\",\"values\":{\"t\":{\"raw\":5,\"eng\":23.5}}}\n";
        assert!(compare(g, g).unwrap().is_empty());
    }

    #[test]
    fn version_bump_alone_does_not_fail() {
        let g = "{\"offset\":0,\"dictionary_version\":\"1.0.0\",\"values\":{\"t\":{\"raw\":5,\"eng\":23.5}}}";
        let a = "{\"offset\":0,\"dictionary_version\":\"2.1.0\",\"values\":{\"t\":{\"raw\":5,\"eng\":23.5}}}";
        assert!(compare(g, a).unwrap().is_empty());
    }

    #[test]
    fn changed_values_are_reported_by_path() {
        let g = "{\"offset\":0,\"values\":{\"t\":{\"raw\":5,\"eng\":23.5,\"state\":\"ON\"}}}\n{\"offset\":10,\"values\":{}}";
        let a = "{\"offset\":0,\"values\":{\"t\":{\"raw\":5,\"eng\":24.0,\"state\":\"OFF\"}}}\n{\"offset\":10,\"values\":{\"x\":{\"raw\":1}}}";
        let d = compare(g, a).unwrap();
        let paths: Vec<_> = d.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "event[0].values.t.eng",
                "event[0].values.t.state",
                "event[1].values.x"
            ]
        );
        assert_eq!(d[0].expected, "23.5");
        assert_eq!(d[0].actual, "24.0");
        assert_eq!(d[1].expected, "\"ON\"");
        assert_eq!(d[2].expected, "<absent>");
        assert_eq!(d[2].actual, "{\"raw\":1}");
    }

    #[test]
    fn numbers_compare_semantically() {
        let g = "{\"v\":{\"a\":0.0,\"big\":18446744073709551615}}";
        // -0.0 == 0.0, but a different 64-bit raw is a real difference.
        let a = "{\"v\":{\"a\":-0.0,\"big\":18446744073709551614}}";
        let d = compare(g, a).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].path, "event[0].v.big");
        assert_eq!(d[0].expected, "18446744073709551615");
    }

    #[test]
    fn event_count_mismatch_is_reported() {
        let g = "{\"offset\":0}\n{\"offset\":10}\n";
        let d = compare(g, "{\"offset\":0}").unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].path, "events");
        assert_eq!(d[0].expected, "2 event(s)");
        assert_eq!(d[0].actual, "1 event(s)");
    }

    #[test]
    fn malformed_golden_names_the_line() {
        let e = compare("{\"offset\":0}\n{bad json}", "{\"offset\":0}").unwrap_err();
        assert_eq!(e.line, 2);
    }
}
