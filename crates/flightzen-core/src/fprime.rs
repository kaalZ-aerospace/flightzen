//! F Prime JSON dictionary import (`fpp-to-dict`, dictionary spec 1.x).
//!
//! F Prime (Apache-2.0, NASA JPL) describes a deployment's commands, events
//! and telemetry channels in a JSON dictionary. This module maps the parts
//! with a fixed wire layout onto the v0 model, for a deployment that sends
//! F Prime packets inside CCSDS space packets (the F Prime v4 `ComCcsds`
//! stack: `ComQueue` sets the APID from the packet descriptor and
//! `SpacePacketFramer` adds no secondary header).
//!
//! | F Prime | FlightZen |
//! |---|---|
//! | `telemetryPacketSets` member (TlmPacketizer packet) | packet on APID `FW_PACKET_PACKETIZED_TLM`, `id` = packet ID |
//! | `events` | packet on APID `FW_PACKET_LOG`, `id` = event ID |
//! | `commands` | command on APID `FW_PACKET_COMMAND`, `id` = opcode |
//! | integer / float types, aliases | field type |
//! | `enum` | representation type + enum states |
//! | `bool` | `u8` with `FW_SERIALIZE_TRUE_VALUE` / `FALSE_VALUE` states |
//! | `struct` | flattened fields `name.member` |
//! | `array` of a scalar / enum / bool element | one `scalar[N]` field |
//! | `array` of a non-scalar element | flattened fields `name_0` … up to 64 elements |
//! | `string` | a `name_len` count (`FwSizeStoreType`) plus `string[N]` `length="name_len"` — the wire value ends with the count, so members after it are skipped |
//! | channel `limits` yellow / red | `warn` / `alarm` (both sides needed) |
//! | `annotation` | description |
//!
//! Every packet starts with the F Prime header, imported as fields: packet
//! descriptor, packet/event ID or opcode, and for telemetry and events the
//! time tag (`time_base`, `time_context`, `time_seconds`, `time_useconds`).
//! Their sizes come from the dictionary's own `FwPacketDescriptorType`,
//! `FwTlmPacketizeIdType`, `FwEventIdType`, `FwOpcodeType`,
//! `FwTimeBaseStoreType` and `FwTimeContextStoreType` aliases; F Prime v4
//! defaults are used, with a note, when one is missing. F Prime serializes
//! big-endian.
//!
//! ## Not read (reported as notes)
//!
//! Channels outside packet sets (TlmChan packets interleave channels, so they
//! have no fixed layout), parameters, data products, members after a string
//! (its wire size is the character count, so later offsets are not fixed),
//! orange limits and one-sided limits.

use crate::eds::MAX_EXPANDED_ARRAY;
use crate::icd::{FlattenMark, Imported};
use crate::json::{self, Value};
use crate::model::*;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

/// An import error, with the 1-based line in the JSON file (0 if unknown).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FprimeError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for FprimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

fn err<T>(message: impl Into<String>) -> Result<T, FprimeError> {
    Err(FprimeError {
        line: 0,
        message: message.into(),
    })
}

/// Mission settings that win over the dictionary's metadata.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FprimeOptions {
    pub name: Option<String>,
    pub version: Option<Version>,
    /// Keep the pre-`[[type]]` `member_member` names instead of emitting
    /// record types (deprecated emission, kept for one release).
    pub flatten: bool,
}

/// Deepest alias / struct / array nesting followed.
const MAX_TYPE_DEPTH: usize = 32;

struct Ctx<'a> {
    types: BTreeMap<&'a str, &'a Value>,
    bool_true: i64,
    bool_false: i64,
    size_store_bits: u32,
    notes: Vec<String>,
    flatten: bool,
    /// `qualifiedName` → (dictionary type name, span in bits) for structs
    /// already laid out as `[[type]]` records.
    record_types: BTreeMap<String, (String, u64)>,
    /// Struct qualified names currently being laid out (cycle guard).
    record_busy: BTreeSet<String>,
    /// Dictionary type names already taken.
    record_names: BTreeSet<String>,
    /// `[[type]]` records emitted so far, in discovery order.
    record_list: Vec<NamedType>,
    /// `# flattened:` markers collected while `--flatten` inlines records.
    markers: Vec<FlattenMark>,
}

impl Ctx<'_> {
    fn note(&mut self, n: String) {
        if !self.notes.contains(&n) {
            self.notes.push(n);
        }
    }
}

/// One laid-out member.
struct Slot {
    name: String,
    offset_bits: u32,
    ty: DataType,
    type_ref: Option<TypeRef>,
    length: Option<LenSource>,
    enumeration: Vec<EnumEntry>,
    description: Option<String>,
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

/// `a.b` + `c` → `a.b.c`; the root member is its own path.
fn join_path(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}.{name}")
    }
}

/// What `place` did with a value.
enum Placed {
    /// Laid out; the cursor moved on.
    Fixed,
    /// A value without a fixed size: nothing after it can be placed.
    Variable,
}

struct Layout<'c, 'a> {
    cx: &'c mut Ctx<'a>,
    owner: String,
    /// `"packet:Name"`/`"command:Name"` for `# flattened:` markers;
    /// `None` for events and record-type layout (no markers).
    mark_owner: Option<String>,
    cursor: u32,
    slots: Vec<Slot>,
}

fn scalar(desc: &Value) -> Option<DataType> {
    let size = desc.get("size")?.as_u64()?;
    match desc.get("kind")?.as_str()? {
        "integer" if (1..=64).contains(&size) => {
            if desc.get("signed").and_then(Value::as_bool) == Some(true) {
                (size >= 2).then_some(DataType::Int(size as u8))
            } else {
                Some(DataType::Uint(size as u8))
            }
        }
        "float" if size == 32 => Some(DataType::F32),
        "float" if size == 64 => Some(DataType::F64),
        _ => None,
    }
}

impl Layout<'_, '_> {
    fn push(
        &mut self,
        name: String,
        ty: DataType,
        en: Vec<EnumEntry>,
        d: Option<String>,
        flat: Option<&Flat>,
    ) {
        if self.cx.flatten {
            if let (Some(f), Some(o)) = (flat, &self.mark_owner) {
                self.cx.note(format!(
                    "DBG mark {o} {} ty={} path={}",
                    sanitize_name(&name),
                    f.ty,
                    f.path
                ));
                self.cx.markers.push(FlattenMark {
                    owner: o.clone(),
                    member: sanitize_name(&name),
                    ty: f.ty.clone(),
                    path: f.path.clone(),
                    span_bits: 0,
                });
            }
        }
        self.slots.push(Slot {
            name: sanitize_name(&name),
            offset_bits: self.cursor,
            ty,
            type_ref: None,
            length: None,
            enumeration: en,
            description: d,
        });
        self.cursor = self.cursor.saturating_add(ty.bits());
    }

    /// A record member: `name` is the member's own name; the span comes
    /// from the already-laid-out type.
    fn push_record(
        &mut self,
        name: &str,
        ty_name: String,
        count: u16,
        span: u64,
        d: Option<String>,
    ) {
        self.slots.push(Slot {
            name: sanitize_name(name),
            offset_bits: self.cursor,
            ty: DataType::Record,
            type_ref: Some(TypeRef {
                name: ty_name,
                count,
            }),
            length: None,
            enumeration: Vec::new(),
            description: d,
        });
        self.cursor = self.cursor.saturating_add((span * count as u64) as u32);
    }

    /// Lays out an FPP `struct` as a `[[type]]`: members keep their bare
    /// names, nested structs become record members of their own types.
    /// `Ok(None)` when a member has no fixed wire size (a string) — the
    /// caller then falls back to flattened placement, which truncates at
    /// the same member. Memoized per qualified name.
    fn record_type(
        &mut self,
        tname: &str,
        def: &Value,
        depth: usize,
    ) -> Result<Option<(String, u64)>, FprimeError> {
        if let Some((n, span)) = self.cx.record_types.get(tname) {
            return Ok(Some((n.clone(), *span)));
        }
        if !self.cx.record_busy.insert(tname.to_string()) {
            return err(format!("struct `{tname}` nests inside itself"));
        }
        let base = sanitize_name(tname);
        let mut dict_name = base.clone();
        let mut k = 2;
        while !self.cx.record_names.insert(dict_name.clone()) {
            dict_name = format!("{base}_{k}");
            k += 1;
        }
        let res = (|| -> Result<Option<(Vec<Slot>, u64)>, FprimeError> {
            let mut members: Vec<(u64, &str, &Value)> = Vec::new();
            for (m, v) in def.get("members").and_then(Value::as_object).unwrap_or(&[]) {
                let Some(i) = v.get("index").and_then(Value::as_u64) else {
                    return err(format!("struct `{tname}`: member `{m}` has no index"));
                };
                members.push((i, m, v));
            }
            members.sort_by_key(|(i, _, _)| *i);
            let mut sub = Layout {
                cx: &mut *self.cx,
                owner: tname.to_string(),
                mark_owner: None,
                cursor: 0,
                slots: Vec::new(),
            };
            for (_, m, v) in members {
                let Some(t) = v.get("type") else {
                    return err(format!("struct `{tname}`: member `{m}` has no type"));
                };
                let placed = match v.get("size").and_then(Value::as_u64) {
                    Some(n) => sub.array(m, n, t, depth + 1, "", None)?,
                    None => sub.place(m, t, annotation(v), depth + 1, "", None)?,
                };
                if let Placed::Variable = placed {
                    return Ok(None);
                }
            }
            Ok(Some((core::mem::take(&mut sub.slots), sub.cursor as u64)))
        })();
        self.cx.record_busy.remove(tname);
        let (slots, span) = match res? {
            Some(x) => x,
            None => {
                self.cx.record_names.remove(&dict_name);
                return Ok(None);
            }
        };
        let fields = slots.into_iter().map(to_field).collect();
        self.cx
            .record_types
            .insert(tname.to_string(), (dict_name.clone(), span));
        self.cx.record_list.push(NamedType {
            name: dict_name.clone(),
            fields,
            description: annotation(def),
            size_bits: Some(span),
        });
        Ok(Some((dict_name, span)))
    }

    /// Lays out one value of type `desc` (a type descriptor) named `name`.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self,
        name: &str,
        desc: &Value,
        description: Option<String>,
        depth: usize,
        path: &str,
        flat: Option<&Flat>,
    ) -> Result<Placed, FprimeError> {
        if depth > MAX_TYPE_DEPTH {
            return err(format!("`{name}`: types nest too deeply (alias loop?)"));
        }
        let kind = desc.get("kind").and_then(Value::as_str).unwrap_or("");
        let tname = desc.get("name").and_then(Value::as_str).unwrap_or("?");
        match kind {
            "integer" | "float" => {
                let Some(ty) = scalar(desc) else {
                    return err(format!("`{name}`: unsupported type `{tname}`"));
                };
                self.push(name.to_string(), ty, Vec::new(), description, flat);
                Ok(Placed::Fixed)
            }
            "bool" => {
                let en = alloc::vec![
                    EnumEntry {
                        raw: self.cx.bool_false,
                        label: "FALSE".into(),
                    },
                    EnumEntry {
                        raw: self.cx.bool_true,
                        label: "TRUE".into(),
                    },
                ];
                self.push(name.to_string(), DataType::Uint(8), en, description, flat);
                Ok(Placed::Fixed)
            }
            "string" => {
                let max = desc.get("size").and_then(Value::as_u64).unwrap_or(0);
                let sb = self.cx.size_store_bits;
                // An FPP string serializes as a `FwSizeStoreType` character
                // count followed by that many octets — a `uN` member plus a
                // `string[max]` member counting from it. The wire value ends
                // with the count, so nothing after it has a fixed offset.
                if max == 0
                    || max > u16::MAX as u64
                    || !(1..=64).contains(&sb)
                    || !sb.is_multiple_of(8)
                    || !self.cursor.is_multiple_of(8)
                {
                    self.cx.note(format!(
                        "{}: string `{name}` ({max} characters) cannot be placed; it and everything after it are skipped",
                        self.owner
                    ));
                    return Ok(Placed::Variable);
                }
                let len = sanitize_name(&format!("{name}_len"));
                self.push(
                    len.clone(),
                    DataType::Uint(sb as u8),
                    Vec::new(),
                    None,
                    flat,
                );
                self.push(
                    name.to_string(),
                    DataType::Text(max as u16),
                    Vec::new(),
                    description,
                    flat,
                );
                self.slots.last_mut().expect("string slot").length = Some(LenSource::Member(len));
                Ok(Placed::Variable)
            }
            "qualifiedIdentifier" => {
                let Some(def) = self.cx.types.get(tname).copied() else {
                    return err(format!("`{name}`: type `{tname}` is not defined"));
                };
                self.place_def(name, tname, def, description, depth + 1, path, flat)
            }
            _ => err(format!("`{name}`: unknown type kind `{kind}`")),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn place_def(
        &mut self,
        name: &str,
        tname: &str,
        def: &Value,
        description: Option<String>,
        depth: usize,
        path: &str,
        flat: Option<&Flat>,
    ) -> Result<Placed, FprimeError> {
        match def.get("kind").and_then(Value::as_str).unwrap_or("") {
            "alias" => {
                let Some(t) = def.get("type") else {
                    return err(format!("alias `{tname}` has no type"));
                };
                self.place(name, t, description, depth, path, flat)
            }
            "enum" => {
                let Some(ty) = def.get("representationType").and_then(scalar) else {
                    return err(format!("enum `{tname}`: unsupported representation type"));
                };
                let en = enum_entries(tname, def)?;
                let d = description.or_else(|| annotation(def));
                self.push(name.to_string(), ty, en, d, flat);
                Ok(Placed::Fixed)
            }
            "array" => {
                let (Some(n), Some(elem)) = (
                    def.get("size").and_then(Value::as_u64),
                    def.get("elementType"),
                ) else {
                    return err(format!("array `{tname}` needs size and elementType"));
                };
                self.array(name, n, elem, depth, path, flat)
            }
            "struct" => {
                // A struct is a `[[type]]` record — unless `--flatten`
                // keeps the old `member_member` inlining, or a member has
                // no fixed wire size (then flattening truncates the same
                // way it always did).
                if !self.cx.flatten {
                    if let Some((dict_name, span)) = self.record_type(tname, def, depth)? {
                        self.push_record(name, dict_name, 1, span, description);
                        return Ok(Placed::Fixed);
                    }
                }
                let mut members: Vec<(u64, &str, &Value)> = Vec::new();
                for (m, v) in def.get("members").and_then(Value::as_object).unwrap_or(&[]) {
                    let Some(i) = v.get("index").and_then(Value::as_u64) else {
                        return err(format!("struct `{tname}`: member `{m}` has no index"));
                    };
                    members.push((i, m, v));
                }
                members.sort_by_key(|(i, _, _)| *i);
                // `--flatten`: members record this struct as their
                // innermost container for `fmt --migrate`.
                let child_flat = Flat {
                    ty: sanitize_name(tname),
                    path: path.to_string(),
                };
                let m0 = self.cx.markers.len();
                let start = self.cursor;
                for (_, m, v) in members {
                    let Some(t) = v.get("type") else {
                        return err(format!("struct `{tname}`: member `{m}` has no type"));
                    };
                    let mname = format!("{name}.{m}");
                    let mpath = join_path(path, m);
                    let placed = match v.get("size").and_then(Value::as_u64) {
                        Some(n) => self.array(&mname, n, t, depth, &mpath, Some(&child_flat))?,
                        None => {
                            self.place(&mname, t, annotation(v), depth, &mpath, Some(&child_flat))?
                        }
                    };
                    if let Placed::Variable = placed {
                        return Ok(Placed::Variable);
                    }
                }
                if self.cx.flatten {
                    // Patch this struct's span onto the markers its
                    // direct members recorded (nested structs patched
                    // theirs already — the 0 sentinel keeps them).
                    let span = u64::from(self.cursor - start);
                    for m in &mut self.cx.markers[m0..] {
                        if m.span_bits == 0 {
                            m.span_bits = span;
                        }
                    }
                }
                Ok(Placed::Fixed)
            }
            other => err(format!("type `{tname}`: unsupported kind `{other}`")),
        }
    }

    /// The scalar element of an FPP array: `Ok(None)` for strings, structs
    /// and nested arrays, which the model holds flattened instead.
    fn scalar_elem(
        &mut self,
        desc: &Value,
        depth: usize,
    ) -> Result<Option<(Scalar, Vec<EnumEntry>)>, FprimeError> {
        if depth > MAX_TYPE_DEPTH {
            return err("array: types nest too deeply (alias loop?)");
        }
        match desc.get("kind").and_then(Value::as_str).unwrap_or("") {
            "integer" | "float" => Ok(scalar(desc)
                .and_then(|d| d.scalar())
                .map(|s| (s, Vec::new()))),
            "bool" => Ok(Some((
                Scalar::Uint(8),
                vec![
                    EnumEntry {
                        raw: self.cx.bool_false,
                        label: "FALSE".into(),
                    },
                    EnumEntry {
                        raw: self.cx.bool_true,
                        label: "TRUE".into(),
                    },
                ],
            ))),
            "qualifiedIdentifier" => {
                let tname = desc.get("name").and_then(Value::as_str).unwrap_or("");
                let Some(def) = self.cx.types.get(tname).copied() else {
                    return err(format!("array element: type `{tname}` is not defined"));
                };
                match def.get("kind").and_then(Value::as_str).unwrap_or("") {
                    "alias" => match def.get("type") {
                        Some(t) => self.scalar_elem(t, depth + 1),
                        None => err(format!("alias `{tname}` has no type")),
                    },
                    "enum" => {
                        let Some(d) = def.get("representationType").and_then(scalar) else {
                            return err(format!("enum `{tname}`: unsupported representation type"));
                        };
                        let Some(s) = d.scalar() else {
                            return err(format!("enum `{tname}`: unsupported representation type"));
                        };
                        Ok(Some((s, enum_entries(tname, def)?)))
                    }
                    _ => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }

    /// The struct definition an array element resolves to, following
    /// alias chains — `Ok(None)` for scalar, enum and other elements.
    fn struct_of(
        &self,
        desc: &Value,
        depth: usize,
    ) -> Result<Option<(String, Value)>, FprimeError> {
        if depth > MAX_TYPE_DEPTH {
            return err("array: types nest too deeply (alias loop?)");
        }
        if desc.get("kind").and_then(Value::as_str) != Some("qualifiedIdentifier") {
            return Ok(None);
        }
        let tname = desc.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(def) = self.cx.types.get(tname).copied() else {
            return err(format!("array element: type `{tname}` is not defined"));
        };
        match def.get("kind").and_then(Value::as_str).unwrap_or("") {
            "alias" => match def.get("type") {
                Some(t) => self.struct_of(t, depth + 1),
                None => err(format!("alias `{tname}` has no type")),
            },
            "struct" => Ok(Some((tname.to_string(), def.clone()))),
            _ => Ok(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn array(
        &mut self,
        name: &str,
        n: u64,
        elem: &Value,
        depth: usize,
        path: &str,
        flat: Option<&Flat>,
    ) -> Result<Placed, FprimeError> {
        // A member-position array of structs is a record array:
        // `type = "Name[N]"` on one field.
        if !self.cx.flatten {
            if let Some((stname, sdef)) = self.struct_of(elem, depth + 1)? {
                if let Some((dict_name, span)) = self.record_type(&stname, &sdef, depth + 1)? {
                    if n <= u16::MAX as u64 {
                        self.push_record(name, dict_name, n as u16, span, None);
                    } else {
                        self.cx.note(format!(
                            "{}: array `{name}` ({n} elements) skipped; a field holds at most 65 535 elements",
                            self.owner
                        ));
                        self.cursor = self
                            .cursor
                            .saturating_add((span * n).min(u64::from(u32::MAX)) as u32);
                    }
                    return Ok(Placed::Fixed);
                }
            }
        }
        // A scalar element is one `scalar[N]` field.
        if let Some((s, en)) = self.scalar_elem(elem, depth + 1)? {
            let each = DataType::Array(s, 1).bits() as u64;
            if n <= u16::MAX as u64 {
                self.push(
                    name.to_string(),
                    DataType::Array(s, n as u16),
                    en,
                    None,
                    flat,
                );
            } else {
                self.cx.note(format!(
                    "{}: array `{name}` ({n} elements) skipped; a field holds at most 65 535 elements",
                    self.owner
                ));
                self.cursor = self
                    .cursor
                    .saturating_add(u32::try_from(each * n).unwrap_or(u32::MAX));
            }
            return Ok(Placed::Fixed);
        }
        if n > MAX_EXPANDED_ARRAY {
            // Lay out one element to learn its size, then skip the rest.
            let start = self.cursor;
            let kept = self.slots.len();
            let mkeep = self.cx.markers.len();
            if let Placed::Variable = self.place(name, elem, None, depth, path, flat)? {
                return Ok(Placed::Variable);
            }
            let each = (self.cursor - start) as u64;
            self.slots.truncate(kept);
            self.cx.markers.truncate(mkeep);
            self.cursor = start.saturating_add(u32::try_from(each * n).unwrap_or(u32::MAX));
            self.cx.note(format!(
                "{}: array `{name}` ({n} elements) skipped; arrays over {MAX_EXPANDED_ARRAY} elements are not expanded",
                self.owner
            ));
            return Ok(Placed::Fixed);
        }
        for i in 0..n {
            let ep = format!("{path}[{i}]");
            if let Placed::Variable =
                self.place(&format!("{name}_{i}"), elem, None, depth, &ep, flat)?
            {
                return Ok(Placed::Variable);
            }
        }
        Ok(Placed::Fixed)
    }
}

fn enum_entries(tname: &str, def: &Value) -> Result<Vec<EnumEntry>, FprimeError> {
    let mut en = Vec::new();
    for c in def
        .get("enumeratedConstants")
        .and_then(Value::as_array)
        .unwrap_or(&[])
    {
        let (Some(label), Some(raw)) = (
            c.get("name").and_then(Value::as_str),
            c.get("value").and_then(Value::as_i64),
        ) else {
            return err(format!("enum `{tname}`: constant without name or value"));
        };
        en.push(EnumEntry {
            raw,
            label: label.to_string(),
        });
    }
    Ok(en)
}

fn annotation(v: &Value) -> Option<String> {
    v.get("annotation")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolves a framework alias (`FwOpcodeType` …) to an unsigned integer.
fn config_type(cx: &mut Ctx<'_>, alias: &str, default: u8) -> u8 {
    let mut name = alias;
    for _ in 0..MAX_TYPE_DEPTH {
        let Some(def) = cx.types.get(name).copied() else {
            break;
        };
        let Some(t) = def.get("type") else { break };
        match t.get("kind").and_then(Value::as_str) {
            Some("integer") => {
                if let Some(DataType::Uint(n)) = scalar(t) {
                    return n;
                }
                break;
            }
            Some("qualifiedIdentifier") => {
                name = t.get("name").and_then(Value::as_str).unwrap_or("");
            }
            _ => break,
        }
    }
    cx.note(format!(
        "`{alias}` not found as an unsigned integer alias; using the F Prime v4 default U{default}"
    ));
    default
}

fn constant(root: &Value, name: &str) -> Option<i64> {
    root.get("constants")?
        .as_array()?
        .iter()
        .find(|c| c.get("qualifiedName").and_then(Value::as_str) == Some(name))?
        .get("value")?
        .as_i64()
}

/// The `ComCfg.Apid` value for a packet type, or the F Prime v4 default.
fn apid(cx: &mut Ctx<'_>, constant: &str, default: u16) -> u16 {
    let found = cx.types.get("ComCfg.Apid").and_then(|e| {
        e.get("enumeratedConstants")?
            .as_array()?
            .iter()
            .find(|c| c.get("name").and_then(Value::as_str) == Some(constant))?
            .get("value")?
            .as_u64()
    });
    match found {
        Some(v) if v < 0x7FF => v as u16,
        _ => {
            cx.note(format!(
                "`ComCfg.Apid.{constant}` not in the dictionary; using APID {default} (F Prime v4 default)"
            ));
            default
        }
    }
}

fn limits(cx: &mut Ctx<'_>, owner: &str, ch: &Value) -> Option<Limits> {
    let l = ch.get("limits")?;
    let level =
        |side: &str, lvl: &str| l.get(side).and_then(|s| s.get(lvl)).and_then(Value::as_f64);
    let pair = |lvl: &str| match (level("low", lvl), level("high", lvl)) {
        (Some(lo), Some(hi)) => Some([lo, hi]),
        _ => None,
    };
    let name = ch.get("name").and_then(Value::as_str).unwrap_or("?");
    if level("low", "orange").is_some() || level("high", "orange").is_some() {
        cx.note(format!(
            "{owner}: orange limits of `{name}` dropped (FlightZen has warn and alarm only)"
        ));
    }
    let (warn, alarm) = (pair("yellow"), pair("red"));
    let one_sided = |lvl: &str| level("low", lvl).is_some() != level("high", lvl).is_some();
    if one_sided("yellow") || one_sided("red") {
        cx.note(format!(
            "{owner}: one-sided limits of `{name}` dropped (FlightZen limits need both sides)"
        ));
    }
    (warn.is_some() || alarm.is_some()).then_some(Limits { warn, alarm })
}

fn to_field(s: Slot) -> Field {
    Field {
        name: s.name,
        offset_bits: s.offset_bits,
        ty: s.ty,
        type_ref: s.type_ref,
        endianness: None,
        length: s.length,
        terminator: None,
        if_: None,
        expr: None,
        calibration: None,
        unit: None,
        limits: None,
        enumeration: s.enumeration,
        description: s.description,
    }
}

/// Imports an F Prime JSON dictionary.
pub fn import(text: &str, opts: FprimeOptions) -> Result<Imported, FprimeError> {
    let root = json::parse(text).map_err(|e| FprimeError {
        line: e.line,
        message: format!("JSON: {}", e.message),
    })?;
    if root.get("metadata").is_none() || root.get("typeDefinitions").is_none() {
        return err("expected an F Prime JSON dictionary (`metadata` and `typeDefinitions`)");
    }
    let meta = root.get("metadata").unwrap_or(&Value::Null);
    let mut cx = Ctx {
        types: BTreeMap::new(),
        bool_true: constant(&root, "FW_SERIALIZE_TRUE_VALUE").unwrap_or(0xFF),
        bool_false: constant(&root, "FW_SERIALIZE_FALSE_VALUE").unwrap_or(0),
        size_store_bits: 16,
        notes: Vec::new(),
        flatten: opts.flatten,
        record_types: BTreeMap::new(),
        record_busy: BTreeSet::new(),
        record_names: BTreeSet::new(),
        record_list: Vec::new(),
        markers: Vec::new(),
    };
    for t in root
        .get("typeDefinitions")
        .and_then(Value::as_array)
        .unwrap_or(&[])
    {
        if let Some(n) = t.get("qualifiedName").and_then(Value::as_str) {
            cx.types.insert(n, t);
        }
    }
    cx.size_store_bits = config_type(&mut cx, "FwSizeStoreType", 16) as u32;
    let desc_bits = config_type(&mut cx, "FwPacketDescriptorType", 16);
    let time_base = config_type(&mut cx, "FwTimeBaseStoreType", 16);
    let time_ctx = config_type(&mut cx, "FwTimeContextStoreType", 8);

    let header = |l: &mut Layout<'_, '_>, id_name: &str, id_bits: u8, with_time: bool| {
        l.push(
            "packet_descriptor".into(),
            DataType::Uint(desc_bits),
            Vec::new(),
            None,
            None,
        );
        l.push(
            id_name.into(),
            DataType::Uint(id_bits),
            Vec::new(),
            None,
            None,
        );
        if with_time {
            l.push(
                "time_base".into(),
                DataType::Uint(time_base),
                Vec::new(),
                None,
                None,
            );
            l.push(
                "time_context".into(),
                DataType::Uint(time_ctx),
                Vec::new(),
                None,
                None,
            );
            l.push(
                "time_seconds".into(),
                DataType::Uint(32),
                Vec::new(),
                None,
                None,
            );
            l.push(
                "time_useconds".into(),
                DataType::Uint(32),
                Vec::new(),
                None,
                None,
            );
        }
    };

    let channels: BTreeMap<&str, &Value> = root
        .get("telemetryChannels")
        .and_then(Value::as_array)
        .unwrap_or(&[])
        .iter()
        .filter_map(|c| Some((c.get("name")?.as_str()?, c)))
        .collect();

    let mut packets = Vec::new();

    // Packetized telemetry.
    let sets = root
        .get("telemetryPacketSets")
        .and_then(Value::as_array)
        .unwrap_or(&[]);
    let mut in_packets: Vec<&str> = Vec::new();
    if let Some(set) = sets.first() {
        if sets.len() > 1 {
            cx.note(format!(
                "{} telemetry packet sets; only the first (`{}`) is imported",
                sets.len(),
                set.get("name").and_then(Value::as_str).unwrap_or("?")
            ));
        }
        let tlm_apid = apid(&mut cx, "FW_PACKET_PACKETIZED_TLM", 4);
        let id_bits = config_type(&mut cx, "FwTlmPacketizeIdType", 16);
        for pk in set.get("members").and_then(Value::as_array).unwrap_or(&[]) {
            let (Some(name), Some(id)) = (
                pk.get("name").and_then(Value::as_str),
                pk.get("id").and_then(Value::as_u64),
            ) else {
                return err("telemetry packet without name or id");
            };
            let owner = format!("packet `{name}`");
            let mut l = Layout {
                cx: &mut cx,
                owner: owner.clone(),
                mark_owner: Some(format!("packet:{name}")),
                cursor: 0,
                slots: Vec::new(),
            };
            header(&mut l, "packet_id", id_bits, true);
            let mut lims: Vec<(String, Limits)> = Vec::new();
            let members = pk.get("members").and_then(Value::as_array).unwrap_or(&[]);
            for (i, m) in members.iter().enumerate() {
                let Some(cname) = m.as_str() else { continue };
                let Some(ch) = channels.get(cname).copied() else {
                    return err(format!("{owner}: channel `{cname}` is not defined"));
                };
                in_packets.push(cname);
                let Some(t) = ch.get("type") else {
                    return err(format!("channel `{cname}` has no type"));
                };
                let before = l.slots.len();
                let cpath = sanitize_name(cname);
                let placed = l.place(cname, t, annotation(ch), 0, &cpath, None)?;
                // Limits apply to a scalar channel only. Slot names are
                // already sanitized; the channel name may carry dots.
                let sname = sanitize_name(cname);
                if l.slots.len() == before + 1 && l.slots[before].name == sname {
                    if let Some(lim) = limits(l.cx, &owner, ch) {
                        lims.push((sname, lim));
                    }
                }
                if let Placed::Variable = placed {
                    if i + 1 < members.len() {
                        l.cx.note(format!(
                            "{owner}: channel(s) after `{cname}` skipped (a string's wire size is its character count)"
                        ));
                    }
                    break;
                }
            }
            let mut fields: Vec<Field> = l.slots.into_iter().map(to_field).collect();
            for (n, lim) in lims {
                if let Some(f) = fields.iter_mut().find(|f| f.name == n) {
                    f.limits = Some(lim);
                }
            }
            packets.push(Packet {
                name: name.to_string(),
                apid: tlm_apid,
                secondary_header: SecondaryHeader::None,
                service: None,
                subservice: None,
                id: Some(IdMatch {
                    field: "packet_id".into(),
                    value: id,
                }),
                rate_hz: None,
                length_bytes: None,
                crc: false,
                description: annotation(pk),
                fields,
            });
        }
    }
    let loose = channels.keys().filter(|c| !in_packets.contains(c)).count();
    if loose > 0 {
        cx.note(format!(
            "{loose} telemetry channel(s) outside packet sets skipped (TlmChan packets have no fixed layout)"
        ));
    }

    // Events.
    let events = root.get("events").and_then(Value::as_array).unwrap_or(&[]);
    if !events.is_empty() {
        let log_apid = apid(&mut cx, "FW_PACKET_LOG", 2);
        let id_bits = config_type(&mut cx, "FwEventIdType", 32);
        for ev in events {
            let (Some(name), Some(id)) = (
                ev.get("name").and_then(Value::as_str),
                ev.get("id").and_then(Value::as_u64),
            ) else {
                return err("event without name or id");
            };
            let mut l = Layout {
                cx: &mut cx,
                owner: format!("event `{name}`"),
                mark_owner: None,
                cursor: 0,
                slots: Vec::new(),
            };
            header(&mut l, "event_id", id_bits, true);
            params(&mut l, ev)?;
            let fields = l.slots.into_iter().map(to_field).collect();
            let severity = ev.get("severity").and_then(Value::as_str);
            let description = match (severity, annotation(ev)) {
                (Some(s), Some(a)) => Some(format!("{s}: {a}")),
                (Some(s), None) => Some(s.to_string()),
                (None, a) => a,
            };
            packets.push(Packet {
                name: name.to_string(),
                apid: log_apid,
                secondary_header: SecondaryHeader::None,
                service: None,
                subservice: None,
                id: Some(IdMatch {
                    field: "event_id".into(),
                    value: id,
                }),
                rate_hz: None,
                length_bytes: None,
                crc: false,
                description,
                fields,
            });
        }
    }

    // Commands.
    let mut commands = Vec::new();
    let cmds = root
        .get("commands")
        .and_then(Value::as_array)
        .unwrap_or(&[]);
    if !cmds.is_empty() {
        let cmd_apid = apid(&mut cx, "FW_PACKET_COMMAND", 0);
        let op_bits = config_type(&mut cx, "FwOpcodeType", 32);
        for c in cmds {
            let (Some(name), Some(opcode)) = (
                c.get("name").and_then(Value::as_str),
                c.get("opcode").and_then(Value::as_u64),
            ) else {
                return err("command without name or opcode");
            };
            let mut l = Layout {
                cx: &mut cx,
                owner: format!("command `{name}`"),
                mark_owner: Some(format!("command:{name}")),
                cursor: 0,
                slots: Vec::new(),
            };
            header(&mut l, "opcode", op_bits, false);
            params(&mut l, c)?;
            let args = l
                .slots
                .into_iter()
                .map(|s| {
                    let default = match s.name.as_str() {
                        "packet_descriptor" => Some(cmd_apid as f64),
                        "opcode" => Some(opcode as f64),
                        _ => None,
                    };
                    Argument {
                        name: s.name,
                        offset_bits: s.offset_bits,
                        ty: s.ty,
                        type_ref: s.type_ref,
                        endianness: None,
                        length: s.length,
                        terminator: None,
                        if_: None,
                        calibration: None,
                        unit: None,
                        range: None,
                        enumeration: s.enumeration,
                        default,
                        description: s.description,
                    }
                })
                .collect();
            commands.push(Command {
                name: name.to_string(),
                apid: cmd_apid,
                service: None,
                subservice: None,
                secondary_header: SecondaryHeader::None,
                id: Some(IdMatch {
                    field: "opcode".into(),
                    value: opcode,
                }),
                description: annotation(c),
                args,
            });
        }
    }

    for (key, what) in [
        ("parameters", "parameter(s)"),
        ("records", "data product record(s)"),
        ("containers", "data product container(s)"),
    ] {
        let n = root
            .get(key)
            .and_then(Value::as_array)
            .map_or(0, <[Value]>::len);
        if n > 0 {
            cx.note(format!("{n} {what} not imported"));
        }
    }

    let name = opts
        .name
        .or_else(|| {
            meta.get("deploymentName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "FPRIME".into());
    let version = match opts.version {
        Some(v) => v,
        None => match meta
            .get("projectVersion")
            .and_then(Value::as_str)
            .and_then(Version::parse)
        {
            Some(v) => v,
            None => {
                cx.note("metadata.projectVersion is not MAJOR.MINOR.PATCH; using 0.1.0".into());
                Version::new(0, 1, 0)
            }
        },
    };
    let description = meta
        .get("frameworkVersion")
        .and_then(Value::as_str)
        .map(|v| format!("Imported from an F Prime {v} JSON dictionary"));

    let mut dictionary = Dictionary {
        imports: Vec::new(),
        mission: Mission {
            name,
            version,
            endianness: Endianness::Big,
            time_code: None,
            spacecraft_id: None,
            frame: None,
            description,
        },
        calibrations: Vec::new(),
        types: core::mem::take(&mut cx.record_list),
        packets,
        commands,
        signature: None,
    };
    dictionary.retain_reachable_types();
    Ok(Imported {
        dictionary,
        notes: cx.notes,
        markers: cx.markers,
    })
}

/// Lays out `formalParams` in order, stopping at the first variable-size one.
fn params(l: &mut Layout<'_, '_>, def: &Value) -> Result<(), FprimeError> {
    let list = def
        .get("formalParams")
        .and_then(Value::as_array)
        .unwrap_or(&[]);
    for (i, p) in list.iter().enumerate() {
        let (Some(n), Some(t)) = (p.get("name").and_then(Value::as_str), p.get("type")) else {
            return err(format!("{}: parameter without name or type", l.owner));
        };
        let ppath = sanitize_name(n);
        if let Placed::Variable = l.place(n, t, annotation(p), 0, &ppath, None)? {
            if i + 1 < list.len() {
                l.cx.note(format!(
                    "{}: member(s) after `{n}` skipped (a string's wire size is its character count)",
                    l.owner
                ));
            }
            break;
        }
    }
    Ok(())
}
