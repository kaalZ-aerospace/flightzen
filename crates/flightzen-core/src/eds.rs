//! CCSDS Electronic Data Sheet (SEDS, CCSDS 876.0) import, as used by NASA cFS.
//!
//! cFS describes every message in EDS: data sheets (`PackageFile`) hold the
//! types and the software-bus interfaces, and mission configuration
//! (`DesignParameters`, e.g. cFE's `config.xml` and `cfe-topicids.xml`)
//! holds the `Define`s that the data sheets refer to as `${PKG/NAME}`. Give
//! the importer all of them at once; defines from options win over files.
//!
//! ## What is read
//!
//! | EDS | FlightZen |
//! | :--- | :--- |
//! | `Integer`/`Enumerated`/`Boolean`/`Float` data types | `u*` / `i*` / `f32` / `f64`, enums, little-endian where `byteOrder="littleEndian"` |
//! | `ContainerDataType` (with `baseType` and nested entries) | fields, nested names joined with `_` (`AppInfo_Name`) |
//! | `ArrayDataType` of a scalar element | one `scalar[N]` field; a non-scalar element expands into `Counts_0`, `Counts_1`, ... up to 64 elements |
//! | `StringDataType` | `string[N]` (it must start on an octet boundary) |
//! | `PaddingEntry`, arrays of over 65 535 elements | skipped, but their size still moves later fields |
//! | `Interface` of type `CFE_SB/Telemetry` with a `TelemetryDataType` map | one packet per interface, named `PACKAGE_INTERFACE` |
//! | `TopicId` parameter map | packet APID (see below) |
//! | `Define` with `${...}` and `+ - * /` | evaluated as integers (decimal, or `0x` hex) |
//!
//! ## cFE header assumptions
//!
//! The cFE message header package is usually not passed in, so the header is
//! built from the mission defines: a 6-octet CCSDS primary header, plus a
//! 4-octet APID qualifier if `MSG_HEADER_TYPE` is `SpacePacketApidQ`, then the
//! telemetry secondary header: `Seconds` (u32) and `Subseconds`
//! (`MSG_TELEMETRY_SUBSECONDS_TYPE`, u16 by default). Those two become fields.
//!
//! **APID = TopicId.** cFE turns topic IDs into message IDs in mission code
//! (`cfe_missionlib`), which EDS does not describe. The importer uses the
//! topic ID as the APID and says so in a note; check it against your mission.
//!
//! ## Not read (reported as notes)
//!
//! Telecommands (cFE tells them apart by function code, which the v0 model
//! cannot key on yet), constraints, list and length entries, error-control
//! entries, and calibrations.

use crate::icd::{FlattenMark, Imported};
use crate::model::*;
use crate::xml::{self, Element};
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// Largest array expanded into one field per element.
pub const MAX_EXPANDED_ARRAY: u64 = 64;
/// Largest packet layout accepted, in bits (64 KiB).
const MAX_BITS: u64 = 65_536 * 8;

/// An import error: which input, which line (0 if unknown), what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdsError {
    pub file: String,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for EdsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.file.is_empty(), self.line) {
            (true, 0) => f.write_str(&self.message),
            (true, l) => write!(f, "line {l}: {}", self.message),
            (false, 0) => write!(f, "{}: {}", self.file, self.message),
            (false, l) => write!(f, "{}:{l}: {}", self.file, self.message),
        }
    }
}

/// Mission settings and define overrides.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EdsOptions {
    pub name: Option<String>,
    pub version: Option<Version>,
    pub time_code: Option<TimeCode>,
    /// `PKG/NAME` → value; these win over `Define`s in the files.
    pub defines: BTreeMap<String, String>,
    /// Keep the pre-`[[type]]` `_`-joined member names instead of emitting
    /// record types (deprecated emission, kept for one release).
    pub flatten: bool,
}

/// One input file: a label for messages (usually the path) and its text.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub label: &'a str,
    pub text: &'a str,
}

struct Ctx<'a> {
    /// `PKG/name` → (package, file index, element) for every data type.
    types: BTreeMap<String, (String, usize, &'a Element)>,
    /// `PKG/NAME` → raw define value.
    defines: BTreeMap<String, String>,
    labels: Vec<String>,
    notes: Vec<String>,
    /// `import --flatten`: member containers inline with `_`-joined names
    /// instead of becoming `[[type]]` records.
    flatten: bool,
    /// `PKG/name` → (dictionary type name, span in bits) for every
    /// `ContainerDataType` already laid out as a `[[type]]`.
    record_types: BTreeMap<String, (String, u64)>,
    /// `[[type]]`s collected so far, in first-use order.
    record_list: Vec<NamedType>,
    /// Container keys currently being laid out (cycle guard).
    record_busy: BTreeSet<String>,
    /// Dictionary type names already taken (cross-package collisions).
    record_names: BTreeSet<String>,
    /// `# flattened:` markers collected while `--flatten` inlines records.
    markers: Vec<FlattenMark>,
}

#[derive(Debug, Clone)]
struct Stop {
    file: usize,
    line: usize,
    message: String,
}

type R<T> = Result<T, Stop>;

impl<'a> Ctx<'a> {
    fn note(&mut self, s: String) {
        if !self.notes.contains(&s) {
            self.notes.push(s);
        }
    }

    /// Replaces every `${PKG/NAME}` and evaluates integer arithmetic.
    fn eval(&self, raw: &str, file: usize, line: usize) -> R<String> {
        self.eval_depth(raw, file, line, 0)
    }

    fn eval_depth(&self, raw: &str, file: usize, line: usize, depth: usize) -> R<String> {
        let stop = |m: String| Stop {
            file,
            line,
            message: m,
        };
        if depth > 32 {
            return Err(stop("defines nest too deeply (loop?)".into()));
        }
        let mut out = String::new();
        let mut rest = raw;
        while let Some(i) = rest.find("${") {
            out.push_str(&rest[..i]);
            let after = &rest[i + 2..];
            let end = after
                .find('}')
                .ok_or_else(|| stop(format!("unterminated `${{` in `{raw}`")))?;
            let name = after[..end].trim();
            let v = self
                .defines
                .get(name)
                .ok_or_else(|| stop(format!("define `{name}` is not set (pass the mission config files or --define {name}=...)")))?;
            out.push_str(&self.eval_depth(v, file, line, depth + 1)?);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(match arith(&out) {
            Some(n) => n.to_string(),
            None => out.trim().to_string(),
        })
    }

    fn eval_num(&self, raw: &str, file: usize, line: usize, what: &str) -> R<i64> {
        let v = self.eval(raw, file, line)?;
        arith(&v).ok_or_else(|| Stop {
            file,
            line,
            message: format!("{what}: `{raw}` is not an integer (got `{v}`)"),
        })
    }

    fn resolve(&self, r: &str, pkg: &str) -> Option<&(String, usize, &'a Element)> {
        if r.contains('/') {
            self.types.get(r)
        } else {
            self.types.get(&format!("{pkg}/{r}"))
        }
    }
}

/// Integer arithmetic over `+ - * /` and parentheses. `None` if `s` is not
/// purely an integer expression. Leading zeros are decimal, as in the cFS
/// EDS toolchain (`+ 011` is eleven).
fn arith(s: &str) -> Option<i64> {
    struct P<'s> {
        b: &'s [u8],
        i: usize,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
        }
        fn expr(&mut self, d: usize) -> Option<i64> {
            let mut v = self.term(d)?;
            loop {
                self.ws();
                match self.b.get(self.i) {
                    Some(b'+') => {
                        self.i += 1;
                        v = v.checked_add(self.term(d)?)?;
                    }
                    Some(b'-') => {
                        self.i += 1;
                        v = v.checked_sub(self.term(d)?)?;
                    }
                    _ => return Some(v),
                }
            }
        }
        fn term(&mut self, d: usize) -> Option<i64> {
            let mut v = self.atom(d)?;
            loop {
                self.ws();
                match self.b.get(self.i) {
                    Some(b'*') => {
                        self.i += 1;
                        v = v.checked_mul(self.atom(d)?)?;
                    }
                    Some(b'/') => {
                        self.i += 1;
                        v = v.checked_div(self.atom(d)?)?;
                    }
                    _ => return Some(v),
                }
            }
        }
        fn atom(&mut self, d: usize) -> Option<i64> {
            if d > 32 {
                return None;
            }
            self.ws();
            match self.b.get(self.i)? {
                b'(' => {
                    self.i += 1;
                    let v = self.expr(d + 1)?;
                    self.ws();
                    (self.b.get(self.i) == Some(&b')')).then(|| self.i += 1)?;
                    Some(v)
                }
                b'-' => {
                    self.i += 1;
                    self.atom(d + 1)?.checked_neg()
                }
                _ => {
                    let start = self.i;
                    while self.i < self.b.len() && self.b[self.i].is_ascii_alphanumeric() {
                        self.i += 1;
                    }
                    let t = core::str::from_utf8(&self.b[start..self.i]).ok()?;
                    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                        i64::from_str_radix(h, 16).ok()
                    } else {
                        t.parse().ok()
                    }
                }
            }
        }
    }
    let mut p = P {
        b: s.as_bytes(),
        i: 0,
    };
    let v = p.expr(0)?;
    p.ws();
    (p.i == p.b.len()).then_some(v)
}

fn description(e: &Element) -> Option<String> {
    e.attr("shortDescription")
        .map(str::to_string)
        .or_else(|| {
            e.child("LongDescription")
                .map(|d| d.text.split_whitespace().collect::<Vec<_>>().join(" "))
        })
        .filter(|t| !t.is_empty())
}

// ---------------------------------------------------------------------------
// Layout

/// A scalar type's `DataType`, byte order and enumerations, as carried by a
/// field or an array's element.
type ScalarDesc = (DataType, Option<Endianness>, Vec<EnumEntry>);

struct Layout<'c, 'a> {
    cx: &'c mut Ctx<'a>,
    fields: Vec<Field>,
    cursor: u64,
    packet: String,
}

fn join(prefix: &str, name: &str) -> String {
    match (prefix.is_empty(), name) {
        (_, "Payload") => prefix.to_string(),
        (true, _) => name.to_string(),
        (false, _) => format!("{prefix}_{name}"),
    }
}

/// `join` for `# flattened:` marker paths: `.`-joined member names with
/// `[i]` for array elements (`.`/`[` never appear in member names — FZ023).
fn join_path(prefix: &str, name: &str) -> String {
    match (prefix.is_empty(), name) {
        (_, "Payload") => prefix.to_string(),
        (true, _) => name.to_string(),
        (false, _) => format!("{prefix}.{name}"),
    }
}

/// The innermost inlined container a flattened leaf belongs to: the
/// record type it would have been and the container's `.`-joined path.
/// `span_bits` on the emitted marker is patched once the container's
/// entries have been laid out (0 = not yet patched).
#[derive(Clone)]
struct Flat {
    ty: String,
    path: String,
}

impl Layout<'_, '_> {
    fn advance(&mut self, bits: u64, file: usize, line: usize) -> R<()> {
        self.cursor = self.cursor.saturating_add(bits);
        if self.cursor > MAX_BITS {
            return Err(Stop {
                file,
                line,
                message: format!("packet `{}` is larger than 64 KiB", self.packet),
            });
        }
        Ok(())
    }

    fn push(
        &mut self,
        name: String,
        ty: DataType,
        endian: Option<Endianness>,
        enumeration: Vec<EnumEntry>,
        desc: Option<String>,
        flat: Option<&Flat>,
    ) {
        if self.cx.flatten {
            if let Some(f) = flat {
                if !f.path.is_empty() {
                    self.cx.markers.push(FlattenMark {
                        owner: format!("packet:{}", self.packet),
                        member: sanitize_name(&name),
                        ty: f.ty.clone(),
                        path: f.path.clone(),
                        span_bits: 0,
                    });
                }
            }
        }
        self.fields.push(Field {
            name: sanitize_name(&name),
            // Relative to the packet start here; rebased by the caller.
            offset_bits: self.cursor as u32,
            ty,
            type_ref: None,
            endianness: endian,
            length: None,
            terminator: None,
            if_: None,
            expr: None,
            calibration: None,
            unit: None,
            limits: None,
            enumeration,
            description: desc,
        });
    }

    /// A `[[type]]` record member: `name` is the entry's own name.
    fn push_record(&mut self, name: &str, ty_name: String, count: u16, desc: Option<String>) {
        self.fields.push(Field {
            name: sanitize_name(name),
            offset_bits: self.cursor as u32,
            ty: DataType::Record,
            type_ref: Some(TypeRef {
                name: ty_name,
                count,
            }),
            endianness: None,
            length: None,
            terminator: None,
            if_: None,
            expr: None,
            calibration: None,
            unit: None,
            limits: None,
            enumeration: Vec::new(),
            description: desc,
        });
    }

    /// Lays out a `ContainerDataType` as a `[[type]]`: the base type's
    /// fields first (records have no inheritance — the base is inlined),
    /// then the entry list. Nested containers become record members of
    /// their own types. Memoized per `PKG/name`; returns the dictionary
    /// type name and the record's span in bits.
    fn container_type(
        &mut self,
        tpkg: &str,
        t: &Element,
        file: usize,
        depth: usize,
    ) -> R<(String, u64)> {
        let tname = t.attr("name").unwrap_or("?").to_string();
        let key = format!("{tpkg}/{tname}");
        if let Some((n, span)) = self.cx.record_types.get(&key) {
            return Ok((n.clone(), *span));
        }
        if !self.cx.record_busy.insert(key.clone()) {
            return Err(Stop {
                file,
                line: t.line,
                message: format!("type `{tname}` nests inside itself"),
            });
        }
        let base_name = sanitize_name(&tname);
        let mut dict_name = base_name.clone();
        let mut k = 2;
        while !self.cx.record_names.insert(dict_name.clone()) {
            dict_name = format!("{base_name}_{k}");
            k += 1;
        }
        let res = (|| -> R<(Vec<Field>, u64)> {
            let mut sub = Layout {
                cx: &mut *self.cx,
                fields: Vec::new(),
                cursor: 0,
                packet: tname.clone(),
            };
            // The base type inlines first, under a fresh name prefix —
            // its entries become this type's leading fields.
            if let Some(base) = t.attr("baseType") {
                sub.place(
                    base,
                    tpkg,
                    "",
                    None,
                    (file, t.line),
                    depth + 1,
                    None,
                    "",
                    None,
                )?;
            }
            let Some(list) = t.child("EntryList") else {
                return Ok((Vec::new(), 0));
            };
            for e in &list.children {
                match e.name.as_str() {
                    "Entry" => {
                        let en = e.attr("name").unwrap_or("?");
                        let et = e.attr("type").unwrap_or("");
                        sub.place(
                            et,
                            tpkg,
                            en,
                            description(e),
                            (file, e.line),
                            depth + 1,
                            Some(en),
                            "",
                            None,
                        )?;
                    }
                    "PaddingEntry" => {
                        let bits = sub.cx.eval_num(
                            e.attr("sizeInBits").unwrap_or("0"),
                            file,
                            e.line,
                            "padding",
                        )?;
                        sub.advance(bits.max(0) as u64, file, e.line)?;
                    }
                    other => {
                        return Err(Stop {
                            file,
                            line: e.line,
                            message: format!("`{tname}`: `{other}` entries are not supported"),
                        })
                    }
                }
            }
            Ok((core::mem::take(&mut sub.fields), sub.cursor))
        })();
        self.cx.record_busy.remove(&key);
        let (fields, span) = match res {
            Ok(x) => x,
            Err(s) => {
                self.cx.record_names.remove(&dict_name);
                return Err(s);
            }
        };
        self.cx.record_types.insert(key, (dict_name.clone(), span));
        self.cx.record_list.push(NamedType {
            name: dict_name.clone(),
            fields,
            description: description(t),
            size_bits: Some(span),
        });
        Ok((dict_name, span))
    }

    /// Follows `AliasDataType` chains to the element a type reference
    /// ultimately names.
    fn resolve_alias<'a>(
        &'a self,
        mut r: &'a str,
        mut pkg: &'a str,
    ) -> Option<(&'a str, &'a Element)> {
        for _ in 0..33 {
            let (tpkg, _, t) = self.cx.resolve(r, pkg)?;
            if t.name == "AliasDataType" {
                r = t.attr("type")?;
                pkg = tpkg;
            } else {
                return Some((tpkg, t));
            }
        }
        None
    }

    /// A `[[type]]` record member: `name` is the entry's own name.
    /// The scalar content of an integer / enumerated / boolean / float type:
    /// its `DataType` (never `Array` or `Text`), byte order and enumerations.
    /// `Ok(None)` for the kinds that are not scalar (`describe_scalar` is only
    /// called on those element names).
    fn describe_scalar(&mut self, t: &Element, file: usize) -> R<Option<ScalarDesc>> {
        let line = t.line;
        let tname = t.attr("name").unwrap_or("?").to_string();
        match t.name.as_str() {
            "IntegerDataType" | "EnumeratedDataType" => {
                let enc = t.child("IntegerDataEncoding").ok_or_else(|| Stop {
                    file,
                    line,
                    message: format!("type `{tname}` has no IntegerDataEncoding"),
                })?;
                let bits = self.cx.eval_num(
                    enc.attr("sizeInBits").unwrap_or("8"),
                    file,
                    enc.line,
                    &tname,
                )?;
                let encoding =
                    self.cx
                        .eval(enc.attr("encoding").unwrap_or("unsigned"), file, enc.line)?;
                let ty = match (encoding.as_str(), bits) {
                    ("unsigned", 1..=64) => DataType::Uint(bits as u8),
                    ("twosComplement", 2..=64) => DataType::Int(bits as u8),
                    (e, b) => {
                        return Err(Stop {
                            file,
                            line,
                            message: format!(
                                "type `{tname}`: {b}-bit `{e}` integers are not supported"
                            ),
                        })
                    }
                };
                let endian = self.byte_order(enc, file)?;
                let mut en = Vec::new();
                if let Some(list) = t.child("EnumerationList") {
                    for e in list.children_named("Enumeration") {
                        match (e.attr("value").and_then(arith), e.attr("label")) {
                            (Some(v), Some(l)) => en.push(EnumEntry {
                                raw: v,
                                label: l.to_string(),
                            }),
                            _ => self.cx.note(format!(
                                "type `{tname}`: enumeration entry without value/label ignored"
                            )),
                        }
                    }
                }
                Ok(Some((ty, endian, en)))
            }
            "BooleanDataType" => {
                let enc = t.child("BooleanDataEncoding");
                let bits = match enc.and_then(|e| e.attr("sizeInBits")) {
                    Some(s) => self.cx.eval_num(s, file, line, &tname)?,
                    None => 1,
                };
                if !(1..=64).contains(&bits) {
                    return Err(Stop {
                        file,
                        line,
                        message: format!("type `{tname}`: boolean of {bits} bits"),
                    });
                }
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
                Ok(Some((DataType::Uint(bits as u8), None, en)))
            }
            "FloatDataType" => {
                let enc = t.child("FloatDataEncoding").ok_or_else(|| Stop {
                    file,
                    line,
                    message: format!("type `{tname}` has no FloatDataEncoding"),
                })?;
                let bits = self.cx.eval_num(
                    enc.attr("sizeInBits").unwrap_or("32"),
                    file,
                    enc.line,
                    &tname,
                )?;
                let ty = match bits {
                    32 => DataType::F32,
                    64 => DataType::F64,
                    b => {
                        return Err(Stop {
                            file,
                            line,
                            message: format!("type `{tname}`: {b}-bit floats are not supported"),
                        })
                    }
                };
                let endian = self.byte_order(enc, file)?;
                Ok(Some((ty, endian, Vec::new())))
            }
            _ => Ok(None),
        }
    }

    /// The scalar element of an `ArrayDataType` (`Ok(None)` for containers,
    /// strings and nested arrays, which the model holds flattened instead).
    fn scalar_elem(
        &mut self,
        r: &str,
        pkg: &str,
        from: (usize, usize),
        depth: usize,
    ) -> R<Option<ScalarDesc>> {
        if depth > 32 {
            return Err(Stop {
                file: from.0,
                line: from.1,
                message: format!("type `{r}` nests too deeply (loop?)"),
            });
        }
        let Some((tpkg, file, t)) = self.cx.resolve(r, pkg).cloned() else {
            return Err(Stop {
                file: from.0,
                line: from.1,
                message: format!("type `{r}` not found (pass the data sheet that defines it)"),
            });
        };
        match t.name.as_str() {
            "AliasDataType" => {
                self.scalar_elem(t.attr("type").unwrap_or(""), &tpkg, from, depth + 1)
            }
            _ => self.describe_scalar(t, file),
        }
    }

    /// Lays out one value of type `r` (resolved in package `pkg`) named `name`.
    /// `mname` marks member position: `Some(own)` is the entry's own name
    /// (the `name` argument may carry a flattened prefix). Member-position
    /// containers become `[[type]]` records unless `flatten` is set.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        r: &str,
        pkg: &str,
        name: &str,
        desc: Option<String>,
        from: (usize, usize),
        depth: usize,
        mname: Option<&str>,
        path: &str,
        flat: Option<&Flat>,
    ) -> R<()> {
        let (file0, line0) = from;
        if depth > 32 {
            return Err(Stop {
                file: file0,
                line: line0,
                message: format!("type `{r}` nests too deeply (loop?)"),
            });
        }
        let Some((tpkg, file, t)) = self.cx.resolve(r, pkg).cloned() else {
            return Err(Stop {
                file: file0,
                line: line0,
                message: format!("type `{r}` not found (pass the data sheet that defines it)"),
            });
        };
        let line = t.line;
        let desc = desc.or_else(|| description(t));
        let tname = t.attr("name").unwrap_or("?").to_string();
        match t.name.as_str() {
            "IntegerDataType" | "EnumeratedDataType" | "BooleanDataType" | "FloatDataType" => {
                let Some((ty, endian, en)) = self.describe_scalar(t, file)? else {
                    unreachable!()
                };
                self.push(name.to_string(), ty, endian, en, desc, flat);
                self.advance(ty.bits() as u64, file, line)
            }
            "StringDataType" => {
                let len = self
                    .cx
                    .eval_num(t.attr("length").unwrap_or("0"), file, line, &tname)?;
                if self.cursor.is_multiple_of(8) && (1..=u16::MAX as i64).contains(&len) {
                    self.push(
                        name.to_string(),
                        DataType::Text(len as u16),
                        None,
                        Vec::new(),
                        desc,
                        flat,
                    );
                } else {
                    let p = self.packet.clone();
                    self.cx.note(format!(
                        "packet `{p}`: string `{name}` ({len} octets) skipped; {}",
                        if !self.cursor.is_multiple_of(8) {
                            "it does not start on an octet boundary"
                        } else {
                            "strings are limited to 65 535 octets"
                        }
                    ));
                }
                self.advance((len.max(0) as u64) * 8, file, line)
            }
            "AliasDataType" => {
                let target = t.attr("type").unwrap_or("");
                self.place(
                    target,
                    &tpkg,
                    name,
                    desc,
                    (file, line),
                    depth + 1,
                    mname,
                    path,
                    flat,
                )
            }
            "ArrayDataType" => {
                let elem = t.attr("dataTypeRef").unwrap_or("");
                let mut count: u64 = 1;
                if let Some(dims) = t.child("DimensionList") {
                    for d in dims.children_named("Dimension") {
                        let n = self.cx.eval_num(
                            d.attr("size").unwrap_or("0"),
                            file,
                            d.line,
                            &tname,
                        )?;
                        count = count.saturating_mul(n.max(0) as u64);
                    }
                }
                // A member-position array of containers is a record array:
                // `type = "Name[N]"` on one field.
                if let Some(own) = mname {
                    if !self.cx.flatten {
                        if let Some((etpkg, et)) = self
                            .resolve_alias(elem, &tpkg)
                            .map(|(p, t)| (p.to_string(), t.clone()))
                        {
                            if et.name == "ContainerDataType" {
                                if count > u16::MAX as u64 {
                                    let p = self.packet.clone();
                                    self.cx.note(format!("packet `{p}`: array `{name}` ({count} elements) skipped; a field holds at most 65 535 elements"));
                                    let (_, span) =
                                        self.container_type(&etpkg, &et, file, depth + 1)?;
                                    return self.advance(span * count, file, line);
                                }
                                let (tn, span) =
                                    self.container_type(&etpkg, &et, file, depth + 1)?;
                                self.push_record(own, tn, count as u16, desc);
                                return self.advance(span * count, file, line);
                            }
                        }
                    }
                }
                if let Some((ty, endian, en)) =
                    self.scalar_elem(elem, &tpkg, (file, line), depth + 1)?
                {
                    // A scalar element is one `scalar[N]` field.
                    if count <= u16::MAX as u64 {
                        let s = ty.scalar().expect("scalar element");
                        self.push(
                            name.to_string(),
                            DataType::Array(s, count as u16),
                            endian,
                            en,
                            desc,
                            flat,
                        );
                        return self.advance(ty.bits() as u64 * count, file, line);
                    }
                    let p = self.packet.clone();
                    self.cx.note(format!("packet `{p}`: array `{name}` ({count} elements) skipped; a field holds at most 65 535 elements"));
                    return self.advance(ty.bits() as u64 * count, file, line);
                }
                if count <= MAX_EXPANDED_ARRAY {
                    for i in 0..count {
                        let n = format!("{name}_{i}");
                        let ep = format!("{path}[{i}]");
                        self.place(
                            elem,
                            &tpkg,
                            &n,
                            None,
                            (file, line),
                            depth + 1,
                            mname.or(Some("")),
                            &ep,
                            flat,
                        )?;
                    }
                    Ok(())
                } else {
                    // Measure one element, then skip the whole array.
                    let mark = (self.cursor, self.fields.len());
                    let mmark = self.cx.markers.len();
                    self.place(
                        elem,
                        &tpkg,
                        name,
                        None,
                        (file, line),
                        depth + 1,
                        mname,
                        path,
                        flat,
                    )?;
                    let each = self.cursor - mark.0;
                    self.cursor = mark.0;
                    self.fields.truncate(mark.1);
                    self.cx.markers.truncate(mmark);
                    let p = self.packet.clone();
                    self.cx.note(format!("packet `{p}`: array `{name}` ({count} elements) skipped; arrays over {MAX_EXPANDED_ARRAY} elements are not expanded"));
                    self.advance(each.saturating_mul(count), file, line)
                }
            }
            "ContainerDataType" => {
                // A member-position container is a `[[type]]` record —
                // unless `--flatten` keeps the old `_`-joined inlining.
                if let (Some(own), false) = (mname, self.cx.flatten) {
                    let (tn, span) = self.container_type(&tpkg, t, file, depth)?;
                    self.push_record(own, tn, 1, desc);
                    return self.advance(span, file, line);
                }
                // `--flatten`: leaves record which inlined container they
                // came from so `fmt --migrate` can fold them back. A
                // member-position container becomes the innermost marker
                // context for its entries; `baseType` and the root keep
                // the caller's context (base fields belong to this type).
                let eff_flat = if self.cx.flatten && mname.is_some() {
                    Some(Flat {
                        ty: sanitize_name(&tname),
                        path: path.to_string(),
                    })
                } else {
                    flat.cloned()
                };
                let m0 = self.cx.markers.len();
                let start = self.cursor;
                if let Some(base) = t.attr("baseType") {
                    if self.cx.resolve(base, &tpkg).is_some() {
                        self.place(
                            base,
                            &tpkg,
                            name,
                            None,
                            (file, line),
                            depth + 1,
                            None,
                            path,
                            eff_flat.as_ref(),
                        )?;
                    } else if depth > 0 {
                        return Err(Stop {
                            file,
                            line,
                            message: format!("base type `{base}` of `{tname}` not found"),
                        });
                    }
                    // depth 0: the cFE message header, laid out by the caller.
                }
                let Some(list) = t.child("EntryList") else {
                    return Ok(());
                };
                for e in &list.children {
                    match e.name.as_str() {
                        "Entry" => {
                            let en = e.attr("name").unwrap_or("?");
                            let et = e.attr("type").unwrap_or("");
                            let n = join(name, en);
                            let ep = join_path(path, en);
                            self.place(
                                et,
                                &tpkg,
                                &n,
                                description(e),
                                (file, e.line),
                                depth + 1,
                                Some(en),
                                &ep,
                                eff_flat.as_ref(),
                            )?;
                        }
                        "PaddingEntry" => {
                            let bits = self.cx.eval_num(
                                e.attr("sizeInBits").unwrap_or("0"),
                                file,
                                e.line,
                                "padding",
                            )?;
                            self.advance(bits.max(0) as u64, file, e.line)?;
                        }
                        other => {
                            return Err(Stop {
                                file,
                                line: e.line,
                                message: format!("`{tname}`: `{other}` entries are not supported"),
                            })
                        }
                    }
                }
                if self.cx.flatten {
                    // Patch this container's span onto the markers its
                    // direct leaves recorded (nested containers already
                    // patched theirs — the 0 sentinel keeps them intact).
                    let span = self.cursor - start;
                    for m in &mut self.cx.markers[m0..] {
                        if m.span_bits == 0 {
                            m.span_bits = span;
                        }
                    }
                }
                Ok(())
            }
            other => Err(Stop {
                file,
                line,
                message: format!("`{other}` (type `{tname}`) is not supported"),
            }),
        }
    }

    fn byte_order(&mut self, enc: &Element, file: usize) -> R<Option<Endianness>> {
        Ok(match enc.attr("byteOrder") {
            None => None,
            Some(b) => match self.cx.eval(b, file, enc.line)?.as_str() {
                "littleEndian" => Some(Endianness::Little),
                _ => None,
            },
        })
    }
}

// ---------------------------------------------------------------------------

fn to_err(cx: &Ctx<'_>, s: Stop) -> EdsError {
    EdsError {
        file: cx.labels.get(s.file).cloned().unwrap_or_default(),
        line: s.line,
        message: s.message,
    }
}

/// Imports EDS data sheets and mission configuration files together.
pub fn import(sources: &[Source<'_>], opts: EdsOptions) -> Result<Imported, EdsError> {
    let mut roots = Vec::new();
    for s in sources {
        let root = xml::parse(s.text).map_err(|e| EdsError {
            file: s.label.to_string(),
            line: e.line,
            message: format!("XML: {}", e.message),
        })?;
        if !matches!(
            root.name.as_str(),
            "PackageFile" | "DataSheet" | "DesignParameters"
        ) {
            return Err(EdsError {
                file: s.label.to_string(),
                line: root.line,
                message: format!("root element is `{}`, expected EDS `PackageFile`, `DataSheet` or `DesignParameters`", root.name),
            });
        }
        roots.push(root);
    }
    let mut cx = Ctx {
        types: BTreeMap::new(),
        defines: BTreeMap::new(),
        labels: sources.iter().map(|s| s.label.to_string()).collect(),
        notes: Vec::new(),
        flatten: opts.flatten,
        record_types: BTreeMap::new(),
        record_list: Vec::new(),
        record_busy: BTreeSet::new(),
        record_names: BTreeSet::new(),
        markers: Vec::new(),
    };
    // Packages: types and defines.
    for (fi, root) in roots.iter().enumerate() {
        for p in root.children_named("Package") {
            let Some(pname) = p.attr("name") else {
                continue;
            };
            for d in p.children_named("Define") {
                if let (Some(n), Some(v)) = (d.attr("name"), d.attr("value")) {
                    cx.defines
                        .entry(format!("{pname}/{n}"))
                        .or_insert_with(|| v.to_string());
                }
            }
            if let Some(set) = p.child("DataTypeSet") {
                for t in &set.children {
                    if let Some(n) = t.attr("name") {
                        let key = format!("{pname}/{n}");
                        let dup = match cx.types.entry(key) {
                            Entry::Occupied(o) => Some(o.key().clone()),
                            Entry::Vacant(v) => {
                                v.insert((pname.to_string(), fi, t));
                                None
                            }
                        };
                        if let Some(key) = dup {
                            cx.note(format!("type `{key}` is defined twice; the first is used"));
                        }
                    }
                }
            }
        }
    }
    for (k, v) in &opts.defines {
        cx.defines.insert(k.clone(), v.clone());
    }
    // Header from mission defines.
    let def = |cx: &Ctx<'_>, n: &str| cx.eval(&format!("${{CFE_MISSION/{n}}}"), 0, 0).ok();
    let apid_q = def(&cx, "MSG_HEADER_TYPE").as_deref() == Some("SpacePacketApidQ");
    let sub_bits: u32 = match def(&cx, "MSG_TELEMETRY_SUBSECONDS_TYPE").as_deref() {
        Some("uint32") => 32,
        _ => 16,
    };
    let primary_extra: u32 = if apid_q { 32 } else { 0 };
    let spacecraft_id = def(&cx, "SPACECRAFT_ID")
        .and_then(|v| arith(&v))
        .and_then(|v| u16::try_from(v).ok());

    // Interfaces → packets.
    let mut packets = Vec::new();
    let mut skipped_tc = 0usize;
    let mut first_pkg: Option<String> = None;
    for (fi, root) in roots.iter().enumerate() {
        for p in root.children_named("Package") {
            let pname = p.attr("name").unwrap_or("?").to_string();
            let Some(comps) = p.child("ComponentSet") else {
                continue;
            };
            first_pkg.get_or_insert_with(|| pname.clone());
            for comp in comps.children_named("Component") {
                // TopicId variables of this component.
                let mut topic_var: BTreeMap<String, String> = BTreeMap::new();
                if let Some(set) = comp.path(&["Implementation", "ParameterMapSet"]) {
                    for m in set.children_named("ParameterMap") {
                        if m.attr("parameter") == Some("TopicId") {
                            if let (Some(i), Some(v)) = (m.attr("interface"), m.attr("variableRef"))
                            {
                                topic_var.insert(i.to_string(), v.to_string());
                            }
                        }
                    }
                }
                let vars: BTreeMap<&str, &Element> = comp
                    .path(&["Implementation", "VariableSet"])
                    .map(|s| {
                        s.children_named("Variable")
                            .filter_map(|v| Some((v.attr("name")?, v)))
                            .collect()
                    })
                    .unwrap_or_default();
                let Some(ifaces) = comp.child("RequiredInterfaceSet") else {
                    continue;
                };
                for iface in ifaces.children_named("Interface") {
                    let iname = iface.attr("name").unwrap_or("?");
                    let kind = iface.attr("type").unwrap_or("");
                    if kind.ends_with("Telecommand") {
                        skipped_tc += 1;
                        continue;
                    }
                    if !kind.ends_with("Telemetry") {
                        continue;
                    }
                    let packet = format!("{pname}_{iname}");
                    let Some(dtype) = iface
                        .path(&["GenericTypeMapSet"])
                        .and_then(|s| {
                            s.children_named("GenericTypeMap")
                                .find(|m| m.attr("name") == Some("TelemetryDataType"))
                        })
                        .and_then(|m| m.attr("type"))
                    else {
                        cx.note(format!(
                            "interface `{packet}` has no TelemetryDataType; skipped"
                        ));
                        continue;
                    };
                    let topic = topic_var
                        .get(iname)
                        .and_then(|v| vars.get(v.as_str()))
                        .and_then(|v| v.attr("initialValue"));
                    let Some(topic) = topic else {
                        cx.note(format!("interface `{packet}` has no TopicId; skipped"));
                        continue;
                    };
                    let apid = match cx.eval_num(topic, fi, iface.line, "TopicId") {
                        Ok(v) => v,
                        Err(s) => {
                            cx.note(format!("packet `{packet}` skipped: {}", s.message));
                            continue;
                        }
                    };
                    if !(0..=0x7FE).contains(&apid) {
                        cx.note(format!(
                            "packet `{packet}`: TopicId {apid} is not a usable APID; skipped"
                        ));
                        continue;
                    }
                    let m0 = cx.markers.len();
                    let mut lay = Layout {
                        cx: &mut cx,
                        fields: Vec::new(),
                        cursor: 48 + primary_extra as u64,
                        packet: packet.clone(),
                    };
                    lay.push(
                        "Seconds".into(),
                        DataType::Uint(32),
                        None,
                        Vec::new(),
                        Some("cFE telemetry header: seconds".into()),
                        None,
                    );
                    lay.cursor += 32;
                    lay.push(
                        "Subseconds".into(),
                        DataType::Uint(sub_bits as u8),
                        None,
                        Vec::new(),
                        Some("cFE telemetry header: subseconds".into()),
                        None,
                    );
                    lay.cursor += sub_bits as u64;
                    let r = lay.place(dtype, &pname, "", None, (fi, iface.line), 0, None, "", None);
                    let fields = core::mem::take(&mut lay.fields);
                    if let Err(s) = r {
                        cx.markers.truncate(m0);
                        let e = to_err(&cx, s);
                        cx.note(format!("packet `{packet}` skipped: {e}"));
                        continue;
                    }
                    let fields = fields
                        .into_iter()
                        .map(|mut f| {
                            f.offset_bits -= 48;
                            f
                        })
                        .collect();
                    packets.push(Packet {
                        name: packet,
                        apid: apid as u16,
                        secondary_header: SecondaryHeader::Custom,
                        service: None,
                        subservice: None,
                        id: None,
                        rate_hz: None,
                        length_bytes: None,
                        crc: false,
                        description: description(iface),
                        fields,
                    });
                }
            }
        }
    }
    if !packets.is_empty() {
        cx.note("APIDs are the cFE TopicIds; check them against your mission's message ID mapping (cfe_missionlib)".into());
    }
    if apid_q {
        cx.note(
            "MSG_HEADER_TYPE is SpacePacketApidQ: the 4-octet APID qualifier is left unnamed"
                .into(),
        );
    }
    if skipped_tc > 0 {
        cx.note(format!(
            "{skipped_tc} telecommand interface(s) skipped: cFE commands are told apart by function code, which the v0 model cannot key on yet"
        ));
    }
    packets.sort_by(|a, b| (a.apid, &a.name).cmp(&(b.apid, &b.name)));
    let name = opts.name.or(first_pkg).ok_or_else(|| EdsError {
        file: String::new(),
        line: 0,
        message: "no data sheet with interfaces found; pass the PackageFile(s)".into(),
    })?;
    let mut dictionary = Dictionary {
        imports: Vec::new(),
        mission: Mission {
            name,
            version: opts.version.unwrap_or(Version::new(0, 1, 0)),
            endianness: Endianness::Big,
            time_code: opts.time_code,
            spacecraft_id,
            frame: None,
            description: None,
        },
        calibrations: Vec::new(),
        types: core::mem::take(&mut cx.record_list),
        packets,
        commands: Vec::new(),
        signature: None,
    };
    dictionary.retain_reachable_types();
    Ok(Imported {
        dictionary,
        notes: cx.notes,
        markers: cx.markers,
    })
}

#[cfg(test)]
mod tests {
    use super::arith;

    #[test]
    fn arithmetic() {
        assert_eq!(arith("1 + 4 + 4 + 256 + 011"), Some(276));
        assert_eq!(arith("0x10 * (2 + 1) - 8 / 2"), Some(44));
        assert_eq!(arith("-3"), Some(-3));
        for bad in [
            "",
            "bigEndian",
            "1 +",
            "(1",
            "1 2",
            "9223372036854775807 + 1",
            "1 / 0",
        ] {
            assert_eq!(arith(bad), None, "{bad}");
        }
    }
}
