//! Simulated traffic: valid synthetic packets generated from a dictionary.
//!
//! `flightzen sim` produces capture files when no hardware exists. Every
//! emitted packet or telecommand is shaped exactly like the real thing —
//! primary header, PUS-C secondary header with a running onboard clock,
//! the declared application-data length, the packet error control — with
//! values drawn deterministically from a seed:
//!
//! * an `id` member always carries its match value, so the packet
//!   identifies back to its own definition,
//! * an enumeration picks one of the declared states,
//! * a field with limits or an argument with `range` is re-sampled until
//!   the *engineering* value lands inside the band (typical traffic is
//!   nominal), falling back to a plain draw after sixteen tries,
//! * a command argument with `default` and no calibration uses it,
//! * everything else draws uniformly from the type's domain — a
//!   believable spread for floats, the full width for integers.
//!
//! Same seed, same stream on every platform. Output decodes through
//! [`crate::decode`] anomaly-free — that is also the harness test.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::bits::{self, Raw};
use crate::crc::crc16_ccitt;
use crate::model::{
    AosFrameConfig, Argument, Calibration, CalibrationRef, CmpOp, Command, Cond, DataType,
    Dictionary, EnumEntry, Field, FrameConfig, LenSource, Packet, SecondaryHeader, TcFrameConfig,
    TmFrameConfig, TypeRef, UslpFrameConfig,
};
use crate::spp::PrimaryHeader;
use crate::time;
use crate::tm::{self, FrameHeader, FHP_NO_PACKET_START, FRAME_HEADER_LEN};

/// SplitMix64 — a small portable generator. Same seed, same stream on any
/// machine: the determinism promise covers `sim` too.
#[derive(Debug, Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n`, rejection-sampling the ragged top of the range.
    fn below(&mut self, n: u64) -> u64 {
        let top = u64::MAX - (u64::MAX % n);
        loop {
            let v = self.next();
            if v < top {
                return v % n;
            }
        }
    }

    /// Uniform f64 in `[lo, hi)` from the top 53 bits.
    fn between(&mut self, lo: f64, hi: f64) -> f64 {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        lo + u * (hi - lo)
    }
}

/// `v` masked into `ty`'s integer domain (sign-extended for `i*`).
/// `ty` is always scalar — callers decompose arrays element by element.
fn masked_int(v: u64, ty: DataType) -> Raw {
    match ty {
        DataType::Uint(n) => Raw::Uint(if n == 64 { v } else { v & ((1u64 << n) - 1) }),
        DataType::Int(n) => Raw::Int(((v << (64 - n)) as i64) >> (64 - n)),
        // Enumerations and `id` never target float fields (FZ010).
        _ => Raw::Uint(v),
    }
}

/// A real-valued target (an inverted engineering value) rounded and
/// clamped into `ty`'s domain. Rounding goes through `i128` — `no_std`
/// has no `f64::round` (and libm is off-limits anyway).
fn masked_float(v: f64, ty: DataType) -> Raw {
    match ty {
        DataType::Uint(n) => {
            let hi = if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
            let r = if v >= 0.0 { (v + 0.5) as i128 } else { 0 };
            Raw::Uint(r.min(hi as i128) as u64)
        }
        DataType::Int(n) => {
            let (lo, hi) = if n == 64 {
                (i64::MIN as i128, i64::MAX as i128)
            } else {
                (-(1i128 << (n - 1)), (1i128 << (n - 1)) - 1)
            };
            let r = if v >= 0.0 {
                (v + 0.5) as i128
            } else {
                (v - 0.5) as i128
            };
            Raw::Int(r.clamp(lo, hi) as i64)
        }
        DataType::F32 => Raw::Float(v as f32 as f64),
        // F64 and unreachable composite types (callers decompose them).
        _ => Raw::Float(v),
    }
}

/// Hard cap in sequence units (elements, octets or records) for a
/// variable member.
fn var_cap(ty: DataType, tref: Option<&TypeRef>) -> Option<u16> {
    match ty {
        DataType::Array(_, n) | DataType::Text(n) | DataType::Bytes(n) => Some(n),
        DataType::Record => tref.map(|t| t.count),
        _ => None,
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    let (mut a, mut b) = (a, b);
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// Step between `RestOfPacket` counts the decoder recovers unchanged.
/// The member starts on an octet boundary (FZ018) and runs to the packet
/// tail, so decode sees `count * unit_bits` bits of room: the count only
/// round-trips when that span fills whole octets — `count` must be a
/// multiple of `8 / gcd(unit, 8)` (1 for octet-divisible units).
fn rest_step(unit_bits: u64) -> u64 {
    8 / gcd(unit_bits.max(1), 8)
}

/// A raw value of `ty` that satisfies `cond` — the range edge nearest the
/// comparison point — or `None` when the domain can't satisfy it (lint
/// already warns; the member just stays absent in traffic).
fn satisfying(ty: DataType, cond: &Cond) -> Option<i128> {
    let (lo, hi) = match ty {
        DataType::Uint(n) => (
            0i128,
            if n == 64 {
                u64::MAX as i128
            } else {
                (1i128 << n) - 1
            },
        ),
        DataType::Int(n) => (-(1i128 << (n - 1)), (1i128 << (n - 1)) - 1),
        _ => return None,
    };
    let v = cond.value as i128;
    let pick = match cond.op {
        CmpOp::Eq => v,
        CmpOp::Ne => {
            if lo != v {
                lo
            } else {
                hi
            }
        }
        CmpOp::Lt | CmpOp::Le => lo,
        CmpOp::Gt | CmpOp::Ge => hi,
    };
    cond.op.test(pick, v).then_some(pick)
}

/// Member wire span: a last variable member only needs its runtime count
/// (in sequence units — elements for an array, octets for strings/bytes,
/// records for a `[[type]]` member); an interior one reserves the cap.
fn wire_bits(
    dict: &Dictionary,
    ty: DataType,
    tref: Option<&TypeRef>,
    is_tail_var: bool,
    count: Option<u16>,
) -> u64 {
    if is_tail_var {
        count.unwrap_or(0) as u64 * dict.member_seq_unit_bits(ty, tref)
    } else {
        dict.member_bits(ty, tref)
    }
}

/// Field `field_span`: application-data octets covering every member.
fn span<'a>(members: impl Iterator<Item = (u32, u64)> + 'a) -> u32 {
    members
        .map(|(o, b)| o as u64 + b)
        .max()
        .unwrap_or(0)
        .div_ceil(8) as u32
}

/// One member's wire descriptor for `write_member`: where it sits, its
/// type, the runtime count when variable, and its terminator.
#[derive(Clone, Copy)]
struct WireMember<'d> {
    offset_bits: u32,
    ty: DataType,
    type_ref: Option<&'d TypeRef>,
    count: Option<u16>,
    terminator: Option<u8>,
    endianness: Option<crate::model::Endianness>,
}

/// What `write_member`'s draw needs about the member/leaf it is drawing:
/// the declared type, calibration, enumeration and band — carried by
/// packet fields, command arguments and `[[type.field]]` leaves alike.
trait DrawMember {
    fn d_ty(&self) -> DataType;
    fn d_cal(&self) -> Option<&CalibrationRef>;
    fn d_enum(&self) -> &[EnumEntry];
    /// Limits band (fields) or range (arguments) a draw should land in.
    fn d_band(&self) -> Option<(f64, f64)>;
    /// Argument `default` (fields have none).
    fn d_default(&self) -> Option<f64> {
        None
    }
}

impl DrawMember for Field {
    fn d_ty(&self) -> DataType {
        self.ty
    }
    fn d_cal(&self) -> Option<&CalibrationRef> {
        self.calibration.as_ref()
    }
    fn d_enum(&self) -> &[EnumEntry] {
        &self.enumeration
    }
    fn d_band(&self) -> Option<(f64, f64)> {
        self.limits
            .as_ref()
            .and_then(|l| l.warn.or(l.alarm))
            .map(|[lo, hi]| (lo, hi))
    }
}

impl DrawMember for Argument {
    fn d_ty(&self) -> DataType {
        self.ty
    }
    fn d_cal(&self) -> Option<&CalibrationRef> {
        self.calibration.as_ref()
    }
    fn d_enum(&self) -> &[EnumEntry] {
        &self.enumeration
    }
    fn d_band(&self) -> Option<(f64, f64)> {
        self.range.map(|[lo, hi]| (lo, hi))
    }
    fn d_default(&self) -> Option<f64> {
        self.default
    }
}

/// Stateful traffic generator: per-APID sequence counts and the onboard
/// clock carry across calls, so a generated stream reads like telemetry.
#[derive(Debug, Clone)]
pub struct Sim<'d> {
    dict: &'d Dictionary,
    rng: Rng,
    seqs: BTreeMap<u16, u16>,
    /// Onboard clock: nanoseconds since the mission epoch.
    since_epoch_ns: i128,
}

impl<'d> Sim<'d> {
    /// A `RestOfPacket` count decode recovers unchanged — snapped to
    /// `rest_step` so the member's span fills whole octets.
    fn rest_count(&mut self, cap: u16, unit_bits: u64) -> u16 {
        let step = rest_step(unit_bits);
        let units = cap as u64 / step;
        (self.rng.below(units + 1) * step) as u16
    }

    /// A generator with a fixed seed — deterministic output.
    pub fn new(dict: &'d Dictionary) -> Self {
        Self::with_seed(dict, 0)
    }

    pub fn with_seed(dict: &'d Dictionary, seed: u64) -> Self {
        Self {
            dict,
            rng: Rng(seed),
            seqs: BTreeMap::new(),
            since_epoch_ns: 0,
        }
    }

    /// Points the onboard clock at `since` nanoseconds past the mission epoch.
    pub fn at(&mut self, since: i128) -> &mut Self {
        self.since_epoch_ns = since;
        self
    }

    /// One telemetry packet: primary header, secondary header per the
    /// definition, declared length, packet error control.
    pub fn packet(&mut self, p: &Packet) -> Result<Vec<u8>, bits::BitError> {
        let mut data = Vec::new();
        if p.secondary_header == SecondaryHeader::PusTmV2 {
            let counter = self.rng.next() as u16;
            data.extend_from_slice(&[
                0x20, // PUS version 2, time-reference status 0
                p.service.unwrap_or(0),
                p.subservice.unwrap_or(0),
                (counter >> 8) as u8,
                counter as u8,
                0,
                0, // destination id
            ]);
            if let Some(tc) = self.dict.mission.time_code.as_ref() {
                data.extend_from_slice(&time::encode(tc, self.since_epoch_ns));
            }
        }
        let mut counts = BTreeMap::new();
        let mut len_values = BTreeMap::new();
        for f in &p.fields {
            // A `terminator` member draws its span: a payload of 0..cap-1
            // octets then the terminator octet (span = payload + 1).
            if f.terminator.is_some() {
                let cap = var_cap(f.ty, f.type_ref.as_ref()).unwrap_or(1);
                let span = self.rng.below(cap as u64) as u16 + 1;
                counts.insert(f.name.clone(), span);
            }
            let (Some(src), Some(cap)) = (f.length.as_ref(), var_cap(f.ty, f.type_ref.as_ref()))
            else {
                continue;
            };
            let count = match src {
                LenSource::Member(name) => {
                    let is_id = p.id.as_ref().is_some_and(|id| id.field == *name);
                    if is_id {
                        p.id.as_ref().map_or(0, |id| id.value.min(cap as u64))
                    } else {
                        let n = self.rng.below(cap as u64 + 1);
                        len_values.insert(name.clone(), n);
                        n
                    }
                }
                LenSource::RestOfPacket => {
                    let u = self.dict.member_seq_unit_bits(f.ty, f.type_ref.as_ref());
                    u64::from(self.rest_count(cap, u))
                }
            } as u16;
            counts.insert(f.name.clone(), count);
        }
        // Conditional members should show up in traffic: half the draws of
        // a condition's source get biased to a satisfying raw value.
        let mut cond_bias: BTreeMap<&str, u64> = BTreeMap::new();
        for f in &p.fields {
            if let Some(c) = &f.if_ {
                if self.rng.below(2) == 0 {
                    continue;
                }
                if let Some(src) = p.fields.iter().find(|s| s.name == c.member) {
                    if let Some(v) = satisfying(src.ty, c) {
                        cond_bias
                            .entry(src.name.as_str())
                            .or_insert(v as i64 as u64);
                    }
                }
            }
        }
        // The last *wire* member (derived members carry no span).
        let last_wire = p.fields.iter().rposition(|f| f.expr.is_none());
        let span_of = |counts: &BTreeMap<String, u16>| {
            span(p.fields.iter().enumerate().filter_map(|(i, f)| {
                (f.expr.is_none()).then_some((
                    f.offset_bits,
                    wire_bits(
                        self.dict,
                        f.ty,
                        f.type_ref.as_ref(),
                        (f.length.is_some() || f.terminator.is_some()) && Some(i) == last_wire,
                        counts.get(&f.name).copied(),
                    ),
                ))
            }))
        };
        let mut user_len = p.length_bytes.unwrap_or_else(|| span_of(&counts));
        // A packet whose every member drew zero span still needs one data
        // octet on the wire (`primary` pads it) — and a `RestOfPacket`
        // tail would read that pad as member bits. Give the tail the
        // smallest count decode recovers instead.
        if user_len == 0 {
            if let Some(f) = p
                .fields
                .iter()
                .find(|f| matches!(f.length, Some(LenSource::RestOfPacket)))
            {
                let u = self.dict.member_seq_unit_bits(f.ty, f.type_ref.as_ref());
                let step = rest_step(u);
                if var_cap(f.ty, f.type_ref.as_ref()).is_some_and(|cap| step <= u64::from(cap)) {
                    counts.insert(f.name.clone(), step as u16);
                    user_len = span_of(&counts);
                }
            }
        }
        let mut user = vec![0u8; user_len as usize];
        // Scalar member values already written — condition sources and
        // derived-member operands (a derived member's evaluated raw is
        // recorded too, so a condition or later expr can read it).
        let mut drawn: BTreeMap<String, i128> = BTreeMap::new();
        let end =
            |f: &Field| f.offset_bits as u64 + self.dict.member_bits(f.ty, f.type_ref.as_ref());
        let max_end = p
            .fields
            .iter()
            .filter(|f| f.expr.is_none())
            .map(&end)
            .max()
            .unwrap_or(0);
        let mut shorten = None;
        for f in &p.fields {
            if let Some(c) = &f.if_ {
                let present = drawn.get(c.member.as_str()).is_some_and(|&v| c.test(v));
                if !present {
                    // The span of an absent interior member stays (zeros);
                    // an absent last member shrinks the packet.
                    if f.expr.is_none() && end(f) == max_end {
                        shorten = Some(f.offset_bits.div_ceil(8) as usize);
                    }
                    continue;
                }
            }
            // A derived member writes nothing; its evaluated raw is
            // recorded so later conditions and expressions can read it.
            if let Some(e) = &f.expr {
                if let Some(v) = e.eval(&mut |n| drawn.get(n).and_then(|&v| i64::try_from(v).ok()))
                {
                    drawn.insert(f.name.clone(), v as i128);
                }
                continue;
            }
            let forced = len_values
                .get(&f.name)
                .copied()
                .or_else(|| cond_bias.get(f.name.as_str()).copied());
            self.write_member(
                &mut user,
                &WireMember {
                    offset_bits: f.offset_bits,
                    ty: f.ty,
                    type_ref: f.type_ref.as_ref(),
                    count: counts.get(&f.name).copied(),
                    terminator: f.terminator,
                    endianness: f.endianness,
                },
                f,
                f.name.as_str(),
                &mut |s: &mut Self, dm: &dyn DrawMember, ty: DataType, q: &str| {
                    let fixed =
                        p.id.as_ref()
                            .filter(|id| id.field == q && matches!(dm.d_ty(), DataType::Uint(_)))
                            .map(|id| id.value)
                            .or(forced);
                    let cal = dm.d_cal().and_then(|c| s.dict.resolve(c));
                    let r = s.member_raw(ty, dm.d_enum(), cal, dm.d_band(), fixed);
                    if dm.d_ty().scalar().is_some() {
                        if let Some(v) = r.as_i128() {
                            drawn.insert(q.to_string(), v);
                        }
                    }
                    r
                },
            )?;
        }
        if let Some(octets) = shorten {
            user.truncate(octets);
        }
        data.extend_from_slice(&user);
        if p.crc {
            data.extend_from_slice(&[0, 0]);
        }
        let mut pkt = primary(
            false,
            p.secondary_header != SecondaryHeader::None,
            p.apid,
            self.next_seq(p.apid),
            data,
        );
        if p.crc {
            let n = pkt.len();
            let c = crc16_ccitt(&pkt[..n - 2]);
            pkt[n - 2..].copy_from_slice(&c.to_be_bytes());
        }
        // The onboard clock advances at the declared rate (1 Hz default);
        // a non-positive or non-finite rate leaves it where it is.
        let period = match p.rate_hz {
            Some(hz) if hz.is_finite() && hz > 0.0 => ((1e9 / hz) as i128).min(i64::MAX as i128),
            Some(_) => 0,
            None => 1_000_000_000,
        };
        self.since_epoch_ns = self.since_epoch_ns.saturating_add(period);
        Ok(pkt)
    }

    /// One telecommand: TC primary header, PUS-C TC secondary header when
    /// declared, argument data.
    pub fn command(&mut self, c: &Command) -> Result<Vec<u8>, bits::BitError> {
        let mut data = Vec::new();
        if c.secondary_header == SecondaryHeader::PusTcV2 {
            let source = self.rng.next() as u16;
            data.extend_from_slice(&[
                0x2F, // PUS version 2, all acknowledgement flags
                c.service.unwrap_or(0),
                c.subservice.unwrap_or(0),
                (source >> 8) as u8,
                source as u8,
            ]);
        }
        let mut counts = BTreeMap::new();
        let mut len_values = BTreeMap::new();
        for a in &c.args {
            if a.terminator.is_some() {
                let cap = var_cap(a.ty, a.type_ref.as_ref()).unwrap_or(1);
                let span = self.rng.below(cap as u64) as u16 + 1;
                counts.insert(a.name.clone(), span);
            }
            let (Some(src), Some(cap)) = (a.length.as_ref(), var_cap(a.ty, a.type_ref.as_ref()))
            else {
                continue;
            };
            let count = match src {
                LenSource::Member(name) => {
                    let is_id = c.id.as_ref().is_some_and(|id| id.field == *name);
                    if is_id {
                        c.id.as_ref().map_or(0, |id| id.value.min(cap as u64))
                    } else {
                        let n = self.rng.below(cap as u64 + 1);
                        len_values.insert(name.clone(), n);
                        n
                    }
                }
                LenSource::RestOfPacket => {
                    let u = self.dict.member_seq_unit_bits(a.ty, a.type_ref.as_ref());
                    u64::from(self.rest_count(cap, u))
                }
            } as u16;
            counts.insert(a.name.clone(), count);
        }
        // Conditional members should show up in traffic: half the draws of
        // a condition's source get biased to a satisfying raw value.
        let mut cond_bias: BTreeMap<&str, u64> = BTreeMap::new();
        for a in &c.args {
            if let Some(co) = &a.if_ {
                if self.rng.below(2) == 0 {
                    continue;
                }
                if let Some(src) = c.args.iter().find(|s| s.name == co.member) {
                    if let Some(v) = satisfying(src.ty, co) {
                        cond_bias
                            .entry(src.name.as_str())
                            .or_insert(v as i64 as u64);
                    }
                }
            }
        }
        let span_of = |counts: &BTreeMap<String, u16>| {
            span(c.args.iter().enumerate().map(|(i, a)| {
                (
                    a.offset_bits,
                    wire_bits(
                        self.dict,
                        a.ty,
                        a.type_ref.as_ref(),
                        (a.length.is_some() || a.terminator.is_some()) && i + 1 == c.args.len(),
                        counts.get(&a.name).copied(),
                    ),
                )
            }))
        };
        let mut user_len = span_of(&counts);
        // Same empty-packet guard as `packet`: a lone `RestOfPacket` tail
        // that drew zero would read `primary`'s pad octet as member bits.
        if user_len == 0 {
            if let Some(a) = c
                .args
                .iter()
                .find(|a| matches!(a.length, Some(LenSource::RestOfPacket)))
            {
                let u = self.dict.member_seq_unit_bits(a.ty, a.type_ref.as_ref());
                let step = rest_step(u);
                if var_cap(a.ty, a.type_ref.as_ref()).is_some_and(|cap| step <= u64::from(cap)) {
                    counts.insert(a.name.clone(), step as u16);
                    user_len = span_of(&counts);
                }
            }
        }
        let mut user = vec![0u8; user_len as usize];
        let mut drawn: BTreeMap<String, i128> = BTreeMap::new();
        let end =
            |a: &Argument| a.offset_bits as u64 + self.dict.member_bits(a.ty, a.type_ref.as_ref());
        let max_end = c.args.iter().map(&end).max().unwrap_or(0);
        let mut shorten = None;
        for a in &c.args {
            if let Some(co) = &a.if_ {
                let present = drawn.get(co.member.as_str()).is_some_and(|&v| co.test(v));
                if !present {
                    if end(a) == max_end {
                        shorten = Some(a.offset_bits.div_ceil(8) as usize);
                    }
                    continue;
                }
            }
            let forced = len_values
                .get(&a.name)
                .copied()
                .or_else(|| cond_bias.get(a.name.as_str()).copied());
            self.write_member(
                &mut user,
                &WireMember {
                    offset_bits: a.offset_bits,
                    ty: a.ty,
                    type_ref: a.type_ref.as_ref(),
                    count: counts.get(&a.name).copied(),
                    terminator: a.terminator,
                    endianness: a.endianness,
                },
                a,
                a.name.as_str(),
                &mut |s: &mut Self, dm: &dyn DrawMember, ty: DataType, q: &str| {
                    let fixed =
                        c.id.as_ref()
                            .filter(|id| id.field == q && matches!(dm.d_ty(), DataType::Uint(_)))
                            .map(|id| id.value)
                            .or(forced);
                    // A declared default without a calibration is already
                    // the raw value (arguments only — fields have none).
                    if fixed.is_none() && dm.d_cal().is_none() && dm.d_enum().is_empty() {
                        if let (Some(d), true) = (
                            dm.d_default(),
                            dm.d_ty().count().is_none() && !dm.d_ty().is_text(),
                        ) {
                            let r = match dm.d_ty() {
                                DataType::Uint(_) | DataType::Int(_) => {
                                    masked_int(d as i64 as u64, dm.d_ty())
                                }
                                DataType::F32 => Raw::Float(d as f32 as f64),
                                _ => Raw::Float(d),
                            };
                            // The default is the drawn raw: `length`, `if`
                            // and `expr` sources read it like any other.
                            if dm.d_ty().scalar().is_some() {
                                if let Some(v) = r.as_i128() {
                                    drawn.insert(q.to_string(), v);
                                }
                            }
                            return r;
                        }
                    }
                    let cal = dm.d_cal().and_then(|r| s.dict.resolve(r));
                    let r = s.member_raw(ty, dm.d_enum(), cal, dm.d_band(), fixed);
                    if dm.d_ty().scalar().is_some() {
                        if let Some(v) = r.as_i128() {
                            drawn.insert(q.to_string(), v);
                        }
                    }
                    r
                },
            )?;
        }
        if let Some(octets) = shorten {
            user.truncate(octets);
        }
        data.extend_from_slice(&user);
        Ok(primary(
            true,
            c.secondary_header != SecondaryHeader::None,
            c.apid,
            self.next_seq(c.apid),
            data,
        ))
    }

    fn next_seq(&mut self, apid: u16) -> u16 {
        let e = self.seqs.entry(apid).or_insert(0);
        let v = *e;
        *e = e.wrapping_add(1) & 0x3FFF;
        v
    }

    /// Writes one member: element by element for arrays, leaf by leaf for
    /// records, padded text for strings, one scalar otherwise. `dm` is the
    /// member/leaf's draw descriptor and `qual` its decoded name (`pos`,
    /// `pos.x`, `history[2].z`) — `draw` produces one scalar value.
    fn write_member(
        &mut self,
        buf: &mut [u8],
        m: &WireMember<'_>,
        dm: &dyn DrawMember,
        qual: &str,
        draw: &mut dyn FnMut(&mut Self, &dyn DrawMember, DataType, &str) -> Raw,
    ) -> Result<(), bits::BitError> {
        let WireMember {
            offset_bits,
            ty,
            type_ref,
            count,
            terminator,
            endianness,
        } = *m;
        let endian = endianness.unwrap_or(self.dict.mission.endianness);
        match ty {
            DataType::Record => {
                let Some(tref) = type_ref else { return Ok(()) };
                let Some(nt) = self.dict.named_type(&tref.name) else {
                    return Ok(());
                };
                let Some(span) = self.dict.type_span(&tref.name) else {
                    return Ok(());
                };
                let indexed = count.is_some() || tref.count > 1;
                for i in 0..count.unwrap_or(tref.count) {
                    let base = offset_bits as u64 + i as u64 * span;
                    let inst = if indexed {
                        alloc::format!("{qual}[{i}]")
                    } else {
                        alloc::string::String::from(qual)
                    };
                    for leaf in &nt.fields {
                        let leaf_qual = alloc::format!("{inst}.{}", leaf.name);
                        self.write_member(
                            buf,
                            &WireMember {
                                offset_bits: (base + leaf.offset_bits as u64) as u32,
                                ty: leaf.ty,
                                type_ref: leaf.type_ref.as_ref(),
                                count: None,
                                terminator: leaf.terminator,
                                endianness: leaf.endianness,
                            },
                            leaf,
                            &leaf_qual,
                            draw,
                        )?;
                    }
                }
                Ok(())
            }
            DataType::Array(elem, cap) => {
                let ebits = elem.dtype().bits() as u64;
                for i in 0..count.unwrap_or(cap) {
                    let raw = draw(self, dm, elem.dtype(), qual);
                    bits::write(
                        buf,
                        offset_bits as u64 + i as u64 * ebits,
                        elem.dtype(),
                        endian,
                        raw,
                    )?;
                }
                Ok(())
            }
            DataType::Text(cap) => {
                // `count` for a terminator member is the whole span —
                // payload octets then the terminator itself.
                let octets = if terminator.is_some() {
                    count.unwrap_or(cap).saturating_sub(1)
                } else {
                    count.unwrap_or(cap)
                };
                bits::write(
                    buf,
                    offset_bits as u64,
                    DataType::Text(octets),
                    endian,
                    Raw::Text(self.text(octets, terminator)),
                )?;
                if let Some(t) = terminator {
                    bits::write(
                        buf,
                        offset_bits as u64 + octets as u64 * 8,
                        DataType::Uint(8),
                        endian,
                        Raw::Uint(t as u64),
                    )?;
                }
                Ok(())
            }
            DataType::Bytes(cap) => {
                let octets = if terminator.is_some() {
                    count.unwrap_or(cap).saturating_sub(1)
                } else {
                    count.unwrap_or(cap)
                };
                let blob: alloc::vec::Vec<u8> = (0..octets)
                    .map(|_| loop {
                        let b = self.rng.next() as u8;
                        if Some(b) != terminator {
                            break b;
                        }
                    })
                    .collect();
                bits::write(
                    buf,
                    offset_bits as u64,
                    DataType::Bytes(octets),
                    endian,
                    Raw::Bytes(alloc::format!("0x{}", crate::hex::encode(&blob))),
                )?;
                if let Some(t) = terminator {
                    bits::write(
                        buf,
                        offset_bits as u64 + octets as u64 * 8,
                        DataType::Uint(8),
                        endian,
                        Raw::Uint(t as u64),
                    )?;
                }
                Ok(())
            }
            scalar => bits::write(
                buf,
                offset_bits as u64,
                scalar,
                endian,
                draw(self, dm, scalar, qual),
            ),
        }
    }

    /// Printable ASCII text for a `string[N]` field (shorter than the field,
    /// so decoders see NUL padding after it).
    fn text(&mut self, octets: u16, terminator: Option<u8>) -> alloc::string::String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-";
        // A payload must never contain its own terminator octet.
        let n = self.rng.below(octets.max(1) as u64) as usize;
        (0..n)
            .map(|_| loop {
                let b = ABC[self.rng.below(ABC.len() as u64) as usize];
                if Some(b) != terminator {
                    break b as char;
                }
            })
            .collect()
    }

    /// A draw from the type's domain: unsigned is masked to the width,
    /// signed sign-extends, floats get a believable spread (a raw uniform
    /// f64 is never realistic telemetry).
    fn domain(&mut self, ty: DataType) -> Raw {
        match ty {
            DataType::Uint(_) | DataType::Int(_) => masked_int(self.rng.next(), ty),
            DataType::F32 => Raw::Float(self.rng.between(-1e4, 1e4) as f32 as f64),
            // F64; composites are decomposed before a draw.
            _ => Raw::Float(self.rng.between(-1e4, 1e4)),
        }
    }

    /// A raw value for one member. `fixed` is the `id` match value; `band`
    /// is an engineering range the value should land inside (limits on
    /// fields, `range` on arguments). With a band, the engineering value is
    /// drawn inside it and inverted through the calibration; when the
    /// calibration cannot be inverted, up to sixteen domain draws try to
    /// land inside the band instead.
    fn member_raw(
        &mut self,
        ty: DataType,
        enumeration: &[EnumEntry],
        cal: Option<&Calibration>,
        band: Option<(f64, f64)>,
        fixed: Option<u64>,
    ) -> Raw {
        if let Some(v) = fixed {
            return masked_int(v, ty);
        }
        if !enumeration.is_empty() {
            let e = &enumeration[self.rng.below(enumeration.len() as u64) as usize];
            return masked_int(e.raw as u64, ty);
        }
        if let Some((lo, hi)) = band {
            let raw = match cal {
                // Uncalibrated: the raw value is the engineering value.
                None => Some(self.rng.between(lo, hi)),
                Some(c) => c.invert(self.rng.between(lo, hi)),
            };
            if let Some(r) = raw {
                return masked_float(r, ty);
            }
            for _ in 0..16 {
                let r = self.domain(ty);
                let eng = cal.map_or_else(|| r.as_f64(), |c| c.apply(r.as_f64()));
                if (lo..=hi).contains(&eng) {
                    return r;
                }
            }
        }
        self.domain(ty)
    }
}

/// A primary header plus application data as one space packet.
fn primary(
    is_telecommand: bool,
    has_secondary_header: bool,
    apid: u16,
    seq: u16,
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
        seq_count: seq & 0x3FFF,
        data_length_field: (data.len() - 1) as u16,
    };
    let mut pkt = h.encode().to_vec();
    pkt.extend_from_slice(&data);
    pkt
}

/// An idle packet (APID 0x7FF) of exactly `len` octets — `None` when fewer
/// than seven octets remain, where plain zeros fill safely (no header can
/// start there).
fn idle_packet(len: usize) -> Option<Vec<u8>> {
    if len < 7 {
        return None;
    }
    Some(primary(false, false, 0x7FF, 0, vec![0u8; len - 6]))
}

/// Packs space packets into a transfer frame stream per `cfg` — TM
/// (CCSDS 132.0-B), AOS (732.0-B) M_PDU, or TC (232.0-B) uplink.
///
/// Downlink protocols fix the frame size: the packet zone carries
/// back-to-back packets with the first header pointer marking where the
/// next packet starts, and the stream tail is closed by an idle packet
/// (or zeros) so no frame carries junk. TC frames declare their own
/// length, so packets pack greedily and a packet larger than the zone
/// spans frames through the segment-header sequence flags. Frame
/// counters run from 0 on one virtual channel.
pub fn frames(cfg: &FrameConfig, spacecraft_id: u16, vcid: u8, packets: &[Vec<u8>]) -> Vec<u8> {
    match cfg {
        FrameConfig::Tm(c) => tm_frames(c, spacecraft_id, vcid, packets),
        FrameConfig::Aos(c) => aos_frames(c, spacecraft_id, vcid, packets),
        FrameConfig::Tc(c) => tc_frames(c, spacecraft_id, vcid, packets),
        FrameConfig::Uslp(c) => uslp_frames(c, spacecraft_id, vcid, packets),
    }
}

/// Concatenates `packets`, records where each one starts, and pads the
/// tail to a `zone` multiple with an idle packet (or zeros).
fn packet_stream(zone: usize, packets: &[Vec<u8>]) -> (Vec<u8>, Vec<usize>) {
    let mut stream = Vec::new();
    let mut starts = Vec::new();
    for p in packets {
        starts.push(stream.len());
        stream.extend_from_slice(p);
    }
    // Close the partial last frame with an idle packet so every data
    // field is all packet bytes.
    let rem = stream.len() % zone;
    if rem != 0 {
        if let Some(idle) = idle_packet(zone - rem) {
            starts.push(stream.len());
            stream.extend_from_slice(&idle);
        } else {
            stream.resize(stream.len() + (zone - rem), 0);
        }
    }
    (stream, starts)
}

/// First packet start inside the chunk at `at`, else none.
fn first_pointer(starts: &[usize], at: usize, len: usize) -> u16 {
    starts
        .iter()
        .copied()
        .find(|&s| s >= at && s < at + len)
        .map_or(FHP_NO_PACKET_START, |s| (s - at) as u16)
}

fn tm_frames(cfg: &TmFrameConfig, spacecraft_id: u16, vcid: u8, packets: &[Vec<u8>]) -> Vec<u8> {
    // A `length` below the structural minimum would underflow — FZ014 is
    // the lint that names it; sim degrades to no frames rather than panic.
    let zone = (cfg.length as usize).saturating_sub(FRAME_HEADER_LEN + tm::trailer_len(cfg));
    if zone == 0 {
        return Vec::new();
    }
    let (stream, starts) = packet_stream(zone, packets);
    let mut out = Vec::new();
    let mut at = 0;
    for (mc, chunk) in stream.chunks(zone).enumerate() {
        let fhp = first_pointer(&starts, at, chunk.len());
        let h = FrameHeader {
            version: 0,
            spacecraft_id,
            vcid,
            ocf_flag: cfg.ocf,
            mc_frame_count: mc as u8,
            vc_frame_count: mc as u8,
            secondary_header_flag: false,
            sync_flag: false,
            packet_order_flag: false,
            segment_length_id: 3,
            first_header_pointer: fhp,
        };
        if cfg.asm {
            out.extend_from_slice(&tm::ASM);
        }
        let mut frame = h.encode().to_vec();
        frame.extend_from_slice(chunk);
        if cfg.ocf {
            frame.extend_from_slice(&[0, 0, 0, 0]);
        }
        if cfg.fecf {
            let c = crc16_ccitt(&frame);
            frame.extend_from_slice(&c.to_be_bytes());
        }
        out.extend_from_slice(&frame);
        at += chunk.len();
    }
    out
}

fn aos_frames(cfg: &AosFrameConfig, spacecraft_id: u16, vcid: u8, packets: &[Vec<u8>]) -> Vec<u8> {
    let zone = (cfg.length as usize).saturating_sub(crate::aos::overhead(cfg));
    if zone == 0 {
        return Vec::new();
    }
    let (stream, starts) = packet_stream(zone, packets);
    let mut out = Vec::new();
    let mut at = 0;
    for (mc, chunk) in stream.chunks(zone).enumerate() {
        let fhp = first_pointer(&starts, at, chunk.len());
        let h = crate::aos::AosHeader {
            version: 1,
            spacecraft_id,
            vcid,
            vc_frame_count: mc as u32,
            vc_count_cycle: 0,
            replay_flag: false,
            vc_count_cycle_use: false,
        };
        out.extend_from_slice(&crate::aos::encode_frame(cfg, &h, fhp, chunk));
        at += chunk.len();
    }
    out
}

/// Packs telecommand packets into TC frames. Frames are sized to their
/// content up to `cfg.length`; a packet that exceeds the zone spans
/// frames and the segment header flags it 01/00/10 (whole-packet frames
/// are 11). Without a segment header spanning is still emitted — the
/// decode side then reports the stranded partial, which is the honest
/// consequence of a frame too short for the packets it carries.
fn tc_frames(cfg: &TcFrameConfig, spacecraft_id: u16, vcid: u8, packets: &[Vec<u8>]) -> Vec<u8> {
    let zone = (cfg.length as usize)
        .saturating_sub(crate::tc::HEADER_LEN + cfg.seg_hdr as usize + cfg.fecf as usize * 2);
    if zone == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seq = 0u8;
    let mut i = 0;
    let emit = |out: &mut Vec<u8>, seq: &mut u8, flags: u8, data: &[u8]| {
        let h = crate::tc::TcHeader {
            version: 0,
            bypass: false,
            control_command: false,
            spacecraft_id,
            vcid,
            length: (crate::tc::HEADER_LEN
                + cfg.seg_hdr as usize
                + data.len()
                + cfg.fecf as usize * 2) as u16,
            vc_frame_seq: *seq,
        };
        *seq = (*seq).wrapping_add(1);
        out.extend_from_slice(&crate::tc::encode_frame(cfg, &h, flags, 0, data));
    };
    while i < packets.len() {
        if packets[i].len() <= zone {
            // Greedy-pack whole packets into one variable-length frame.
            let mut j = i + 1;
            let mut used = packets[i].len();
            while j < packets.len() && used + packets[j].len() <= zone {
                used += packets[j].len();
                j += 1;
            }
            let mut data = Vec::with_capacity(used);
            for p in &packets[i..j] {
                data.extend_from_slice(p);
            }
            emit(&mut out, &mut seq, 3, &data);
            i = j;
        } else {
            // The packet exceeds the zone — it spans frames, flagged
            // first(01)/continuing(00)/last(10) by the segment header.
            let p = &packets[i];
            let mut off = 0usize;
            while off < p.len() {
                let n = zone.min(p.len() - off);
                let flags = match (off == 0, off + n == p.len()) {
                    (true, true) => 3,
                    (true, false) => 1,
                    (false, true) => 2,
                    (false, false) => 0,
                };
                emit(&mut out, &mut seq, flags, &p[off..off + n]);
                off += n;
            }
            i += 1;
        }
    }
    out
}

/// Packs packets into USLP frames: fixed `cfg.length` frames whose
/// TFDF uses construction rule 000 (first header pointer) — legal on
/// both links and giving the shared extractor its usual spanning
/// semantics — on `cfg.map_id`'s MAP. The `uplink` flag sets the
/// source/destination bit; `vc_count_octets` sizes the counter.
fn uslp_frames(
    cfg: &UslpFrameConfig,
    spacecraft_id: u16,
    vcid: u8,
    packets: &[Vec<u8>],
) -> Vec<u8> {
    let zone = (cfg.length as usize).saturating_sub(crate::uslp::overhead(cfg));
    if zone == 0 {
        return Vec::new();
    }
    let (stream, starts) = packet_stream(zone, packets);
    let mut out = Vec::new();
    let mut at = 0;
    for (mc, chunk) in stream.chunks(zone).enumerate() {
        let fhp = first_pointer(&starts, at, chunk.len());
        let fhp = (fhp != FHP_NO_PACKET_START).then_some(fhp);
        let h = crate::uslp::UslpHeader {
            spacecraft_id,
            source_or_dest: cfg.uplink,
            vcid,
            map_id: cfg.map_id,
            truncated: false,
            bypass: false,
            control_command: false,
            ocf_flag: false,
            vc_count_len: cfg.vc_count_octets,
            vc_frame_count: Some(mc as u64),
            length: 0,
        };
        out.extend_from_slice(&crate::uslp::encode_frame(cfg, &h, 0, fhp, chunk));
        at += chunk.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::Decoder;
    use crate::dict;

    const DICT: &str = r#"
[mission]
name = "SIM"
version = "1.0.0"
endianness = "big"
time_code = { kind = "CUC", coarse_octets = 4, fine_octets = 2, epoch = "2020-01-01T00:00:00 TAI" }
spacecraft_id = 42

[[packet]]
name = "HK"
apid = 0x10
secondary_header = "pus_tm_v2"
service = 3
subservice = 25
rate_hz = 1
crc = true
  [[packet.field]]
  name = "mode"
  offset_bits = 0
  type = "u8"
  enum = { 0 = "SAFE", 1 = "NOMINAL" }
  [[packet.field]]
  name = "temp"
  offset_bits = 8
  type = "i16"
  unit = "degC"
  calibration = { kind = "poly", coeffs = [-40.0, 0.1] }
  limits = { warn = [-20.0, 50.0], alarm = [-40.0, 60.0] }

[[command]]
name = "PING"
apid = 0x20
secondary_header = "pus_tc_v2"
service = 17
subservice = 1
  [[command.arg]]
  name = "opcode"
  offset_bits = 0
  type = "u16"
  [[command.arg]]
  name = "level"
  offset_bits = 16
  type = "u8"
  default = 3.0
"#;

    #[test]
    fn generated_packets_decode_anomaly_free() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 42);
        let mut stream = Vec::new();
        for _ in 0..4 {
            stream.extend(sim.packet(&d.packets[0]).unwrap());
        }
        stream.extend(sim.command(&d.commands[0]).unwrap());
        let mut dec = Decoder::new(&d);
        let events = dec.decode_packets(&stream);
        assert_eq!(events.len(), 5);
        for e in &events {
            let crate::decode::Event::Packet(p) = e else {
                panic!("anomaly event: {e:?}")
            };
            assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
        }
    }

    /// `length = "packet"` tails: decode recovers the count from the bits
    /// that remain, so sim may only emit counts whose span fills whole
    /// octets — including the all-zero draw, where `primary`'s mandatory
    /// pad octet would otherwise read back as member bits.
    #[test]
    fn rest_of_packet_counts_decode_cleanly() {
        let d = dict::from_str(
            r#"
[mission]
name = "REST"
version = "1.0.0"
endianness = "big"

[[packet]]
name = "HK"
apid = 0x10
secondary_header = "none"
  [[packet.field]]
  name = "wide"
  offset_bits = 0
  type = "u16[8]"
  length = "packet"

[[packet]]
name = "BITS"
apid = 0x11
secondary_header = "none"
  [[packet.field]]
  name = "flags"
  offset_bits = 0
  type = "u1[16]"
  length = "packet"

[[command]]
name = "DUMP"
apid = 0x20
secondary_header = "none"
  [[command.arg]]
  name = "blob"
  offset_bits = 0
  type = "u32[4]"
  length = "packet"
"#,
        )
        .unwrap();
        for seed in 0..50u64 {
            let mut sim = Sim::with_seed(&d, seed);
            let mut stream = Vec::new();
            stream.extend(sim.packet(&d.packets[0]).unwrap());
            stream.extend(sim.packet(&d.packets[1]).unwrap());
            stream.extend(sim.command(&d.commands[0]).unwrap());
            let mut dec = Decoder::new(&d);
            let events = dec.decode_packets(&stream);
            assert_eq!(events.len(), 3, "seed {seed}");
            for e in &events {
                let crate::decode::Event::Packet(p) = e else {
                    panic!("anomaly event: {e:?}")
                };
                assert!(p.anomalies.is_empty(), "seed {seed}: {:?}", p.anomalies);
            }
        }
    }

    #[test]
    fn same_seed_same_bytes() {
        let d = dict::from_str(DICT).unwrap();
        let a = Sim::with_seed(&d, 7).packet(&d.packets[0]).unwrap();
        let b = Sim::with_seed(&d, 7).packet(&d.packets[0]).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn onboard_time_advances_at_rate_hz() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 1);
        let mut stream = Vec::new();
        for _ in 0..3 {
            stream.extend(sim.packet(&d.packets[0]).unwrap());
        }
        let mut dec = Decoder::new(&d);
        let events = dec.decode_packets(&stream);
        let times: Vec<i128> = events
            .iter()
            .filter_map(|e| match e {
                crate::decode::Event::Packet(p) => p.onboard_time.map(|t| t.since_epoch_ns),
                _ => None,
            })
            .collect();
        assert_eq!(times, [0, 1_000_000_000, 2_000_000_000]);
    }

    #[test]
    fn enum_states_and_default_are_used() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 9);
        let mut stream = Vec::new();
        stream.extend(sim.packet(&d.packets[0]).unwrap());
        stream.extend(sim.command(&d.commands[0]).unwrap());
        let mut dec = Decoder::new(&d);
        let events = dec.decode_packets(&stream);
        let crate::decode::Event::Packet(hk) = &events[0] else {
            panic!()
        };
        let mode = hk.values.iter().find(|v| v.name == "mode").unwrap();
        assert!(matches!(mode.state, Some("SAFE" | "NOMINAL")));
        let crate::decode::Event::Packet(ping) = &events[1] else {
            panic!()
        };
        let level = ping.values.iter().find(|v| v.name == "level").unwrap();
        assert_eq!(level.raw, Raw::Uint(3));
    }

    #[test]
    fn frames_carry_every_packet() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 5);
        let packets: Vec<Vec<u8>> = (0..6).map(|_| sim.packet(&d.packets[0]).unwrap()).collect();
        let cfg = FrameConfig::Tm(TmFrameConfig {
            length: 64,
            ocf: false,
            fecf: true,
            asm: true,
        });
        let stream = frames(&cfg, 42, 0, &packets);
        assert!(stream.starts_with(&tm::ASM));
        let mut dec = Decoder::new(&d);
        let events = dec.decode_frames(&stream, &cfg);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, crate::decode::Event::Packet(_)))
                .count(),
            6
        );
        for e in &events {
            let crate::decode::Event::Packet(p) = e else {
                panic!("anomaly event: {e:?}")
            };
            assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
        }
    }

    #[test]
    fn aos_frames_carry_every_packet() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 5);
        let packets: Vec<Vec<u8>> = (0..6).map(|_| sim.packet(&d.packets[0]).unwrap()).collect();
        let cfg = FrameConfig::Aos(AosFrameConfig {
            length: 64,
            insert_zone: 3,
            fhec: true,
            ocf: true,
            fecf: true,
            asm: true,
        });
        let stream = frames(&cfg, 0x2AB, 2, &packets);
        assert!(stream.starts_with(&tm::ASM));
        // SCID 0x2AB: GVCID low byte 0xAB, extension 0b10 in the signaling
        // field — checked bit-exactly, not just round-tripped.
        assert_eq!(stream[5] & 0x3F, 2); // VCID low bits in GVCID
        assert_eq!(stream[9] & 0x30, 0x20); // SCID extension
        let mut dec = Decoder::new(&d);
        let events = dec.decode_frames(&stream, &cfg);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, crate::decode::Event::Packet(_)))
                .count(),
            6
        );
        for e in &events {
            let crate::decode::Event::Packet(p) = e else {
                panic!("anomaly event: {e:?}")
            };
            assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
        }
    }

    #[test]
    fn tc_frames_carry_telecommand() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 5);
        let packets: Vec<Vec<u8>> = (0..4)
            .map(|_| sim.command(&d.commands[0]).unwrap())
            .collect();
        let cfg = FrameConfig::Tc(TcFrameConfig {
            length: 64,
            fecf: true,
            asm: true,
            seg_hdr: true,
        });
        let stream = frames(&cfg, 0x2AB, 5, &packets);
        assert!(stream.starts_with(&tm::ASM));
        // w0: version 00, 10-bit SCID 0x2AB; w1: VCID 5 high.
        assert_eq!(u16::from_be_bytes([stream[4], stream[5]]) & 0x3FF, 0x2AB);
        assert_eq!(stream[6] >> 2, 5);
        let mut dec = Decoder::new(&d);
        let events = dec.decode_frames(&stream, &cfg);
        let packets_decoded: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, crate::decode::Event::Packet(_)))
            .collect();
        assert_eq!(packets_decoded.len(), 4);
        for e in &packets_decoded {
            let crate::decode::Event::Packet(p) = e else {
                unreachable!()
            };
            assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
        }
    }

    #[test]
    fn tc_frames_span_an_oversized_packet() {
        let d = dict::from_str(DICT).unwrap();
        // A packet bigger than the zone spans frames through the segment
        // header — first(01)/last(10) on the way through.
        let big = {
            let h = crate::spp::PrimaryHeader {
                version: 0,
                is_telecommand: true,
                has_secondary_header: false,
                apid: 0x21,
                seq_flags: 3,
                seq_count: 0,
                data_length_field: 99,
            };
            let mut v = h.encode().to_vec();
            v.extend([0xAB; 100]);
            v
        };
        let tcfg = TcFrameConfig {
            length: 40,
            fecf: false,
            asm: false,
            seg_hdr: true,
        };
        let cfg = FrameConfig::Tc(tcfg);
        let stream = frames(&cfg, 1, 0, core::slice::from_ref(&big));
        // Zone = 40-5-1 = 34; 106-octet packet → 4 frames.
        let (f1, _) = crate::tc::TcFrame::parse(&stream, &tcfg).unwrap();
        assert_eq!(f1.seg_seq_flags, 1);
        let mut dec = Decoder::new(&d);
        let events = dec.decode_frames(&stream, &cfg);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, crate::decode::Event::Packet(_)))
                .count(),
            1
        );
    }

    #[test]
    fn uslp_frames_carry_every_packet() {
        let d = dict::from_str(DICT).unwrap();
        let mut sim = Sim::with_seed(&d, 5);
        let packets: Vec<Vec<u8>> = (0..6).map(|_| sim.packet(&d.packets[0]).unwrap()).collect();
        let cfg = FrameConfig::Uslp(UslpFrameConfig {
            length: 32,
            insert_zone: 2,
            vc_count_octets: 3,
            map_id: 5,
            uplink: false,
            fecf: crate::model::UslpFecf::Crc32,
            truncated_length: None,
            asm: true,
        });
        let stream = frames(&cfg, 0xBEEF, 9, &packets);
        assert!(stream.starts_with(&tm::ASM));
        // First word after the ASM: TFVN 12, SCID 0xBEEF, S/D 0
        // (downlink), VCID 9, MAP 5, EOFPH 0.
        let w = u32::from_be_bytes([stream[4], stream[5], stream[6], stream[7]]);
        assert_eq!(w >> 28, 12);
        assert_eq!((w >> 12) & 0xFFFF, 0xBEEF);
        assert_eq!((w >> 11) & 1, 0);
        assert_eq!((w >> 5) & 0x3F, 9);
        assert_eq!((w >> 1) & 0xF, 5);
        assert_eq!(w & 1, 0);
        let mut dec = Decoder::new(&d);
        let events = dec.decode_frames(&stream, &cfg);
        let packets_decoded: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, crate::decode::Event::Packet(_)))
            .collect();
        assert_eq!(packets_decoded.len(), 6);
        for e in &packets_decoded {
            let crate::decode::Event::Packet(p) = e else {
                unreachable!()
            };
            assert!(p.anomalies.is_empty(), "{:?}", p.anomalies);
        }
    }

    #[test]
    fn uslp_frames_span_a_packet_across_zones() {
        let d = dict::from_str(DICT).unwrap();
        // Zone = 32 - overhead(4+2+1+1count+0ins+1sig+2fhp+0fecf = 11) = 21;
        // a 28-octet packet (6 header + 22 data) must span two frames.
        let big = {
            let h = crate::spp::PrimaryHeader {
                version: 0,
                is_telecommand: false,
                has_secondary_header: false,
                apid: 0x10,
                seq_flags: 3,
                seq_count: 0,
                data_length_field: 21,
            };
            let mut v = h.encode().to_vec();
            v.extend([0x5A; 22]);
            v
        };
        let cfg = FrameConfig::Uslp(UslpFrameConfig {
            length: 32,
            insert_zone: 0,
            vc_count_octets: 1,
            map_id: 0,
            uplink: false,
            fecf: crate::model::UslpFecf::None,
            truncated_length: None,
            asm: false,
        });
        let stream = frames(&cfg, 7, 0, core::slice::from_ref(&big));
        assert_eq!(stream.len(), 64); // two fixed-length frames
        let mut dec = Decoder::new(&d);
        let events = dec.decode_frames(&stream, &cfg);
        let packets_decoded: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, crate::decode::Event::Packet(_)))
            .collect();
        assert_eq!(packets_decoded.len(), 1);
    }
}
