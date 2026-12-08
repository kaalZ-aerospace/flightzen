//! CCSDS 133.0-B Space Packet Protocol, plus PUS-C (ECSS-E-ST-70-41C)
//! secondary headers (header only).

use alloc::collections::BTreeMap;
use core::fmt;

/// Length of the packet primary header in octets.
pub const PRIMARY_HEADER_LEN: usize = 6;
/// APID reserved for idle packets.
pub const IDLE_APID: u16 = 0x7FF;
/// Largest possible space packet: 6-octet header + 65 536-octet data field.
pub const MAX_PACKET_LEN: usize = PRIMARY_HEADER_LEN + 65_536;
/// Sequence counts wrap at 2^14.
pub const SEQ_MODULO: u16 = 1 << 14;

/// Decoded primary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PrimaryHeader {
    /// Packet version number (always 0 for CCSDS 133.0-B).
    pub version: u8,
    /// Packet type: `true` for telecommand, `false` for telemetry.
    pub is_telecommand: bool,
    pub has_secondary_header: bool,
    pub apid: u16,
    /// 0b01 first, 0b00 continuation, 0b10 last, 0b11 unsegmented.
    pub seq_flags: u8,
    /// Sequence count (TM) or packet name (TC), 14 bits.
    pub seq_count: u16,
    /// Packet data length field: data field octets minus one.
    pub data_length_field: u16,
}

impl PrimaryHeader {
    /// Total packet length in octets as declared by the header.
    pub fn packet_len(&self) -> usize {
        PRIMARY_HEADER_LEN + self.data_length_field as usize + 1
    }

    pub fn is_idle(&self) -> bool {
        self.apid == IDLE_APID
    }

    /// Parses the first 6 octets of `buf`.
    pub fn parse(buf: &[u8]) -> Result<Self, SppError> {
        if buf.len() < PRIMARY_HEADER_LEN {
            return Err(SppError::Truncated {
                needed: PRIMARY_HEADER_LEN,
                available: buf.len(),
            });
        }
        let w0 = u16::from_be_bytes([buf[0], buf[1]]);
        let w1 = u16::from_be_bytes([buf[2], buf[3]]);
        let w2 = u16::from_be_bytes([buf[4], buf[5]]);
        let version = (w0 >> 13) as u8;
        if version != 0 {
            return Err(SppError::BadVersion(version));
        }
        Ok(Self {
            version,
            is_telecommand: w0 & 0x1000 != 0,
            has_secondary_header: w0 & 0x0800 != 0,
            apid: w0 & 0x07FF,
            seq_flags: (w1 >> 14) as u8,
            seq_count: w1 & 0x3FFF,
            data_length_field: w2,
        })
    }

    /// Encodes the header into 6 octets.
    pub fn encode(&self) -> [u8; PRIMARY_HEADER_LEN] {
        let w0 = ((self.version as u16 & 0x7) << 13)
            | ((self.is_telecommand as u16) << 12)
            | ((self.has_secondary_header as u16) << 11)
            | (self.apid & 0x07FF);
        let w1 = ((self.seq_flags as u16 & 0x3) << 14) | (self.seq_count & 0x3FFF);
        let mut out = [0u8; 6];
        out[..2].copy_from_slice(&w0.to_be_bytes());
        out[2..4].copy_from_slice(&w1.to_be_bytes());
        out[4..].copy_from_slice(&self.data_length_field.to_be_bytes());
        out
    }
}

/// Space packet errors. Parsing never panics; it returns one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SppError {
    Truncated { needed: usize, available: usize },
    BadVersion(u8),
}

impl fmt::Display for SppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => write!(
                f,
                "truncated packet: header declares {needed} octets, {available} available"
            ),
            Self::BadVersion(v) => write!(f, "packet version {v} is not 0"),
        }
    }
}

/// A space packet borrowed from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpacePacket<'a> {
    pub header: PrimaryHeader,
    /// Packet data field (secondary header + user data + optional CRC).
    pub data: &'a [u8],
    /// The whole packet, header included.
    pub raw: &'a [u8],
}

impl<'a> SpacePacket<'a> {
    /// Parses one packet from the start of `buf`; returns it and the rest.
    pub fn parse(buf: &'a [u8]) -> Result<(Self, &'a [u8]), SppError> {
        let header = PrimaryHeader::parse(buf)?;
        let len = header.packet_len();
        if buf.len() < len {
            return Err(SppError::Truncated {
                needed: len,
                available: buf.len(),
            });
        }
        let (raw, rest) = buf.split_at(len);
        Ok((
            Self {
                header,
                data: &raw[PRIMARY_HEADER_LEN..],
                raw,
            },
            rest,
        ))
    }
}

/// Iterates over back-to-back packets in a buffer. Stops after the first
/// error (a truncated or malformed packet), which it yields once.
#[derive(Debug, Clone)]
pub struct PacketIter<'a> {
    rest: &'a [u8],
    offset: usize,
    done: bool,
}

impl<'a> PacketIter<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self {
            rest: buf,
            offset: 0,
            done: false,
        }
    }
}

impl<'a> Iterator for PacketIter<'a> {
    /// `(byte offset in the input, packet or error)`.
    type Item = (usize, Result<SpacePacket<'a>, SppError>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.done || self.rest.is_empty() {
            return None;
        }
        let at = self.offset;
        match SpacePacket::parse(self.rest) {
            Ok((p, rest)) => {
                self.offset += p.raw.len();
                self.rest = rest;
                Some((at, Ok(p)))
            }
            Err(e) => {
                self.done = true;
                Some((at, Err(e)))
            }
        }
    }
}

/// PUS-C telemetry secondary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PusTmHeader<'a> {
    pub pus_version: u8,
    pub time_reference_status: u8,
    pub service: u8,
    pub subservice: u8,
    pub message_type_counter: u16,
    pub destination_id: u16,
    /// Onboard time field, in the mission time code.
    pub time: &'a [u8],
}

impl<'a> PusTmHeader<'a> {
    /// Fixed part length before the time field.
    pub const FIXED_LEN: usize = 7;

    /// Parses from the start of the packet data field.
    pub fn parse(data: &'a [u8], time_len: usize) -> Option<Self> {
        let len = Self::FIXED_LEN.checked_add(time_len)?;
        if data.len() < len {
            return None;
        }
        Some(Self {
            pus_version: data[0] >> 4,
            time_reference_status: data[0] & 0x0F,
            service: data[1],
            subservice: data[2],
            message_type_counter: u16::from_be_bytes([data[3], data[4]]),
            destination_id: u16::from_be_bytes([data[5], data[6]]),
            time: &data[Self::FIXED_LEN..len],
        })
    }
}

/// PUS-C telecommand secondary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PusTcHeader {
    pub pus_version: u8,
    pub ack_flags: u8,
    pub service: u8,
    pub subservice: u8,
    pub source_id: u16,
}

impl PusTcHeader {
    pub const LEN: usize = 5;

    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < Self::LEN {
            return None;
        }
        Some(Self {
            pus_version: data[0] >> 4,
            ack_flags: data[0] & 0x0F,
            service: data[1],
            subservice: data[2],
            source_id: u16::from_be_bytes([data[3], data[4]]),
        })
    }
}

/// A detected break in a per-APID sequence count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeqGap {
    pub expected: u16,
    pub received: u16,
    /// Packets missing, modulo 2^14.
    pub missing: u16,
}

/// Tracks telemetry sequence counts per APID to flag gaps.
#[derive(Debug, Clone, Default)]
pub struct SeqTracker {
    last: BTreeMap<u16, u16>,
}

impl SeqTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a packet; returns a gap if its count is not the successor of
    /// the previous count on the same APID. Idle packets are ignored.
    pub fn observe(&mut self, h: &PrimaryHeader) -> Option<SeqGap> {
        if h.is_idle() || h.is_telecommand {
            return None;
        }
        let prev = self.last.insert(h.apid, h.seq_count)?;
        let expected = (prev + 1) % SEQ_MODULO;
        if expected == h.seq_count {
            return None;
        }
        Some(SeqGap {
            expected,
            received: h.seq_count,
            missing: (h.seq_count + SEQ_MODULO - expected) % SEQ_MODULO,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_header() {
        // TM, sec hdr, APID 0x064, unsegmented, count 5, data length 7 (8 octets).
        let b = [
            0x08, 0x64, 0xC0, 0x05, 0x00, 0x07, 1, 2, 3, 4, 5, 6, 7, 8, 0xAA,
        ];
        let (p, rest) = SpacePacket::parse(&b).unwrap();
        assert_eq!(p.header.apid, 0x64);
        assert!(p.header.has_secondary_header);
        assert!(!p.header.is_telecommand);
        assert_eq!(p.header.seq_flags, 3);
        assert_eq!(p.header.seq_count, 5);
        assert_eq!(p.data, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(rest, &[0xAA]);
        assert_eq!(p.header.encode(), [0x08, 0x64, 0xC0, 0x05, 0x00, 0x07]);
    }

    #[test]
    fn truncation_and_version() {
        assert!(matches!(
            SpacePacket::parse(&[0x08, 0x64, 0xC0, 0x05, 0x00, 0x07, 1]),
            Err(SppError::Truncated {
                needed: 14,
                available: 7
            })
        ));
        assert_eq!(
            PrimaryHeader::parse(&[0x20, 0, 0, 0, 0, 0]),
            Err(SppError::BadVersion(1))
        );
    }

    #[test]
    fn seq_gaps_wrap() {
        let mut t = SeqTracker::new();
        let mut h = PrimaryHeader::parse(&[0x08, 0x64, 0xFF, 0xFE, 0, 0]).unwrap();
        assert_eq!(t.observe(&h), None);
        h.seq_count = 0x3FFF;
        assert_eq!(t.observe(&h), None);
        h.seq_count = 0;
        assert_eq!(t.observe(&h), None);
        h.seq_count = 3;
        assert_eq!(
            t.observe(&h),
            Some(SeqGap {
                expected: 1,
                received: 3,
                missing: 2
            })
        );
    }
}
