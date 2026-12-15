//! CCSDS 732.0-B AOS transfer frames — primary header, M_PDU packet
//! service, and the parts of the frame layout a ground decoder needs.
//!
//! Scope, stated honestly: AOS frames are handled on the M_PDU path —
//! every virtual channel except 63 (the only-idle-data channel) is taken
//! to carry the 2-octet M_PDU header with its first header pointer and a
//! zone of space packets. B_PDU bitstream service and M_SDU/insert-zone
//! semantics are out of scope. When `fhec` is configured the 2-octet
//! frame header error control is skipped opaquely: FlightZen does not
//! Reed-Solomon-correct the header.

use crate::crc::crc16_ccitt;
use crate::model::AosFrameConfig;
use crate::tm::VcFrameView;
use alloc::vec::Vec;
use core::fmt;

/// AOS primary header length, without the optional error control field.
pub const HEADER_LEN: usize = 6;
/// M_PDU header: the 2-octet first header pointer field opening the data field.
pub const MPDU_HEADER_LEN: usize = 2;
/// M_PDU first header pointer: no packet starts in this frame.
pub const FHP_NO_PACKET_START: u16 = 0x7FF;
/// Virtual channel carrying only idle data.
pub const IDLE_VCID: u8 = 63;

/// Decoded AOS transfer frame primary header (CCSDS 732.0-B 4.1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AosHeader {
    /// Transfer frame version number; 0b01 for AOS.
    pub version: u8,
    /// 10-bit spacecraft id — the 8-bit field extended by the 2 signaling
    /// field bits (B-4/B-5 SCID extension, reserved spares in B-3).
    pub spacecraft_id: u16,
    /// 6-bit global virtual channel identifier suffix.
    pub vcid: u8,
    /// 24-bit virtual channel frame count.
    pub vc_frame_count: u32,
    /// Signaling field bit 7.
    pub replay_flag: bool,
    /// Signaling field bit 6: the count cycle field is meaningful.
    pub vc_count_cycle_use: bool,
    /// Signaling field low nibble: VC frame count cycle.
    pub vc_count_cycle: u8,
}

impl AosHeader {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < HEADER_LEN {
            return None;
        }
        let gvcid = u16::from_be_bytes([b[0], b[1]]);
        let sig = b[5];
        Some(Self {
            version: (gvcid >> 14) as u8,
            spacecraft_id: ((sig & 0x30) as u16) << 4 | (gvcid >> 6) & 0xFF,
            vcid: (gvcid & 0x3F) as u8,
            vc_frame_count: u32::from_be_bytes([0, b[2], b[3], b[4]]),
            replay_flag: sig & 0x80 != 0,
            vc_count_cycle_use: sig & 0x40 != 0,
            vc_count_cycle: sig & 0x0F,
        })
    }

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let gvcid = ((self.version as u16 & 0x3) << 14)
            | ((self.spacecraft_id & 0xFF) << 6)
            | (self.vcid as u16 & 0x3F);
        let sig = (self.replay_flag as u8) << 7
            | (self.vc_count_cycle_use as u8) << 6
            | (((self.spacecraft_id >> 8) as u8) & 0x3) << 4
            | (self.vc_count_cycle & 0x0F);
        let mut out = [0u8; HEADER_LEN];
        out[..2].copy_from_slice(&gvcid.to_be_bytes());
        out[2..5].copy_from_slice(&self.vc_frame_count.to_be_bytes()[1..]);
        out[5] = sig;
        out
    }
}

/// A parsed AOS frame borrowed from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AosFrame<'a> {
    pub header: AosHeader,
    /// M_PDU packet zone — insert zone and the 2-octet FHP field stripped.
    pub data: &'a [u8],
    /// Offset into `data` where the first packet starts; `None` when no
    /// packet header begins in this frame (FHP 0x7FF).
    pub first_header_pointer: Option<u16>,
    pub ocf: Option<u32>,
    /// `(computed, received)` FECF, when present.
    pub fecf: Option<(u16, u16)>,
}

impl<'a> AosFrame<'a> {
    /// True when there is no FECF or it matches.
    pub fn crc_ok(&self) -> bool {
        self.fecf.is_none_or(|(c, r)| c == r)
    }

    /// VCID 63: the channel carries only idle data.
    pub fn is_idle(&self) -> bool {
        self.header.vcid == IDLE_VCID
    }

    /// The normalized view the packet extractor consumes.
    pub fn view(&self) -> VcFrameView<'a> {
        VcFrameView {
            vcid: self.header.vcid,
            vc_frame_count: Some(self.header.vc_frame_count as u64),
            count_wrap: 1 << 24,
            first_header_pointer: self.first_header_pointer,
            idle: self.is_idle(),
            data: self.data,
        }
    }
}

/// Octets after the data field: OCF (4) and FECF (2) as configured.
pub fn trailer_len(cfg: &AosFrameConfig) -> usize {
    (if cfg.ocf { 4 } else { 0 }) + (if cfg.fecf { 2 } else { 0 })
}

/// Octets the frame spends on everything but the packet zone: primary
/// header, FHEC, insert zone, M_PDU header and the trailer.
pub fn overhead(cfg: &AosFrameConfig) -> usize {
    HEADER_LEN
        + if cfg.fhec { 2 } else { 0 }
        + cfg.insert_zone as usize
        + MPDU_HEADER_LEN
        + trailer_len(cfg)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AosError {
    /// Buffer shorter than the configured frame length.
    Truncated { needed: usize, available: usize },
    /// Transfer frame version is not 1 (AOS).
    BadVersion(u8),
    /// Config is inconsistent (frame too short for header and trailer).
    BadConfig,
}

impl fmt::Display for AosError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => {
                write!(
                    f,
                    "truncated frame: need {needed} octets, {available} available"
                )
            }
            Self::BadVersion(v) => write!(f, "transfer frame version {v} is not 1 (AOS)"),
            Self::BadConfig => f.write_str("frame length too short for header and trailer"),
        }
    }
}

impl<'a> AosFrame<'a> {
    /// Parses one frame of `cfg.length` octets from the start of `buf`
    /// (ASM already removed).
    pub fn parse(buf: &'a [u8], cfg: &AosFrameConfig) -> Result<Self, AosError> {
        let len = cfg.length as usize;
        if len < overhead(cfg) {
            return Err(AosError::BadConfig);
        }
        if buf.len() < len {
            return Err(AosError::Truncated {
                needed: len,
                available: buf.len(),
            });
        }
        let frame = &buf[..len];
        let header = AosHeader::parse(frame).ok_or(AosError::BadConfig)?;
        if header.version != 1 {
            return Err(AosError::BadVersion(header.version));
        }
        let mut end = len;
        let fecf = if cfg.fecf {
            end -= 2;
            Some((
                crc16_ccitt(&frame[..end]),
                u16::from_be_bytes([frame[end], frame[end + 1]]),
            ))
        } else {
            None
        };
        let ocf = if cfg.ocf {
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
        let mut start = HEADER_LEN + if cfg.fhec { 2 } else { 0 } + cfg.insert_zone as usize;
        // M_PDU header: first header pointer relative to the packet zone
        // (the octets right after this field).
        let fhp_raw = u16::from_be_bytes([frame[start], frame[start + 1]]) & 0x7FF;
        start += MPDU_HEADER_LEN;
        let first_header_pointer = (fhp_raw != FHP_NO_PACKET_START).then_some(fhp_raw);
        Ok(Self {
            header,
            data: &frame[start..end],
            first_header_pointer,
            ocf,
            fecf,
        })
    }
}

/// Builds an AOS frame around a packet-zone chunk: primary header, FHEC
/// placeholder, insert zone, M_PDU header, data (zero-padded to the zone),
/// OCF, FECF — `asm` prepends the marker.
pub fn encode_frame(cfg: &AosFrameConfig, header: &AosHeader, fhp: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(cfg.length as usize + 4);
    if cfg.asm {
        out.extend_from_slice(&crate::tm::ASM);
    }
    let body = out.len();
    out.extend_from_slice(&header.encode());
    if cfg.fhec {
        out.extend_from_slice(&[0, 0]);
    }
    out.resize(out.len() + cfg.insert_zone as usize, 0);
    out.extend_from_slice(&(fhp & 0x7FF).to_be_bytes());
    out.extend_from_slice(data);
    let zone_end = body + cfg.length as usize - trailer_len(cfg);
    if out.len() < zone_end {
        out.resize(zone_end, 0);
    }
    if cfg.ocf {
        out.extend_from_slice(&[0, 0, 0, 0]);
    }
    if cfg.fecf {
        let c = crc16_ccitt(&out[body..]);
        out.extend_from_slice(&c.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spp::PrimaryHeader;

    const CFG: AosFrameConfig = AosFrameConfig {
        length: 34,
        insert_zone: 0,
        fhec: false,
        ocf: false,
        fecf: true,
        asm: false,
    };

    fn header(count: u32) -> AosHeader {
        AosHeader {
            version: 1,
            spacecraft_id: 0x2AB,
            vcid: 5,
            vc_frame_count: count,
            replay_flag: false,
            vc_count_cycle_use: false,
            vc_count_cycle: 0,
        }
    }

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

    #[test]
    fn header_roundtrip() {
        let h = AosHeader {
            version: 1,
            spacecraft_id: 0x2AB,
            vcid: 63,
            vc_frame_count: 0xABCDEF,
            replay_flag: true,
            vc_count_cycle_use: true,
            vc_count_cycle: 9,
        };
        let p = AosHeader::parse(&h.encode()).unwrap();
        assert_eq!(p, h);
        // The 10-bit SCID spans the GVCID low byte and the signaling field.
        assert_eq!(p.spacecraft_id, 0x2AB);
    }

    #[test]
    fn frame_parse_and_crc() {
        let payload = pkt(0x10, 10);
        let f = encode_frame(&CFG, &header(0x010203), 0, &payload);
        let a = AosFrame::parse(&f, &CFG).unwrap();
        assert_eq!(a.header.vc_frame_count, 0x010203);
        assert_eq!(a.header.spacecraft_id, 0x2AB);
        assert_eq!(a.first_header_pointer, Some(0));
        assert_eq!(a.data.len(), 34 - overhead(&CFG));
        assert!(a.crc_ok());
        let mut bad = f.clone();
        bad[12] ^= 1;
        assert!(!AosFrame::parse(&bad, &CFG).unwrap().crc_ok());
    }

    #[test]
    fn insert_zone_and_fhec_offset_the_zone() {
        let cfg = AosFrameConfig {
            insert_zone: 4,
            fhec: true,
            ..CFG
        };
        let payload = pkt(0x10, 10);
        let f = encode_frame(&cfg, &header(1), 0, &payload);
        let a = AosFrame::parse(&f, &cfg).unwrap();
        assert_eq!(&a.data[..4], &payload[..4]);
    }

    #[test]
    fn idle_channel_and_no_packet_start() {
        let mut h = header(0);
        h.vcid = IDLE_VCID;
        let f = encode_frame(&CFG, &h, FHP_NO_PACKET_START, &[0xFF; 10]);
        let a = AosFrame::parse(&f, &CFG).unwrap();
        assert!(a.is_idle());
        assert_eq!(a.first_header_pointer, None);
    }

    #[test]
    fn version_checked() {
        let mut h = header(0);
        h.version = 0;
        let f = encode_frame(&CFG, &h, 0, &[0; 10]);
        assert_eq!(AosFrame::parse(&f, &CFG), Err(AosError::BadVersion(0)));
    }

    #[test]
    fn extraction_spans_frames_and_gaps() {
        use crate::tm::{PacketExtractor, VcEvent};
        let cfg = AosFrameConfig { length: 32, ..CFG };
        let zone = 32 - overhead(&cfg); // 22 octets
        let a = pkt(0x10, 20); // 26 octets: spans frames 1 and 2
        let b = pkt(0x11, 2); // 8 octets, starts at zone offset 6
        let idle = pkt(0x7FF, 4); // 10 octets of idle fill closing the zone
        let mut stream = a.clone();
        stream.extend_from_slice(&b);
        stream.extend_from_slice(&idle);
        // Frame 1: zone = stream[..22]; frame 2: 4 octets of `a` tail, then
        // `b` at zone offset 4, then the idle packet.
        let f1 = encode_frame(&cfg, &header(0), 0, &stream[..zone]);
        let tail = stream[zone..].to_vec();
        let fhp = (a.len() - zone) as u16;
        let f2 = encode_frame(&cfg, &header(1), fhp, &tail);
        // Frame 3 skips a sequence number: gap + resync.
        let f4 = encode_frame(&cfg, &header(3), 0, &pkt(0x12, 4));
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        for f in [&f1, &f2, &f4] {
            ex.push(&AosFrame::parse(f, &cfg).unwrap().view(), &mut ev);
        }
        assert_eq!(ev[0], VcEvent::Packet(a));
        assert_eq!(ev[1], VcEvent::Packet(b.clone()));
        assert_eq!(ev[2], VcEvent::Packet(idle));
        assert_eq!(
            ev[3],
            VcEvent::FrameGap {
                vcid: 5,
                expected: 2,
                received: 3
            }
        );
        assert_eq!(ev[4], VcEvent::Packet(pkt(0x12, 4)));
    }

    #[test]
    fn idle_frames_are_skipped_not_counted() {
        use crate::tm::PacketExtractor;
        let mut h = header(0);
        h.vcid = IDLE_VCID;
        let f = encode_frame(&CFG, &h, FHP_NO_PACKET_START, &[0xFF; 10]);
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        ex.push(&AosFrame::parse(&f, &CFG).unwrap().view(), &mut ev);
        assert!(ev.is_empty());
    }
}
