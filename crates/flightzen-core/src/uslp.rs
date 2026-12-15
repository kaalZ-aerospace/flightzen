//! CCSDS 732.1-B USLP transfer frames — the unified link that carries
//! both directions. The primary header is variable (4–14 octets): a
//! 4-octet fixed part (TFVN 12, 16-bit SCID, source-or-destination flag,
//! 6-bit VCID, 4-bit MAP ID, end-of-header flag), then — unless the
//! end-of-header flag marks a *truncated* frame — a 16-bit length field
//! (stored length-1, so frames self-delimit), a flag octet (bypass,
//! control-command, OCF flag, VC-count length), and the VC frame count
//! (0–7 octets). The data field always opens with a signaling octet
//! (3-bit construction rule + 5-bit protocol identifier); construction
//! rule 000 adds a 2-octet first header pointer, rule 111 means the
//! first packet starts immediately.
//!
//! Scope, stated honestly: the packet service only — MAP IDs are read
//! and reported but every packet-zone octet is treated as packet data;
//! SDLS security, COP procedures and the bitstream/VCA services are out
//! of scope. `vc_count_octets`/`map_id`/`uplink` in the config guide
//! what `sim --frames` writes; decode reads them per frame.

use crate::crc::{crc16_ccitt, proximity_crc32};
use crate::model::{UslpFecf, UslpFrameConfig};
use crate::tm::VcFrameView;
use alloc::vec::Vec;
use core::fmt;

/// USLP transfer frame version number.
pub const VERSION: u8 = 12;
/// Virtual channel carrying only idle data.
pub const IDLE_VCID: u8 = 63;
/// Octets of the fixed part of the primary header.
pub const FIXED_HEADER_LEN: usize = 4;
/// First-header-pointer value meaning no packet starts in the frame.
pub const FHP_NO_PACKET_START: u16 = 0xFFFF;

/// Decoded USLP transfer frame header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UslpHeader {
    /// 16-bit spacecraft identifier.
    pub spacecraft_id: u16,
    /// Source-or-destination flag: `true` when the SCID is the
    /// destination (uplink), `false` when it is the source (downlink).
    pub source_or_dest: bool,
    /// 6-bit virtual channel identifier.
    pub vcid: u8,
    /// 4-bit multiplexer access point identifier.
    pub map_id: u8,
    /// End-of-primary-header flag: this is a truncated transfer frame —
    /// no length field, flags octet or VC frame count follow.
    pub truncated: bool,
    /// Bypass flag (expedited vs sequence-controlled QoS).
    pub bypass: bool,
    /// Protocol control command flag — a COP directive, not packets.
    pub control_command: bool,
    /// Operational Control Field is present.
    pub ocf_flag: bool,
    /// VC frame count width in octets (0–7) carried in the header.
    pub vc_count_len: u8,
    /// VC frame count, `None` for truncated frames and zero-length
    /// counters.
    pub vc_frame_count: Option<u64>,
    /// Total frame length in octets.
    pub length: u16,
}

/// A parsed USLP frame borrowed from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UslpFrame<'a> {
    pub header: UslpHeader,
    /// TFDF construction rules (3 bits): 0 = offset packets via the
    /// first header pointer, 7 = packets from the data-zone start.
    pub tfdz_rules: u8,
    /// USLP protocol identifier (5 bits); 0 = packet service.
    pub protocol_id: u8,
    /// Offset into `data` where the next packet starts (`None` = no
    /// packet starts here, continuation of a spanning packet).
    pub first_header_pointer: Option<u16>,
    /// Insert zone octets (skipped opaquely).
    pub insert_zone: &'a [u8],
    /// Transfer frame data zone (signaling field and FHP stripped).
    pub data: &'a [u8],
    /// Operational Control Field when flagged.
    pub ocf: Option<u32>,
    /// `(computed, received)` frame check sequence when configured.
    pub fecf: Option<(u32, u32)>,
}

impl<'a> UslpFrame<'a> {
    /// True when there is no FECF or it matches.
    pub fn crc_ok(&self) -> bool {
        self.fecf.is_none_or(|(c, r)| c == r)
    }

    /// VCID 63 (only idle data) or a protocol-control-command frame —
    /// neither carries packets.
    pub fn is_idle(&self) -> bool {
        self.header.vcid == IDLE_VCID || self.header.control_command
    }

    /// The normalized view the packet extractor consumes.
    pub fn view(&self) -> VcFrameView<'a> {
        VcFrameView {
            vcid: self.header.vcid,
            vc_frame_count: self.header.vc_frame_count,
            count_wrap: 1u64 << (self.header.vc_count_len as u64 * 8).min(63),
            first_header_pointer: if self.is_idle() {
                None
            } else {
                self.first_header_pointer
            },
            idle: self.is_idle(),
            data: self.data,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UslpError {
    /// Fewer than the frame's octets available.
    Truncated { needed: usize, available: usize },
    /// Transfer frame version is not 12 (USLP).
    BadVersion(u8),
    /// The header's length field exceeds the configured maximum.
    FrameTooLong { length: u16, max: u16 },
    /// The declared length cannot hold the configured layout.
    BadLength { length: u16, minimum: usize },
    /// A truncated frame arrived but no `truncated_length` is
    /// configured — there is no length field to walk by.
    TruncatedFrameUnconfigured,
    /// TFDF protocol identifier is not 0 (packet service).
    BadProtocolId(u8),
    /// TFDF construction rule is not 000 or 111 (packet service).
    BadConstructionRule(u8),
    /// First header pointer lands outside the data zone.
    BadFhp { pointer: u16, data: usize },
}

impl fmt::Display for UslpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => {
                write!(
                    f,
                    "truncated frame: need {needed} octets, {available} available"
                )
            }
            Self::BadVersion(v) => write!(f, "transfer frame version {v} is not 12 (USLP)"),
            Self::FrameTooLong { length, max } => {
                write!(f, "frame length {length} exceeds configured maximum {max}")
            }
            Self::BadLength { length, minimum } => {
                write!(
                    f,
                    "frame length {length} is below the structural minimum {minimum}"
                )
            }
            Self::TruncatedFrameUnconfigured => write!(
                f,
                "truncated frame received but no truncated_length is configured"
            ),
            Self::BadProtocolId(p) => {
                write!(f, "TFDF protocol id {p} is not 0 (packet service)")
            }
            Self::BadConstructionRule(r) => {
                write!(
                    f,
                    "TFDF construction rule {r} is not 000 or 111 (packet service)"
                )
            }
            Self::BadFhp { pointer, data } => {
                write!(
                    f,
                    "first header pointer {pointer} is outside the {data}-octet data zone"
                )
            }
        }
    }
}

impl<'a> UslpFrame<'a> {
    /// Parses one frame from the start of `buf` (ASM already removed) and
    /// returns it with the consumed length. Non-truncated frames declare
    /// their own length; truncated frames use `cfg.truncated_length`.
    pub fn parse(buf: &'a [u8], cfg: &UslpFrameConfig) -> Result<(Self, usize), UslpError> {
        if buf.len() < FIXED_HEADER_LEN {
            return Err(UslpError::Truncated {
                needed: FIXED_HEADER_LEN,
                available: buf.len(),
            });
        }
        let w32 = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
        let version = (w32 >> 28) as u8;
        if version != VERSION {
            return Err(UslpError::BadVersion(version));
        }
        let spacecraft_id = ((w32 >> 12) & 0xFFFF) as u16;
        let source_or_dest = (w32 >> 11) & 1 != 0;
        let vcid = ((w32 >> 5) & 0x3F) as u8;
        let map_id = ((w32 >> 1) & 0xF) as u8;
        let truncated = w32 & 1 != 0;

        let (length, bypass, control_command, ocf_flag, vc_count_len, vc_frame_count, mut off) =
            if truncated {
                let len = cfg
                    .truncated_length
                    .ok_or(UslpError::TruncatedFrameUnconfigured)?;
                (len, false, false, false, 0, None, FIXED_HEADER_LEN)
            } else {
                if buf.len() < 7 {
                    return Err(UslpError::Truncated {
                        needed: 7,
                        available: buf.len(),
                    });
                }
                let len = u16::from_be_bytes([buf[4], buf[5]]) + 1;
                if len > cfg.length {
                    return Err(UslpError::FrameTooLong {
                        length: len,
                        max: cfg.length,
                    });
                }
                let b6 = buf[6];
                let vc_count_len = b6 & 0x7;
                if buf.len() < 7 + vc_count_len as usize {
                    return Err(UslpError::Truncated {
                        needed: 7 + vc_count_len as usize,
                        available: buf.len(),
                    });
                }
                let vc_frame_count = if vc_count_len == 0 {
                    None
                } else {
                    let mut n = 0u64;
                    for i in 0..vc_count_len as usize {
                        n = (n << 8) | buf[7 + i] as u64;
                    }
                    Some(n)
                };
                (
                    len,
                    b6 & 0x80 != 0,
                    b6 & 0x40 != 0,
                    b6 & 0x08 != 0,
                    vc_count_len,
                    vc_frame_count,
                    7 + vc_count_len as usize + cfg.insert_zone as usize,
                )
            };

        let len = length as usize;
        // header + insert + signaling + ≥1 data + OCF + fecf
        let min = off + 1 + 1 + cfg.fecf.len() + if ocf_flag && !truncated { 4 } else { 0 };
        if len < min {
            return Err(UslpError::BadLength {
                length,
                minimum: min,
            });
        }
        if buf.len() < len {
            return Err(UslpError::Truncated {
                needed: len,
                available: buf.len(),
            });
        }
        let frame = &buf[..len];

        let mut end = len;
        let fecf = match cfg.fecf {
            UslpFecf::None => None,
            UslpFecf::Crc16 => {
                end -= 2;
                Some((
                    crc16_ccitt(&frame[..end]) as u32,
                    u16::from_be_bytes([frame[end], frame[end + 1]]) as u32,
                ))
            }
            UslpFecf::Crc32 => {
                end -= 4;
                Some((
                    proximity_crc32(&frame[..end]),
                    u32::from_be_bytes([
                        frame[end],
                        frame[end + 1],
                        frame[end + 2],
                        frame[end + 3],
                    ]),
                ))
            }
        };
        let ocf = if ocf_flag && !truncated {
            end -= 4;
            Some(u32::from_be_bytes([
                frame[end],
                frame[end + 1],
                frame[end + 2],
                frame[end + 3],
            ]))
        } else {
            None
        };

        let insert_zone = if truncated {
            &frame[0..0]
        } else {
            &frame[7 + vc_count_len as usize..off]
        };
        if off >= end {
            return Err(UslpError::BadLength {
                length,
                minimum: off + 1,
            });
        }
        let signaling = frame[off];
        let tfdz_rules = signaling >> 5;
        let protocol_id = signaling & 0x1F;
        if protocol_id != 0 {
            return Err(UslpError::BadProtocolId(protocol_id));
        }
        off += 1;
        let first_header_pointer = match tfdz_rules {
            0 => {
                if off + 2 > end {
                    return Err(UslpError::BadLength {
                        length,
                        minimum: off + 2,
                    });
                }
                let raw = u16::from_be_bytes([frame[off], frame[off + 1]]);
                off += 2;
                if raw == FHP_NO_PACKET_START {
                    None
                } else {
                    if raw as usize > end - off {
                        return Err(UslpError::BadFhp {
                            pointer: raw,
                            data: end - off,
                        });
                    }
                    Some(raw)
                }
            }
            7 => Some(0),
            r => return Err(UslpError::BadConstructionRule(r)),
        };

        Ok((
            Self {
                header: UslpHeader {
                    spacecraft_id,
                    source_or_dest,
                    vcid,
                    map_id,
                    truncated,
                    bypass,
                    control_command,
                    ocf_flag,
                    vc_count_len,
                    vc_frame_count,
                    length,
                },
                tfdz_rules,
                protocol_id,
                first_header_pointer,
                insert_zone,
                data: &frame[off..end],
                ocf,
                fecf,
            },
            len,
        ))
    }
}

/// Per-frame overhead leaving packet octets: fixed header (4), length
/// (2), flags (1), VC count, insert zone, signaling octet, FHP for
/// rule-000 zones (2), FECF.
pub fn overhead(cfg: &UslpFrameConfig) -> usize {
    FIXED_HEADER_LEN
        + 3
        + cfg.vc_count_octets as usize
        + cfg.insert_zone as usize
        + 3
        + cfg.fecf.len()
}

/// Builds a USLP frame (non-truncated): the variable header, insert
/// zone, data zone header (+FHP for construction rule 0), data, OCF,
/// FECF — `asm` prepends the marker. The frame's length is computed
/// from its parts; `h.length`/`h.truncated`/`h.vc_count_len` are
/// ignored.
pub fn encode_frame(
    cfg: &UslpFrameConfig,
    h: &UslpHeader,
    rules: u8,
    fhp: Option<u16>,
    data: &[u8],
) -> Vec<u8> {
    let zone_hdr = 1 + if rules == 0 { 2 } else { 0 };
    let vc_len = h.vc_frame_count.map_or(0, |_| cfg.vc_count_octets) as usize;
    let length = FIXED_HEADER_LEN
        + 2
        + 1
        + vc_len
        + cfg.insert_zone as usize
        + zone_hdr
        + data.len()
        + cfg.fecf.len();
    let mut out = Vec::with_capacity(length + 4);
    if cfg.asm {
        out.extend_from_slice(&crate::tm::ASM);
    }
    let body = out.len();
    let w32 = (VERSION as u32) << 28
        | (h.spacecraft_id as u32) << 12
        | (cfg.uplink as u32) << 11
        | (h.vcid as u32 & 0x3F) << 5
        | (h.map_id as u32 & 0xF) << 1;
    out.extend_from_slice(&w32.to_be_bytes());
    out.extend_from_slice(&((length - 1) as u16).to_be_bytes());
    out.push((h.bypass as u8) << 7 | (h.control_command as u8) << 6 | (vc_len as u8 & 0x7));
    if let Some(n) = h.vc_frame_count {
        for i in (0..vc_len).rev() {
            out.push((n >> (8 * i)) as u8);
        }
    }
    out.resize(out.len() + cfg.insert_zone as usize, 0);
    out.push(rules << 5);
    if rules == 0 {
        out.extend_from_slice(&fhp.unwrap_or(FHP_NO_PACKET_START).to_be_bytes());
    }
    out.extend_from_slice(data);
    match cfg.fecf {
        UslpFecf::None => {}
        UslpFecf::Crc16 => {
            let c = crc16_ccitt(&out[body..]);
            out.extend_from_slice(&c.to_be_bytes());
        }
        UslpFecf::Crc32 => {
            let c = proximity_crc32(&out[body..]);
            out.extend_from_slice(&c.to_be_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spp::PrimaryHeader;
    use alloc::vec;

    const CFG: UslpFrameConfig = UslpFrameConfig {
        length: 1024,
        insert_zone: 0,
        vc_count_octets: 3,
        map_id: 0,
        uplink: false,
        fecf: UslpFecf::Crc16,
        truncated_length: None,
        asm: false,
    };

    fn pkt(apid: u16, n: usize) -> Vec<u8> {
        let h = PrimaryHeader {
            version: 0,
            is_telecommand: false,
            has_secondary_header: false,
            apid,
            seq_flags: 3,
            seq_count: 0,
            data_length_field: (n - 1) as u16,
        };
        let mut v = h.encode().to_vec();
        v.extend((0..n).map(|i| i as u8));
        v
    }

    fn hdr(scid: u16, vcid: u8, map_id: u8, count: Option<u64>) -> UslpHeader {
        UslpHeader {
            spacecraft_id: scid,
            source_or_dest: false,
            vcid,
            map_id,
            truncated: false,
            bypass: false,
            control_command: false,
            ocf_flag: false,
            vc_count_len: 0,
            vc_frame_count: count,
            length: 0,
        }
    }

    #[test]
    fn frame_roundtrip() {
        let data = pkt(0x20, 10);
        let f = encode_frame(&CFG, &hdr(0xBEEF, 5, 3, Some(0xAB_CD)), 0, Some(0), &data);
        let (p, used) = UslpFrame::parse(&f, &CFG).unwrap();
        assert_eq!(used, f.len());
        assert_eq!(p.header.spacecraft_id, 0xBEEF);
        assert_eq!(p.header.vcid, 5);
        assert_eq!(p.header.map_id, 3);
        assert_eq!(p.header.vc_frame_count, Some(0xABCD));
        assert_eq!(p.header.vc_count_len, 3);
        assert_eq!(p.tfdz_rules, 0);
        assert_eq!(p.first_header_pointer, Some(0));
        assert!(p.crc_ok());
        assert_eq!(p.data, &data[..]);
    }

    #[test]
    fn rule_7_and_wide_counter() {
        let cfg = UslpFrameConfig {
            vc_count_octets: 7,
            fecf: UslpFecf::Crc32,
            ..CFG
        };
        let data = pkt(0x21, 4);
        let f = encode_frame(&cfg, &hdr(1, 2, 0, Some(0x01_0203_0405)), 7, None, &data);
        let (p, used) = UslpFrame::parse(&f, &cfg).unwrap();
        assert_eq!(used, f.len());
        assert_eq!(p.header.vc_frame_count, Some(0x01_0203_0405));
        assert_eq!(p.first_header_pointer, Some(0));
        assert!(p.crc_ok());
    }

    #[test]
    fn truncated_frame_needs_configured_length() {
        // Truncated frames have a 4-octet header then the signaling octet.
        let mut b = vec![
            0xC0, 0x00, 0x00, 0x01, // version 12, eofph=1
            0xE0, // rules 7, protocol 0
            0xAA, 0xBB, 0x00, // data
        ];
        let cfg = UslpFrameConfig {
            truncated_length: None,
            fecf: UslpFecf::None,
            ..CFG
        };
        assert_eq!(
            UslpFrame::parse(&b, &cfg).unwrap_err(),
            UslpError::TruncatedFrameUnconfigured
        );
        let cfg = UslpFrameConfig {
            truncated_length: Some(8),
            ..cfg
        };
        let (p, used) = UslpFrame::parse(&b, &cfg).unwrap();
        assert_eq!(used, 8);
        assert!(p.header.truncated);
        assert_eq!(p.header.vc_frame_count, None);
        assert_eq!(p.data, &[0xAA, 0xBB, 0x00]);
        b.push(0xCC);
        let (p, used) = UslpFrame::parse(&b, &cfg).unwrap();
        assert_eq!(used, 8);
        assert_eq!(p.data, &[0xAA, 0xBB, 0x00]);
    }

    #[test]
    fn errors_are_named_not_swallowed() {
        let f = encode_frame(&CFG, &hdr(1, 0, 0, Some(1)), 0, Some(0), &pkt(0x20, 4));
        let mut bad = f.clone();
        bad[0] = 0xB0; // version 11
        assert_eq!(
            UslpFrame::parse(&bad, &CFG).unwrap_err(),
            UslpError::BadVersion(11)
        );
        // Signaling octet at 4+2+1+vc_count_len(3) = 10.
        let mut bad = f.clone();
        bad[10] = 0x02; // rules 0, protocol id 2
        assert_eq!(
            UslpFrame::parse(&bad, &CFG).unwrap_err(),
            UslpError::BadProtocolId(2)
        );
        let mut bad = f.clone();
        bad[10] = 0x40; // rules 010 — not a packet rule
        assert_eq!(
            UslpFrame::parse(&bad, &CFG).unwrap_err(),
            UslpError::BadConstructionRule(2)
        );
    }

    #[test]
    fn a_short_buffer_cannot_overrun_the_header() {
        // A frame whose flag octet declares a 7-octet VC count needs 14
        // header octets — a shorter buffer is `Truncated`, not a panic.
        let mut b = encode_frame(&CFG, &hdr(1, 0, 0, Some(1)), 0, Some(0), &pkt(0x20, 4));
        b[6] |= 0x7;
        b.truncate(10);
        assert!(matches!(
            UslpFrame::parse(&b, &CFG).unwrap_err(),
            UslpError::Truncated { .. }
        ));
        // And a length field that can't hold the OCF it flags is
        // `BadLength`, not an underflow.
        let mut b = encode_frame(&CFG, &hdr(1, 0, 0, Some(1)), 0, Some(0), &pkt(0x20, 4));
        b[6] |= 0x08; // OCF flag — OCF needs 4 octets the length omits
        b[4..6].copy_from_slice(&12u16.to_be_bytes()); // declares 13 < 18
        assert!(matches!(
            UslpFrame::parse(&b, &CFG).unwrap_err(),
            UslpError::BadLength { .. }
        ));
    }

    #[test]
    fn fhp_outside_data_is_an_error() {
        let data = pkt(0x20, 4);
        let f = encode_frame(&CFG, &hdr(1, 0, 0, Some(1)), 0, Some(500), &data);
        assert!(matches!(
            UslpFrame::parse(&f, &CFG).unwrap_err(),
            UslpError::BadFhp { pointer: 500, .. }
        ));
    }
}
