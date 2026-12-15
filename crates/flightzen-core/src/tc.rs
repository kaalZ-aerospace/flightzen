//! CCSDS 232.0-B TC telecommand transfer frames — the uplink counterpart
//! to `tm`/`aos`. The 5-octet primary header declares its own frame
//! length (10 bits, value = length - 1), so a capture is walked frame by
//! frame rather than by a configured stride.
//!
//! Scope, stated honestly: packet extraction works the way the protocol
//! walks packets — there is no first header pointer, boundaries come from
//! each packet's own length field. The optional segment header (sequence
//! flags + MAP ID) governs whether the data field *starts* inside a
//! continuing packet (seq flags 00/10 — appended only when a partial
//! packet is pending) or at a packet boundary (01/11). CLTU coding
//! (0xEB90 marker, BCH) is physical-layer and out of scope, like FEC.

use crate::crc::crc16_ccitt;
use crate::model::TcFrameConfig;
use crate::tm::VcFrameView;
use alloc::vec::Vec;
use core::fmt;

/// TC primary header length.
pub const HEADER_LEN: usize = 5;
/// Segment header length when configured.
pub const SEGMENT_HEADER_LEN: usize = 1;
/// Virtual channel carrying only idle data.
pub const IDLE_VCID: u8 = 63;

/// Decoded TC transfer frame primary header (CCSDS 232.0-B 4.1.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcHeader {
    /// Transfer frame version number; 0b00 for TC.
    pub version: u8,
    /// Bypass flag: 0 = sequence-controlled (type-A), 1 = expedited (type-B).
    pub bypass: bool,
    /// Control command flag: 1 = BC frame carrying a COP directive
    /// (unlock / set V(R)), not packets.
    pub control_command: bool,
    /// 10-bit spacecraft identifier.
    pub spacecraft_id: u16,
    /// 6-bit virtual channel identifier.
    pub vcid: u8,
    /// Frame length in octets (the field carries length - 1).
    pub length: u16,
    /// 8-bit virtual channel frame sequence number.
    pub vc_frame_seq: u8,
}

impl TcHeader {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < HEADER_LEN {
            return None;
        }
        let w0 = u16::from_be_bytes([b[0], b[1]]);
        let w1 = u16::from_be_bytes([b[2], b[3]]);
        Some(Self {
            version: (w0 >> 14) as u8,
            bypass: w0 & 0x2000 != 0,
            control_command: w0 & 0x1000 != 0,
            spacecraft_id: w0 & 0x3FF,
            vcid: (w1 >> 10) as u8,
            length: (w1 & 0x3FF) + 1,
            vc_frame_seq: b[4],
        })
    }

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let w0 = ((self.version as u16 & 0x3) << 14)
            | (self.bypass as u16) << 13
            | (self.control_command as u16) << 12
            | (self.spacecraft_id & 0x3FF);
        // The field is 10 bits carrying length-1: 0 would underflow and
        // >1024 would wrap — clamp instead of emitting a corrupt header.
        let w1 = ((self.vcid as u16 & 0x3F) << 10) | (self.length.clamp(1, 1024) - 1);
        let mut out = [0u8; HEADER_LEN];
        out[..2].copy_from_slice(&w0.to_be_bytes());
        out[2..4].copy_from_slice(&w1.to_be_bytes());
        out[4] = self.vc_frame_seq;
        out
    }
}

/// A parsed TC frame borrowed from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcFrame<'a> {
    pub header: TcHeader,
    /// Segment header sequence flags (0..3), when `cfg.seg_hdr`.
    pub seg_seq_flags: u8,
    /// Segment header MAP ID (6 bits), when `cfg.seg_hdr`.
    pub map_id: u8,
    /// Transfer frame data field (segment header stripped).
    pub data: &'a [u8],
    /// `(computed, received)` FECF, when present.
    pub fecf: Option<(u16, u16)>,
}

impl<'a> TcFrame<'a> {
    /// True when there is no FECF or it matches.
    pub fn crc_ok(&self) -> bool {
        self.fecf.is_none_or(|(c, r)| c == r)
    }

    /// VCID 63 (only idle data) or a control-command frame — neither
    /// carries packets.
    pub fn is_idle(&self) -> bool {
        self.header.vcid == IDLE_VCID || self.header.control_command
    }

    /// The normalized view the packet extractor consumes. TC has no first
    /// header pointer — packets are walked from the data start and may
    /// continue into the next frame. A continuing segment (flags 00/10)
    /// maps to `None` (append when a partial packet is pending); a fresh
    /// start (01/11, or no segment header) maps to `Some(0)` which also
    /// reports any stranded partial as discarded.
    pub fn view(&self) -> VcFrameView<'a> {
        let first_header_pointer =
            if self.is_idle() || self.seg_seq_flags == 0 || self.seg_seq_flags == 2 {
                None
            } else {
                Some(0)
            };
        VcFrameView {
            vcid: self.header.vcid,
            vc_frame_count: Some(self.header.vc_frame_seq as u64),
            count_wrap: 256,
            first_header_pointer,
            idle: self.is_idle(),
            data: self.data,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcError {
    /// Fewer than the primary header's octets available.
    Truncated { needed: usize, available: usize },
    /// Transfer frame version is not 0 (TC).
    BadVersion(u8),
    /// The header's length field exceeds the configured maximum.
    FrameTooLong { length: u16, max: u16 },
    /// The declared length cannot hold the configured layout.
    BadLength { length: u16, minimum: usize },
}

impl fmt::Display for TcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => {
                write!(
                    f,
                    "truncated frame: need {needed} octets, {available} available"
                )
            }
            Self::BadVersion(v) => write!(f, "transfer frame version {v} is not 0 (TC)"),
            Self::FrameTooLong { length, max } => {
                write!(f, "frame length {length} exceeds configured maximum {max}")
            }
            Self::BadLength { length, minimum } => {
                write!(
                    f,
                    "frame length {length} is below the structural minimum {minimum}"
                )
            }
        }
    }
}

impl<'a> TcFrame<'a> {
    /// Parses one frame from the start of `buf` (ASM already removed).
    /// The frame's own header length field bounds it; `cfg.length` is the
    /// configured maximum.
    pub fn parse(buf: &'a [u8], cfg: &TcFrameConfig) -> Result<(Self, usize), TcError> {
        let header = TcHeader::parse(buf).ok_or(TcError::Truncated {
            needed: HEADER_LEN,
            available: buf.len(),
        })?;
        if header.version != 0 {
            return Err(TcError::BadVersion(header.version));
        }
        if header.length > cfg.length {
            return Err(TcError::FrameTooLong {
                length: header.length,
                max: cfg.length,
            });
        }
        let len = header.length as usize;
        let min = HEADER_LEN + if cfg.seg_hdr { 1 } else { 0 } + if cfg.fecf { 2 } else { 0 };
        if len < min {
            // The declared length cannot hold the configured layout —
            // this is a bad frame, not a short buffer.
            return Err(TcError::BadLength {
                length: header.length,
                minimum: min,
            });
        }
        if buf.len() < len {
            return Err(TcError::Truncated {
                needed: len,
                available: buf.len(),
            });
        }
        let frame = &buf[..len];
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
        let mut start = HEADER_LEN;
        let (seg_seq_flags, map_id) = if cfg.seg_hdr {
            seg_seq_flags_and_map(frame[start])
        } else {
            (3, 0)
        };
        if cfg.seg_hdr {
            start += SEGMENT_HEADER_LEN;
        }
        Ok((
            Self {
                header,
                seg_seq_flags,
                map_id,
                data: &frame[start..end],
                fecf,
            },
            len,
        ))
    }
}

fn seg_seq_flags_and_map(b: u8) -> (u8, u8) {
    (b >> 6, b & 0x3F)
}

/// Builds a TC frame: primary header, optional segment header, data,
/// FECF — `asm` prepends the marker.
pub fn encode_frame(
    cfg: &TcFrameConfig,
    header: &TcHeader,
    seg_flags: u8,
    map_id: u8,
    data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(header.length as usize + 4);
    if cfg.asm {
        out.extend_from_slice(&crate::tm::ASM);
    }
    let body = out.len();
    out.extend_from_slice(&header.encode());
    if cfg.seg_hdr {
        out.push((seg_flags & 0x3) << 6 | (map_id & 0x3F));
    }
    out.extend_from_slice(data);
    let zone_end = (body + header.length as usize).saturating_sub(if cfg.fecf { 2 } else { 0 });
    if out.len() < zone_end {
        out.resize(zone_end, 0);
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

    const CFG: TcFrameConfig = TcFrameConfig {
        length: 64,
        fecf: true,
        asm: false,
        seg_hdr: false,
    };

    fn header(seq: u8) -> TcHeader {
        TcHeader {
            version: 0,
            bypass: false,
            control_command: false,
            spacecraft_id: 0x2AB,
            vcid: 5,
            length: 64,
            vc_frame_seq: seq,
        }
    }

    fn pkt(apid: u16, n: usize) -> Vec<u8> {
        let h = PrimaryHeader {
            version: 0,
            is_telecommand: true,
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
        let h = TcHeader {
            version: 0,
            bypass: true,
            control_command: true,
            spacecraft_id: 0x3FF,
            vcid: 63,
            length: 1024,
            vc_frame_seq: 0xAB,
        };
        assert_eq!(TcHeader::parse(&h.encode()), Some(h));
    }

    #[test]
    fn frame_self_delimits() {
        let mut h = header(9);
        h.length = 20;
        let mut stream = encode_frame(&CFG, &h, 3, 0, &pkt(0x20, 7));
        stream.extend_from_slice(&[0xAA; 50]);
        let (f, used) = TcFrame::parse(&stream, &CFG).unwrap();
        assert_eq!(used, 20);
        assert_eq!(f.header.vc_frame_seq, 9);
        assert!(f.crc_ok());
        assert_eq!(f.data.len(), 13);
    }

    #[test]
    fn too_long_and_bad_version_rejected() {
        let mut h = header(0);
        h.length = 1024;
        let f = encode_frame(&CFG, &h, 3, 0, &[]);
        assert_eq!(
            TcFrame::parse(&f, &CFG).unwrap_err(),
            TcError::FrameTooLong {
                length: 1024,
                max: 64
            }
        );
        let mut h = header(0);
        h.version = 1;
        let f = encode_frame(&CFG, &h, 3, 0, &[]);
        assert_eq!(
            TcFrame::parse(&f, &CFG).unwrap_err(),
            TcError::BadVersion(1)
        );
    }

    #[test]
    fn segment_header_continuation() {
        use crate::tm::{PacketExtractor, VcEvent};
        use alloc::vec;
        let cfg = TcFrameConfig {
            seg_hdr: true,
            ..CFG
        };
        // A 40-octet packet; frame 1 flags 01 (first segment) holds 30
        // octets, frame 2 flags 00 continues with the remaining 10 then
        // a full packet.
        let a = pkt(0x21, 34);
        let b = pkt(0x22, 4);
        let mut h = header(0);
        h.length = 5 + 1 + 30 + 2;
        let f1 = encode_frame(&cfg, &h, 1, 0, &a[..30]);
        let mut tail = a[30..].to_vec();
        tail.extend_from_slice(&b);
        let mut h = header(1);
        h.length = 5 + 1 + tail.len() as u16 + 2;
        let f2 = encode_frame(&cfg, &h, 0, 0, &tail);
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        for f in [&f1, &f2] {
            let (t, _) = TcFrame::parse(f, &cfg).unwrap();
            ex.push(&t.view(), &mut ev);
        }
        assert_eq!(ev, vec![VcEvent::Packet(a), VcEvent::Packet(b)]);
    }

    #[test]
    fn control_frame_consumes_sequence_without_packets_or_gap() {
        // A BC control frame sits in the VC's sequence space: skipping
        // its payload is right, but the count must still advance or the
        // next data frame reports a false gap.
        use crate::tm::{PacketExtractor, VcEvent};
        let cfg = TcFrameConfig {
            seg_hdr: false,
            fecf: false,
            ..CFG
        };
        let data_frame = |seq: u8| {
            let mut h = header(seq);
            h.length = (HEADER_LEN + 13) as u16;
            encode_frame(&cfg, &h, 3, 0, &pkt(0x20, 7))
        };
        let bc = |seq: u8| {
            let mut h = header(seq);
            h.bypass = true;
            h.control_command = true;
            h.length = HEADER_LEN as u16 + 4;
            encode_frame(&cfg, &h, 3, 0, &[0xAA; 4])
        };
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        for f in [data_frame(0), bc(1), data_frame(2)] {
            let (t, _) = TcFrame::parse(&f, &cfg).unwrap();
            ex.push(&t.view(), &mut ev);
        }
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert!(ev.iter().all(|e| matches!(e, VcEvent::Packet(_))));
    }

    #[test]
    fn declared_length_below_layout_is_bad_length_not_truncated() {
        let mut h = header(0);
        h.length = 6;
        let cfg = TcFrameConfig {
            seg_hdr: true,
            fecf: true,
            ..CFG
        };
        let f = encode_frame(&cfg, &h, 3, 0, &[]);
        assert_eq!(
            TcFrame::parse(&f, &cfg).unwrap_err(),
            TcError::BadLength {
                length: 6,
                minimum: 5 + 1 + 2
            }
        );
    }

    #[test]
    fn encoder_clamps_the_length_field() {
        let mut h = header(0);
        h.length = 0;
        assert_eq!(h.encode()[3], 0); // clamps to 1 → field 0
        h.length = 2000;
        assert_eq!(h.encode()[3], 0xFF); // clamps to 1024 → field 1023
    }
}
