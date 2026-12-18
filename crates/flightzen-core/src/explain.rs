//! `explain`: a bit-by-bit breakdown of packets and frames.
//!
//! Hex goes in; out comes a list of sections (frame header, packet primary
//! header, PUS secondary header, application data, packet error control),
//! each with one row per field: where it sits, its raw bits and what it
//! means. Works without a dictionary (headers only) and with one (every
//! parameter, calibrated, with enum states and limits).

use crate::bits::Raw;
use crate::crc::check_trailing;
use crate::decode::{Anomaly, Decoder, Definition};
use crate::model::*;
use crate::spp::{PrimaryHeader, PusTcHeader, PusTmHeader, SpacePacket, PRIMARY_HEADER_LEN};
use crate::time;
use crate::tm::{self, FrameHeader, PacketExtractor, TmFrame, VcEvent, VcFrameView};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;

/// One field of the breakdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// First bit, relative to the section's `base_octet` (or the section).
    pub bit: u64,
    pub width: u32,
    /// The raw bits: binary for fields up to 16 bits, hex above that.
    pub bits: String,
    pub name: String,
    pub value: String,
    /// Set when something is wrong with this field (CRC mismatch, ...).
    pub problem: Option<String>,
}

/// A group of rows (one header or data block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    /// Octet offset of this section in the input, when it maps to the input
    /// directly (packets reassembled from frames have none).
    pub base_octet: Option<usize>,
    pub rows: Vec<Row>,
}

/// The full breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Explanation {
    pub sections: Vec<Section>,
    /// Stream-level problems (truncation, unknown APIDs, sequence gaps...).
    pub problems: Vec<String>,
}

/// How to read the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Frames if the dictionary has a `tm_frame` layout and the input starts
    /// with an ASM (or is a whole number of frames); packets otherwise.
    Auto,
    Packets,
    Frames,
}

fn bit_string(v: u64, width: u32) -> String {
    if width <= 16 {
        let mut s = String::with_capacity(width as usize + width as usize / 4);
        for i in (0..width).rev() {
            s.push(if (v >> i) & 1 == 1 { '1' } else { '0' });
            if i % 4 == 0 && i != 0 {
                s.push(' ');
            }
        }
        s
    } else {
        format!("0x{:0w$x}", v, w = width.div_ceil(4) as usize)
    }
}

fn bytes_hex(b: &[u8]) -> String {
    let mut s = String::from("0x");
    for x in b.iter().take(12) {
        let _ = write!(s, "{x:02x}");
    }
    if b.len() > 12 {
        s.push('…');
    }
    s
}

fn row(bit: u64, width: u32, v: u64, name: &str, value: String) -> Row {
    Row {
        bit,
        width,
        bits: bit_string(v, width),
        name: name.into(),
        value,
        problem: None,
    }
}

fn raw_text(r: &Raw) -> String {
    match r {
        Raw::Uint(u) => u.to_string(),
        Raw::Int(i) => i.to_string(),
        Raw::Float(f) => format!("{f:?}"),
        Raw::Text(s) | Raw::Bytes(s) => format!("{s:?}"),
    }
}

fn eng_text(f: f64) -> String {
    // Short human form; the exact value is in `decode` output.
    let s = format!("{f:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

fn seq_flags_text(f: u8) -> &'static str {
    match f {
        0 => "continuation segment",
        1 => "first segment",
        2 => "last segment",
        _ => "unsegmented",
    }
}

fn anomaly_text(a: &Anomaly) -> String {
    match a {
        Anomaly::CrcFail { computed, received } => {
            format!("CRC_FAIL: computed 0x{computed:04X}, packet says 0x{received:04X}")
        }
        Anomaly::SeqGap {
            expected,
            received,
            missing,
        } => format!("SEQ_GAP: expected count {expected}, got {received} ({missing} missing)"),
        Anomaly::LenMismatch { expected, actual } => {
            format!("LEN_MISMATCH: dictionary expects a {expected}-octet data field, packet has {actual}")
        }
        Anomaly::UnknownPacket => "UNKNOWN_PACKET: no definition for this APID".into(),
        Anomaly::BadSecondaryHeader => {
            "BAD_SECONDARY_HEADER: flag or length disagrees with the dictionary".into()
        }
        Anomaly::FieldOutOfBounds { field } => {
            format!("FIELD_OUT_OF_BOUNDS: field #{field} lies past the end of the packet")
        }
        Anomaly::Malformed => "MALFORMED: truncated or invalid data".into(),
        Anomaly::VcFrameGap {
            vcid,
            expected,
            received,
        } => format!("VC_FRAME_GAP: VC {vcid} expected frame {expected}, got {received}"),
        Anomaly::VcDiscarded { vcid, octets } => {
            format!("VC_DISCARDED: VC {vcid} dropped {octets} octets while resynchronising")
        }
        Anomaly::TerminatorMissing { field } => format!(
            "TERMINATOR_MISSING: member #{field} reached its cap without the terminator octet"
        ),
        Anomaly::PartialTail { field } => format!(
            "PARTIAL_TAIL: member #{field}'s remaining bits did not fill a whole element — the tail was dropped"
        ),
    }
}

struct Ctx<'d> {
    dict: Option<&'d Dictionary>,
    decoder: Option<Decoder<'d>>,
    out: Explanation,
}

impl<'d> Ctx<'d> {
    fn new(dict: Option<&'d Dictionary>) -> Self {
        Self {
            dict,
            decoder: dict.map(Decoder::new),
            out: Explanation::default(),
        }
    }

    fn packet(&mut self, p: &SpacePacket<'_>, base: Option<usize>, label: &str) {
        let h = p.header;
        let decoded = self
            .decoder
            .as_mut()
            .map(|d| d.decode_packet(p, base.unwrap_or(0)));
        let def = decoded.as_ref().and_then(|d| d.definition);
        let def_name = def.map(|d| d.name().to_string());
        let w0 = u16::from_be_bytes([p.raw[0], p.raw[1]]) as u64;
        let w1 = u16::from_be_bytes([p.raw[2], p.raw[3]]) as u64;
        let mut rows = Vec::new();
        rows.push(row(0, 3, w0 >> 13, "version", format!("{}", h.version)));
        rows.push(row(
            3,
            1,
            h.is_telecommand as u64,
            "type",
            (if h.is_telecommand {
                "TC (telecommand)"
            } else {
                "TM (telemetry)"
            })
            .into(),
        ));
        rows.push(row(
            4,
            1,
            h.has_secondary_header as u64,
            "secondary header flag",
            (if h.has_secondary_header {
                "present"
            } else {
                "absent"
            })
            .into(),
        ));
        let apid_meaning = match (&def_name, h.is_idle()) {
            (_, true) => " idle packet".into(),
            (Some(n), _) => format!(" {n}"),
            (None, _) if self.dict.is_some() => " (not in dictionary)".into(),
            _ => String::new(),
        };
        rows.push(row(
            5,
            11,
            h.apid as u64,
            "APID",
            format!("0x{:03X} = {}{apid_meaning}", h.apid, h.apid),
        ));
        rows.push(row(
            16,
            2,
            w1 >> 14,
            "sequence flags",
            seq_flags_text(h.seq_flags).into(),
        ));
        rows.push(row(
            18,
            14,
            h.seq_count as u64,
            if h.is_telecommand {
                "packet name / sequence count"
            } else {
                "sequence count"
            },
            h.seq_count.to_string(),
        ));
        rows.push(row(
            32,
            16,
            h.data_length_field as u64,
            "packet data length",
            format!(
                "{} → data field is {} octets (packet {} octets)",
                h.data_length_field,
                h.data_length_field as usize + 1,
                p.raw.len()
            ),
        ));
        let title = match &def_name {
            Some(n) => format!("{label}: {n} — primary header"),
            None => format!("{label} — primary header"),
        };
        self.out.sections.push(Section {
            title,
            base_octet: base,
            rows,
        });

        let Some(dict) = self.dict else { return };
        let time_code = dict.mission.time_code.as_ref();
        /// `(member index, name, bit offset, type, type ref, length source, condition, expr)`.
        type MemberRow<'a> = (
            usize,
            &'a str,
            u32,
            DataType,
            Option<&'a TypeRef>,
            Option<&'a LenSource>,
            Option<&'a Cond>,
            Option<&'a Expr>,
        );
        let (sh, crc, fields): (SecondaryHeader, bool, Vec<MemberRow<'_>>) = match def {
            Some(Definition::Telemetry(pk)) => (
                pk.secondary_header,
                pk.crc,
                pk.fields
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        (
                            i,
                            f.name.as_str(),
                            f.offset_bits,
                            f.ty,
                            f.type_ref.as_ref(),
                            f.length.as_ref(),
                            f.if_.as_ref(),
                            f.expr.as_ref(),
                        )
                    })
                    .collect(),
            ),
            Some(Definition::Command(c)) => (
                c.secondary_header,
                false,
                c.args
                    .iter()
                    .enumerate()
                    .map(|(i, a)| {
                        (
                            i,
                            a.name.as_str(),
                            a.offset_bits,
                            a.ty,
                            a.type_ref.as_ref(),
                            a.length.as_ref(),
                            a.if_.as_ref(),
                            None,
                        )
                    })
                    .collect(),
            ),
            None => (SecondaryHeader::None, false, Vec::new()),
        };
        let sh_len = sh.len(time_code);
        let sec_base = base.map(|b| b + PRIMARY_HEADER_LEN);

        // Secondary header.
        if sh == SecondaryHeader::PusTmV2 && h.has_secondary_header {
            if let Some(t) = PusTmHeader::parse(p.data, time_code.map_or(0, TimeCode::len)) {
                let mut rows = Vec::from([
                    row(
                        0,
                        4,
                        t.pus_version as u64,
                        "PUS version",
                        format!("{}", t.pus_version),
                    ),
                    row(
                        4,
                        4,
                        t.time_reference_status as u64,
                        "time reference status",
                        format!("{}", t.time_reference_status),
                    ),
                    row(
                        8,
                        8,
                        t.service as u64,
                        "service type",
                        format!("{}", t.service),
                    ),
                    row(
                        16,
                        8,
                        t.subservice as u64,
                        "message subtype",
                        format!("{}", t.subservice),
                    ),
                    row(
                        24,
                        16,
                        t.message_type_counter as u64,
                        "message type counter",
                        format!("{}", t.message_type_counter),
                    ),
                    row(
                        40,
                        16,
                        t.destination_id as u64,
                        "destination id",
                        format!("{}", t.destination_id),
                    ),
                ]);
                if let Some(tc) = time_code {
                    let w = (t.time.len() * 8) as u32;
                    let value = match time::decode(tc, t.time) {
                        Some(ot) => format!(
                            "{} s after epoch → {}",
                            eng_text(ot.since_epoch_ns as f64 / 1e9),
                            time::format_tai(ot.tai_ns)
                        ),
                        None => "undecodable".into(),
                    };
                    rows.push(Row {
                        bit: 56,
                        width: w,
                        bits: bytes_hex(t.time),
                        name: "onboard time".into(),
                        value,
                        problem: None,
                    });
                }
                self.out.sections.push(Section {
                    title: "PUS-C TM secondary header".into(),
                    base_octet: sec_base,
                    rows,
                });
            }
        } else if sh == SecondaryHeader::PusTcV2 && h.has_secondary_header {
            if let Some(t) = PusTcHeader::parse(p.data) {
                self.out.sections.push(Section {
                    title: "PUS-C TC secondary header".into(),
                    base_octet: sec_base,
                    rows: Vec::from([
                        row(
                            0,
                            4,
                            t.pus_version as u64,
                            "PUS version",
                            format!("{}", t.pus_version),
                        ),
                        row(
                            4,
                            4,
                            t.ack_flags as u64,
                            "acknowledgement flags",
                            format!("{:04b}", t.ack_flags),
                        ),
                        row(
                            8,
                            8,
                            t.service as u64,
                            "service type",
                            format!("{}", t.service),
                        ),
                        row(
                            16,
                            8,
                            t.subservice as u64,
                            "message subtype",
                            format!("{}", t.subservice),
                        ),
                        row(
                            24,
                            16,
                            t.source_id as u64,
                            "source id",
                            format!("{}", t.source_id),
                        ),
                    ]),
                });
            }
        }

        // Application data.
        let Some(decoded) = decoded else { return };
        let user_end = if crc {
            p.data.len().saturating_sub(2)
        } else {
            p.data.len()
        };
        let user = p.data.get(sh_len.min(user_end)..user_end).unwrap_or(&[]);
        if !fields.is_empty() {
            let mut rows = Vec::new();
            let mut order = fields.clone();
            // Wire members by offset; derived members (no span) last, in
            // declaration order.
            order.sort_by_key(|f| (f.6.is_some(), f.2));
            let mut cursor: u64 = 0;
            for (i, name, off, ty, tref, length, cond, expr) in order {
                if let Some(e) = expr {
                    let v = decoded.values.iter().find(|v| v.name == name);
                    let (value, problem) = match v {
                        Some(v) => {
                            let mut s = format!("{} {} ← {e}", raw_text(&v.raw), ty);
                            if let Some(st) = v.state {
                                let _ = write!(s, " → {st}");
                            }
                            if let Some(eng) = v.eng {
                                if eng != v.raw.as_f64() {
                                    let _ = write!(s, " → {}", eng_text(eng));
                                }
                                if let Some(u) = v.unit {
                                    let _ = write!(s, " {u}");
                                }
                            }
                            if let Some(l) = v.limit {
                                let _ = write!(s, " [{}]", l.as_str());
                            }
                            (s, None)
                        }
                        None => {
                            let unmet = cond.and_then(|c| {
                                decoded
                                    .values
                                    .iter()
                                    .find(|v| v.name == c.member.as_str() && v.index.is_none())
                                    .and_then(|v| v.raw.as_i128())
                                    .filter(|&v| !c.test(v))
                                    .map(|_| c)
                            });
                            match unmet {
                                Some(c) => (format!("(not present — if {c})"), None),
                                None => (format!("(absent — expr {e})"), None),
                            }
                        }
                    };
                    rows.push(Row {
                        bit: cursor,
                        width: 0,
                        bits: String::new(),
                        name: name.into(),
                        value,
                        problem,
                    });
                    continue;
                }
                let off = off as u64;
                if off > cursor {
                    let gap = (off - cursor) as u32;
                    let v = crate::bits::read_bits(user, cursor, gap.min(64)).unwrap_or(0);
                    rows.push(row(cursor, gap, v, "(spare)", String::new()));
                }
                let span = dict.member_bits(ty, tref);
                cursor = cursor.max(off + span);
                // A record member's decoded values are its leaves —
                // `position.x`, `history[2].z` — matched by prefix.
                let is_record = ty == DataType::Record;
                let vals: Vec<&crate::decode::Value<'_>> = if is_record {
                    let p1 = alloc::format!("{name}.");
                    let p2 = alloc::format!("{name}[");
                    decoded
                        .values
                        .iter()
                        .filter(|v| {
                            v.name.starts_with(p1.as_str()) || v.name.starts_with(p2.as_str())
                        })
                        .collect()
                } else {
                    decoded.values.iter().filter(|v| v.name == name).collect()
                };
                if vals.is_empty() {
                    let oob = decoded.anomalies.iter().any(
                        |a| matches!(a, crate::decode::Anomaly::FieldOutOfBounds { field } if *field == i),
                    );
                    // A conditional member with no values whose condition
                    // does not hold is simply absent — not an error.
                    let absent = cond.and_then(|c| {
                        decoded
                            .values
                            .iter()
                            .find(|v| v.name == c.member.as_str() && v.index.is_none())
                            .and_then(|v| v.raw.as_i128())
                            .filter(|&v| !c.test(v))
                            .map(|_| c)
                    });
                    let (value, problem) = match (absent, oob, length) {
                        (Some(c), _, _) => (format!("(not present — if {c})"), None),
                        (None, false, Some(LenSource::Member(n))) => {
                            (format!("(0 elements — len {n})"), None)
                        }
                        (None, false, Some(LenSource::RestOfPacket)) => {
                            ("(0 octets — len packet)".into(), None)
                        }
                        (None, oob, _) => (
                            String::new(),
                            oob.then(|| "past the end of the packet".into()),
                        ),
                    };
                    rows.push(Row {
                        bit: off,
                        width: span.min(u32::MAX as u64) as u32,
                        bits: String::new(),
                        name: name.into(),
                        value,
                        problem,
                    });
                    continue;
                }
                for v in vals {
                    // A record leaf resolves its own wire place through the
                    // dotted key; scalars/arrays keep member-relative math.
                    let place = if is_record {
                        match def {
                            Some(Definition::Telemetry(pk)) => {
                                dict.resolve_path(&pk.fields, v.name.as_ref())
                            }
                            Some(Definition::Command(c)) => {
                                dict.resolve_path(&c.args, v.name.as_ref())
                            }
                            None => None,
                        }
                    } else {
                        None
                    };
                    if is_record && place.is_none() {
                        continue;
                    }
                    let (voff, vwidth, vty) = match place {
                        Some(p) => (
                            p.offset_bits as u64,
                            dict.member_bits(p.ty, p.type_ref.as_ref()),
                            p.ty,
                        ),
                        None => {
                            let ebits = ty.elem_dtype().bits() as u64;
                            (
                                off + v.index.map_or(0, |i| i as u64) * ebits,
                                if v.index.is_some() {
                                    ebits
                                } else {
                                    ty.bits() as u64
                                },
                                ty,
                            )
                        }
                    };
                    let eoff = voff;
                    let width = vwidth.min(u32::MAX as u64) as u32;
                    let shown = width.min(64);
                    let bits_v = crate::bits::read_bits(user, eoff, shown).unwrap_or(0);
                    let mut value = format!("{} {}", raw_text(&v.raw), vty);
                    if let Some(s) = v.state {
                        let _ = write!(value, " → {s}");
                    }
                    if let Some(e) = v.eng {
                        // Only show the engineering value when calibration changed it.
                        if e != v.raw.as_f64() {
                            let _ = write!(value, " → {}", eng_text(e));
                        }
                        if let Some(u) = v.unit {
                            let _ = write!(value, " {u}");
                        }
                    }
                    let problem = match v.limit {
                        Some(LimitState::Nominal) | None => None,
                        Some(l) => Some(l.as_str().to_string()),
                    };
                    if let Some(l) = v.limit {
                        let _ = write!(value, " [{}]", l.as_str());
                    }
                    rows.push(Row {
                        bit: eoff,
                        width,
                        bits: bit_string(bits_v, shown),
                        name: if is_record {
                            v.name.to_string()
                        } else {
                            match v.index {
                                Some(i) => format!("{name}[{i}]"),
                                None => name.into(),
                            }
                        },
                        value,
                        problem,
                    });
                }
            }
            let total = user.len() as u64 * 8;
            if total > cursor {
                let gap = (total - cursor) as u32;
                let v = crate::bits::read_bits(user, cursor, gap.min(64)).unwrap_or(0);
                rows.push(row(cursor, gap, v, "(spare)", String::new()));
            }
            self.out.sections.push(Section {
                title: format!("application data ({} octets)", user.len()),
                base_octet: base.map(|b| b + PRIMARY_HEADER_LEN + sh_len),
                rows,
            });
        }

        if crc {
            if let Some((computed, received)) = check_trailing(p.raw) {
                let ok = computed == received;
                self.out.sections.push(Section {
                    title: "packet error control".into(),
                    base_octet: base.map(|b| b + p.raw.len() - 2),
                    rows: Vec::from([Row {
                        bit: 0,
                        width: 16,
                        bits: format!("0x{received:04x}"),
                        name: "CRC-16-CCITT".into(),
                        value: if ok {
                            "matches".into()
                        } else {
                            format!("computed 0x{computed:04x}")
                        },
                        problem: (!ok).then(|| "CRC_FAIL".into()),
                    }]),
                });
            }
        }
        for a in &decoded.anomalies {
            self.out
                .problems
                .push(format!("{label}: {}", anomaly_text(a)));
        }
    }

    fn packets(&mut self, bytes: &[u8]) {
        let mut n = 0;
        for (pos, r) in crate::spp::PacketIter::new(bytes) {
            match r {
                Ok(p) => {
                    self.packet(&p, Some(pos), &format!("packet {n} @ octet {pos}"));
                    n += 1;
                }
                Err(e) => self.out.problems.push(format!("octet {pos}: {e}")),
            }
        }
        if n == 0 && self.out.problems.is_empty() {
            self.out.problems.push("no data".into());
        }
    }

    fn frames(&mut self, bytes: &[u8], cfg: &FrameConfig) {
        match cfg {
            FrameConfig::Tm(c) => self.tm_frames(bytes, c),
            FrameConfig::Aos(c) => self.aos_frames(bytes, c),
            FrameConfig::Tc(c) => self.tc_frames(bytes, c),
            FrameConfig::Uslp(c) => self.uslp_frames(bytes, c),
        }
    }

    /// The ASM-scan loop skeleton shared by the frame explainers: finds the
    /// marker, reports skipped octets, and emits the ASM section. Returns the
    /// frame's offset in `bytes`.
    fn asm_at(&mut self, bytes: &[u8], pos: usize, index: usize) -> Option<usize> {
        match tm::find_asm(bytes, pos) {
            Some(a) => {
                if a != pos {
                    self.out.problems.push(format!(
                        "octet {pos}: skipped {} octets before the ASM",
                        a - pos
                    ));
                }
                self.out.sections.push(Section {
                    title: format!("frame {index} — attached sync marker"),
                    base_octet: Some(a),
                    rows: Vec::from([row(
                        0,
                        32,
                        u32::from_be_bytes(tm::ASM) as u64,
                        "ASM",
                        "0x1ACFFC1D (CCSDS 131.0-B)".into(),
                    )]),
                });
                Some(a + 4)
            }
            None => {
                self.out
                    .problems
                    .push(format!("octet {pos}: no attached sync marker found"));
                None
            }
        }
    }

    /// Feeds the extractor and narrates its events (packets decoded, gaps,
    /// discards). `vcid`/`ok` describe the frame just parsed.
    fn extract(
        &mut self,
        ex: &mut PacketExtractor,
        ev: &mut Vec<VcEvent>,
        npk: &mut usize,
        view: &VcFrameView<'_>,
        ok: bool,
        index: usize,
    ) {
        if !ok {
            self.out.problems.push(format!(
                "frame {index}: CRC_FAIL, not used for packet extraction"
            ));
            return;
        }
        ex.push(view, ev);
        for e in ev.drain(..) {
            match e {
                VcEvent::Packet(b) => {
                    if let Ok((p, _)) = SpacePacket::parse(&b) {
                        if p.header.is_idle() {
                            continue;
                        }
                        let label = format!(
                            "packet {npk} (completed in frame {index}, VC {})",
                            view.vcid
                        );
                        self.packet(&p, None, &label);
                        *npk += 1;
                    }
                }
                VcEvent::FrameGap {
                    vcid,
                    expected,
                    received,
                } => self.out.problems.push(format!(
                    "frame {index}: {}",
                    anomaly_text(&Anomaly::VcFrameGap {
                        vcid,
                        expected,
                        received,
                    })
                )),
                VcEvent::Discarded { vcid, octets } => self.out.problems.push(format!(
                    "frame {index}: {}",
                    anomaly_text(&Anomaly::VcDiscarded { vcid, octets })
                )),
            }
        }
    }

    fn tm_frames(&mut self, bytes: &[u8], cfg: &TmFrameConfig) {
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        let mut pos = 0usize;
        let mut index = 0usize;
        let mut npk = 0usize;
        while pos < bytes.len() {
            let at = if cfg.asm {
                match self.asm_at(bytes, pos, index) {
                    Some(a) => a,
                    None => break,
                }
            } else {
                pos
            };
            let frame = match TmFrame::parse(&bytes[at..], cfg) {
                Ok(f) => f,
                Err(e) => {
                    self.out
                        .problems
                        .push(format!("frame {index} @ octet {at}: {e}"));
                    break;
                }
            };
            let h: FrameHeader = frame.header;
            let w0 = u16::from_be_bytes([bytes[at], bytes[at + 1]]) as u64;
            let w2 = u16::from_be_bytes([bytes[at + 4], bytes[at + 5]]) as u64;
            let fhp = match h.first_header_pointer {
                tm::FHP_NO_PACKET_START => "0x7FF: no packet starts in this frame".into(),
                tm::FHP_IDLE => "0x7FE: idle data only".into(),
                n => format!("first packet starts at data octet {n}"),
            };
            let scid_note = match self.dict.and_then(|d| d.mission.spacecraft_id) {
                Some(id) if id == h.spacecraft_id => " (matches dictionary)".to_string(),
                Some(id) => format!(" (dictionary says {id})"),
                None => String::new(),
            };
            let mut rows = Vec::from([
                row(0, 2, w0 >> 14, "version", format!("{}", h.version)),
                row(
                    2,
                    10,
                    h.spacecraft_id as u64,
                    "spacecraft id",
                    format!("0x{:03X} = {}{scid_note}", h.spacecraft_id, h.spacecraft_id),
                ),
                row(
                    12,
                    3,
                    h.vcid as u64,
                    "virtual channel",
                    format!("{}", h.vcid),
                ),
                row(
                    15,
                    1,
                    h.ocf_flag as u64,
                    "OCF flag",
                    (if h.ocf_flag { "OCF present" } else { "no OCF" }).into(),
                ),
                row(
                    16,
                    8,
                    h.mc_frame_count as u64,
                    "master channel frame count",
                    format!("{}", h.mc_frame_count),
                ),
                row(
                    24,
                    8,
                    h.vc_frame_count as u64,
                    "virtual channel frame count",
                    format!("{}", h.vc_frame_count),
                ),
                row(
                    32,
                    1,
                    w2 >> 15,
                    "secondary header flag",
                    format!("{}", h.secondary_header_flag as u8),
                ),
                row(
                    33,
                    1,
                    (w2 >> 14) & 1,
                    "sync flag",
                    format!("{}", h.sync_flag as u8),
                ),
                row(
                    34,
                    1,
                    (w2 >> 13) & 1,
                    "packet order flag",
                    format!("{}", h.packet_order_flag as u8),
                ),
                row(
                    35,
                    2,
                    h.segment_length_id as u64,
                    "segment length id",
                    format!("{}", h.segment_length_id),
                ),
                row(
                    37,
                    11,
                    h.first_header_pointer as u64,
                    "first header pointer",
                    fhp,
                ),
            ]);
            let data_bits = (frame.data.len() * 8) as u32;
            let data_start =
                (cfg.length as usize - tm::trailer_len(cfg) - frame.data.len()) as u64 * 8;
            rows.push(Row {
                bit: data_start,
                width: data_bits,
                bits: bytes_hex(frame.data),
                name: "data field".into(),
                value: format!("{} octets", frame.data.len()),
                problem: None,
            });
            let mut tbit = data_start + data_bits as u64;
            if let Some(ocf) = frame.ocf {
                rows.push(row(
                    tbit,
                    32,
                    ocf as u64,
                    "operational control field",
                    format!("0x{ocf:08X}"),
                ));
                tbit += 32;
            }
            if let Some((computed, received)) = frame.fecf {
                let ok = computed == received;
                rows.push(Row {
                    bit: tbit,
                    width: 16,
                    bits: format!("0x{received:04x}"),
                    name: "frame error control (CRC-16)".into(),
                    value: if ok {
                        "matches".into()
                    } else {
                        format!("computed 0x{computed:04x}")
                    },
                    problem: (!ok).then(|| "CRC_FAIL".into()),
                });
            }
            self.out.sections.push(Section {
                title: format!("frame {index} — TM transfer frame ({} octets)", cfg.length),
                base_octet: Some(at),
                rows,
            });
            self.extract(
                &mut ex,
                &mut ev,
                &mut npk,
                &frame.view(),
                frame.crc_ok(),
                index,
            );
            index += 1;
            pos = at + cfg.length as usize;
        }
    }

    fn aos_frames(&mut self, bytes: &[u8], cfg: &AosFrameConfig) {
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        let mut pos = 0usize;
        let mut index = 0usize;
        let mut npk = 0usize;
        while pos < bytes.len() {
            let at = if cfg.asm {
                match self.asm_at(bytes, pos, index) {
                    Some(a) => a,
                    None => break,
                }
            } else {
                pos
            };
            let frame = match crate::aos::AosFrame::parse(&bytes[at..], cfg) {
                Ok(f) => f,
                Err(e) => {
                    self.out
                        .problems
                        .push(format!("frame {index} @ octet {at}: {e}"));
                    break;
                }
            };
            let h: crate::aos::AosHeader = frame.header;
            let fhp = match frame.first_header_pointer {
                None => "0x7FF: no packet starts in this frame".into(),
                Some(n) => format!("first packet starts at packet-zone octet {n}"),
            };
            let scid_note = match self.dict.and_then(|d| d.mission.spacecraft_id) {
                Some(id) if id == h.spacecraft_id => " (matches dictionary)".to_string(),
                Some(id) => format!(" (dictionary says {id})"),
                None => String::new(),
            };
            let mut rows = Vec::from([
                row(0, 2, h.version as u64, "version", "1 (AOS)".into()),
                row(
                    2,
                    8,
                    (h.spacecraft_id & 0xFF) as u64,
                    "spacecraft id",
                    format!(
                        "effective 0x{:03X} = {}{scid_note}",
                        h.spacecraft_id, h.spacecraft_id
                    ),
                ),
                row(
                    10,
                    6,
                    h.vcid as u64,
                    "virtual channel",
                    if h.vcid == crate::aos::IDLE_VCID {
                        "63 — only idle data".into()
                    } else {
                        format!("{}", h.vcid)
                    },
                ),
                row(
                    16,
                    24,
                    h.vc_frame_count as u64,
                    "virtual channel frame count",
                    format!("{}", h.vc_frame_count),
                ),
                row(
                    40,
                    1,
                    h.replay_flag as u64,
                    "replay flag",
                    format!("{}", h.replay_flag as u8),
                ),
                row(
                    41,
                    1,
                    h.vc_count_cycle_use as u64,
                    "count cycle use flag",
                    format!("{}", h.vc_count_cycle_use as u8),
                ),
                row(
                    42,
                    2,
                    (h.spacecraft_id >> 8) as u64,
                    "SCID extension",
                    "high bits of spacecraft id".into(),
                ),
                row(
                    44,
                    4,
                    h.vc_count_cycle as u64,
                    "VC frame count cycle",
                    format!("{}", h.vc_count_cycle),
                ),
            ]);
            let mut off = crate::aos::HEADER_LEN as u64;
            if cfg.fhec {
                rows.push(Row {
                    bit: off * 8,
                    width: 16,
                    bits: bytes_hex(&bytes[at + off as usize..at + off as usize + 2]),
                    name: "frame header error control".into(),
                    value: "not checked".into(),
                    problem: None,
                });
                off += 2;
            }
            if cfg.insert_zone > 0 {
                rows.push(Row {
                    bit: off * 8,
                    width: cfg.insert_zone as u32 * 8,
                    bits: bytes_hex(
                        &bytes[at + off as usize..at + off as usize + cfg.insert_zone as usize],
                    ),
                    name: "insert zone".into(),
                    value: format!("{} octets", cfg.insert_zone),
                    problem: None,
                });
                off += cfg.insert_zone as u64;
            }
            rows.push(row(
                off * 8,
                16,
                u16::from_be_bytes([bytes[at + off as usize], bytes[at + off as usize + 1]]) as u64,
                "M_PDU first header pointer",
                fhp,
            ));
            off += 2;
            let data_bits = (frame.data.len() * 8) as u32;
            rows.push(Row {
                bit: off * 8,
                width: data_bits,
                bits: bytes_hex(frame.data),
                name: "M_PDU packet zone".into(),
                value: format!("{} octets", frame.data.len()),
                problem: None,
            });
            let mut tbit = off * 8 + data_bits as u64;
            if let Some(ocf) = frame.ocf {
                rows.push(row(
                    tbit,
                    32,
                    ocf as u64,
                    "operational control field",
                    format!("0x{ocf:08X}"),
                ));
                tbit += 32;
            }
            if let Some((computed, received)) = frame.fecf {
                let ok = computed == received;
                rows.push(Row {
                    bit: tbit,
                    width: 16,
                    bits: format!("0x{received:04x}"),
                    name: "frame error control (CRC-16)".into(),
                    value: if ok {
                        "matches".into()
                    } else {
                        format!("computed 0x{computed:04x}")
                    },
                    problem: (!ok).then(|| "CRC_FAIL".into()),
                });
            }
            self.out.sections.push(Section {
                title: format!("frame {index} — AOS transfer frame ({} octets)", cfg.length),
                base_octet: Some(at),
                rows,
            });
            self.extract(
                &mut ex,
                &mut ev,
                &mut npk,
                &frame.view(),
                frame.crc_ok(),
                index,
            );
            index += 1;
            pos = at + cfg.length as usize;
        }
    }

    fn tc_frames(&mut self, bytes: &[u8], cfg: &crate::model::TcFrameConfig) {
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        let mut pos = 0usize;
        let mut index = 0usize;
        let mut npk = 0usize;
        while pos < bytes.len() {
            let at = if cfg.asm {
                match self.asm_at(bytes, pos, index) {
                    Some(a) => a,
                    None => break,
                }
            } else {
                pos
            };
            let (frame, used) = match crate::tc::TcFrame::parse(&bytes[at..], cfg) {
                Ok(f) => f,
                Err(e) => {
                    self.out
                        .problems
                        .push(format!("frame {index} @ octet {at}: {e}"));
                    break;
                }
            };
            let h: crate::tc::TcHeader = frame.header;
            let scid_note = match self.dict.and_then(|d| d.mission.spacecraft_id) {
                Some(id) if id == h.spacecraft_id => " (matches dictionary)".to_string(),
                Some(id) => format!(" (dictionary says {id})"),
                None => String::new(),
            };
            let type_note = match (h.bypass, h.control_command) {
                (false, false) => "type-A, sequence-controlled",
                (true, false) => "type-B, expedited",
                (false, true) => "reserved combination",
                (true, true) => "type-BC control command (no packets)",
            };
            let w0 = u16::from_be_bytes([bytes[at], bytes[at + 1]]) as u64;
            let mut rows = Vec::from([
                row(0, 2, h.version as u64, "version", "0 (TC)".into()),
                row(
                    2,
                    1,
                    h.bypass as u64,
                    "bypass flag",
                    (if h.bypass {
                        "expedited"
                    } else {
                        "sequence-controlled"
                    })
                    .into(),
                ),
                row(
                    3,
                    1,
                    h.control_command as u64,
                    "control command flag",
                    type_note.into(),
                ),
                row(
                    4,
                    2,
                    (w0 >> 10) & 0x3,
                    "reserved",
                    format!("{}", (w0 >> 10) & 0x3),
                ),
                row(
                    6,
                    10,
                    h.spacecraft_id as u64,
                    "spacecraft id",
                    format!("0x{:03X} = {}{scid_note}", h.spacecraft_id, h.spacecraft_id),
                ),
                row(
                    16,
                    6,
                    h.vcid as u64,
                    "virtual channel",
                    if h.vcid == crate::tc::IDLE_VCID {
                        "63 — only idle data".into()
                    } else {
                        format!("{}", h.vcid)
                    },
                ),
                row(
                    22,
                    10,
                    (h.length - 1) as u64,
                    "frame length field",
                    format!("{} octets (field carries length - 1)", h.length),
                ),
                row(
                    32,
                    8,
                    h.vc_frame_seq as u64,
                    "VC frame sequence",
                    format!("{}", h.vc_frame_seq),
                ),
            ]);
            let mut off = crate::tc::HEADER_LEN as u64;
            if cfg.seg_hdr {
                let flag_text = match frame.seg_seq_flags {
                    0 => "continues a packet from the previous frame".into(),
                    1 => "starts a packet that continues past this frame".into(),
                    2 => "completes a packet started in a previous frame".into(),
                    _ => "no segmentation".into(),
                };
                rows.push(row(
                    off * 8,
                    2,
                    frame.seg_seq_flags as u64,
                    "segment sequence flags",
                    flag_text,
                ));
                rows.push(row(
                    off * 8 + 2,
                    6,
                    frame.map_id as u64,
                    "MAP id",
                    format!("{}", frame.map_id),
                ));
                off += 1;
            }
            rows.push(Row {
                bit: off * 8,
                width: (frame.data.len() * 8) as u32,
                bits: bytes_hex(frame.data),
                name: "data field".into(),
                value: format!("{} octets", frame.data.len()),
                problem: None,
            });
            let tbit = off * 8 + (frame.data.len() * 8) as u64;
            if let Some((computed, received)) = frame.fecf {
                let ok = computed == received;
                rows.push(Row {
                    bit: tbit,
                    width: 16,
                    bits: format!("0x{received:04x}"),
                    name: "frame error control (CRC-16)".into(),
                    value: if ok {
                        "matches".into()
                    } else {
                        format!("computed 0x{computed:04x}")
                    },
                    problem: (!ok).then(|| "CRC_FAIL".into()),
                });
            }
            self.out.sections.push(Section {
                title: format!("frame {index} — TC transfer frame ({used} octets)"),
                base_octet: Some(at),
                rows,
            });
            self.extract(
                &mut ex,
                &mut ev,
                &mut npk,
                &frame.view(),
                frame.crc_ok(),
                index,
            );
            index += 1;
            pos = at + used;
        }
        if index == 0 && self.out.problems.is_empty() {
            self.out.problems.push("no data".into());
        }
    }

    fn uslp_frames(&mut self, bytes: &[u8], cfg: &crate::model::UslpFrameConfig) {
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        let mut pos = 0usize;
        let mut index = 0usize;
        let mut npk = 0usize;
        while pos < bytes.len() {
            let at = if cfg.asm {
                match self.asm_at(bytes, pos, index) {
                    Some(a) => a,
                    None => break,
                }
            } else {
                pos
            };
            let (frame, used) = match crate::uslp::UslpFrame::parse(&bytes[at..], cfg) {
                Ok(f) => f,
                Err(e) => {
                    self.out
                        .problems
                        .push(format!("frame {index} @ octet {at}: {e}"));
                    break;
                }
            };
            let h = frame.header;
            let scid_note = match self.dict.and_then(|d| d.mission.spacecraft_id) {
                Some(id) if id == h.spacecraft_id => " (matches dictionary)".to_string(),
                Some(id) => format!(" (dictionary says {id})"),
                None => String::new(),
            };
            let mut rows = Vec::from([
                row(0, 4, 12, "transfer frame version", "12 (USLP)".into()),
                row(
                    4,
                    16,
                    h.spacecraft_id as u64,
                    "spacecraft id",
                    format!("0x{:04X} = {}{scid_note}", h.spacecraft_id, h.spacecraft_id),
                ),
                row(
                    20,
                    1,
                    h.source_or_dest as u64,
                    "source/destination flag",
                    (if h.source_or_dest {
                        "SCID is the destination (uplink)"
                    } else {
                        "SCID is the source (downlink)"
                    })
                    .into(),
                ),
                row(
                    21,
                    6,
                    h.vcid as u64,
                    "virtual channel",
                    if h.vcid == crate::uslp::IDLE_VCID {
                        "63 — only idle data".into()
                    } else {
                        format!("{}", h.vcid)
                    },
                ),
                row(27, 4, h.map_id as u64, "MAP id", format!("{}", h.map_id)),
                row(
                    31,
                    1,
                    h.truncated as u64,
                    "end of primary header flag",
                    (if h.truncated {
                        "truncated frame — header ends here"
                    } else {
                        "primary header continues"
                    })
                    .into(),
                ),
            ]);
            let mut off = 4u64;
            if !h.truncated {
                let b6 = bytes[at + 6];
                rows.push(row(
                    32,
                    16,
                    (h.length - 1) as u64,
                    "frame length field",
                    format!("{} octets (field carries length - 1)", h.length),
                ));
                rows.push(row(
                    48,
                    1,
                    h.bypass as u64,
                    "bypass flag",
                    (if h.bypass {
                        "expedited"
                    } else {
                        "sequence-controlled"
                    })
                    .into(),
                ));
                rows.push(row(
                    49,
                    1,
                    h.control_command as u64,
                    "control command flag",
                    (if h.control_command {
                        "COP directive — no packets"
                    } else {
                        "data frame"
                    })
                    .into(),
                ));
                rows.push(row(
                    50,
                    2,
                    ((b6 >> 4) & 0x3) as u64,
                    "spare",
                    format!("{}", (b6 >> 4) & 0x3),
                ));
                rows.push(row(
                    52,
                    1,
                    h.ocf_flag as u64,
                    "OCF flag",
                    (if h.ocf_flag { "OCF present" } else { "no OCF" }).into(),
                ));
                rows.push(row(
                    53,
                    3,
                    h.vc_count_len as u64,
                    "VC frame count length",
                    format!("{} octets", h.vc_count_len),
                ));
                off += 3;
                if let Some(n) = h.vc_frame_count {
                    rows.push(row(
                        off * 8,
                        h.vc_count_len as u32 * 8,
                        n,
                        "virtual channel frame count",
                        format!("{n}"),
                    ));
                }
                off += h.vc_count_len as u64;
            }
            if !frame.insert_zone.is_empty() {
                rows.push(Row {
                    bit: off * 8,
                    width: (frame.insert_zone.len() * 8) as u32,
                    bits: bytes_hex(frame.insert_zone),
                    name: "insert zone".into(),
                    value: format!("{} octets", frame.insert_zone.len()),
                    problem: None,
                });
                off += frame.insert_zone.len() as u64;
            }
            if !h.truncated || used > off as usize {
                let rule_text = match frame.tfdz_rules {
                    0 => "000 — packets via first header pointer".into(),
                    7 => "111 — first packet at zone start".into(),
                    r => format!("{r:03b} — not a packet rule"),
                };
                rows.push(row(
                    off * 8,
                    3,
                    frame.tfdz_rules as u64,
                    "TFDZ construction rule",
                    rule_text,
                ));
                rows.push(row(
                    off * 8 + 3,
                    5,
                    frame.protocol_id as u64,
                    "protocol id",
                    if frame.protocol_id == 0 {
                        "0 — packet service".into()
                    } else {
                        format!("{}", frame.protocol_id)
                    },
                ));
                off += 1;
            }
            if frame.tfdz_rules == 0 {
                let raw =
                    u16::from_be_bytes([bytes[at + off as usize], bytes[at + off as usize + 1]]);
                let text = if frame.first_header_pointer.is_none() {
                    "0xFFFF: no packet starts in this frame".into()
                } else {
                    format!("first packet starts at data-zone octet {raw}")
                };
                rows.push(row(off * 8, 16, raw as u64, "first header pointer", text));
                off += 2;
            }
            rows.push(Row {
                bit: off * 8,
                width: (frame.data.len() * 8) as u32,
                bits: bytes_hex(frame.data),
                name: "transfer frame data zone".into(),
                value: format!("{} octets", frame.data.len()),
                problem: None,
            });
            let mut tbit = off * 8 + (frame.data.len() * 8) as u64;
            if let Some(ocf) = frame.ocf {
                rows.push(row(
                    tbit,
                    32,
                    ocf as u64,
                    "operational control field",
                    format!("0x{ocf:08X}"),
                ));
                tbit += 32;
            }
            if let Some((computed, received)) = frame.fecf {
                let ok = computed == received;
                let width = if cfg.fecf == crate::model::UslpFecf::Crc32 {
                    32
                } else {
                    16
                };
                rows.push(Row {
                    bit: tbit,
                    width,
                    bits: format!("0x{received:0width$x}", width = width as usize / 4),
                    name: if width == 32 {
                        "frame error control (Proximity CRC-32)".into()
                    } else {
                        "frame error control (CRC-16)".into()
                    },
                    value: if ok {
                        "matches".into()
                    } else {
                        format!("computed 0x{computed:0width$x}", width = width as usize / 4)
                    },
                    problem: (!ok).then(|| "CRC_FAIL".into()),
                });
            }
            self.out.sections.push(Section {
                title: format!("frame {index} — USLP transfer frame ({used} octets)"),
                base_octet: Some(at),
                rows,
            });
            self.extract(
                &mut ex,
                &mut ev,
                &mut npk,
                &frame.view(),
                frame.crc_ok(),
                index,
            );
            index += 1;
            pos = at + used;
        }
        if index == 0 && self.out.problems.is_empty() {
            self.out.problems.push("no data".into());
        }
    }
}

/// Explains `bytes` (already de-hexed). Pass a dictionary to name packets and
/// break down their parameters.
pub fn explain(bytes: &[u8], dict: Option<&Dictionary>, mode: Mode) -> Explanation {
    let mut cx = Ctx::new(dict);
    let frame_cfg = dict.and_then(|d| d.mission.frame);
    let frames = match (mode, frame_cfg) {
        (Mode::Packets, _) | (Mode::Auto, None) => None,
        (Mode::Frames, Some(cfg)) => Some(cfg),
        (Mode::Frames, None) => {
            cx.out.problems.push(
                "frames need a [mission] frame key (tm_frame, aos_frame, tc_frame, uslp_frame) in the dictionary".into(),
            );
            return cx.out;
        }
        (Mode::Auto, Some(cfg)) => {
            let unit = cfg.length() as usize + if cfg.asm() { 4 } else { 0 };
            let looks_framed = if cfg.asm() {
                bytes.starts_with(&tm::ASM)
            } else {
                !bytes.is_empty()
                    && bytes.len().is_multiple_of(unit)
                    && PrimaryHeader::parse(bytes).is_err()
            };
            looks_framed.then_some(cfg)
        }
    };
    match frames {
        Some(cfg) => cx.frames(bytes, &cfg),
        None => cx.packets(bytes),
    }
    cx.out
}

impl Explanation {
    /// Plain-text rendering, one table per section.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for sec in &self.sections {
            let _ = writeln!(s, "{}", sec.title);
            let base = sec.base_octet.map(|b| b as u64 * 8);
            for r in &sec.rows {
                let start = r.bit + base.unwrap_or(0);
                let range = if r.width <= 1 {
                    format!("{start}")
                } else {
                    format!("{start}-{}", start + r.width as u64 - 1)
                };
                let _ = write!(
                    s,
                    "  {range:>11}  {:<20}  {:<28}  {}",
                    r.bits, r.name, r.value
                );
                if let Some(p) = &r.problem {
                    let _ = write!(s, "  ⚠ {p}");
                }
                s.push('\n');
            }
            s.push('\n');
        }
        if !self.problems.is_empty() {
            let _ = writeln!(s, "problems");
            for p in &self.problems {
                let _ = writeln!(s, "  ⚠ {p}");
            }
        }
        while s.ends_with("\n\n") {
            s.pop();
        }
        s
    }

    /// JSON rendering (used by the WASM playground). Bit offsets in `rows`
    /// are absolute in the input when `base_octet` is set.
    pub fn to_json(&self) -> String {
        let mut s = String::from("{\"sections\":[");
        for (i, sec) in self.sections.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"title\":");
            json_str(&mut s, &sec.title);
            match sec.base_octet {
                Some(b) => {
                    let _ = write!(s, ",\"base_octet\":{b}");
                }
                None => s.push_str(",\"base_octet\":null"),
            }
            s.push_str(",\"rows\":[");
            for (j, r) in sec.rows.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                let _ = write!(s, "{{\"bit\":{},\"width\":{},\"bits\":", r.bit, r.width);
                json_str(&mut s, &r.bits);
                s.push_str(",\"name\":");
                json_str(&mut s, &r.name);
                s.push_str(",\"value\":");
                json_str(&mut s, &r.value);
                s.push_str(",\"problem\":");
                match &r.problem {
                    Some(p) => json_str(&mut s, p),
                    None => s.push_str("null"),
                }
                s.push('}');
            }
            s.push_str("]}");
        }
        s.push_str("],\"problems\":[");
        for (i, p) in self.problems.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            json_str(&mut s, p);
        }
        s.push_str("]}");
        s
    }
}

fn json_str(out: &mut String, v: &str) {
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_only_without_dictionary() {
        let b = [0x08, 0x64, 0xC0, 0x05, 0x00, 0x01, 0xAB, 0xCD];
        let e = explain(&b, None, Mode::Auto);
        assert_eq!(e.sections.len(), 1);
        let apid = &e.sections[0].rows[3];
        assert_eq!(apid.name, "APID");
        assert_eq!(apid.bits, "000 0110 0100");
        assert_eq!(apid.value, "0x064 = 100");
        assert!(e.problems.is_empty());
        let t = e.to_text();
        assert!(t.contains("APID"), "{t}");
    }

    #[test]
    fn truncated_input_is_a_problem() {
        let e = explain(&[0x08, 0x64, 0xC0], None, Mode::Packets);
        assert_eq!(e.problems.len(), 1);
        assert!(e
            .to_json()
            .starts_with("{\"sections\":[],\"problems\":[\"octet 0:"));
    }

    #[test]
    fn bit_strings() {
        assert_eq!(bit_string(0b101, 3), "101");
        assert_eq!(bit_string(0x1c2a, 16), "0001 1100 0010 1010");
        assert_eq!(bit_string(0x12345, 20), "0x12345");
    }
}
