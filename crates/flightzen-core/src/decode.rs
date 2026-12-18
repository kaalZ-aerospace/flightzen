//! Decoding packets against a dictionary.
//!
//! The decoder turns raw space packets into parameter values and flags link
//! anomalies (`CRC_FAIL`, `SEQ_GAP`, `LEN_MISMATCH`, ...). It is a pure
//! function of the input bytes, the dictionary and the order packets arrive in:
//! no clocks, no I/O.

use crate::bits::{self, Raw};
use crate::crc::check_trailing;
use crate::model::*;
use crate::spp::{PrimaryHeader, PusTcHeader, PusTmHeader, SeqTracker, SpacePacket};
use crate::time::{self, OnboardTime};
use crate::tm::{PacketExtractor, TmFrame, VcEvent};
use alloc::vec::Vec;

/// A link or decode anomaly attached to a packet or frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anomaly {
    /// Packet error control or frame FECF mismatch.
    CrcFail { computed: u32, received: u32 },
    /// Sequence count discontinuity on this APID.
    SeqGap {
        expected: u16,
        received: u16,
        missing: u16,
    },
    /// Data field length differs from what the dictionary declares.
    LenMismatch { expected: usize, actual: usize },
    /// No packet definition matches this APID (and service/subservice).
    UnknownPacket,
    /// Secondary header flag disagrees with the dictionary, or it is too short.
    BadSecondaryHeader,
    /// A field lies (partly) beyond the end of the packet; it was skipped.
    FieldOutOfBounds { field: usize },
    /// A malformed or truncated packet in the input stream.
    Malformed,
    /// Transfer frame: virtual channel frame count jumped.
    VcFrameGap {
        vcid: u8,
        expected: u64,
        received: u64,
    },
    /// TM frame: octets dropped while resynchronising.
    VcDiscarded { vcid: u8, octets: usize },
    /// A `terminator`-ended member reached its cap (or the packet end)
    /// without meeting the terminator octet.
    TerminatorMissing { field: usize },
    /// A `length = "packet"` member's remaining bits did not fill a
    /// whole element — the tail bits were dropped, not silently.
    PartialTail { field: usize },
}

impl Anomaly {
    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::CrcFail { .. } => "CRC_FAIL",
            Self::SeqGap { .. } => "SEQ_GAP",
            Self::LenMismatch { .. } => "LEN_MISMATCH",
            Self::UnknownPacket => "UNKNOWN_PACKET",
            Self::BadSecondaryHeader => "BAD_SECONDARY_HEADER",
            Self::FieldOutOfBounds { .. } => "FIELD_OUT_OF_BOUNDS",
            Self::Malformed => "MALFORMED",
            Self::VcFrameGap { .. } => "VC_FRAME_GAP",
            Self::VcDiscarded { .. } => "VC_DISCARDED",
            Self::TerminatorMissing { .. } => "TERMINATOR_MISSING",
            Self::PartialTail { .. } => "PARTIAL_TAIL",
        }
    }
}

/// Decoded PUS secondary header summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PusInfo {
    pub service: u8,
    pub subservice: u8,
    /// Message type counter (TM) or source id (TC).
    pub counter_or_source: u16,
}

/// One decoded parameter or argument — one per array element too
/// (`index` set, name shared). Record leaves carry their dotted/indexed
/// key verbatim (`pos.x`, `history[2].z`) with `index` unset.
#[derive(Debug, Clone, PartialEq)]
pub struct Value<'d> {
    pub name: alloc::borrow::Cow<'d, str>,
    /// Element index when the field is a fixed array.
    pub index: Option<u16>,
    pub raw: Raw,
    /// Engineering value after calibration (`None` for pure enums without
    /// calibration, where `state` carries the meaning, and for text).
    pub eng: Option<f64>,
    pub unit: Option<&'d str>,
    /// Enumeration label, if the raw value has one.
    pub state: Option<&'d str>,
    pub limit: Option<LimitState>,
}

/// What a packet was matched to in the dictionary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Definition<'d> {
    Telemetry(&'d Packet),
    Command(&'d Command),
}

impl Definition<'_> {
    pub fn name(&self) -> &str {
        match self {
            Self::Telemetry(p) => &p.name,
            Self::Command(c) => &c.name,
        }
    }
}

/// A decoded packet.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedPacket<'d> {
    /// Octet offset of the packet in the input (packet streams) or the index
    /// of the frame it completed in (frame streams).
    pub position: usize,
    pub header: PrimaryHeader,
    pub definition: Option<Definition<'d>>,
    pub pus: Option<PusInfo>,
    pub onboard_time: Option<OnboardTime>,
    pub values: Vec<Value<'d>>,
    pub anomalies: Vec<Anomaly>,
    pub length: usize,
}

/// An item produced while decoding a stream.
#[derive(Debug, Clone, PartialEq)]
pub enum Event<'d> {
    Packet(DecodedPacket<'d>),
    /// An anomaly not attached to a packet (malformed stream, frame errors).
    Anomaly {
        position: usize,
        anomaly: Anomaly,
    },
}

/// Stateful decoder (tracks sequence counts across packets).
#[derive(Debug, Clone)]
pub struct Decoder<'d> {
    dict: &'d Dictionary,
    seq: SeqTracker,
    /// Emit idle packets (APID 0x7FF) as events.
    pub keep_idle: bool,
}

/// Picks the definition for an APID: an `id` match or an exact PUS
/// service/subservice match wins over a definition that declares neither.
/// `id` is `Some(matched)` for definitions that declare one.
fn select<'d, T>(
    items: impl Iterator<Item = (&'d T, u16, Option<u8>, Option<u8>, Option<bool>)>,
    apid: u16,
    pus: Option<PusInfo>,
) -> Option<&'d T> {
    let mut fallback = None;
    for (item, a, s, ss, id) in items {
        if a != apid || id == Some(false) {
            continue;
        }
        if id == Some(true) && s.is_none() && ss.is_none() {
            return Some(item);
        }
        match (s, ss, pus) {
            (None, None, _) => fallback = fallback.or(Some(item)),
            (s, ss, Some(info))
                if s.is_none_or(|s| s == info.service)
                    && ss.is_none_or(|ss| ss == info.subservice) =>
            {
                return Some(item)
            }
            _ => {}
        }
    }
    fallback
}

/// Whether the packet data carries `id.value` in the named field, placed
/// after the definition's secondary header.
fn id_matches(
    dict: &Dictionary,
    data: &[u8],
    sh: SecondaryHeader,
    id: &IdMatch,
    place: Option<(u32, DataType, Option<Endianness>)>,
) -> bool {
    let Some((offset_bits, ty, endianness)) = place else {
        return false;
    };
    let base = sh.len(dict.mission.time_code.as_ref()) as u64 * 8;
    let endian = endianness.unwrap_or(dict.mission.endianness);
    matches!(
        bits::read(data, base + offset_bits as u64, ty, endian),
        Ok(Raw::Uint(v)) if v == id.value
    )
}

fn find_packet<'d>(
    dict: &'d Dictionary,
    apid: u16,
    pus: Option<PusInfo>,
    data: &[u8],
) -> Option<&'d Packet> {
    let it = dict.packets.iter().map(|p| {
        let id = p.id.as_ref().map(|id| {
            let place = resolve_leaf(dict, &p.fields, &id.field);
            id_matches(dict, data, p.secondary_header, id, place)
        });
        (p, p.apid, p.service, p.subservice, id)
    });
    select(it, apid, pus)
}

fn find_command<'d>(
    dict: &'d Dictionary,
    apid: u16,
    pus: Option<PusInfo>,
    data: &[u8],
) -> Option<&'d Command> {
    let it = dict.commands.iter().map(|c| {
        let id = c.id.as_ref().map(|id| {
            let place = resolve_leaf(dict, &c.args, &id.field);
            id_matches(dict, data, c.secondary_header, id, place)
        });
        (c, c.apid, c.service, c.subservice, id)
    });
    select(it, apid, pus)
}

/// A decoded-key path — `pos.x`, `history[2].z`, `pos.inner.a` — resolved
/// against a member list and `dict.types` for `id` matching.
fn resolve_leaf<M: MemberLayout>(
    dict: &Dictionary,
    members: &[M],
    path: &str,
) -> Option<(u32, DataType, Option<Endianness>)> {
    dict.resolve_path(members, path)
        .map(|p| (p.offset_bits, p.ty, p.endianness))
}

/// One wire value with calibration, enum and limits applied.
#[allow(clippy::too_many_arguments)]
fn one_value<'d>(
    dict: &'d Dictionary,
    name: alloc::borrow::Cow<'d, str>,
    index: Option<u16>,
    raw: Raw,
    calibration: &'d Option<CalibrationRef>,
    unit: &'d Option<String>,
    enumeration: &'d [EnumEntry],
    limits: Option<&Limits>,
) -> Value<'d> {
    let state = raw.as_i128().and_then(|r| {
        enumeration
            .iter()
            .find(|e| e.raw as i128 == r)
            .map(|e| e.label.as_str())
    });
    let eng = match calibration.as_ref().and_then(|c| dict.resolve(c)) {
        _ if matches!(raw, Raw::Text(_) | Raw::Bytes(_)) => None,
        Some(c) => Some(c.apply(raw.as_f64())),
        None if enumeration.is_empty() => Some(raw.as_f64()),
        None => None,
    };
    let limit = match (limits, eng) {
        (Some(l), Some(e)) => Some(l.check(e)),
        _ => None,
    };
    Value {
        name,
        index,
        raw,
        eng,
        unit: unit.as_deref(),
        state,
        limit,
    }
}

/// Whether a member's `if` condition holds over the values decoded so far.
/// A source that was never decoded (out of bounds) reads as absent.
fn cond_met(cond: &Cond, values: &[Value<'_>]) -> bool {
    values
        .iter()
        .find(|v| v.name == cond.member.as_str() && v.index.is_none())
        .and_then(|v| v.raw.as_i128())
        .is_some_and(|v| cond.test(v))
}

/// Runtime octet/element count for a capped variable member — the count
/// is in the member's sequence units (`unit_bits`: an array's element
/// width, 8 for strings/bytes). Returns the count plus, for
/// `RestOfPacket`, whether the remaining bits did not fill a whole unit
/// (`PARTIAL_TAIL`).
fn var_count(
    source: &LenSource,
    values: &[Value<'_>],
    buf: &[u8],
    offset_bits: u32,
    cap: u16,
    unit_bits: u64,
) -> (u16, bool) {
    let room_bits = (buf.len() as u64 * 8).saturating_sub(offset_bits as u64);
    let room = room_bits / unit_bits;
    let (wanted, partial) = match source {
        LenSource::RestOfPacket => (room, !room_bits.is_multiple_of(unit_bits)),
        LenSource::Member(name) => (
            values
                .iter()
                .find(|v| v.name == name.as_str() && v.index.is_none())
                .and_then(|v| v.raw.as_i128())
                .filter(|&n| n >= 0)
                .map_or(0, |n| n as u64),
            false,
        ),
    };
    (wanted.min(cap as u64).min(room) as u16, partial)
}

/// Wire span in octets for a `terminator`-ended member: up to the first
/// terminator octet inclusive, bounded by the cap and by what the buffer
/// actually holds. `false` when the cap (or the packet end) arrived first.
fn term_octets(buf: &[u8], offset_bits: u32, cap: u16, term: u8) -> (u16, bool) {
    let start = (offset_bits / 8) as usize;
    let avail = (cap as usize).min(buf.len().saturating_sub(start));
    match buf
        .get(start..start + avail)
        .unwrap_or(&[])
        .iter()
        .position(|&b| b == term)
    {
        Some(i) => (i as u16 + 1, true),
        None => (avail as u16, false),
    }
}

/// Saturates an `i64` into a member type's raw domain — the derived-member
/// result representation.
fn sat_raw(v: i64, ty: DataType) -> Raw {
    match ty {
        // `max_unsigned` exceeds i64 for 64-bit members; i64 inputs never
        // reach it, so only the zero bound can bite there.
        DataType::Uint(64) => Raw::Uint(v.max(0) as u64),
        DataType::Uint(n) => Raw::Uint(v.clamp(0, max_unsigned(n) as i64) as u64),
        DataType::Int(n) => {
            let half = 1i64 << (n - 1);
            Raw::Int(v.clamp(-half, half - 1))
        }
        _ => unreachable!("lint restricts expr members to integers"),
    }
}

/// Reads one field/argument: one [`Value`] per element for array fields,
/// one per leaf for records (`outer.inner` / `outer[i].inner` keys),
/// otherwise a single value. `None` when the member lies (partly) beyond
/// the buffer; `Some(empty)` is a legitimately empty variable member.
#[allow(clippy::too_many_arguments)]
fn read_values<'d>(
    dict: &'d Dictionary,
    buf: &[u8],
    name: alloc::borrow::Cow<'d, str>,
    offset_bits: u32,
    ty: DataType,
    type_ref: Option<&'d TypeRef>,
    length: Option<&LenSource>,
    terminator: Option<u8>,
    field_index: usize,
    anomalies: &mut Vec<Anomaly>,
    values: &[Value<'_>],
    endianness: Option<Endianness>,
    calibration: &'d Option<CalibrationRef>,
    unit: &'d Option<String>,
    enumeration: &'d [EnumEntry],
    limits: Option<&Limits>,
) -> Option<Vec<Value<'d>>> {
    let endian = endianness.unwrap_or(dict.mission.endianness);
    if let DataType::Record = ty {
        let tref = type_ref?;
        let nt = dict.named_type(&tref.name)?;
        let span = dict.type_span(&tref.name)?;
        let (count, partial) = length.map_or((tref.count, false), |l| {
            var_count(l, values, buf, offset_bits, tref.count, span)
        });
        if partial {
            anomalies.push(Anomaly::PartialTail { field: field_index });
        }
        let mut out: Vec<Value<'d>> = Vec::new();
        for i in 0..count {
            let base = offset_bits as u64 + i as u64 * span;
            // `pos.x` for a single record, `history[2].z` for elements of
            // a record array — the same key shape arrays get.
            let inst = if tref.count > 1 || length.is_some() {
                alloc::format!("{name}[{i}]")
            } else {
                alloc::string::String::from(name.as_ref())
            };
            for leaf in &nt.fields {
                // A leaf `if` reads sibling leaves of this record
                // instance (`if = "flag == 1"` looks up `pos.flag`,
                // falling back to a plain member name).
                if let Some(c) = &leaf.if_ {
                    let key = alloc::format!("{inst}.{}", c.member);
                    let met = out
                        .iter()
                        .find(|v| v.name.as_ref() == key.as_str() && v.index.is_none())
                        .or_else(|| {
                            values
                                .iter()
                                .find(|v| v.name.as_ref() == c.member.as_str() && v.index.is_none())
                        })
                        .and_then(|v| v.raw.as_i128())
                        .is_some_and(|v| c.test(v));
                    if !met {
                        continue;
                    }
                }
                let key = alloc::format!("{inst}.{}", leaf.name);
                let vs = read_values(
                    dict,
                    buf,
                    key.into(),
                    (base + leaf.offset_bits as u64) as u32,
                    leaf.ty,
                    leaf.type_ref.as_ref(),
                    leaf.length.as_ref(),
                    leaf.terminator,
                    field_index,
                    anomalies,
                    values,
                    leaf.endianness,
                    &leaf.calibration,
                    &leaf.unit,
                    &leaf.enumeration,
                    leaf.limits.as_ref(),
                )?;
                out.extend(vs);
            }
        }
        return Some(out);
    }
    if let DataType::Array(elem, cap) = ty {
        let ebits = elem.dtype().bits() as u64;
        let (count, partial) = length.map_or((cap, false), |l| {
            var_count(l, values, buf, offset_bits, cap, ebits)
        });
        if partial {
            anomalies.push(Anomaly::PartialTail { field: field_index });
        }
        let mut out = Vec::new();
        for i in 0..count {
            let raw = bits::read(
                buf,
                offset_bits as u64 + i as u64 * ebits,
                elem.dtype(),
                endian,
            )
            .ok()?;
            out.push(one_value(
                dict,
                name.clone(),
                Some(i),
                raw,
                calibration,
                unit,
                enumeration,
                limits,
            ));
        }
        return Some(out);
    }
    let ty = match (ty, length, terminator) {
        (DataType::Text(cap), Some(l), _) => {
            DataType::Text(var_count(l, values, buf, offset_bits, cap, 8).0)
        }
        (DataType::Bytes(cap), Some(l), _) => {
            DataType::Bytes(var_count(l, values, buf, offset_bits, cap, 8).0)
        }
        (DataType::Text(cap), None, Some(t)) | (DataType::Bytes(cap), None, Some(t)) => {
            let (span, found) = term_octets(buf, offset_bits, cap, t);
            if !found {
                anomalies.push(Anomaly::TerminatorMissing { field: field_index });
            }
            // The terminator octet is wire framing, not value: the member's
            // payload stops one octet before the end of its span.
            let payload = span - found as u16;
            match ty {
                DataType::Text(_) => DataType::Text(payload),
                _ => DataType::Bytes(payload),
            }
        }
        _ => ty,
    };
    bits::read(buf, offset_bits as u64, ty, endian)
        .ok()
        .map(|raw| {
            alloc::vec![one_value(
                dict,
                name,
                None,
                raw,
                calibration,
                unit,
                enumeration,
                limits,
            )]
        })
}

use alloc::string::String;

impl<'d> Decoder<'d> {
    pub fn new(dict: &'d Dictionary) -> Self {
        Self {
            dict,
            seq: SeqTracker::new(),
            keep_idle: false,
        }
    }

    pub fn dictionary(&self) -> &'d Dictionary {
        self.dict
    }

    /// Decodes one already-delimited space packet.
    pub fn decode_packet(&mut self, p: &SpacePacket<'_>, position: usize) -> DecodedPacket<'d> {
        let dict = self.dict;
        let h = p.header;
        let mut anomalies = Vec::new();
        if let Some(g) = self.seq.observe(&h) {
            anomalies.push(Anomaly::SeqGap {
                expected: g.expected,
                received: g.received,
                missing: g.missing,
            });
        }
        let time_code = dict.mission.time_code.as_ref();
        let mut out = DecodedPacket {
            position,
            header: h,
            definition: None,
            pus: None,
            onboard_time: None,
            values: Vec::new(),
            anomalies: Vec::new(),
            length: p.raw.len(),
        };

        // Peek PUS header for packet identification (service/subservice).
        let sec_kind = if h.is_telecommand {
            SecondaryHeader::PusTcV2
        } else {
            SecondaryHeader::PusTmV2
        };
        let wants_pus = |sh: SecondaryHeader| sh == sec_kind && h.has_secondary_header;
        let peek_pus = if h.has_secondary_header {
            if h.is_telecommand {
                PusTcHeader::parse(p.data).map(|t| PusInfo {
                    service: t.service,
                    subservice: t.subservice,
                    counter_or_source: t.source_id,
                })
            } else {
                PusTmHeader::parse(p.data, time_code.map_or(0, TimeCode::len)).map(|t| PusInfo {
                    service: t.service,
                    subservice: t.subservice,
                    counter_or_source: t.message_type_counter,
                })
            }
        } else {
            None
        };

        let (sh, crc, length_bytes, def) = if h.is_telecommand {
            match find_command(dict, h.apid, peek_pus, p.data) {
                Some(c) => (
                    c.secondary_header,
                    false,
                    None,
                    Some(Definition::Command(c)),
                ),
                None => (SecondaryHeader::None, false, None, None),
            }
        } else {
            match find_packet(dict, h.apid, peek_pus, p.data) {
                Some(pk) => (
                    pk.secondary_header,
                    pk.crc,
                    pk.length_bytes,
                    Some(Definition::Telemetry(pk)),
                ),
                None => (SecondaryHeader::None, false, None, None),
            }
        };
        out.definition = def;
        if def.is_none() {
            if !h.is_idle() {
                anomalies.push(Anomaly::UnknownPacket);
            }
            out.pus = peek_pus;
            out.anomalies = anomalies;
            return out;
        }

        // Secondary header.
        let sh_len = sh.len(time_code);
        if (sh != SecondaryHeader::None) != h.has_secondary_header || p.data.len() < sh_len {
            anomalies.push(Anomaly::BadSecondaryHeader);
        }
        if wants_pus(sh) {
            out.pus = peek_pus;
            if sh == SecondaryHeader::PusTmV2 {
                if let (Some(tc), Some(t)) = (
                    time_code,
                    PusTmHeader::parse(p.data, time_code.map_or(0, TimeCode::len)),
                ) {
                    out.onboard_time = time::decode(tc, t.time);
                }
            }
        }

        // Packet error control.
        let mut user_end = p.data.len();
        if crc {
            if let Some((computed, received)) = check_trailing(p.raw) {
                if computed != received {
                    anomalies.push(Anomaly::CrcFail {
                        computed: computed as u32,
                        received: received as u32,
                    });
                }
            }
            user_end = user_end.saturating_sub(2);
        }
        let user = p.data.get(sh_len.min(user_end)..user_end).unwrap_or(&[]);

        if let Some(expected) = length_bytes {
            if user.len() != expected as usize {
                anomalies.push(Anomaly::LenMismatch {
                    expected: sh_len + expected as usize + if crc { 2 } else { 0 },
                    actual: p.data.len(),
                });
            }
        }

        match def {
            Some(Definition::Telemetry(pk)) => {
                for (i, f) in pk.fields.iter().enumerate() {
                    // An absent conditional member decodes no values; its
                    // wire span, when the packet includes it, is ignored.
                    if f.if_.as_ref().is_some_and(|c| !cond_met(c, &out.values)) {
                        continue;
                    }
                    // A derived member computes from the values decoded so
                    // far; an absent operand or a zero divisor leaves it
                    // absent too.
                    if let Some(e) = &f.expr {
                        let v = e.eval(&mut |n| {
                            out.values
                                .iter()
                                .find(|v| v.name == n && v.index.is_none())
                                .and_then(|v| v.raw.as_i128())
                                .and_then(|v| i64::try_from(v).ok())
                        });
                        if let Some(v) = v {
                            out.values.push(one_value(
                                dict,
                                f.name.as_str().into(),
                                None,
                                sat_raw(v, f.ty),
                                &f.calibration,
                                &f.unit,
                                &f.enumeration,
                                f.limits.as_ref(),
                            ));
                        }
                        continue;
                    }
                    let vs = read_values(
                        dict,
                        user,
                        f.name.as_str().into(),
                        f.offset_bits,
                        f.ty,
                        f.type_ref.as_ref(),
                        f.length.as_ref(),
                        f.terminator,
                        i,
                        &mut anomalies,
                        &out.values,
                        f.endianness,
                        &f.calibration,
                        &f.unit,
                        &f.enumeration,
                        f.limits.as_ref(),
                    );
                    match vs {
                        Some(vs) => out.values.extend(vs),
                        None => anomalies.push(Anomaly::FieldOutOfBounds { field: i }),
                    }
                }
            }
            Some(Definition::Command(c)) => {
                for (i, a) in c.args.iter().enumerate() {
                    if a.if_.as_ref().is_some_and(|c| !cond_met(c, &out.values)) {
                        continue;
                    }
                    let vs = read_values(
                        dict,
                        user,
                        a.name.as_str().into(),
                        a.offset_bits,
                        a.ty,
                        a.type_ref.as_ref(),
                        a.length.as_ref(),
                        a.terminator,
                        i,
                        &mut anomalies,
                        &out.values,
                        a.endianness,
                        &a.calibration,
                        &a.unit,
                        &a.enumeration,
                        None,
                    );
                    match vs {
                        Some(vs) => out.values.extend(vs),
                        None => anomalies.push(Anomaly::FieldOutOfBounds { field: i }),
                    }
                }
            }
            None => {}
        }
        // Without a declared length, fields running off the end already
        // produced FIELD_OUT_OF_BOUNDS; also flag the packet as too short.
        if length_bytes.is_none() {
            // A variable or conditional member that is last on the wire may
            // legitimately carry nothing — the packet may end at its offset.
            let min_bits = |max_end: u64, off: u32, span: u64, shrinkable: bool| {
                let end = off as u64 + span;
                if shrinkable && end == max_end {
                    off as u64
                } else {
                    end
                }
            };
            let need_bits = match def {
                Some(Definition::Telemetry(pk)) => {
                    let span = |f: &Field| dict.member_bits(f.ty, f.type_ref.as_ref());
                    let max = pk
                        .fields
                        .iter()
                        .filter(|f| f.expr.is_none())
                        .map(|f| f.offset_bits as u64 + span(f))
                        .max()
                        .unwrap_or(0);
                    pk.fields
                        .iter()
                        .filter(|f| f.expr.is_none())
                        .map(|f| {
                            min_bits(
                                max,
                                f.offset_bits,
                                span(f),
                                f.length.is_some() || f.if_.is_some() || f.terminator.is_some(),
                            )
                        })
                        .max()
                }
                Some(Definition::Command(c)) => {
                    let span = |a: &Argument| dict.member_bits(a.ty, a.type_ref.as_ref());
                    let max = c
                        .args
                        .iter()
                        .map(|a| a.offset_bits as u64 + span(a))
                        .max()
                        .unwrap_or(0);
                    c.args
                        .iter()
                        .map(|a| {
                            min_bits(
                                max,
                                a.offset_bits,
                                span(a),
                                a.length.is_some() || a.if_.is_some() || a.terminator.is_some(),
                            )
                        })
                        .max()
                }
                None => None,
            }
            .unwrap_or(0);
            let need = need_bits.div_ceil(8) as usize;
            if user.len() < need {
                anomalies.push(Anomaly::LenMismatch {
                    expected: sh_len + need + if crc { 2 } else { 0 },
                    actual: p.data.len(),
                });
            }
        }
        out.anomalies = anomalies;
        out
    }

    /// Decodes a buffer of back-to-back space packets.
    pub fn decode_packets(&mut self, buf: &[u8]) -> Vec<Event<'d>> {
        let mut events = Vec::new();
        for (pos, r) in crate::spp::PacketIter::new(buf) {
            match r {
                Ok(p) => {
                    if p.header.is_idle() && !self.keep_idle {
                        continue;
                    }
                    events.push(Event::Packet(self.decode_packet(&p, pos)));
                }
                Err(_) => events.push(Event::Anomaly {
                    position: pos,
                    anomaly: Anomaly::Malformed,
                }),
            }
        }
        events
    }

    /// Decodes a buffer of fixed-length transfer frames (optionally
    /// ASM-prefixed), extracting packets per virtual channel. Frames failing
    /// FECF are reported and not used for extraction.
    pub fn decode_frames(&mut self, buf: &[u8], cfg: &FrameConfig) -> Vec<Event<'d>> {
        let mut events = Vec::new();
        let mut ex = PacketExtractor::new();
        let mut vc = Vec::new();
        let mut pos = 0usize;
        let mut index = 0usize;
        while pos < buf.len() {
            let mut at = pos;
            if cfg.asm() {
                match crate::tm::find_asm(buf, pos) {
                    Some(a) => {
                        if a != pos {
                            events.push(Event::Anomaly {
                                position: index,
                                anomaly: Anomaly::Malformed,
                            });
                        }
                        at = a + 4;
                    }
                    None => {
                        events.push(Event::Anomaly {
                            position: index,
                            anomaly: Anomaly::Malformed,
                        });
                        break;
                    }
                }
            }
            let parsed = match cfg {
                FrameConfig::Tm(c) => TmFrame::parse(&buf[at..], c)
                    .map(|f| {
                        (
                            f.view(),
                            f.fecf.map(|(a, b)| (a as u32, b as u32)),
                            c.length as usize,
                        )
                    })
                    .ok(),
                FrameConfig::Aos(c) => crate::aos::AosFrame::parse(&buf[at..], c)
                    .map(|f| {
                        (
                            f.view(),
                            f.fecf.map(|(a, b)| (a as u32, b as u32)),
                            c.length as usize,
                        )
                    })
                    .ok(),
                FrameConfig::Tc(c) => crate::tc::TcFrame::parse(&buf[at..], c)
                    .map(|(f, used)| (f.view(), f.fecf.map(|(c, r)| (c as u32, r as u32)), used))
                    .ok(),
                FrameConfig::Uslp(c) => crate::uslp::UslpFrame::parse(&buf[at..], c)
                    .map(|(f, used)| (f.view(), f.fecf, used))
                    .ok(),
            };
            let (view, fecf, consumed) = match parsed {
                Some(p) => p,
                None => {
                    events.push(Event::Anomaly {
                        position: index,
                        anomaly: Anomaly::Malformed,
                    });
                    break;
                }
            };
            if let Some((computed, received)) = fecf.filter(|(c, r)| c != r) {
                events.push(Event::Anomaly {
                    position: index,
                    anomaly: Anomaly::CrcFail { computed, received },
                });
            } else {
                ex.push(&view, &mut vc);
                for e in vc.drain(..) {
                    match e {
                        VcEvent::Packet(bytes) => {
                            if let Ok((p, _)) = SpacePacket::parse(&bytes) {
                                if p.header.is_idle() && !self.keep_idle {
                                    continue;
                                }
                                events.push(Event::Packet(self.decode_packet(&p, index)));
                            }
                        }
                        VcEvent::FrameGap {
                            vcid,
                            expected,
                            received,
                        } => events.push(Event::Anomaly {
                            position: index,
                            anomaly: Anomaly::VcFrameGap {
                                vcid,
                                expected,
                                received,
                            },
                        }),
                        VcEvent::Discarded { vcid, octets } => events.push(Event::Anomaly {
                            position: index,
                            anomaly: Anomaly::VcDiscarded { vcid, octets },
                        }),
                    }
                }
            }
            index += 1;
            pos = at + consumed;
        }
        events
    }
}
