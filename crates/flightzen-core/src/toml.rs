//! A small, zero-dependency TOML reader for `.flightzen` dictionaries.
//!
//! It implements the subset of TOML 1.0 that dictionaries need: tables,
//! arrays of tables, dotted keys, basic/literal (and multi-line) strings,
//! integers (decimal, hex, octal, binary, with `_`), floats, booleans, arrays
//! and inline tables. Date-time values are not supported (epochs are strings).
//! Key order is preserved so diagnostics and round-trips are deterministic.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// A TOML value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Array(Vec<Value>),
    Table(Table),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::String(_) => "string",
            Self::Integer(_) => "integer",
            Self::Float(_) => "float",
            Self::Boolean(_) => "boolean",
            Self::Array(_) => "array",
            Self::Table(_) => "table",
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_integer(&self) -> Option<i64> {
        match *self {
            Self::Integer(i) => Some(i),
            _ => None,
        }
    }
    /// Integers are accepted where a float is expected.
    pub fn as_float(&self) -> Option<f64> {
        match *self {
            Self::Float(f) => Some(f),
            Self::Integer(i) => Some(i as f64),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Boolean(b) => Some(b),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Self::Table(t) => Some(t),
            _ => None,
        }
    }
}

/// An insertion-ordered table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    pub entries: Vec<(String, Value)>,
}

impl Table {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }
}

/// A parse error with a 1-based line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for TomlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Parses a TOML document into its root table.
pub fn parse(src: &str) -> Result<Table, TomlError> {
    let mut p = Parser {
        s: src.as_bytes(),
        src,
        pos: 0,
        line: 1,
    };
    p.document()
}

struct Parser<'a> {
    s: &'a [u8],
    src: &'a str,
    pos: usize,
    line: usize,
}

type R<T> = Result<T, TomlError>;

/// Tables created by `[header]` are "explicit"; we track explicitly defined
/// header paths to reject duplicates.
struct Doc {
    root: Table,
    defined: Vec<Vec<String>>,
}

impl<'a> Parser<'a> {
    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(TomlError {
            line: self.line,
            message: msg.into(),
        })
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn peek_at(&self, off: usize) -> Option<u8> {
        self.s.get(self.pos + off).copied()
    }

    fn starts_with(&self, lit: &str) -> bool {
        self.s[self.pos..].starts_with(lit.as_bytes())
    }

    fn bump(&mut self) -> Option<u8> {
        let c = self.peek()?;
        self.pos += 1;
        if c == b'\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some(b'#') {
            while !matches!(self.peek(), None | Some(b'\n')) {
                self.pos += 1;
            }
        }
    }

    /// Skips whitespace, comments and newlines.
    fn skip_blank(&mut self) {
        loop {
            self.skip_ws();
            self.skip_comment();
            match self.peek() {
                Some(b'\n') => {
                    self.bump();
                }
                Some(b'\r') if self.peek_at(1) == Some(b'\n') => {
                    self.pos += 1;
                    self.bump();
                }
                _ => break,
            }
        }
    }

    fn end_of_line(&mut self) -> R<()> {
        self.skip_ws();
        self.skip_comment();
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.bump();
                Ok(())
            }
            Some(b'\r') if self.peek_at(1) == Some(b'\n') => {
                self.pos += 1;
                self.bump();
                Ok(())
            }
            Some(c) => self.err(format!("expected end of line, found `{}`", c as char)),
        }
    }

    fn document(&mut self) -> R<Table> {
        let mut doc = Doc {
            root: Table::default(),
            defined: Vec::new(),
        };
        let mut current: Vec<PathSeg> = Vec::new();
        loop {
            self.skip_blank();
            match self.peek() {
                None => break,
                Some(b'[') => {
                    let array = self.peek_at(1) == Some(b'[');
                    self.pos += if array { 2 } else { 1 };
                    self.skip_ws();
                    let key = self.key()?;
                    self.skip_ws();
                    let close = if array { "]]" } else { "]" };
                    if !self.starts_with(close) {
                        return self.err(format!("expected `{close}`"));
                    }
                    self.pos += close.len();
                    self.end_of_line()?;
                    current = self.open_header(&mut doc, &key, array)?;
                }
                Some(_) => {
                    let key = self.key()?;
                    self.skip_ws();
                    if self.bump() != Some(b'=') {
                        return self.err("expected `=` after key");
                    }
                    self.skip_ws();
                    let value = self.value()?;
                    self.end_of_line()?;
                    let line = self.line;
                    let table = navigate(&mut doc.root, &current)
                        .map_err(|m| TomlError { line, message: m })?;
                    insert_dotted(table, &key, value).map_err(|m| TomlError {
                        line: line - 1,
                        message: m,
                    })?;
                }
            }
        }
        Ok(doc.root)
    }

    fn open_header(&self, doc: &mut Doc, key: &[String], array: bool) -> R<Vec<PathSeg>> {
        let mut table = &mut doc.root;
        let mut path = Vec::new();
        for (i, k) in key.iter().enumerate() {
            let last = i + 1 == key.len();
            if last && array {
                match table.get_mut(k) {
                    None => {
                        table.entries.push((
                            k.clone(),
                            Value::Array(Vec::from([Value::Table(Table::default())])),
                        ));
                    }
                    Some(Value::Array(a)) if a.iter().all(|v| matches!(v, Value::Table(_))) => {
                        a.push(Value::Table(Table::default()));
                    }
                    Some(_) => return self.err(format!("`{k}` is not an array of tables")),
                }
                path.push(PathSeg::LastOf(k.clone()));
                return Ok(path);
            }
            if table.get(k).is_none() {
                table
                    .entries
                    .push((k.clone(), Value::Table(Table::default())));
            }
            let seg = match table.get_mut(k) {
                Some(Value::Table(_)) => PathSeg::Key(k.clone()),
                Some(Value::Array(a)) if matches!(a.last(), Some(Value::Table(_))) && !last => {
                    PathSeg::LastOf(k.clone())
                }
                _ => return self.err(format!("`{k}` is already defined as a value")),
            };
            table = match seg_mut(table, &seg) {
                Some(t) => t,
                None => return self.err("invalid table path"),
            };
            path.push(seg);
        }
        if !array {
            let p: Vec<String> = key.to_vec();
            // Only reject redefinition of plain (non-array) headers whose path
            // contains no array element; nested `[a.b]` under `[[a]]` is fine
            // because each element is a fresh table.
            if !path.iter().any(|s| matches!(s, PathSeg::LastOf(_))) {
                if doc.defined.contains(&p) {
                    return self.err(format!("table `[{}]` defined twice", p.join(".")));
                }
                doc.defined.push(p);
            }
        }
        Ok(path)
    }

    fn key(&mut self) -> R<Vec<String>> {
        let mut parts = Vec::new();
        loop {
            self.skip_ws();
            let part = match self.peek() {
                Some(b'"') => {
                    self.pos += 1;
                    self.basic_string()?
                }
                Some(b'\'') => {
                    self.pos += 1;
                    self.literal_string()?
                }
                _ => {
                    let start = self.pos;
                    while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                    {
                        self.pos += 1;
                    }
                    if start == self.pos {
                        return self.err("expected a key");
                    }
                    self.src[start..self.pos].to_string()
                }
            };
            parts.push(part);
            self.skip_ws();
            if self.peek() == Some(b'.') {
                self.pos += 1;
            } else {
                return Ok(parts);
            }
        }
    }

    fn value(&mut self) -> R<Value> {
        match self.peek() {
            None => self.err("expected a value"),
            Some(b'"') => {
                if self.starts_with("\"\"\"") {
                    self.pos += 3;
                    self.ml_basic_string().map(Value::String)
                } else {
                    self.pos += 1;
                    self.basic_string().map(Value::String)
                }
            }
            Some(b'\'') => {
                if self.starts_with("'''") {
                    self.pos += 3;
                    self.ml_literal_string().map(Value::String)
                } else {
                    self.pos += 1;
                    self.literal_string().map(Value::String)
                }
            }
            Some(b'[') => {
                self.pos += 1;
                self.array()
            }
            Some(b'{') => {
                self.pos += 1;
                self.inline_table()
            }
            Some(_) => self.scalar(),
        }
    }

    fn array(&mut self) -> R<Value> {
        let mut items = Vec::new();
        loop {
            self.skip_blank();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(Value::Array(items));
            }
            items.push(self.value()?);
            self.skip_blank();
            match self.bump() {
                Some(b',') => {}
                Some(b']') => return Ok(Value::Array(items)),
                _ => return self.err("expected `,` or `]` in array"),
            }
        }
    }

    fn inline_table(&mut self) -> R<Value> {
        let mut t = Table::default();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Table(t));
        }
        loop {
            self.skip_ws();
            let key = self.key()?;
            self.skip_ws();
            if self.bump() != Some(b'=') {
                return self.err("expected `=` in inline table");
            }
            self.skip_ws();
            let v = self.value()?;
            let line = self.line;
            insert_dotted(&mut t, &key, v).map_err(|m| TomlError { line, message: m })?;
            self.skip_ws();
            match self.bump() {
                Some(b',') => {
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        return Ok(Value::Table(t));
                    }
                }
                Some(b'}') => return Ok(Value::Table(t)),
                _ => return self.err("expected `,` or `}` in inline table"),
            }
        }
    }

    fn escape(&mut self, out: &mut String) -> R<()> {
        let c = match self.bump() {
            Some(c) => c,
            None => return self.err("unterminated escape"),
        };
        let ch = match c {
            b'b' => '\u{8}',
            b't' => '\t',
            b'n' => '\n',
            b'f' => '\u{c}',
            b'r' => '\r',
            b'"' => '"',
            b'\\' => '\\',
            b'u' | b'U' => {
                let n = if c == b'u' { 4 } else { 8 };
                let end = self.pos + n;
                let hex = match self.src.get(self.pos..end) {
                    Some(h) => h,
                    None => return self.err("truncated unicode escape"),
                };
                let cp = match u32::from_str_radix(hex, 16) {
                    Ok(cp) => cp,
                    Err(_) => return self.err("invalid unicode escape"),
                };
                self.pos = end;
                match char::from_u32(cp) {
                    Some(ch) => ch,
                    None => return self.err("invalid unicode scalar"),
                }
            }
            _ => return self.err(format!("invalid escape `\\{}`", c as char)),
        };
        out.push(ch);
        Ok(())
    }

    /// Pushes the UTF-8 character starting at the cursor.
    fn push_char(&mut self, out: &mut String) {
        let rest = &self.src[self.pos..];
        let ch = rest.chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        for _ in 0..ch.len_utf8() {
            self.bump();
        }
    }

    fn basic_string(&mut self) -> R<String> {
        let mut out = String::new();
        loop {
            match self.peek() {
                None | Some(b'\n') => return self.err("unterminated string"),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    self.escape(&mut out)?;
                }
                Some(_) => self.push_char(&mut out),
            }
        }
    }

    fn literal_string(&mut self) -> R<String> {
        let start = self.pos;
        loop {
            match self.peek() {
                None | Some(b'\n') => return self.err("unterminated string"),
                Some(b'\'') => {
                    let s = self.src[start..self.pos].to_string();
                    self.pos += 1;
                    return Ok(s);
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    fn skip_leading_newline(&mut self) {
        if self.peek() == Some(b'\n') {
            self.bump();
        } else if self.starts_with("\r\n") {
            self.pos += 1;
            self.bump();
        }
    }

    fn ml_basic_string(&mut self) -> R<String> {
        self.skip_leading_newline();
        let mut out = String::new();
        loop {
            if self.starts_with("\"\"\"") {
                self.pos += 3;
                // Up to two extra quotes may close the string.
                while self.peek() == Some(b'"') && out.len() < usize::MAX {
                    out.push('"');
                    self.pos += 1;
                }
                return Ok(out);
            }
            match self.peek() {
                None => return self.err("unterminated multi-line string"),
                Some(b'\\') => {
                    self.pos += 1;
                    // Line-ending backslash trims following whitespace.
                    let save = (self.pos, self.line);
                    self.skip_ws();
                    if matches!(self.peek(), Some(b'\n' | b'\r')) {
                        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                            self.bump();
                        }
                    } else {
                        (self.pos, self.line) = save;
                        self.escape(&mut out)?;
                    }
                }
                Some(_) => self.push_char(&mut out),
            }
        }
    }

    fn ml_literal_string(&mut self) -> R<String> {
        self.skip_leading_newline();
        let start = self.pos;
        loop {
            if self.starts_with("'''") {
                let mut end = self.pos;
                self.pos += 3;
                while self.peek() == Some(b'\'') {
                    self.pos += 1;
                    end += 1;
                }
                return Ok(self.src[start..end].to_string());
            }
            if self.bump().is_none() {
                return self.err("unterminated multi-line string");
            }
        }
    }

    fn scalar(&mut self) -> R<Value> {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'+' | b'-' | b'.' | b':'))
        {
            self.pos += 1;
        }
        let tok = &self.src[start..self.pos];
        if tok.is_empty() {
            return self.err("expected a value");
        }
        match parse_scalar(tok) {
            Some(v) => Ok(v),
            None => self.err(format!("invalid value `{tok}`")),
        }
    }
}

fn parse_scalar(tok: &str) -> Option<Value> {
    match tok {
        "true" => return Some(Value::Boolean(true)),
        "false" => return Some(Value::Boolean(false)),
        "inf" | "+inf" => return Some(Value::Float(f64::INFINITY)),
        "-inf" => return Some(Value::Float(f64::NEG_INFINITY)),
        "nan" | "+nan" | "-nan" => return Some(Value::Float(f64::NAN)),
        _ => {}
    }
    if tok.contains(':') {
        return None; // date-times unsupported
    }
    let (neg, body) = match tok.as_bytes()[0] {
        b'-' => (true, &tok[1..]),
        b'+' => (false, &tok[1..]),
        _ => (false, tok),
    };
    if body.is_empty() || !valid_underscores(body) {
        return None;
    }
    let radix = match body.get(..2) {
        Some("0x") => Some(16),
        Some("0o") => Some(8),
        Some("0b") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        if tok.starts_with(['+', '-']) {
            return None;
        }
        let digits: String = body[2..].chars().filter(|&c| c != '_').collect();
        if digits.is_empty() {
            return None;
        }
        return i64::from_str_radix(&digits, radix).ok().map(Value::Integer);
    }
    let clean: String = body.chars().filter(|&c| c != '_').collect();
    let is_float = clean.contains(['.', 'e', 'E']);
    if !clean.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    if !is_float {
        if clean.len() > 1 && clean.starts_with('0') {
            return None;
        }
        let v: i64 = if neg {
            format!("-{clean}").parse().ok()?
        } else {
            clean.parse().ok()?
        };
        return Some(Value::Integer(v));
    }
    // TOML floats need digits on both sides of `.`.
    if let Some(i) = clean.find('.') {
        let after = clean.as_bytes().get(i + 1)?;
        if !after.is_ascii_digit() {
            return None;
        }
    }
    let f: f64 = clean.parse().ok()?;
    Some(Value::Float(if neg { -f } else { f }))
}

fn valid_underscores(s: &str) -> bool {
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b'_' {
            let ok = i > 0
                && i + 1 < b.len()
                && b[i - 1].is_ascii_alphanumeric()
                && b[i + 1].is_ascii_alphanumeric();
            if !ok {
                return false;
            }
        }
    }
    true
}

#[derive(Debug, Clone)]
enum PathSeg {
    Key(String),
    LastOf(String),
}

fn seg_mut<'t>(t: &'t mut Table, seg: &PathSeg) -> Option<&'t mut Table> {
    match seg {
        PathSeg::Key(k) => match t.get_mut(k)? {
            Value::Table(t) => Some(t),
            _ => None,
        },
        PathSeg::LastOf(k) => match t.get_mut(k)? {
            Value::Array(a) => match a.last_mut()? {
                Value::Table(t) => Some(t),
                _ => None,
            },
            _ => None,
        },
    }
}

fn navigate<'t>(root: &'t mut Table, path: &[PathSeg]) -> Result<&'t mut Table, String> {
    let mut t = root;
    for seg in path {
        t = seg_mut(t, seg).ok_or_else(|| String::from("invalid table path"))?;
    }
    Ok(t)
}

fn insert_dotted(table: &mut Table, key: &[String], value: Value) -> Result<(), String> {
    let (last, parents) = key.split_last().ok_or_else(|| String::from("empty key"))?;
    let mut t = table;
    for k in parents {
        if t.get(k).is_none() {
            t.entries.push((k.clone(), Value::Table(Table::default())));
        }
        t = match t.get_mut(k) {
            Some(Value::Table(inner)) => inner,
            _ => return Err(format!("`{k}` is not a table")),
        };
    }
    if t.get(last).is_some() {
        return Err(format!("duplicate key `{}`", key.join(".")));
    }
    t.entries.push((last.clone(), value));
    Ok(())
}

// ---------------------------------------------------------------------------
// Writing helpers (used by the dictionary serializer).

/// Formats a string as a TOML basic string.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Formats a key, quoting it when it is not a bare key.
pub fn key(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        s.to_string()
    } else {
        quote(s)
    }
}

/// Formats a float so that it reads back bit-identically.
pub fn float(f: f64) -> String {
    if f.is_nan() {
        "nan".into()
    } else if f.is_infinite() {
        if f > 0.0 { "inf" } else { "-inf" }.into()
    } else {
        // `Debug` is the shortest round-trip form and always has `.` or `e`.
        format!("{f:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_example() {
        let src = r#"
# comment
[mission]
name = "KZ-SIM-1"
version = "1.4.0"
time_code = { kind = "CUC", coarse_octets = 4, fine_octets = 2, epoch = "2000-01-01T00:00:00 TAI" }

[[packet]]
name = "EPS_HK"
apid = 0x064
rate_hz = 1

  [[packet.field]]
  name = "batt_voltage"
  calibration = { kind = "poly", coeffs = [0.0, 0.001] }
  limits = { warn = [6.8, 8.4], alarm = [6.4, 8.6] }

  [[packet.field]]
  name = "heater_state"
  enum = { 0 = "OFF", 1 = "ON" }

[[packet]]
name = "B"
apid = 1_000
"#;
        let t = parse(src).unwrap();
        let m = t.get("mission").unwrap().as_table().unwrap();
        assert_eq!(m.get("name").unwrap().as_str(), Some("KZ-SIM-1"));
        let tc = m.get("time_code").unwrap().as_table().unwrap();
        assert_eq!(tc.get("fine_octets").unwrap().as_integer(), Some(2));
        let pk = t.get("packet").unwrap().as_array().unwrap();
        assert_eq!(pk.len(), 2);
        let p0 = pk[0].as_table().unwrap();
        assert_eq!(p0.get("apid").unwrap().as_integer(), Some(0x64));
        let fields = p0.get("field").unwrap().as_array().unwrap();
        assert_eq!(fields.len(), 2);
        let e = fields[1].as_table().unwrap().get("enum").unwrap();
        assert_eq!(e.as_table().unwrap().get("1").unwrap().as_str(), Some("ON"));
        assert_eq!(
            pk[1].as_table().unwrap().get("apid").unwrap().as_integer(),
            Some(1000)
        );
    }

    #[test]
    fn strings_and_numbers() {
        let t = parse(
            "a = \"x\\ty\\u00e9\"\nb = 'C:\\\\p'\nc = -1.5e3\nd = [\n 1,\n 2, # c\n]\ne = \"\"\"\nhi\\\n   there\"\"\"\nf = 0b101\ng.h = true\n",
        )
        .unwrap();
        assert_eq!(t.get("a").unwrap().as_str(), Some("x\tyé"));
        assert_eq!(t.get("b").unwrap().as_str(), Some("C:\\\\p"));
        assert_eq!(t.get("c").unwrap().as_float(), Some(-1500.0));
        assert_eq!(t.get("d").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(t.get("e").unwrap().as_str(), Some("hithere"));
        assert_eq!(t.get("f").unwrap().as_integer(), Some(5));
        let g = t.get("g").unwrap().as_table().unwrap();
        assert_eq!(g.get("h").unwrap().as_bool(), Some(true));
    }

    #[test]
    fn errors_have_lines() {
        let e = parse("a = 1\na = 2\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(parse("[x]\n[x]\n").is_err());
        assert!(parse("a = 01\n").is_err());
        assert!(parse("a = 1.\n").is_err());
        assert!(parse("a = \"open\n").is_err());
        assert!(parse("a = 1 b\n").is_err());
        assert!(parse("a = 1979-05-27T07:32:00Z\n").is_err());
    }

    #[test]
    fn float_roundtrip() {
        for f in [0.0, 1.0, -0.001, 1e-7, 6.02e23, 0.1 + 0.2] {
            let s = float(f);
            assert_eq!(parse_scalar(&s), Some(Value::Float(f)), "{s}");
        }
    }
}
