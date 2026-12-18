//! C header import: packet layouts from the C structs flight software
//! already compiles.
//!
//! It reads a practical subset of C declarations, not the whole language:
//! `struct`, `union`, `enum` and `typedef` at file scope, fixed-width and
//! basic integer types, `float`, `double`, `bool`, fixed arrays, bit-fields,
//! object-like `#define` constants, `#pragma pack` and `packed` attributes.
//! Function declarations and other file-scope code are skipped. The
//! preprocessor is not run: `#include` is ignored and both branches of an
//! `#if` are read.
//!
//! ## Which structs become packets
//!
//! A struct becomes a packet or command only when told so, either by a
//! `@flightzen` line in the comment right before it, or by
//! [`CHeaderOptions::packets`] / [`CHeaderOptions::commands`]:
//!
//! ```c
//! /**
//!  * EPS housekeeping.
//!  * @flightzen packet apid=0x064 service=3 subservice=25 secondary_header=pus_tm_v2
//!  */
//! typedef struct __attribute__((packed)) { ... } EpsHk_t;
//! ```
//!
//! Keys: `apid` (required), `service`, `subservice`, `id=FIELD:VALUE`,
//! `secondary_header=none|pus_tm_v2|pus_tc_v2|custom`, `name=NAME`, and the
//! flag `primary_header` when the struct starts with the 6-octet CCSDS
//! primary header (its members are dropped and later offsets rebased).
//! Without `primary_header` the struct is the application data after the
//! secondary header.
//!
//! ## Layout rules (stated, not guessed per file)
//!
//! * Byte order is the mission's (`--endianness`); a C header does not say.
//! * Natural alignment: each scalar is aligned to its size, a struct to its
//!   largest member, with tail padding. `#pragma pack(N)` and
//!   `__attribute__((packed))` (also `__packed`, or a `#define` that expands
//!   to it) cap alignment.
//! * Bit-fields follow the GCC/Clang (System V) rules: a field never crosses
//!   a boundary of its declared type's size unless the struct is packed, and
//!   a non-bit-field member starts at the next aligned octet. On big-endian
//!   targets fields fill from the most significant bit; on little-endian
//!   targets from the least significant bit, so a field there must sit
//!   within one octet. MSVC lays bit-fields out differently.
//! * `char`, `short`, `int` and `long long` are 8, 16, 32 and 64 bits; plain
//!   `long` is rejected (its size differs between targets). An `enum` member
//!   is a 32-bit signed integer with the enum's labels.
//! * A member comment that starts with `[unit]` sets the unit, e.g.
//!   `uint16_t vbat; /**< [mV] battery voltage */`.
//! * `char s[N]` is `string[N]`; `char s[M][N]` expands into `s_0`, `s_1`, ….
//!   Scalar members with a count — `uint16_t v[3]`, `float f[4][2]` — are
//!   `scalar[N]` fields (dimensions fold flat).
//!
//! ## Not read (reported as notes)
//!
//! Unions keep their space but are not decoded; arrays over 65 535 elements
//! (or over 64 strings / struct elements) are skipped; structs without a
//! `@flightzen` line are used only as member types.

use crate::eds::{Source, MAX_EXPANDED_ARRAY};
use crate::icd::{FlattenMark, Imported};
use crate::model::*;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// An import error with the file label and 1-based line (0 if unknown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CHeaderError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for CHeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.file.is_empty(), self.line) {
            (true, 0) => f.write_str(&self.message),
            (false, 0) => write!(f, "{}: {}", self.file, self.message),
            (_, l) => write!(f, "{}:{}: {}", self.file, l, self.message),
        }
    }
}

/// Mission settings and struct selections.
#[derive(Debug, Clone, PartialEq)]
pub struct CHeaderOptions {
    pub name: String,
    pub version: Version,
    /// Target byte order; `None` means big-endian, with a note.
    pub endianness: Option<Endianness>,
    pub time_code: Option<TimeCode>,
    /// Struct (typedef or tag) name → APID, for headers without annotations.
    pub packets: BTreeMap<String, u16>,
    /// Struct name → APID for telecommands.
    pub commands: BTreeMap<String, u16>,
    /// Keep the pre-`[[type]]` `_`-joined member names instead of emitting
    /// record types (deprecated emission, kept for one release).
    pub flatten: bool,
}

impl Default for CHeaderOptions {
    fn default() -> Self {
        Self {
            name: "MISSION".into(),
            version: Version::new(0, 1, 0),
            endianness: None,
            time_code: None,
            packets: BTreeMap::new(),
            commands: BTreeMap::new(),
            flatten: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Lexer

#[derive(Debug, Clone, PartialEq)]
enum T {
    Ident(String),
    Num(String),
    Punct(&'static str),
    /// A string or character literal (content not needed).
    Lit,
    /// A preprocessor line, without the `#`.
    Directive(String),
}

#[derive(Debug, Clone)]
struct Tok {
    t: T,
    line: usize,
}

#[derive(Debug, Clone)]
struct Comment {
    text: String,
    /// Index of the token right after the comment.
    next: usize,
    /// The comment starts on the same line as the token before it.
    trailing: bool,
}

const PUNCTS: &[&str] = &[
    "<<", ">>", "::", "{", "}", "(", ")", "[", "]", ";", ",", ":", "=", "*", "+", "-", "/", "%",
    "&", "|", "^", "~", "<", ">", "!", "?", ".",
];

fn lex(src: &str) -> Result<(Vec<Tok>, Vec<Comment>), (usize, String)> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut line = 1;
    let mut toks: Vec<Tok> = Vec::new();
    let mut comments = Vec::new();
    let mut line_start = true;
    let mut last_tok_line = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            line_start = true;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            let start = i + 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            comments.push(Comment {
                text: src[start..i].to_string(),
                next: toks.len(),
                trailing: last_tok_line == line && !toks.is_empty(),
            });
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            let start_line = line;
            let start = i + 2;
            i += 2;
            loop {
                if i + 1 >= b.len() {
                    return Err((start_line, "unterminated comment".into()));
                }
                if b[i] == b'*' && b[i + 1] == b'/' {
                    break;
                }
                if b[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            comments.push(Comment {
                text: src[start..i].to_string(),
                next: toks.len(),
                trailing: last_tok_line == start_line && !toks.is_empty(),
            });
            i += 2;
            continue;
        }
        if c == b'#' && line_start {
            let l = line;
            let mut text = String::new();
            i += 1;
            while i < b.len() && b[i] != b'\n' {
                if b[i] == b'\\' && b.get(i + 1) == Some(&b'\n') {
                    line += 1;
                    i += 2;
                    text.push(' ');
                    continue;
                }
                if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                    break;
                }
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    i += 2;
                    while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                        if b[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                    i += 2;
                    text.push(' ');
                    continue;
                }
                // Directive text is ASCII-significant; keep other bytes as-is.
                let ch_len = utf8_len(b[i]);
                text.push_str(src.get(i..i + ch_len).unwrap_or(" "));
                i += ch_len;
            }
            toks.push(Tok {
                t: T::Directive(text.trim().to_string()),
                line: l,
            });
            last_tok_line = line;
            continue;
        }
        line_start = false;
        let l = line;
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            toks.push(Tok {
                t: T::Ident(src[s..i].to_string()),
                line: l,
            });
        } else if c.is_ascii_digit() {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                i += 1;
            }
            toks.push(Tok {
                t: T::Num(src[s..i].to_string()),
                line: l,
            });
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                if b[i] == b'\\' {
                    i += 1;
                }
                if i < b.len() && b[i] == b'\n' {
                    return Err((l, "unterminated literal".into()));
                }
                i += 1;
            }
            if i >= b.len() {
                return Err((l, "unterminated literal".into()));
            }
            i += 1;
            toks.push(Tok { t: T::Lit, line: l });
        } else if let Some(p) = PUNCTS.iter().find(|p| b[i..].starts_with(p.as_bytes())) {
            i += p.len();
            toks.push(Tok {
                t: T::Punct(p),
                line: l,
            });
        } else {
            // Anything else (`@`, `$`, `\`, non-ASCII) is not C we read.
            i += utf8_len(c);
            toks.push(Tok {
                t: T::Punct("?"),
                line: l,
            });
        }
        last_tok_line = l;
    }
    Ok((toks, comments))
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xF0..=0xF7 => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

// ---------------------------------------------------------------------------
// Declarations

#[derive(Debug, Clone, PartialEq)]
enum Ty {
    Int {
        bits: u8,
        signed: bool,
    },
    F32,
    F64,
    Bool,
    Char,
    /// A typedef name, resolved at layout time.
    Named(String),
    Struct(String),
    Enum(String),
}

#[derive(Debug, Clone)]
struct Member {
    name: String,
    ty: Ty,
    dims: Vec<u64>,
    bits: Option<u32>,
    doc: Option<String>,
    line: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Ann {
    command: bool,
    apid: Option<u16>,
    service: Option<u8>,
    subservice: Option<u8>,
    id: Option<IdMatch>,
    secondary_header: Option<SecondaryHeader>,
    name: Option<String>,
    primary_header: bool,
}

#[derive(Debug, Clone)]
struct Rec {
    /// Tag or generated name.
    key: String,
    /// The typedef name, if any (preferred for packet names).
    alias: Option<String>,
    members: Vec<Member>,
    union: bool,
    /// Maximum alignment in octets (`Some(1)` = packed).
    pack: Option<u64>,
    doc: Option<String>,
    ann: Option<Ann>,
    file: usize,
    line: usize,
}

struct Parser<'a> {
    toks: &'a [Tok],
    comments: &'a [Comment],
    i: usize,
    file: usize,
    label: &'a str,
}

#[derive(Default)]
struct Defs {
    defines: BTreeMap<String, String>,
    consts: BTreeMap<String, i64>,
    enums: BTreeMap<String, Vec<EnumEntry>>,
    typedefs: BTreeMap<String, (Ty, Vec<u64>)>,
    recs: Vec<Rec>,
    pack_stack: Vec<Option<u64>>,
    pack: Option<u64>,
    anon: usize,
    notes: Vec<String>,
}

impl Defs {
    fn note(&mut self, n: String) {
        if !self.notes.contains(&n) {
            self.notes.push(n);
        }
    }
}

type PResult<T> = Result<T, CHeaderError>;

impl Parser<'_> {
    fn err<T>(&self, msg: impl Into<String>) -> PResult<T> {
        let line = self
            .toks
            .get(self.i)
            .or_else(|| self.toks.last())
            .map_or(0, |t| t.line);
        Err(CHeaderError {
            file: self.label.to_string(),
            line,
            message: msg.into(),
        })
    }

    fn peek(&self) -> Option<&T> {
        self.toks.get(self.i).map(|t| &t.t)
    }

    fn line(&self) -> usize {
        self.toks.get(self.i).map_or(0, |t| t.line)
    }

    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Some(T::Punct(q)) if *q == p)
    }

    fn expect(&mut self, p: &str) -> PResult<()> {
        if self.is(p) {
            self.i += 1;
            Ok(())
        } else {
            self.err(format!("expected `{p}`"))
        }
    }

    fn ident(&mut self) -> PResult<String> {
        match self.peek() {
            Some(T::Ident(s)) => {
                let s = s.clone();
                self.i += 1;
                Ok(s)
            }
            _ => self.err("expected a name"),
        }
    }

    /// Doc comment text attached before token `at` (not trailing another token).
    fn doc_before(&self, at: usize) -> Option<String> {
        let parts: Vec<&str> = self
            .comments
            .iter()
            .filter(|c| c.next == at && !c.trailing)
            .map(|c| c.text.as_str())
            .collect();
        clean_doc(&parts.join("\n"))
    }

    /// Comment trailing token `at - 1` on the same line.
    fn doc_after(&self, at: usize) -> Option<String> {
        let parts: Vec<&str> = self
            .comments
            .iter()
            .filter(|c| c.next == at && c.trailing)
            .map(|c| c.text.as_str())
            .collect();
        clean_doc(&parts.join("\n"))
    }

    /// Skips balanced parentheses starting at `(`; returns the inner text.
    fn skip_parens(&mut self) -> PResult<String> {
        self.expect("(")?;
        let mut depth = 1;
        let mut text = String::new();
        while depth > 0 {
            match self.peek() {
                None => return self.err("unbalanced parentheses"),
                Some(T::Punct("(")) => depth += 1,
                Some(T::Punct(")")) => depth -= 1,
                Some(T::Ident(s)) | Some(T::Num(s)) => {
                    text.push_str(s);
                    text.push(' ');
                }
                _ => {}
            }
            self.i += 1;
        }
        Ok(text)
    }

    /// Skips attributes and qualifiers; returns whether one asked for packing.
    fn attrs(&mut self, d: &Defs) -> PResult<bool> {
        let mut packed = false;
        loop {
            match self.peek() {
                Some(T::Ident(s)) if s == "__attribute__" || s == "__declspec" => {
                    self.i += 1;
                    packed |= self.skip_parens()?.contains("packed");
                }
                Some(T::Ident(s))
                    if matches!(s.as_str(), "__packed" | "__PACKED" | "_Packed" | "packed") =>
                {
                    self.i += 1;
                    packed = true;
                }
                Some(T::Ident(s))
                    if matches!(
                        s.as_str(),
                        "const" | "volatile" | "static" | "extern" | "register" | "__extension__"
                    ) =>
                {
                    self.i += 1;
                }
                Some(T::Ident(s)) if s == "alignas" || s == "_Alignas" => {
                    self.i += 1;
                    self.skip_parens()?;
                }
                // A macro that expands to a packing attribute, e.g. `PACKED`.
                Some(T::Ident(s)) if d.defines.get(s).is_some_and(|v| v.contains("packed")) => {
                    self.i += 1;
                    packed = true;
                }
                _ => return Ok(packed),
            }
        }
    }

    /// Integer constant expression up to (not including) a closing token.
    fn const_expr(&mut self, d: &Defs, stop: &[&str]) -> PResult<i64> {
        let start = self.i;
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            match t {
                T::Punct("(") | T::Punct("[") => depth += 1,
                T::Punct(")") | T::Punct("]") if depth > 0 => depth -= 1,
                T::Punct(p) if depth == 0 && stop.contains(p) => break,
                _ => {}
            }
            self.i += 1;
        }
        let toks = &self.toks[start..self.i];
        match eval(toks, d, 0) {
            Some(v) => Ok(v),
            None => {
                let text: Vec<String> = toks.iter().map(tok_text).collect();
                self.i = start;
                self.err(format!(
                    "cannot evaluate `{}` as an integer constant",
                    text.join(" ")
                ))
            }
        }
    }

    /// A type specifier: builtin, typedef name, or struct/union/enum.
    fn type_spec(&mut self, d: &mut Defs) -> PResult<Ty> {
        self.attrs(d)?;
        let line = self.line();
        let Some(T::Ident(first)) = self.peek().cloned() else {
            return self.err("expected a type");
        };
        match first.as_str() {
            "struct" | "union" => {
                self.i += 1;
                let union = first == "union";
                let packed = self.attrs(d)?;
                let tag = match self.peek() {
                    Some(T::Ident(_)) => Some(self.ident()?),
                    _ => None,
                };
                if self.is("{") {
                    let key = tag.unwrap_or_else(|| {
                        d.anon += 1;
                        format!("<anonymous {}>", d.anon)
                    });
                    self.record_body(d, key.clone(), union, packed, line)?;
                    Ok(Ty::Struct(key))
                } else {
                    match tag {
                        Some(t) => Ok(Ty::Struct(t)),
                        None => self.err("struct needs a tag or a body"),
                    }
                }
            }
            "enum" => {
                self.i += 1;
                let mut packed = self.attrs(d)?;
                let tag = match self.peek() {
                    Some(T::Ident(_)) => Some(self.ident()?),
                    _ => None,
                };
                // C++11 / C23 fixed underlying type: `enum E : uint8_t`.
                let mut base = None;
                if self.is(":") {
                    self.i += 1;
                    base = Some(self.type_spec(d)?);
                }
                let key = tag.unwrap_or_else(|| {
                    d.anon += 1;
                    format!("<anonymous enum {}>", d.anon)
                });
                if self.is("{") {
                    self.enum_body(d, &key)?;
                    packed |= self.attrs(d)?;
                }
                if packed && base.is_none() {
                    base = Some(packed_enum_base(
                        d.enums.get(&key).map_or(&[], Vec::as_slice),
                    ));
                }
                match base {
                    Some(b) => {
                        d.typedefs.insert(format!("enum {key}"), (b, Vec::new()));
                    }
                    None => {
                        d.typedefs.entry(format!("enum {key}")).or_insert((
                            Ty::Int {
                                bits: 32,
                                signed: true,
                            },
                            Vec::new(),
                        ));
                    }
                }
                Ok(Ty::Enum(key))
            }
            _ => self.builtin_or_named(),
        }
    }

    fn builtin_or_named(&mut self) -> PResult<Ty> {
        let mut signed = None;
        let mut words: Vec<String> = Vec::new();
        while let Some(T::Ident(s)) = self.peek().cloned() {
            match s.as_str() {
                "signed" | "__signed__" => signed = Some(true),
                "unsigned" => signed = Some(false),
                "char" | "short" | "int" | "long" | "float" | "double" | "_Bool" | "bool"
                | "void" => words.push(s),
                "const" | "volatile" => {}
                _ => {
                    if words.is_empty() && signed.is_none() {
                        self.i += 1;
                        return Ok(fixed_width(&s).unwrap_or(Ty::Named(s)));
                    }
                    break;
                }
            }
            self.i += 1;
        }
        let w: Vec<&str> = words.iter().map(String::as_str).collect();
        let s = signed.unwrap_or(true);
        Ok(match w.as_slice() {
            ["char"] => match signed {
                None => Ty::Char,
                Some(sg) => Ty::Int {
                    bits: 8,
                    signed: sg,
                },
            },
            ["short"] | ["short", "int"] => Ty::Int {
                bits: 16,
                signed: s,
            },
            ["int"] | [] if signed.is_some() || !w.is_empty() => Ty::Int {
                bits: 32,
                signed: s,
            },
            ["long", "long"] | ["long", "long", "int"] => Ty::Int {
                bits: 64,
                signed: s,
            },
            ["long"] | ["long", "int"] => {
                return self.err(
                    "`long` has no fixed size (32 or 64 bits by target); use int32_t or int64_t",
                )
            }
            ["float"] => Ty::F32,
            ["double"] => Ty::F64,
            ["long", "double"] => return self.err("`long double` is not supported"),
            ["_Bool"] | ["bool"] => Ty::Bool,
            ["void"] => return self.err("`void` has no size"),
            _ => return self.err("unsupported type"),
        })
    }

    fn enum_body(&mut self, d: &mut Defs, key: &str) -> PResult<()> {
        self.expect("{")?;
        let mut next = 0i64;
        let mut entries = Vec::new();
        while !self.is("}") {
            let name = self.ident()?;
            self.attrs(d)?;
            if self.is("=") {
                self.i += 1;
                next = self.const_expr(d, &[",", "}"])?;
            }
            d.consts.insert(name.clone(), next);
            entries.push(EnumEntry {
                raw: next,
                label: name,
            });
            next = next.saturating_add(1);
            if self.is(",") {
                self.i += 1;
            } else if !self.is("}") {
                return self.err("expected `,` or `}` in enum");
            }
        }
        self.i += 1;
        d.enums.insert(key.to_string(), entries);
        Ok(())
    }

    fn record_body(
        &mut self,
        d: &mut Defs,
        key: String,
        union: bool,
        packed_before: bool,
        line: usize,
    ) -> PResult<()> {
        self.expect("{")?;
        let mut members = Vec::new();
        while !self.is("}") {
            if self.peek().is_none() {
                return self.err("unterminated struct");
            }
            if let Some(T::Directive(dir)) = self.peek().cloned() {
                self.directive(d, &dir)?;
                self.i += 1;
                continue;
            }
            if self.is(";") {
                self.i += 1;
                continue;
            }
            let first = self.i;
            let doc_pre = self.doc_before(first);
            let ty = self.type_spec(d)?;
            // Anonymous struct/union member: its members are inlined by name.
            if self.is(";") {
                let mline = self.line();
                self.i += 1;
                if let Ty::Struct(k) = &ty {
                    if k.starts_with("<anonymous") {
                        members.push(Member {
                            name: String::new(),
                            ty,
                            dims: Vec::new(),
                            bits: None,
                            doc: doc_pre,
                            line: mline,
                        });
                    }
                }
                continue;
            }
            loop {
                self.attrs(d)?;
                if self.is("*") {
                    return self.err("pointer members have no fixed wire meaning");
                }
                // Unnamed bit-field: padding.
                if self.is(":") {
                    let mline = self.line();
                    self.i += 1;
                    let w = self.const_expr(d, &[",", ";"])?;
                    if !(0..=64).contains(&w) {
                        return self.err(format!("bit-field width {w} out of range"));
                    }
                    members.push(Member {
                        name: String::new(),
                        ty: ty.clone(),
                        dims: Vec::new(),
                        bits: Some(w as u32),
                        doc: None,
                        line: mline,
                    });
                    let more = self.is(",");
                    self.i += 1;
                    if more {
                        continue;
                    }
                    break;
                }
                let mline = self.line();
                let name = self.ident()?;
                let mut dims = Vec::new();
                while self.is("[") {
                    self.i += 1;
                    if self.is("]") {
                        return self.err(format!(
                            "`{name}`: flexible array members have no fixed size"
                        ));
                    }
                    let n = self.const_expr(d, &["]"])?;
                    self.expect("]")?;
                    if n < 0 {
                        return self.err(format!("`{name}`: negative array size"));
                    }
                    dims.push(n as u64);
                }
                let mut bits = None;
                if self.is(":") {
                    self.i += 1;
                    let w = self.const_expr(d, &[",", ";"])?;
                    if !(0..=64).contains(&w) {
                        return self.err(format!("`{name}`: bit-field width {w} out of range"));
                    }
                    bits = Some(w as u32);
                }
                self.attrs(d)?;
                let more = self.is(",");
                if !more && !self.is(";") {
                    return self.err(format!("expected `;` after member `{name}`"));
                }
                self.i += 1;
                let doc = self.doc_after(self.i).or_else(|| doc_pre.clone());
                members.push(Member {
                    name,
                    ty: ty.clone(),
                    dims,
                    bits,
                    doc,
                    line: mline,
                });
                if !more {
                    break;
                }
            }
        }
        self.i += 1;
        let packed_after = self.attrs(d)?;
        let pack = if packed_before || packed_after {
            Some(1)
        } else {
            d.pack
        };
        d.recs.push(Rec {
            key,
            alias: None,
            members,
            union,
            pack,
            doc: None,
            ann: None,
            file: self.file,
            line,
        });
        Ok(())
    }

    fn directive(&mut self, d: &mut Defs, dir: &str) -> PResult<()> {
        let mut words = dir.splitn(2, char::is_whitespace);
        let head = words.next().unwrap_or("");
        let rest = words.next().unwrap_or("").trim();
        match head {
            "define" => {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let after = &rest[name.len()..];
                // Function-like macros are not expanded.
                if !name.is_empty() && !after.starts_with('(') {
                    d.defines.insert(name, after.trim().to_string());
                }
            }
            "pragma" => {
                let compact: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
                if let Some(args) = compact
                    .strip_prefix("pack(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let parts: Vec<&str> = args.split(',').collect();
                    let num = |s: &str| s.parse::<u64>().ok().filter(|n| n.is_power_of_two());
                    match parts.as_slice() {
                        [""] => d.pack = None,
                        ["pop", ..] => d.pack = d.pack_stack.pop().unwrap_or(None),
                        ["push"] => d.pack_stack.push(d.pack),
                        ["push", n] => {
                            d.pack_stack.push(d.pack);
                            d.pack = num(n);
                        }
                        [n] => d.pack = num(n),
                        _ => d.note(format!("`#pragma {rest}` not understood; ignored")),
                    }
                }
            }
            "if" | "ifdef" | "ifndef" | "elif"
                if !rest.contains("_H") && !rest.contains("__cplusplus") =>
            {
                d.note("preprocessor conditionals are not evaluated; every branch is read".into());
            }
            _ => {}
        }
        Ok(())
    }

    /// Skips one unrecognized file-scope declaration or block.
    fn skip_decl(&mut self) {
        let mut depth = 0;
        while let Some(t) = self.peek() {
            match t {
                T::Punct("{") => depth += 1,
                T::Punct("}") => {
                    depth -= 1;
                    if depth <= 0 {
                        self.i += 1;
                        if self.is(";") {
                            self.i += 1;
                        }
                        return;
                    }
                }
                T::Punct(";") if depth == 0 => {
                    self.i += 1;
                    return;
                }
                _ => {}
            }
            self.i += 1;
        }
    }

    fn file_scope(&mut self, d: &mut Defs) -> PResult<()> {
        while let Some(t) = self.peek().cloned() {
            let start = self.i;
            match t {
                T::Directive(dir) => {
                    self.directive(d, &dir)?;
                    self.i += 1;
                }
                T::Punct(";") | T::Punct("}") => self.i += 1,
                // `extern "C" {`
                T::Ident(s)
                    if s == "extern"
                        && self.toks.get(self.i + 1).is_some_and(|t| t.t == T::Lit) =>
                {
                    self.i += 2;
                    if self.is("{") {
                        self.i += 1;
                    }
                }
                T::Ident(s) if s == "typedef" => {
                    self.i += 1;
                    let recs_before = d.recs.len();
                    let ty = self.type_spec(d)?;
                    let new_rec = (d.recs.len() > recs_before).then(|| d.recs.len() - 1);
                    loop {
                        self.attrs(d)?;
                        if self.is("*") || self.is("(") {
                            // Pointer or function-pointer typedef: not a wire type.
                            self.skip_decl();
                            break;
                        }
                        let name = self.ident()?;
                        let mut dims = Vec::new();
                        while self.is("[") {
                            self.i += 1;
                            let n = self.const_expr(d, &["]"])?;
                            self.expect("]")?;
                            dims.push(n.max(0) as u64);
                        }
                        let packed = self.attrs(d)?;
                        if let (Some(r), Ty::Struct(k)) = (new_rec, &ty) {
                            let rec = &mut d.recs[r];
                            if &rec.key == k && rec.alias.is_none() && dims.is_empty() {
                                rec.alias = Some(name.clone());
                                if packed {
                                    rec.pack = Some(1);
                                }
                            }
                        }
                        if let Ty::Enum(k) = &ty {
                            if let Some(e) = d.enums.get(k).cloned() {
                                d.enums.entry(name.clone()).or_insert(e);
                            }
                        }
                        d.typedefs.insert(name, (ty.clone(), dims));
                        if self.is(",") {
                            self.i += 1;
                            continue;
                        }
                        if self.is(";") {
                            self.i += 1;
                        }
                        break;
                    }
                    if let Some(r) = new_rec {
                        let doc = self.doc_before(start);
                        let rec = &mut d.recs[r];
                        rec.ann = doc
                            .as_deref()
                            .map(parse_ann)
                            .transpose()
                            .map_err(|m| CHeaderError {
                                file: self.label.to_string(),
                                line: rec.line,
                                message: m,
                            })?
                            .flatten();
                        rec.doc = doc.map(|t| strip_ann(&t)).filter(|t| !t.is_empty());
                    }
                }
                T::Ident(s) if s == "struct" || s == "union" || s == "enum" => {
                    let recs_before = d.recs.len();
                    let save = self.i;
                    let ty = self.type_spec(d)?;
                    if self.is(";") {
                        self.i += 1;
                        if d.recs.len() > recs_before {
                            let doc = self.doc_before(start);
                            let r = d.recs.len() - 1;
                            let line = d.recs[r].line;
                            d.recs[r].ann = doc
                                .as_deref()
                                .map(parse_ann)
                                .transpose()
                                .map_err(|m| CHeaderError {
                                    file: self.label.to_string(),
                                    line,
                                    message: m,
                                })?
                                .flatten();
                            d.recs[r].doc = doc.map(|t| strip_ann(&t)).filter(|t| !t.is_empty());
                        }
                    } else {
                        // A variable or function using the type: skip it.
                        let _ = (ty, save);
                        self.skip_decl();
                    }
                }
                _ => self.skip_decl(),
            }
            if self.i == start {
                self.i += 1;
            }
        }
        Ok(())
    }
}

fn tok_text(t: &Tok) -> String {
    match &t.t {
        T::Ident(s) | T::Num(s) => s.clone(),
        T::Punct(p) => (*p).to_string(),
        T::Lit => "\"…\"".into(),
        T::Directive(d) => format!("#{d}"),
    }
}

/// Strips comment decoration (`*`, `<`, `!`, `/`) and blank lines.
fn clean_doc(raw: &str) -> Option<String> {
    let lines: Vec<String> = raw
        .lines()
        .map(|l| {
            l.trim()
                .trim_start_matches(['*', '<', '!', '/'])
                .trim_start_matches('<')
                .trim()
                .to_string()
        })
        .filter(|l| !l.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn strip_ann(doc: &str) -> String {
    doc.lines()
        .filter(|l| !l.trim_start().starts_with("@flightzen"))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string()
}

fn parse_int(s: &str) -> Option<i64> {
    let t = s.trim_end_matches(['u', 'U', 'l', 'L']);
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()
    } else if let Some(b) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        i64::from_str_radix(b, 2).ok()
    } else if t.len() > 1 && t.starts_with('0') {
        i64::from_str_radix(&t[1..], 8).ok()
    } else {
        t.parse().ok()
    }
}

/// `Ok(None)` when the doc has no `@flightzen` line.
fn parse_ann(doc: &str) -> Result<Option<Ann>, String> {
    let Some(line) = doc
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("@flightzen"))
    else {
        return Ok(None);
    };
    let mut words = line.split_whitespace();
    let mut a = Ann::default();
    match words.next() {
        Some("packet") => {}
        Some("command") => a.command = true,
        other => {
            return Err(format!(
                "@flightzen must be followed by `packet` or `command`, not `{}`",
                other.unwrap_or("")
            ))
        }
    }
    for w in words {
        if w == "primary_header" {
            a.primary_header = true;
            continue;
        }
        let Some((k, v)) = w.split_once('=') else {
            return Err(format!("@flightzen: `{w}` is not KEY=VALUE"));
        };
        let int = |max: i64| {
            parse_int(v)
                .filter(|n| (0..=max).contains(n))
                .ok_or_else(|| format!("@flightzen: `{k}={v}` is out of range"))
        };
        match k {
            "apid" => a.apid = Some(int(0x7FE)? as u16),
            "service" => a.service = Some(int(255)? as u8),
            "subservice" => a.subservice = Some(int(255)? as u8),
            "name" => a.name = Some(v.to_string()),
            "secondary_header" => {
                a.secondary_header = Some(
                    SecondaryHeader::parse(v)
                        .ok_or_else(|| format!("@flightzen: unknown secondary_header `{v}`"))?,
                )
            }
            "id" => {
                let (f, n) = v
                    .split_once(':')
                    .ok_or_else(|| format!("@flightzen: id `{v}` must be FIELD:VALUE"))?;
                let value = parse_int(n)
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| format!("@flightzen: id value `{n}` is not an integer"))?;
                a.id = Some(IdMatch {
                    field: f.to_string(),
                    value: value as u64,
                });
            }
            _ => return Err(format!("@flightzen: unknown key `{k}`")),
        }
    }
    if a.apid.is_none() {
        return Err("@flightzen needs apid=…".into());
    }
    Ok(Some(a))
}

/// GCC's `packed` enum: the smallest integer that holds every value.
fn packed_enum_base(entries: &[EnumEntry]) -> Ty {
    let lo = entries.iter().map(|e| e.raw).min().unwrap_or(0);
    let hi = entries.iter().map(|e| e.raw).max().unwrap_or(0);
    let signed = lo < 0;
    for bits in [8u8, 16, 32] {
        let fits = if signed {
            lo >= -(1i64 << (bits - 1)) && hi < (1i64 << (bits - 1))
        } else {
            hi < (1i64 << bits)
        };
        if fits {
            return Ty::Int { bits, signed };
        }
    }
    Ty::Int { bits: 64, signed }
}

fn fixed_width(s: &str) -> Option<Ty> {
    let (signed, rest) = match s.strip_prefix('u') {
        Some(r) => (false, r),
        None => (true, s),
    };
    let n = rest
        .strip_prefix("int")
        .and_then(|r| r.strip_suffix("_t").or(Some(r)))?;
    let bits: u8 = n.parse().ok()?;
    matches!(bits, 8 | 16 | 32 | 64)
        .then_some(Ty::Int { bits, signed })
        .or(match s {
            "float32_t" | "float32" => Some(Ty::F32),
            "float64_t" | "float64" => Some(Ty::F64),
            _ => None,
        })
}

/// Evaluates a C integer constant expression (`+ - * / % << >> & | ^ ~`,
/// parentheses, casts to integer types, `#define` names, enum constants).
fn eval(toks: &[Tok], d: &Defs, depth: usize) -> Option<i64> {
    if depth > 16 {
        return None;
    }
    struct E<'t, 'd> {
        t: &'t [Tok],
        i: usize,
        d: &'d Defs,
        depth: usize,
    }
    impl E<'_, '_> {
        fn p(&self) -> Option<&'static str> {
            match self.t.get(self.i).map(|t| &t.t) {
                Some(T::Punct(p)) => Some(p),
                _ => None,
            }
        }
        fn bin(&mut self, level: usize) -> Option<i64> {
            const LEVELS: &[&[&str]] = &[
                &["|"],
                &["^"],
                &["&"],
                &["<<", ">>"],
                &["+", "-"],
                &["*", "/", "%"],
            ];
            if level == LEVELS.len() {
                return self.unary();
            }
            let mut v = self.bin(level + 1)?;
            while let Some(op) = self.p().filter(|p| LEVELS[level].contains(p)) {
                self.i += 1;
                let r = self.bin(level + 1)?;
                v = match op {
                    "|" => v | r,
                    "^" => v ^ r,
                    "&" => v & r,
                    "<<" => v.checked_shl(u32::try_from(r).ok()?)?,
                    ">>" => v.checked_shr(u32::try_from(r).ok()?)?,
                    "+" => v.checked_add(r)?,
                    "-" => v.checked_sub(r)?,
                    "*" => v.checked_mul(r)?,
                    "/" => v.checked_div(r)?,
                    _ => v.checked_rem(r)?,
                };
            }
            Some(v)
        }
        fn unary(&mut self) -> Option<i64> {
            match self.p() {
                Some("-") => {
                    self.i += 1;
                    self.unary()?.checked_neg()
                }
                Some("+") => {
                    self.i += 1;
                    self.unary()
                }
                Some("~") => {
                    self.i += 1;
                    Some(!self.unary()?)
                }
                Some("(") => {
                    self.i += 1;
                    // A cast to an integer type: `(uint16_t)5`.
                    if let Some(T::Ident(s)) = self.t.get(self.i).map(|t| &t.t) {
                        let is_type = fixed_width(s).is_some()
                            || matches!(
                                s.as_str(),
                                "int" | "unsigned" | "signed" | "char" | "short"
                            );
                        if is_type {
                            while matches!(self.t.get(self.i).map(|t| &t.t), Some(T::Ident(_))) {
                                self.i += 1;
                            }
                            if self.p() != Some(")") {
                                return None;
                            }
                            self.i += 1;
                            return self.unary();
                        }
                    }
                    let v = self.bin(0)?;
                    (self.p() == Some(")")).then(|| self.i += 1)?;
                    Some(v)
                }
                _ => {
                    let t = self.t.get(self.i)?;
                    self.i += 1;
                    match &t.t {
                        T::Num(n) => parse_int(n),
                        T::Ident(name) => {
                            if let Some(v) = self.d.consts.get(name) {
                                return Some(*v);
                            }
                            let text = self.d.defines.get(name)?;
                            let (toks, _) = lex(text).ok()?;
                            eval(&toks, self.d, self.depth + 1)
                        }
                        _ => None,
                    }
                }
            }
        }
    }
    let mut e = E {
        t: toks,
        i: 0,
        d,
        depth,
    };
    let v = e.bin(0)?;
    (e.i == toks.len()).then_some(v)
}

// ---------------------------------------------------------------------------
// Layout

/// Deepest typedef / nested-struct chain followed.
const MAX_DEPTH: usize = 32;

struct Slot {
    name: String,
    offset_bits: u32,
    ty: DataType,
    /// Record reference for `DataType::Record` members.
    type_ref: Option<TypeRef>,
    /// Wire span in bits (`ty.bits()` for scalars, record span × count).
    span_bits: u64,
    enumeration: Vec<EnumEntry>,
    unit: Option<String>,
    description: Option<String>,
}

/// `[[type]]` records emitted while laying out member structs, shared by
/// every `Layout` of one import run.
#[derive(Default)]
struct RecordTypes {
    /// `Rec` pointer → (dictionary type name, span in bits).
    types: BTreeMap<usize, (String, u64)>,
    /// Rec pointers currently being laid out (cycle guard).
    busy: BTreeSet<usize>,
    /// Dictionary type names already taken.
    names: BTreeSet<String>,
    /// `[[type]]` records in discovery order.
    list: Vec<NamedType>,
}

/// The innermost inlined struct a flattened leaf belongs to: the record
/// type it would have been and the struct's `.`-joined path (`[i]` for
/// array elements). `span_bits` on the marker is patched once the
/// struct's members have been laid out (0 = not yet patched).
#[derive(Clone)]
struct Flat {
    ty: String,
    path: String,
}

/// `a.b` + `c` → `a.b.c`; the root struct is the empty path.
fn join_path(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}.{name}")
    }
}

struct Layout<'d, 'r> {
    d: &'d Defs,
    records: &'r mut RecordTypes,
    flatten: bool,
    endian: Endianness,
    notes: Vec<String>,
    label: &'d str,
    owner: String,
    /// `"packet:Name"`/`"command:Name"` for `# flattened:` markers.
    mark_owner: String,
    /// `# flattened:` markers collected while `--flatten` inlines structs.
    markers: Vec<FlattenMark>,
}

/// A resolved member type.
#[derive(Clone)]
enum R<'d> {
    Scalar(DataType, Vec<EnumEntry>),
    Char,
    Rec(&'d Rec),
}

impl<'d, 'r> Layout<'d, 'r> {
    fn err<T>(&self, line: usize, msg: impl Into<String>) -> PResult<T> {
        Err(CHeaderError {
            file: self.label.to_string(),
            line,
            message: msg.into(),
        })
    }

    fn note(&mut self, n: String) {
        if !self.notes.contains(&n) {
            self.notes.push(n);
        }
    }

    fn find_rec(&self, key: &str) -> Option<&'d Rec> {
        self.d
            .recs
            .iter()
            .rev()
            .find(|r| r.key == key && !r.members.is_empty())
            .or_else(|| self.d.recs.iter().rev().find(|r| r.key == key))
    }

    /// Resolves typedefs; returns the base type and accumulated array dims.
    fn resolve(&self, ty: &Ty, line: usize) -> PResult<(R<'d>, Vec<u64>)> {
        let mut ty = ty.clone();
        let mut dims = Vec::new();
        let mut labels: Option<Vec<EnumEntry>> = None;
        for _ in 0..MAX_DEPTH {
            match ty {
                Ty::Int { bits, signed } => {
                    let dt = if signed {
                        DataType::Int(bits)
                    } else {
                        DataType::Uint(bits)
                    };
                    return Ok((R::Scalar(dt, labels.unwrap_or_default()), dims));
                }
                Ty::F32 => return Ok((R::Scalar(DataType::F32, Vec::new()), dims)),
                Ty::F64 => return Ok((R::Scalar(DataType::F64, Vec::new()), dims)),
                Ty::Bool => {
                    let en = vec![
                        EnumEntry {
                            raw: 0,
                            label: "FALSE".into(),
                        },
                        EnumEntry {
                            raw: 1,
                            label: "TRUE".into(),
                        },
                    ];
                    return Ok((R::Scalar(DataType::Uint(8), en), dims));
                }
                Ty::Char => return Ok((R::Char, dims)),
                Ty::Struct(ref k) => {
                    let Some(r) = self.find_rec(k) else {
                        return self.err(line, format!("struct `{k}` is not defined"));
                    };
                    return Ok((R::Rec(r), dims));
                }
                Ty::Enum(ref k) => {
                    labels = labels.or_else(|| self.d.enums.get(k).cloned());
                    let Some((base, _)) = self.d.typedefs.get(&format!("enum {k}")) else {
                        return self.err(line, format!("enum `{k}` is not defined"));
                    };
                    ty = base.clone();
                }
                Ty::Named(ref n) => {
                    if let Some(r) = self
                        .d
                        .recs
                        .iter()
                        .rev()
                        .find(|r| r.alias.as_deref() == Some(n))
                    {
                        return Ok((R::Rec(r), dims));
                    }
                    let Some((t, ds)) = self.d.typedefs.get(n) else {
                        return self.err(line, format!("type `{n}` is not defined"));
                    };
                    dims.extend_from_slice(ds);
                    if labels.is_none() {
                        labels = self.d.enums.get(n).cloned();
                    }
                    ty = t.clone();
                }
            }
        }
        self.err(line, "typedefs nest too deeply (a loop?)")
    }

    /// Natural size and alignment in octets.
    fn size_align(&mut self, r: &R<'d>, depth: usize, line: usize) -> PResult<(u64, u64)> {
        match r {
            R::Scalar(dt, _) => {
                let n = (dt.bits() / 8) as u64;
                Ok((n, n))
            }
            R::Char => Ok((1, 1)),
            R::Rec(rec) => self.rec(rec, 0, "", None, depth + 1, line, ""),
        }
    }

    /// Lays out a member struct as a `[[type]]` record: its members keep
    /// their C names and offsets (padding included), nested structs become
    /// record members of their own types. Memoized per `Rec`; the span is
    /// the struct's aligned size — tail padding a member-end computation
    /// cannot see.
    fn rec_type(&mut self, rec: &'d Rec, depth: usize, line: usize) -> PResult<(String, u64)> {
        let key = rec as *const Rec as usize;
        if let Some((n, span)) = self.records.types.get(&key) {
            return Ok((n.clone(), *span));
        }
        if !self.records.busy.insert(key) {
            return self.err(line, format!("struct `{}` nests inside itself", rec.key));
        }
        let base = sanitize_name(rec.alias.as_deref().unwrap_or(&rec.key));
        let mut dict_name = base.clone();
        let mut k = 2;
        while !self.records.names.insert(dict_name.clone()) {
            dict_name = format!("{base}_{k}");
            k += 1;
        }
        let res = (|| -> PResult<(Vec<Slot>, u64)> {
            let mut slots = Vec::new();
            let (size, _) = self.rec(rec, 0, "", Some(&mut slots), depth + 1, line, "")?;
            Ok((slots, size * 8))
        })();
        self.records.busy.remove(&key);
        let (slots, span) = match res {
            Ok(x) => x,
            Err(e) => {
                self.records.names.remove(&dict_name);
                return Err(e);
            }
        };
        let fields = slots
            .into_iter()
            .map(|s| Field {
                name: s.name,
                offset_bits: s.offset_bits,
                ty: s.ty,
                type_ref: s.type_ref,
                endianness: None,
                length: None,
                terminator: None,
                if_: None,
                expr: None,
                calibration: None,
                unit: s.unit,
                limits: None,
                enumeration: s.enumeration,
                description: s.description,
            })
            .collect();
        self.records.types.insert(key, (dict_name.clone(), span));
        self.records.list.push(NamedType {
            name: dict_name.clone(),
            fields,
            description: rec.doc.clone(),
            size_bits: Some(span),
        });
        Ok((dict_name, span))
    }

    /// A record member slot: `name` is the member's own (possibly
    /// `_`-joined) name; `span` is one element's wire span in bits.
    #[allow(clippy::too_many_arguments)]
    fn emit_record(
        &mut self,
        out: &mut Vec<Slot>,
        name: &str,
        bits: u64,
        ty_name: String,
        count: u16,
        span: u64,
        m: &Member,
    ) -> PResult<()> {
        let offset_bits =
            u32::try_from(bits).or_else(|_| self.err(m.line, "struct is too large"))?;
        // A record member has no scalar value — a `[unit]` doc tag has
        // nowhere to go (lint FZ024); the text stays as the description.
        let (_, description) = split_unit(m.doc.as_deref());
        out.push(Slot {
            name: name.to_string(),
            offset_bits,
            ty: DataType::Record,
            type_ref: Some(TypeRef {
                name: ty_name,
                count,
            }),
            span_bits: span * u64::from(count),
            enumeration: Vec::new(),
            unit: None,
            description,
        });
        Ok(())
    }

    /// Lays out a struct or union. With `out`, also emits its scalars at
    /// `base` bits under `prefix`. Returns (size, alignment) in octets.
    #[allow(clippy::too_many_arguments)]
    fn rec(
        &mut self,
        rec: &'d Rec,
        base: u64,
        prefix: &str,
        mut out: Option<&mut Vec<Slot>>,
        depth: usize,
        line: usize,
        path: &str,
    ) -> PResult<(u64, u64)> {
        if depth > MAX_DEPTH {
            return self.err(line, "structs nest too deeply (a loop?)");
        }
        if rec.members.is_empty() {
            return self.err(
                line,
                format!("struct `{}` has no members here (only declared?)", rec.key),
            );
        }
        let cap = |a: u64| rec.pack.map_or(a, |p| a.min(p));
        let packed = rec.pack == Some(1);
        let mut pos_bits: u64 = 0;
        let mut max_align = 1u64;
        let mut union_size = 0u64;
        if rec.union {
            if out.is_some() {
                let what = if prefix.is_empty() {
                    rec.key.clone()
                } else {
                    prefix.to_string()
                };
                self.note(format!(
                    "{}: union `{what}` keeps its space but is not decoded",
                    self.owner
                ));
            }
            for m in &rec.members {
                let (r, dims) = self.resolve(&m.ty, m.line)?;
                let (s, a) = self.size_align(&r, depth, m.line)?;
                let count = dims.iter().chain(&m.dims).product::<u64>();
                union_size = union_size.max(s * count);
                max_align = max_align.max(cap(a));
            }
            let size = union_size.div_ceil(max_align) * max_align;
            return Ok((size, max_align));
        }
        // `--flatten`: members record this struct as their innermost
        // container for `fmt --migrate`. The root struct (empty path) is
        // the packet itself — its members are fields, not record leaves.
        let child_flat = if self.flatten && out.is_some() && !path.is_empty() {
            Some(Flat {
                ty: sanitize_name(rec.alias.as_deref().unwrap_or(&rec.key)),
                path: path.to_string(),
            })
        } else {
            None
        };
        let m0 = self.markers.len();
        for m in &rec.members {
            let (r, mut dims) = self.resolve(&m.ty, m.line)?;
            dims.splice(0..0, m.dims.iter().copied());
            let (s, a) = self.size_align(&r, depth, m.line)?;
            let full_name = match (prefix.is_empty(), m.name.is_empty()) {
                (_, true) => prefix.to_string(),
                (true, false) => m.name.clone(),
                // `_`-joined like the other importers: `.` is reserved for
                // decoded keys (FZ023).
                (false, false) => format!("{prefix}_{}", m.name),
            };
            let mpath = join_path(path, &m.name);
            let mflat = if m.name.is_empty() {
                None
            } else {
                child_flat.as_ref()
            };
            if let Some(w) = m.bits {
                let R::Scalar(dt, en) = &r else {
                    return self.err(
                        m.line,
                        format!("bit-field `{}` must have an integer type", m.name),
                    );
                };
                if !matches!(dt, DataType::Uint(_) | DataType::Int(_)) {
                    return self.err(
                        m.line,
                        format!("bit-field `{}` must have an integer type", m.name),
                    );
                }
                let unit = s * 8;
                if !packed {
                    max_align = max_align.max(cap(a));
                }
                let w = w as u64;
                if w == 0 {
                    pos_bits = pos_bits.div_ceil(unit) * unit;
                    continue;
                }
                if w > unit {
                    return self.err(
                        m.line,
                        format!("bit-field `{}` is wider than its type", m.name),
                    );
                }
                if !packed && pos_bits / unit != (pos_bits + w - 1) / unit {
                    pos_bits = pos_bits.div_ceil(unit) * unit;
                }
                let at = match self.endian {
                    Endianness::Big => pos_bits,
                    Endianness::Little => {
                        let byte = pos_bits / 8;
                        let lo = pos_bits % 8;
                        if lo + w > 8 {
                            return self.err(m.line, format!(
                                "bit-field `{}` spans octets on a little-endian target; FlightZen fields are MSB-first, so it cannot be described",
                                m.name
                            ));
                        }
                        byte * 8 + (8 - lo - w)
                    }
                };
                if let (Some(o), false) = (out.as_deref_mut(), m.name.is_empty()) {
                    let ty = match dt {
                        DataType::Int(_) if w >= 2 => DataType::Int(w as u8),
                        _ => DataType::Uint(w as u8),
                    };
                    self.emit(o, &full_name, base + at, ty, en.clone(), m, mflat)?;
                }
                pos_bits += w;
                continue;
            }
            let a = cap(a);
            max_align = max_align.max(a);
            let mut off = pos_bits.div_ceil(8);
            off = off.div_ceil(a) * a;
            let count: u64 = dims.iter().product();
            if let Some(o) = out.as_deref_mut() {
                self.emit_value(
                    o,
                    &r,
                    &dims,
                    &full_name,
                    base + off * 8,
                    s,
                    depth,
                    m,
                    &mpath,
                    mflat,
                )?;
            }
            pos_bits = (off + s.checked_mul(count).unwrap_or(u64::MAX / 16)) * 8;
            if pos_bits > u32::MAX as u64 {
                return self.err(m.line, "struct is too large");
            }
        }
        let size = pos_bits.div_ceil(8).div_ceil(max_align) * max_align;
        // Patch this struct's span onto the markers its direct members
        // recorded (nested structs patched theirs already — the 0
        // sentinel keeps them intact).
        for m in &mut self.markers[m0..] {
            if m.span_bits == 0 {
                m.span_bits = size * 8;
            }
        }
        Ok((size, max_align))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        out: &mut Vec<Slot>,
        name: &str,
        bits: u64,
        ty: DataType,
        enumeration: Vec<EnumEntry>,
        m: &Member,
        flat: Option<&Flat>,
    ) -> PResult<()> {
        if self.flatten {
            if let Some(f) = flat {
                if !f.path.is_empty() {
                    self.markers.push(FlattenMark {
                        owner: self.mark_owner.clone(),
                        member: name.to_string(),
                        ty: f.ty.clone(),
                        path: f.path.clone(),
                        span_bits: 0,
                    });
                }
            }
        }
        let offset_bits =
            u32::try_from(bits).or_else(|_| self.err(m.line, "struct is too large"))?;
        let (unit, description) = split_unit(m.doc.as_deref());
        out.push(Slot {
            name: name.to_string(),
            offset_bits,
            ty,
            type_ref: None,
            span_bits: u64::from(ty.bits()),
            enumeration,
            unit,
            description,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_value(
        &mut self,
        out: &mut Vec<Slot>,
        r: &R<'d>,
        dims: &[u64],
        name: &str,
        bits: u64,
        elem: u64,
        depth: usize,
        m: &Member,
        path: &str,
        flat: Option<&Flat>,
    ) -> PResult<()> {
        if let R::Char = r {
            if dims.is_empty() {
                return self.emit(out, name, bits, DataType::Uint(8), Vec::new(), m, flat);
            }
            // `char s[N]` is a fixed string; `char s[M][N]` is M strings —
            // rows expand into `s_0`, `s_1`, … one `text[N]` field each.
            let (&row, rows_dims) = dims.split_last().expect("dims");
            let rows: u64 = rows_dims.iter().product();
            if rows > MAX_EXPANDED_ARRAY {
                self.note(format!(
                    "{}: char array `{name}` ({rows} strings) keeps its space but is not decoded",
                    self.owner
                ));
                return Ok(());
            }
            if row == 0 || row > u16::MAX as u64 {
                self.note(format!(
                    "{}: char array `{name}` ({row} octets) keeps its space but is not decoded",
                    self.owner
                ));
                return Ok(());
            }
            if rows_dims.is_empty() {
                return self.emit(
                    out,
                    name,
                    bits,
                    DataType::Text(row as u16),
                    Vec::new(),
                    m,
                    flat,
                );
            }
            for i in 0..rows {
                self.emit(
                    out,
                    &format!("{name}_{i}"),
                    bits + i * row * 8,
                    DataType::Text(row as u16),
                    Vec::new(),
                    m,
                    flat,
                )?;
            }
            return Ok(());
        }
        if let Some((&n, rest)) = dims.split_first() {
            let total: u64 = dims.iter().product();
            // An array of structs is one record-array field
            // (`type = "Name[N]"`), unless `--flatten` or a union keeps
            // the old per-element inlining.
            if let R::Rec(rec) = r {
                if !self.flatten && !rec.union {
                    if total > 0 && total <= u16::MAX as u64 {
                        let (dict_name, span) = self.rec_type(rec, depth + 1, m.line)?;
                        return self.emit_record(out, name, bits, dict_name, total as u16, span, m);
                    }
                    self.note(format!(
                        "{}: array `{name}` ({total} elements) skipped; a field holds at most 65 535 elements",
                        self.owner
                    ));
                    return Ok(());
                }
            }
            // A scalar element is one `scalar[total]` field (multi-dimension
            // members are contiguous, so they fold into a flat array).
            if let R::Scalar(dt, en) = r {
                if let Some(s) = dt.scalar() {
                    if total <= u16::MAX as u64 && total > 0 {
                        return self.emit(
                            out,
                            name,
                            bits,
                            DataType::Array(s, total as u16),
                            en.clone(),
                            m,
                            flat,
                        );
                    }
                    self.note(format!(
                        "{}: array `{name}` ({total} elements) skipped; a field holds at most 65 535 elements",
                        self.owner
                    ));
                    return Ok(());
                }
            }
            if total > MAX_EXPANDED_ARRAY {
                self.note(format!(
                    "{}: array `{name}` ({total} elements) skipped; arrays over {MAX_EXPANDED_ARRAY} elements are not expanded",
                    self.owner
                ));
                return Ok(());
            }
            let stride = elem * rest.iter().product::<u64>();
            for i in 0..n {
                let ep = format!("{path}[{i}]");
                self.emit_value(
                    out,
                    r,
                    rest,
                    &format!("{name}_{i}"),
                    bits + i * stride * 8,
                    elem,
                    depth,
                    m,
                    &ep,
                    flat,
                )?;
            }
            return Ok(());
        }
        match r {
            R::Scalar(dt, en) => self.emit(out, name, bits, *dt, en.clone(), m, flat),
            R::Rec(rec) => {
                // A struct member is a `[[type]]` record — unions keep
                // their space undecoded as before, `--flatten` inlines.
                if !self.flatten && !rec.union {
                    let (dict_name, span) = self.rec_type(rec, depth + 1, m.line)?;
                    self.emit_record(out, name, bits, dict_name, 1, span, m)
                } else {
                    self.rec(rec, bits, name, Some(out), depth + 1, m.line, path)?;
                    Ok(())
                }
            }
            R::Char => Ok(()),
        }
    }
}

/// `[unit] text` → (unit, text).
fn split_unit(doc: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(doc) = doc else { return (None, None) };
    let doc = doc.trim();
    if let Some(rest) = doc.strip_prefix('[') {
        if let Some((u, t)) = rest.split_once(']') {
            let u = u.trim();
            let t = t.trim();
            if !u.is_empty() && !u.contains(char::is_whitespace) {
                return (Some(u.to_string()), (!t.is_empty()).then(|| t.to_string()));
            }
        }
    }
    (None, Some(doc.to_string()))
}

/// Imports packet and command layouts from C headers.
pub fn import(files: &[Source<'_>], opts: CHeaderOptions) -> Result<Imported, CHeaderError> {
    if files.is_empty() {
        return Err(CHeaderError {
            file: String::new(),
            line: 0,
            message: "no header files given".into(),
        });
    }
    let mut d = Defs::default();
    for (fi, f) in files.iter().enumerate() {
        let (toks, comments) = lex(f.text).map_err(|(line, message)| CHeaderError {
            file: f.label.to_string(),
            line,
            message,
        })?;
        let mut p = Parser {
            toks: &toks,
            comments: &comments,
            i: 0,
            file: fi,
            label: f.label,
        };
        p.file_scope(&mut d)?;
    }
    let endian = opts.endianness.unwrap_or_else(|| {
        d.note("byte order not given; big-endian assumed (pass --endianness little for most microcontrollers)".into());
        Endianness::Big
    });

    // Which records become definitions.
    let mut chosen: Vec<(&Rec, Ann)> = Vec::new();
    for (name, apid, command) in opts
        .packets
        .iter()
        .map(|(n, a)| (n, *a, false))
        .chain(opts.commands.iter().map(|(n, a)| (n, *a, true)))
    {
        let Some(r) = d.recs.iter().rev().find(|r| {
            !r.members.is_empty() && (r.alias.as_deref() == Some(name.as_str()) || r.key == *name)
        }) else {
            return Err(CHeaderError {
                file: String::new(),
                line: 0,
                message: format!("struct `{name}` not found in the headers"),
            });
        };
        let mut a = r.ann.clone().unwrap_or_default();
        a.apid = Some(apid);
        a.command = command;
        chosen.retain(|(c, _)| !core::ptr::eq(*c, r));
        chosen.push((r, a));
    }
    for r in &d.recs {
        if let Some(a) = &r.ann {
            if !chosen.iter().any(|(c, _)| core::ptr::eq(*c, r)) {
                chosen.push((r, a.clone()));
            }
        }
    }
    chosen.sort_by_key(|(r, _)| (r.file, r.line));
    let unused = d
        .recs
        .iter()
        .filter(|r| !r.members.is_empty() && !r.key.starts_with('<') || r.alias.is_some())
        .filter(|r| !chosen.iter().any(|(c, _)| core::ptr::eq(*c, *r)))
        .count();

    let mut notes = core::mem::take(&mut d.notes);
    let mut markers = Vec::new();
    let mut record_types = RecordTypes::default();
    if chosen.is_empty() {
        return Err(CHeaderError {
            file: String::new(),
            line: 0,
            message: "no struct is marked as a packet or command (add a `@flightzen packet apid=…` comment, or pass --packet NAME=APID)".into(),
        });
    }
    let mut packets = Vec::new();
    let mut commands = Vec::new();
    for (r, a) in chosen {
        let name = a
            .name
            .clone()
            .or_else(|| r.alias.clone())
            .unwrap_or_else(|| r.key.clone());
        let label = files[r.file].label;
        let mut lay = Layout {
            d: &d,
            records: &mut record_types,
            flatten: opts.flatten,
            endian,
            notes: Vec::new(),
            label,
            owner: format!("{} `{name}`", if a.command { "command" } else { "packet" }),
            mark_owner: format!("{}:{name}", if a.command { "command" } else { "packet" }),
            markers: Vec::new(),
        };
        let mut slots = Vec::new();
        lay.rec(r, 0, "", Some(&mut slots), 0, r.line, "")?;
        for n in lay.notes {
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
        markers.append(&mut lay.markers);
        if a.primary_header {
            if let Some(s) = slots
                .iter()
                .find(|s| s.offset_bits < 48 && s.offset_bits as u64 + s.span_bits > 48)
            {
                return Err(CHeaderError {
                    file: label.to_string(),
                    line: r.line,
                    message: format!(
                        "`{name}`: member `{}` straddles the 6-octet primary header",
                        s.name
                    ),
                });
            }
            slots.retain(|s| s.offset_bits >= 48);
            for s in &mut slots {
                s.offset_bits -= 48;
            }
        }
        let apid = a.apid.unwrap_or(0);
        if a.command {
            let args = slots
                .into_iter()
                .map(|s| Argument {
                    default: a
                        .id
                        .as_ref()
                        .filter(|id| id.field == s.name)
                        .map(|id| id.value as f64),
                    name: s.name,
                    offset_bits: s.offset_bits,
                    ty: s.ty,
                    type_ref: s.type_ref,
                    endianness: None,
                    length: None,
                    terminator: None,
                    if_: None,
                    calibration: None,
                    unit: s.unit,
                    range: None,
                    enumeration: s.enumeration,
                    description: s.description,
                })
                .collect();
            commands.push(Command {
                name,
                apid,
                service: a.service,
                subservice: a.subservice,
                secondary_header: a.secondary_header.unwrap_or(SecondaryHeader::None),
                id: a.id,
                description: r.doc.clone(),
                args,
            });
        } else {
            let fields = slots
                .into_iter()
                .map(|s| Field {
                    name: s.name,
                    offset_bits: s.offset_bits,
                    ty: s.ty,
                    type_ref: s.type_ref,
                    endianness: None,
                    length: None,
                    terminator: None,
                    if_: None,
                    expr: None,
                    calibration: None,
                    unit: s.unit,
                    limits: None,
                    enumeration: s.enumeration,
                    description: s.description,
                })
                .collect();
            packets.push(Packet {
                name,
                apid,
                secondary_header: a.secondary_header.unwrap_or(SecondaryHeader::None),
                service: a.service,
                subservice: a.subservice,
                id: a.id,
                rate_hz: None,
                length_bytes: None,
                crc: false,
                description: r.doc.clone(),
                fields,
            });
        }
    }
    if unused > 0 {
        notes.push(format!(
            "{unused} struct(s) without a @flightzen line used only as member types"
        ));
    }
    let mut dictionary = Dictionary {
        imports: Vec::new(),
        mission: Mission {
            name: opts.name,
            version: opts.version,
            endianness: endian,
            time_code: opts.time_code,
            spacecraft_id: None,
            frame: None,
            description: None,
        },
        calibrations: Vec::new(),
        types: core::mem::take(&mut record_types.list),
        packets,
        commands,
        signature: None,
    };
    dictionary.retain_reachable_types();
    Ok(Imported {
        dictionary,
        notes,
        markers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs(src: &str) -> Defs {
        let (toks, comments) = lex(src).unwrap();
        let mut d = Defs::default();
        Parser {
            toks: &toks,
            comments: &comments,
            i: 0,
            file: 0,
            label: "t.h",
        }
        .file_scope(&mut d)
        .unwrap();
        d
    }

    #[test]
    fn constant_expressions() {
        let d = defs("#define A 4u\n#define B (A * 2 + 1)\nenum { X = B << 2, Y };\n");
        let (toks, _) = lex("(uint16_t)(Y - 010) | 0x100").unwrap();
        // Y = 37, 010 is octal 8.
        assert_eq!(eval(&toks, &d, 0), Some(29 | 0x100));
        for bad in ["1 +", "UNKNOWN", "1 / 0", "(1"] {
            let (toks, _) = lex(bad).unwrap();
            assert_eq!(eval(&toks, &d, 0), None, "{bad}");
        }
    }

    #[test]
    fn annotations() {
        let a = parse_ann("text\n@flightzen packet apid=0x64 service=3 id=pid:7 primary_header secondary_header=custom")
            .unwrap()
            .unwrap();
        assert_eq!(a.apid, Some(0x64));
        assert_eq!(
            a.id,
            Some(IdMatch {
                field: "pid".into(),
                value: 7
            })
        );
        assert!(a.primary_header && !a.command);
        assert_eq!(a.secondary_header, Some(SecondaryHeader::Custom));
        assert_eq!(parse_ann("no annotation"), Ok(None));
        for bad in [
            "@flightzen packet",
            "@flightzen thing apid=1",
            "@flightzen packet apid=0x800",
            "@flightzen packet apid=1 color=red",
        ] {
            assert!(parse_ann(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn units_from_comments() {
        assert_eq!(
            split_unit(Some("[mV] battery")),
            (Some("mV".into()), Some("battery".into()))
        );
        assert_eq!(
            split_unit(Some("[see note] x")),
            (None, Some("[see note] x".into()))
        );
        assert_eq!(split_unit(Some("plain")), (None, Some("plain".into())));
    }
}
