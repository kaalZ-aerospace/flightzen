//! Five-surface agreement harness.
//!
//! The product's core promise is that every surface agrees: the `.flightzen`
//! text format, `lint`, `diff`, `decode` and the code generators. Over
//! randomly generated, lint-clean dictionaries this file proves:
//!
//! 1. the dictionary survives its own text format unchanged and `diff`
//!    reports nothing — canonicalisation never changes semantics;
//! 2. packets and commands the dictionary *encodes* decode to the same
//!    values — the model and the wire format agree;
//! 3. `gen --target xtce` output re-imports without a `BREAKING` semantic
//!    drift inside the documented XTCE boundary and decodes the same bytes
//!    to the same values.
//!
//! New dictionary-model features must pass this harness before they ship.

mod common;

use common::*;
use flightzen_core::bits::{self, Raw};
use flightzen_core::codegen::xtce as gen_xtce;
use flightzen_core::codegen::{c as gen_c, python as gen_py};
use flightzen_core::crc::crc16_ccitt;
use flightzen_core::decode::{Decoder, Event};
use flightzen_core::diff::{self, Class};
use flightzen_core::explain::{explain, Mode};
use flightzen_core::model::*;
use flightzen_core::sim::Sim;
use flightzen_core::spp::{PrimaryHeader, SpacePacket};
use flightzen_core::{dict, lint, xtce};
use proptest::prelude::*;
use std::collections::BTreeSet;

// ----- from arbitrary to lint-clean ----------------------------------------

/// Repairs a generated dictionary into lint-clean shape, keeping as much
/// randomness as the rules allow. Field `limits` and argument `range`s are
/// dropped: their validity depends on calibration reachability, which the
/// dedicated lint tests cover — what this harness exercises is wire semantics
/// (offsets, types, endianness, calibrations, enums, ids, headers, crc).
fn sanitise(d: &mut Dictionary) {
    match &mut d.mission.frame {
        Some(FrameConfig::Tm(f)) => f.length = f.length.max(16),
        Some(FrameConfig::Aos(a)) => {
            a.length = a.length.max(flightzen_core::aos::overhead(a) as u16 + 1)
        }
        Some(FrameConfig::Tc(t)) => {
            let min =
                flightzen_core::tc::HEADER_LEN as u16 + t.seg_hdr as u16 + t.fecf as u16 * 2 + 1;
            t.length = t.length.max(min);
        }
        Some(FrameConfig::Uslp(u)) => {
            let min = flightzen_core::uslp::overhead(u) as u16 + 1;
            u.length = u.length.max(min);
        }
        None => {}
    }
    // A PUS time field is an integer parameter like any other: past 8 octets
    // it exceeds the 64-bit integer domain the model (and XTCE re-import)
    // can hold. The format allows 0..=10; keep the round-trip part inside.
    if let Some(TimeCode::Cuc { fine_octets, .. }) = &mut d.mission.time_code {
        *fine_octets = (*fine_octets).min(8);
    }
    for c in &mut d.calibrations {
        fix_calibration(&mut c.calibration);
    }
    uniq_names(d.calibrations.iter_mut().map(|c| &mut c.name).collect());
    // Packet and command names share one namespace in the lint rules.
    uniq_names(
        d.packets
            .iter_mut()
            .map(|p| &mut p.name)
            .chain(d.commands.iter_mut().map(|c| &mut c.name))
            .collect(),
    );
    let mut apids = BTreeSet::new();
    for p in &mut d.packets {
        p.apid = free_apid(&mut apids, p.apid);
        sanitise_members(&mut p.fields, d.mission.endianness, &d.calibrations);
        if p.secondary_header == SecondaryHeader::PusTcV2 {
            p.secondary_header = SecondaryHeader::PusTmV2;
        }
        // A PUS TM header needs a time code; without one the packet's own
        // fields describe the header ("custom").
        if p.secondary_header == SecondaryHeader::PusTmV2 && d.mission.time_code.is_none() {
            p.secondary_header = SecondaryHeader::Custom;
        }
        // service/subservice are only meaningful with the matching PUS
        // header; on anything else they could never match at decode time.
        if p.secondary_header == SecondaryHeader::PusTmV2 {
            p.service = Some(p.service.unwrap_or(0));
            p.subservice = Some(p.subservice.unwrap_or(0));
        } else {
            p.service = None;
            p.subservice = None;
        }
        p.length_bytes = Some(
            p.fields
                .iter()
                .filter(|f| f.expr.is_none())
                .map(|f| f.offset_bits + f.ty.bits())
                .max()
                .unwrap_or(0)
                .div_ceil(8),
        );
        let id = p.id.take();
        // An id member must be on the wire unconditionally.
        p.id = id.and_then(|id| {
            fix_id(
                id,
                p.fields
                    .iter()
                    .filter(|f| f.if_.is_none() && f.expr.is_none())
                    .map(|f| (&f.name, f.ty)),
            )
        });
    }
    d.packets.retain(|p| !p.fields.is_empty());
    let mut capids = BTreeSet::new();
    for c in &mut d.commands {
        c.apid = free_apid(&mut capids, c.apid);
        sanitise_members(&mut c.args, d.mission.endianness, &d.calibrations);
        for a in &mut c.args {
            // Defaults are scalar-only; strings take no range either
            // (range was dropped by `drop_extras`).
            if a.ty.scalar().is_none() {
                a.default = None;
            }
        }
        if c.secondary_header == SecondaryHeader::PusTmV2 {
            c.secondary_header = SecondaryHeader::PusTcV2;
        }
        match c.secondary_header {
            SecondaryHeader::PusTcV2 => {
                c.service = Some(c.service.unwrap_or(0));
                c.subservice = Some(c.subservice.unwrap_or(0));
            }
            _ => {
                c.service = None;
                c.subservice = None;
            }
        }
        let id = c.id.take();
        c.id = id.and_then(|id| {
            fix_id(
                id,
                c.args
                    .iter()
                    .filter(|a| a.if_.is_none())
                    .map(|a| (&a.name, a.ty)),
            )
        });
    }
}

fn free_apid(used: &mut BTreeSet<u16>, want: u16) -> u16 {
    let mut a = want.min(0x7FE);
    while !used.insert(a) {
        a = (a + 1) % 0x7FF;
    }
    a
}

fn uniq_names(names: Vec<&mut String>) {
    let mut seen = BTreeSet::new();
    for (i, n) in names.into_iter().enumerate() {
        while !seen.insert(n.clone()) {
            *n = format!("{n}_d{i}");
        }
    }
}

fn fix_calibration(c: &mut Calibration) {
    match c {
        Calibration::Poly { coeffs } if coeffs.is_empty() => *coeffs = vec![0.0, 1.0],
        Calibration::Table { points } => {
            // NaN/∞ raws can never be "strictly increasing"; a surviving
            // single point is replaced by a canonical two-point table.
            points.retain(|p| p[0].is_finite() && p[1].is_finite());
            points.sort_by(|a, b| a[0].total_cmp(&b[0]));
            points.dedup_by(|a, b| a[0] == b[0]);
            if points.len() < 2 {
                *points = vec![[0.0, 0.0], [1.0, 0.0]];
            }
        }
        _ => {}
    }
}

/// Shared fixups for packet fields and command arguments.
trait Member {
    fn name(&self) -> &str;
    fn rename(&mut self, name: String);
    fn offset(&self) -> u32;
    fn set_offset(&mut self, v: u32);
    fn ty(&self) -> DataType;
    fn ty_mut(&mut self) -> &mut DataType;
    fn endianness(&self) -> Option<Endianness>;
    fn set_endianness(&mut self, v: Option<Endianness>);
    fn calibration_mut(&mut self) -> &mut Option<CalibrationRef>;
    fn enumeration_mut(&mut self) -> &mut Vec<EnumEntry>;
    fn unit_mut(&mut self) -> &mut Option<String>;
    /// Drop members whose validity depends on calibration reachability.
    fn drop_extras(&mut self);
    fn length(&self) -> Option<&LenSource>;
    fn length_mut(&mut self) -> &mut Option<LenSource>;
    fn cond(&self) -> Option<&Cond>;
    fn cond_mut(&mut self) -> &mut Option<Cond>;
    /// Derived expression — `Field` only; arguments always report `None`.
    fn expr(&self) -> Option<&Expr>;
    /// `Some` slot for `Field`, `None` for `Argument` (no derived args).
    fn expr_mut(&mut self) -> Option<&mut Option<Expr>>;
}

impl Member for Field {
    fn name(&self) -> &str {
        &self.name
    }
    fn rename(&mut self, name: String) {
        self.name = name;
    }
    fn offset(&self) -> u32 {
        self.offset_bits
    }
    fn set_offset(&mut self, v: u32) {
        self.offset_bits = v;
    }
    fn ty(&self) -> DataType {
        self.ty
    }
    fn ty_mut(&mut self) -> &mut DataType {
        &mut self.ty
    }
    fn endianness(&self) -> Option<Endianness> {
        self.endianness
    }
    fn set_endianness(&mut self, v: Option<Endianness>) {
        self.endianness = v;
    }
    fn calibration_mut(&mut self) -> &mut Option<CalibrationRef> {
        &mut self.calibration
    }
    fn enumeration_mut(&mut self) -> &mut Vec<EnumEntry> {
        &mut self.enumeration
    }
    fn unit_mut(&mut self) -> &mut Option<String> {
        &mut self.unit
    }
    fn drop_extras(&mut self) {
        self.limits = None;
    }
    fn length(&self) -> Option<&LenSource> {
        self.length.as_ref()
    }
    fn length_mut(&mut self) -> &mut Option<LenSource> {
        &mut self.length
    }
    fn cond(&self) -> Option<&Cond> {
        self.if_.as_ref()
    }
    fn cond_mut(&mut self) -> &mut Option<Cond> {
        &mut self.if_
    }
    fn expr(&self) -> Option<&Expr> {
        self.expr.as_ref()
    }
    fn expr_mut(&mut self) -> Option<&mut Option<Expr>> {
        Some(&mut self.expr)
    }
}

impl Member for Argument {
    fn name(&self) -> &str {
        &self.name
    }
    fn rename(&mut self, name: String) {
        self.name = name;
    }
    fn offset(&self) -> u32 {
        self.offset_bits
    }
    fn set_offset(&mut self, v: u32) {
        self.offset_bits = v;
    }
    fn ty(&self) -> DataType {
        self.ty
    }
    fn ty_mut(&mut self) -> &mut DataType {
        &mut self.ty
    }
    fn endianness(&self) -> Option<Endianness> {
        self.endianness
    }
    fn set_endianness(&mut self, v: Option<Endianness>) {
        self.endianness = v;
    }
    fn calibration_mut(&mut self) -> &mut Option<CalibrationRef> {
        &mut self.calibration
    }
    fn enumeration_mut(&mut self) -> &mut Vec<EnumEntry> {
        &mut self.enumeration
    }
    fn unit_mut(&mut self) -> &mut Option<String> {
        &mut self.unit
    }
    fn drop_extras(&mut self) {
        self.range = None;
    }
    fn length(&self) -> Option<&LenSource> {
        self.length.as_ref()
    }
    fn length_mut(&mut self) -> &mut Option<LenSource> {
        &mut self.length
    }
    fn cond(&self) -> Option<&Cond> {
        self.if_.as_ref()
    }
    fn cond_mut(&mut self) -> &mut Option<Cond> {
        &mut self.if_
    }
    fn expr(&self) -> Option<&Expr> {
        None
    }
    fn expr_mut(&mut self) -> Option<&mut Option<Expr>> {
        None
    }
}

/// Sequential, non-overlapping layout; little-endian only on whole-octet
/// aligned fields; unresolved calibration names rebound to an identity
/// polynomial; enums clamped into the field's integer domain.
fn sanitise_members<T: Member>(
    members: &mut [T],
    mission_endian: Endianness,
    cals: &[NamedCalibration],
) {
    let mut cursor = 0u32;
    let mut renames: Vec<(String, String)> = Vec::new();
    for (i, m) in members.iter_mut().enumerate() {
        m.drop_extras();
        renames.push((m.name().to_string(), format!("f{i}_{}", m.name())));
        m.rename(format!("f{i}_{}", m.name()));
        // A derived member carries no wire layout: no offset, no byte
        // order. Its type must be integer (FZ020); calibration, enum and
        // unit remain value-space attributes like any other member's.
        if m.expr().is_some() {
            m.set_endianness(None);
            if !matches!(m.ty(), DataType::Uint(_) | DataType::Int(_)) {
                *m.ty_mut() = DataType::Uint(16);
            }
        } else {
            let ty = m.ty();
            let octet_blob = ty.is_text() || matches!(ty, DataType::Bytes(_));
            if octet_blob {
                // Strings and byte blocks take no calibration, enum or
                // endianness and must start on an octet boundary (FZ017).
                *m.calibration_mut() = None;
                m.enumeration_mut().clear();
                m.set_endianness(None);
            }
            let bits = ty.bits();
            let mut endian = m.endianness().unwrap_or(mission_endian);
            // Endianness works per element for arrays.
            let ebits = ty.elem_dtype().bits();
            if ebits <= 8 || octet_blob {
                endian = Endianness::Big;
                m.set_endianness(None);
            } else if endian == Endianness::Little && ebits % 8 != 0 {
                // Little-endian requires whole octets; force big instead.
                endian = Endianness::Big;
                m.set_endianness(Some(Endianness::Big));
            }
            if endian == Endianness::Little || octet_blob || m.length().is_some() {
                cursor = cursor.div_ceil(8) * 8;
            }
            m.set_offset(cursor);
            cursor += bits;
        }
        match m.calibration_mut() {
            Some(r @ CalibrationRef::Named(_)) => {
                if let CalibrationRef::Named(n) = r {
                    if cals.iter().all(|c| &c.name != n) {
                        *r = CalibrationRef::Inline(Calibration::Poly {
                            coeffs: vec![0.0, 1.0],
                        });
                    }
                }
            }
            Some(CalibrationRef::Inline(c)) => fix_calibration(c),
            _ => {}
        }
        let ty = m.ty();
        fix_enum(m.enumeration_mut(), ty);
        // XTCE keeps a unit only as element text: blank is absent and outer
        // whitespace is trimmed on the way back.
        match m.unit_mut().as_deref().map(str::trim) {
            Some("") => *m.unit_mut() = None,
            Some(u) => *m.unit_mut() = Some(u.to_string()),
            None => {}
        }
    }
    // Length, condition and expression sources name an earlier member:
    // chase the renames.
    for m in members.iter_mut() {
        if let Some(LenSource::Member(n)) = m.length_mut() {
            if let Some((_, new)) = renames.iter().find(|(old, _)| old == n) {
                *n = new.clone();
            }
        }
        if let Some(c) = m.cond_mut() {
            if let Some((_, new)) = renames.iter().find(|(old, _)| old == &c.member) {
                c.member = new.clone();
            }
        }
        if let Some(Some(e)) = m.expr_mut() {
            e.members_mut(|n| {
                if let Some((_, new)) = renames.iter().find(|(old, _)| old == n) {
                    *n = new.clone();
                }
            });
        }
    }
}

/// Enum raw values must exist inside the field's integer domain; floats
/// and strings cannot hold enumerations.
fn fix_enum(entries: &mut Vec<EnumEntry>, ty: DataType) {
    let ty = ty.elem_dtype();
    if ty.is_float() {
        entries.clear();
        return;
    }
    let n = ty.bits();
    for e in entries.iter_mut() {
        e.raw = match ty {
            // The i64 store can only hold the low half of u64's domain; clamp.
            DataType::Uint(64) => e.raw.clamp(0, i64::MAX),
            DataType::Uint(_) => (e.raw as u64 & ((1u64 << n) - 1)) as i64,
            _ => {
                let m = 1i128 << n;
                (((e.raw as i128 % m) + m) % m - (m / 2)) as i64
            }
        };
    }
    let mut seen = BTreeSet::new();
    entries.retain(|e| seen.insert(e.raw));
}

/// Retarget `id` to the first unsigned-integer member, clamping the value;
/// drop it when no such member exists.
fn fix_id<'a>(
    mut id: IdMatch,
    members: impl Iterator<Item = (&'a String, DataType)>,
) -> Option<IdMatch> {
    let mut first: Option<(&'a String, u8)> = None;
    for (name, ty) in members {
        let DataType::Uint(n) = ty else { continue };
        if *name == id.field {
            first = Some((name, n));
            break;
        }
        if first.is_none() {
            first = Some((name, n));
        }
    }
    let (name, n) = first?;
    id.field = name.clone();
    id.value &= if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
    Some(id)
}

// ----- wire builders ---------------------------------------------------------

fn rng(seed: u64) -> impl FnMut() -> u64 {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    }
}

fn rand_raw(next: &mut impl FnMut() -> u64, ty: DataType) -> Raw {
    let v = next();
    match ty {
        DataType::Uint(n) => Raw::Uint(if n == 64 { v } else { v & ((1u64 << n) - 1) }),
        DataType::Int(n) => Raw::Int(((v << (64 - n)) as i64) >> (64 - n)),
        DataType::F32 => Raw::Float(((v >> 40) as f32 / 1024.0) as f64),
        DataType::F64 => Raw::Float((v >> 11) as f64 / 4096.0),
        _ => unreachable!("composites are decomposed by the caller"),
    }
}

/// Printable ASCII content for a `string[N]` field — never contains NUL,
/// which decoders treat as end-of-content.
fn rand_text(next: &mut impl FnMut() -> u64, octets: u16) -> Raw {
    const ABC: &[u8] = b"FLIGHTZEN0123456789-";
    let n = (next() % (octets as u64 + 1)) as usize;
    let s: String = (0..n)
        .map(|_| ABC[next() as usize % ABC.len()] as char)
        .collect();
    Raw::Text(s)
}

/// Writes random raw values into each member's position — the `id` member
/// always carries the expected value — and returns `(name, ty, raw)` per
/// decoded value (one entry per array element too). `drawn` mirrors the
/// decoder: the scalar raw each earlier member produced, whether it came
/// from the wire or from a derived expression — `length`, `if` and `expr`
/// sources all read through it.
/// Saturate an `i64` expression result into the member's integer type —
/// mirrors `decode::sat_raw`.
fn sat_raw(v: i64, ty: DataType) -> Raw {
    match ty {
        DataType::Uint(64) => Raw::Uint(v.max(0) as u64),
        DataType::Uint(n) => Raw::Uint(v.clamp(0, ((1u64 << n) - 1) as i64) as u64),
        DataType::Int(n) => {
            let half = 1i64 << (n - 1);
            Raw::Int(v.clamp(-half, half - 1))
        }
        _ => unreachable!("lint restricts expr members to integers"),
    }
}

fn fill_members<T: Member>(
    buf: &mut Vec<u8>,
    members: &[T],
    mission_endian: Endianness,
    id: &Option<IdMatch>,
    next: &mut impl FnMut() -> u64,
) -> Vec<(String, DataType, Raw)> {
    let max_end = members
        .iter()
        .filter(|m| m.expr().is_none())
        .map(|m| m.offset() + m.ty().bits())
        .max()
        .unwrap_or(0);
    let mut drawn = std::collections::BTreeMap::new();
    let mut out = Vec::new();
    for m in members.iter() {
        let ty = m.ty();
        let endian = m.endianness().unwrap_or(mission_endian);
        // A conditional member whose source fails is absent: an interior
        // member keeps its (untouched) span; the wire-last member's span
        // falls off the end of the image.
        if let Some(c) = m.cond() {
            if !drawn.get(&c.member).is_some_and(|&v| c.test(v)) {
                if m.expr().is_none() && m.offset() + ty.bits() == max_end {
                    buf.truncate(m.offset().div_ceil(8) as usize);
                }
                continue;
            }
        }
        // A derived member evaluates over earlier members' raws and emits
        // a value without touching the wire; failure means absent.
        if let Some(e) = m.expr() {
            if let Some(v) = e.eval(&mut |n| drawn.get(n).and_then(|&v| i64::try_from(v).ok())) {
                let r = sat_raw(v, ty);
                drawn.insert(m.name().to_string(), r.as_i128().unwrap());
                out.push((m.name().to_string(), ty, r));
            }
            continue;
        }
        // A `Member`-sourced variable member decodes the count its source
        // member carries — read back what was written and clamp like the
        // decoder does. `RestOfPacket` always sees the whole cap span here.
        let runtime = match m.length() {
            Some(LenSource::Member(name)) => {
                drawn.get(name).filter(|&&n| n >= 0).map(|&n| n as u64)
            }
            _ => None,
        };
        match ty {
            DataType::Array(elem, cap) => {
                let count = runtime.map_or(cap, |n| n.min(cap as u64) as u16);
                let et = elem.dtype();
                let ebits = et.bits() as u64;
                for i in 0..count {
                    let r = rand_raw(next, et);
                    bits::write(
                        buf,
                        m.offset() as u64 + i as u64 * ebits,
                        et,
                        endian,
                        r.clone(),
                    )
                    .unwrap();
                    out.push((format!("{}[{i}]", m.name()), et, r));
                }
            }
            DataType::Text(octets) => {
                let count = runtime.map_or(octets, |n| n.min(octets as u64) as u16);
                let r = rand_text(next, count);
                bits::write(
                    buf,
                    m.offset() as u64,
                    DataType::Text(count),
                    endian,
                    r.clone(),
                )
                .unwrap();
                out.push((m.name().to_string(), DataType::Text(count), r));
            }
            DataType::Bytes(octets) => {
                let count = runtime.map_or(octets, |n| n.min(octets as u64) as u16);
                let r = Raw::Bytes(format!(
                    "0x{}",
                    (0..count)
                        .map(|_| format!("{:02x}", (next() & 0xFF) as u8))
                        .collect::<String>()
                ));
                bits::write(
                    buf,
                    m.offset() as u64,
                    DataType::Bytes(count),
                    endian,
                    r.clone(),
                )
                .unwrap();
                out.push((m.name().to_string(), DataType::Bytes(count), r));
            }
            _ => {
                let mut r = rand_raw(next, ty);
                if let Some(id) = id {
                    if id.field == m.name() {
                        r = Raw::Uint(id.value);
                    }
                }
                bits::write(buf, m.offset() as u64, ty, endian, r.clone()).unwrap();
                if let Some(v) = r.as_i128() {
                    drawn.insert(m.name().to_string(), v);
                }
                out.push((m.name().to_string(), ty, r));
            }
        }
    }
    out
}

fn wrap_primary(
    is_telecommand: bool,
    has_secondary_header: bool,
    apid: u16,
    seq: u64,
    mut data: Vec<u8>,
) -> Vec<u8> {
    if data.is_empty() {
        data.push(0);
    }
    let h = PrimaryHeader {
        version: 0,
        is_telecommand,
        has_secondary_header,
        apid,
        seq_flags: 3,
        seq_count: (seq as u16) & 0x3FFF,
        data_length_field: (data.len() - 1) as u16,
    };
    let mut pkt = h.encode().to_vec();
    pkt.extend_from_slice(&data);
    pkt
}

/// Wire bytes for one telemetry packet: primary header, PUS secondary header
/// when declared, field data, trailing CRC-16-CCITT when declared.
fn wire_packet(d: &Dictionary, pk: &Packet, seed: u64) -> (Vec<u8>, Vec<(String, DataType, Raw)>) {
    let mut next = rng(seed);
    let mut data = Vec::new();
    if pk.secondary_header == SecondaryHeader::PusTmV2 {
        data.extend_from_slice(&[
            0x20,
            pk.service.unwrap_or(0),
            pk.subservice.unwrap_or(0),
            0,
            0,
            0,
            0,
        ]);
        data.resize(
            data.len() + d.mission.time_code.as_ref().map_or(0, TimeCode::len),
            0,
        );
    }
    let user_len = pk.length_bytes.unwrap_or_else(|| {
        pk.fields
            .iter()
            .map(|f| f.offset_bits + f.ty.bits())
            .max()
            .unwrap_or(0)
            .div_ceil(8)
    });
    let mut user = vec![0u8; user_len as usize];
    let raws = fill_members(
        &mut user,
        &pk.fields,
        d.mission.endianness,
        &pk.id,
        &mut next,
    );
    data.extend_from_slice(&user);
    if pk.crc {
        data.extend_from_slice(&[0, 0]);
    }
    let mut pkt = wrap_primary(
        false,
        pk.secondary_header != SecondaryHeader::None,
        pk.apid,
        seed,
        data,
    );
    if pk.crc {
        let n = pkt.len();
        let c = crc16_ccitt(&pkt[..n - 2]);
        pkt[n - 2..].copy_from_slice(&c.to_be_bytes());
    }
    (pkt, raws)
}

/// Wire bytes for one command: TC primary header, PUS TC secondary header
/// when declared, argument data.
fn wire_command(d: &Dictionary, c: &Command, seed: u64) -> (Vec<u8>, Vec<(String, DataType, Raw)>) {
    let mut next = rng(seed);
    let mut data = Vec::new();
    if c.secondary_header == SecondaryHeader::PusTcV2 {
        data.extend_from_slice(&[
            0x2F,
            c.service.unwrap_or(0),
            c.subservice.unwrap_or(0),
            0,
            1,
        ]);
    }
    let need = c
        .args
        .iter()
        .map(|a| a.offset_bits + a.ty.bits())
        .max()
        .unwrap_or(0)
        .div_ceil(8) as usize;
    let mut user = vec![0u8; need];
    let raws = fill_members(&mut user, &c.args, d.mission.endianness, &c.id, &mut next);
    data.extend_from_slice(&user);
    (
        wrap_primary(
            true,
            c.secondary_header != SecondaryHeader::None,
            c.apid,
            seed,
            data,
        ),
        raws,
    )
}

fn assert_raw_eq(got: Raw, want: Raw, ty: DataType, at: &str) -> Result<(), TestCaseError> {
    match (got, want) {
        (Raw::Float(a), Raw::Float(b)) if ty == DataType::F32 => {
            prop_assert_eq!((a as f32).to_bits(), (b as f32).to_bits(), "{}", at)
        }
        (Raw::Float(a), Raw::Float(b)) => prop_assert_eq!(a.to_bits(), b.to_bits(), "{}", at),
        (a, b) => prop_assert_eq!(a, b, "{}", at),
    }
    Ok(())
}

fn assert_eng_eq(a: Option<f64>, b: Option<f64>, at: &str) -> Result<(), TestCaseError> {
    match (a, b) {
        // Engineering values are compared numerically: -0.0 == 0.0 (the two
        // calibrations also diff equal), NaN never equals itself.
        (Some(e), Some(f)) => {
            prop_assert!(e == f || (e.is_nan() && f.is_nan()), "{at}: {e:?} != {f:?}")
        }
        (a, b) => prop_assert_eq!(a, b, "{}", at),
    }
    Ok(())
}

// ----- the harness -----------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Text, diff and decode agree on lint-clean dictionaries: the dictionary
    /// survives serialisation, diffs clean against itself, and every packet
    /// and command it encodes decodes to the encoded values.
    #[test]
    fn encode_decode_and_diff_agree(mut d in dictionary()) {
        sanitise(&mut d);
        prop_assume!(lint::error_count(&lint::lint(&d)) == 0);

        // Text surface.
        let text = dict::to_string(&d);
        let back = dict::from_str(&text).map_err(|e| TestCaseError::fail(format!("{e}\n{text}")))?;
        prop_assert_eq!(&back, &d);

        // Diff surface: identical, and identical through the text format.
        prop_assert!(diff::diff(&d, &d).changes.is_empty());
        prop_assert!(diff::diff(&d, &back).changes.is_empty());

        // Book surface: renders without panic, deterministically, and names
        // every definition.
        let book = flightzen_core::book::book(&d);
        prop_assert_eq!(&book, &flightzen_core::book::book(&d));
        for n in d
            .packets
            .iter()
            .map(|p| &p.name)
            .chain(d.commands.iter().map(|c| &c.name))
        {
            prop_assert!(book.contains(&format!("### `{n}`")), "book misses {n}");
        }

        // Decode surface: one decoder over a concatenated stream.
        let mut stream = Vec::new();
        let mut expected = Vec::new();
        for (i, pk) in d.packets.iter().enumerate() {
            let (wire, raws) = wire_packet(&d, pk, 0xBEEF + i as u64);
            let _ = explain(&wire, Some(&d), Mode::Packets); // must not panic
            stream.extend_from_slice(&wire);
            expected.push((pk.name.clone(), raws));
        }
        for (i, c) in d.commands.iter().enumerate() {
            let (wire, raws) = wire_command(&d, c, 0xCAFE + i as u64);
            stream.extend_from_slice(&wire);
            expected.push((c.name.clone(), raws));
        }
        let mut dec = Decoder::new(&d);
        let events = dec.decode_packets(&stream);
        prop_assert_eq!(events.len(), expected.len());
        for (e, (name, raws)) in events.iter().zip(&expected) {
            let Event::Packet(p) = e else {
                return Err(TestCaseError::fail(format!("{name}: not a packet event")));
            };
            prop_assert_eq!(p.definition.map(|x| x.name().to_string()), Some(name.clone()));
            prop_assert!(p.anomalies.is_empty(), "{}: {:?}", name, p.anomalies);
            prop_assert_eq!(p.values.len(), raws.len(), "{}", name);
            for (v, (fname, ty, r)) in p.values.iter().zip(raws) {
                assert_raw_eq(v.raw.clone(), r.clone(), *ty, &format!("{name}.{fname}"))?;
            }
        }

        // Every calibrated value carries the calibration's engineering value.
        for (i, pk) in d.packets.iter().enumerate() {
            let (wire, raws) = wire_packet(&d, pk, 0xBEEF + i as u64);
            let (sp, rest) = SpacePacket::parse(&wire).unwrap();
            prop_assert!(rest.is_empty());
            let out = Decoder::new(&d).decode_packet(&sp, i);
            for (v, (_, _, r)) in out.values.iter().zip(&raws) {
                // `raws` are per element; the calibration lives on the member.
                let f = pk.fields.iter().find(|f| f.name == v.name).unwrap();
                if let Some(cal) = f.calibration.as_ref().and_then(|c| d.resolve(c)) {
                    let e = cal.apply(r.as_f64());
                    match (v.eng, e) {
                        (Some(g), e) if e.is_nan() => prop_assert!(g.is_nan(), "{}.{}", pk.name, f.name),
                        (g, e) => prop_assert_eq!(g, Some(e), "{}.{}", pk.name, f.name),
                    }
                }
            }
        }
    }

    /// The `sim` surface: traffic the dictionary *generates* decodes back
    /// through it — every emitted packet identifies a definition with zero
    /// anomalies (per-APID sequence counters, onboard clock, declared
    /// lengths and CRCs all hold up).
    #[test]
    fn sim_output_decodes_cleanly(mut d in dictionary()) {
        sanitise(&mut d);
        prop_assume!(lint::error_count(&lint::lint(&d)) == 0);
        let mut sim = Sim::with_seed(&d, 0x515EED);
        let mut stream = Vec::new();
        let mut emitted = 0;
        for p in &d.packets {
            let w = sim
                .packet(p)
                .map_err(|e| TestCaseError::fail(format!("sim.packet {}: {e:?}", p.name)))?;
            stream.extend_from_slice(&w);
            emitted += 1;
        }
        for c in &d.commands {
            let w = sim
                .command(c)
                .map_err(|e| TestCaseError::fail(format!("sim.command {}: {e:?}", c.name)))?;
            stream.extend_from_slice(&w);
            emitted += 1;
        }
        let mut dec = Decoder::new(&d);
        let events = dec.decode_packets(&stream);
        prop_assert_eq!(events.len(), emitted, "events vs emitted");
        for e in &events {
            let Event::Packet(p) = e else {
                return Err(TestCaseError::fail(format!("stream anomaly: {e:?}")));
            };
            prop_assert!(
                p.definition.is_some(),
                "apid {:#05x} matched no definition",
                p.header.apid
            );
            prop_assert!(
                p.anomalies.is_empty(),
                "{}: {:?}",
                p.definition.map(|x| x.name().to_string()).unwrap_or_default(),
                p.anomalies
            );
        }
    }

    /// `gen --target xtce` output re-imports without semantic drift inside the
    /// documented XTCE boundary (no `tm_frame`/`spacecraft_id`/`length_bytes`/
    /// `crc`/`rate_hz`), and the imported dictionary decodes the same bytes
    /// to the same values.
    #[test]
    fn xtce_export_reimports_without_breaking(mut d in dictionary()) {
        sanitise(&mut d);
        prop_assume!(lint::error_count(&lint::lint(&d)) == 0);

        // Keys outside the XTCE 1.2 boundary are stripped before comparing;
        // they are documented as dropped (docs/claims.md).
        let mut x = d.clone();
        x.mission.frame = None;
        x.mission.spacecraft_id = None;
        for p in &mut x.packets {
            p.length_bytes = None;
            p.crc = false;
        }

        // Generated code is total: any lint-clean dictionary generates, and
        // every distinct unit on an eng-valued member yields exactly one
        // typedef / `float` subclass (mangle collisions only ever suffix).
        let h = gen_c::generate(&x);
        let py = gen_py::generate(&x);
        let mut units = BTreeSet::new();
        let mut seen = |unit: &Option<String>, cal: bool, en: bool, ty: DataType| {
            if unit.is_some() && (cal || !en) && !ty.is_text() {
                units.insert(unit.clone().unwrap());
            }
        };
        for p in &x.packets {
            for f in &p.fields {
                seen(&f.unit, f.calibration.is_some(), !f.enumeration.is_empty(), f.ty);
            }
        }
        for c in &x.commands {
            for a in &c.args {
                seen(&a.unit, a.calibration.is_some(), !a.enumeration.is_empty(), a.ty);
            }
        }
        prop_assert_eq!(
            h.matches("typedef struct { double v; }").count(),
            units.len(),
            "C unit typedefs"
        );
        prop_assert_eq!(py.matches("(float):").count(), units.len(), "py unit classes");

        // XTCE 1.2 and 1.3 exports both round-trip: the 1.3 document states
        // member-sourced tail sizes natively, the 1.2 one leans on ancillary
        // data — the same dictionary must come back from either.
        for text in [gen_xtce::generate(&x), gen_xtce::generate_v13(&x)] {
            let back = xtce::import(
                &text,
                xtce::XtceOptions {
                    time_code: x.mission.time_code.clone(),
                    endianness: Some(x.mission.endianness),
                    ..xtce::XtceOptions::default()
                },
            )
            .map_err(|e| TestCaseError::fail(format!("reimport: {e}\n{text}")))?;

            // No breaking change except under `mission`, which carries the
            // link-layer metadata XTCE cannot express.
            let rep = diff::diff(&x, &back.dictionary);
            for c in rep.changes.iter().filter(|c| c.class == Class::Breaking) {
                prop_assert_eq!(c.path.as_str(), "mission", "breaking drift: {}\n{}", c, text);
            }

            // Same bytes decode the same values through the re-imported dictionary.
            for (i, pk) in x.packets.iter().enumerate() {
                if back.dictionary.packets.iter().all(|q| q.name != pk.name) {
                    return Err(TestCaseError::fail(format!("{} lost on export\n{text}", pk.name)));
                }
                let (wire, raws) = wire_packet(&x, pk, 0xD00D + i as u64);
                let (sp, rest) = SpacePacket::parse(&wire).unwrap();
                prop_assert!(rest.is_empty());
                let a = Decoder::new(&x).decode_packet(&sp, 0);
                let b = Decoder::new(&back.dictionary).decode_packet(&sp, 0);
                prop_assert_eq!(b.definition.map(|x| x.name().to_string()), Some(pk.name.clone()));
                prop_assert_eq!(a.values.len(), b.values.len(), "{}", pk.name);
                for ((v, w), (fname, ty, r)) in a.values.iter().zip(&b.values).zip(&raws) {
                    assert_raw_eq(v.raw.clone(), w.raw.clone(), *ty, &format!("{}.{fname}", pk.name))?;
                    assert_eng_eq(v.eng, w.eng, &format!("{}.{fname}", pk.name))?;
                    assert_raw_eq(v.raw.clone(), r.clone(), *ty, &format!("{}.{fname}", pk.name))?;
                }
            }
        }
    }
}

/// RFC 0001 PR-3 merge gate: every record shape the harness carries must
/// survive XTCE 1.2 and 1.3 export → re-import — same dictionary semantics,
/// same bytes decoding to the same values. Shapes covered: a bare record
/// member, a fixed record array, a member-counted variable record array, a
/// nested record, an annotated leaf (unit + enum), and a leaf `if` gate.
#[test]
fn xtce_records_round_trip() {
    fn field(name: &str, offset: u32, ty: DataType, tref: Option<TypeRef>) -> Field {
        Field {
            name: name.into(),
            offset_bits: offset,
            ty,
            endianness: None,
            length: None,
            terminator: None,
            if_: None,
            expr: None,
            type_ref: tref,
            calibration: None,
            unit: None,
            limits: None,
            enumeration: Vec::new(),
            description: None,
        }
    }
    let tref = |n: &str, c: u16| {
        Some(TypeRef {
            name: n.into(),
            count: c,
        })
    };
    let d = Dictionary {
        imports: Vec::new(),
        mission: Mission {
            name: "Rec".into(),
            version: Version::new(0, 4, 0),
            endianness: Endianness::Big,
            time_code: None,
            spacecraft_id: None,
            frame: None,
            description: None,
        },
        calibrations: Vec::new(),
        types: vec![
            NamedType {
                size_bits: None,
                name: "Vec3".into(),
                fields: vec![
                    Field {
                        unit: Some("m".into()),
                        ..field("x", 0, DataType::F32, None)
                    },
                    Field {
                        unit: Some("m".into()),
                        ..field("y", 32, DataType::F32, None)
                    },
                    field("z", 64, DataType::F32, None),
                ],
                description: None,
            },
            NamedType {
                size_bits: None,
                name: "State".into(),
                fields: vec![
                    field("mode", 0, DataType::Uint(2), None),
                    Field {
                        if_: Some(Cond {
                            member: "mode".into(),
                            op: CmpOp::Le,
                            value: 3,
                        }),
                        ..field("pos", 2, DataType::Record, tref("Vec3", 1))
                    },
                ],
                description: None,
            },
        ],
        packets: vec![Packet {
            name: "nav".into(),
            apid: 0x30,
            secondary_header: SecondaryHeader::None,
            service: None,
            subservice: None,
            id: None,
            rate_hz: None,
            length_bytes: None,
            crc: false,
            description: None,
            fields: vec![
                field("state", 0, DataType::Record, tref("State", 1)),
                field("track_len", 104, DataType::Uint(8), None),
                Field {
                    length: Some(LenSource::Member("track_len".into())),
                    ..field("track", 112, DataType::Record, tref("Vec3", 8))
                },
            ],
        }],
        commands: vec![Command {
            name: "set_vec".into(),
            apid: 0x31,
            service: None,
            subservice: None,
            id: None,
            secondary_header: SecondaryHeader::None,
            description: None,
            args: vec![Argument {
                name: "target".into(),
                offset_bits: 0,
                ty: DataType::Record,
                endianness: None,
                length: None,
                terminator: None,
                if_: None,
                type_ref: tref("Vec3", 1),
                calibration: None,
                unit: None,
                range: None,
                enumeration: Vec::new(),
                default: None,
                description: None,
            }],
        }],
        signature: None,
    };

    // Lint-clean and text-stable before any surface runs.
    assert_eq!(
        lint::error_count(&lint::lint(&d)),
        0,
        "{:?}",
        lint::lint(&d)
    );
    let text = dict::to_string(&d);
    assert_eq!(&dict::from_str(&text).unwrap(), &d);

    // Wire truth: sim emits, the dictionary decodes — dotted leaf keys.
    let mut sim = Sim::with_seed(&d, 0xDEC0D);
    let wire = sim.packet(&d.packets[0]).unwrap();
    let (sp, rest) = SpacePacket::parse(&wire).unwrap();
    assert!(rest.is_empty());
    let out = Decoder::new(&d).decode_packet(&sp, 0);
    assert!(out.anomalies.is_empty(), "{:?}", out.anomalies);
    let names: Vec<&str> = out.values.iter().map(|v| v.name.as_ref()).collect();
    for want in [
        "state.mode",
        "state.pos.x",
        "state.pos.y",
        "state.pos.z",
        "track_len",
        "track[0].x",
    ] {
        assert!(names.contains(&want), "missing {want} in {names:?}");
    }

    for xtce_text in [gen_xtce::generate(&d), gen_xtce::generate_v13(&d)] {
        let back = xtce::import(
            &xtce_text,
            xtce::XtceOptions {
                endianness: Some(d.mission.endianness),
                ..xtce::XtceOptions::default()
            },
        )
        .unwrap_or_else(|e| panic!("reimport: {e}\n{xtce_text}"));
        // Same bytes decode the same values through the re-imported dict.
        let out2 = Decoder::new(&back.dictionary).decode_packet(&sp, 0);
        assert_eq!(out.values.len(), out2.values.len());
        for (a, b) in out.values.iter().zip(&out2.values) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.raw, b.raw, "{}", a.name);
        }
        // The record shapes themselves survive: both [[type]]s and the
        // record-typed members.
        let bd = &back.dictionary;
        assert!(bd.types.iter().any(|t| t.name == "Vec3"), "{bd:?}");
        assert!(bd.types.iter().any(|t| t.name == "State"), "{bd:?}");
        let pk = bd.packets.iter().find(|p| p.name == "nav").unwrap();
        assert!(pk.fields.iter().any(|f| f.ty == DataType::Record));
        let cmd = bd.commands.iter().find(|c| c.name == "set_vec").unwrap();
        assert!(cmd.args.iter().any(|a| a.ty == DataType::Record));
    }
}
