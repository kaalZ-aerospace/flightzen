//! CCSDS 132.0-B TM Space Data Link Protocol transfer frames, CCSDS 131.0-B
//! attached sync marker detection, and packet extraction per virtual channel.
//!
//! Physical-layer decoding (Reed-Solomon, convolutional, LDPC) is the modem's
//! job and is out of scope.

use crate::crc::crc16_ccitt;
use crate::model::TmFrameConfig;
use crate::spp::{PrimaryHeader, PRIMARY_HEADER_LEN};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;

/// Attached sync marker.
pub const ASM: [u8; 4] = [0x1A, 0xCF, 0xFC, 0x1D];
/// Frame primary header length.
pub const FRAME_HEADER_LEN: usize = 6;
/// First header pointer: no packet starts in this frame.
pub const FHP_NO_PACKET_START: u16 = 0x7FF;
/// First header pointer: frame carries only idle data.
pub const FHP_IDLE: u16 = 0x7FE;

/// Decoded TM transfer frame primary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub version: u8,
    pub spacecraft_id: u16,
    pub vcid: u8,
    pub ocf_flag: bool,
    pub mc_frame_count: u8,
    pub vc_frame_count: u8,
    pub secondary_header_flag: bool,
    pub sync_flag: bool,
    pub packet_order_flag: bool,
    pub segment_length_id: u8,
    pub first_header_pointer: u16,
}

impl FrameHeader {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < FRAME_HEADER_LEN {
            return None;
        }
        let w0 = u16::from_be_bytes([b[0], b[1]]);
        let w2 = u16::from_be_bytes([b[4], b[5]]);
        Some(Self {
            version: (w0 >> 14) as u8,
            spacecraft_id: (w0 >> 4) & 0x3FF,
            vcid: ((w0 >> 1) & 0x7) as u8,
            ocf_flag: w0 & 1 != 0,
            mc_frame_count: b[2],
            vc_frame_count: b[3],
            secondary_header_flag: w2 & 0x8000 != 0,
            sync_flag: w2 & 0x4000 != 0,
            packet_order_flag: w2 & 0x2000 != 0,
            segment_length_id: ((w2 >> 11) & 0x3) as u8,
            first_header_pointer: w2 & 0x07FF,
        })
    }

    pub fn encode(&self) -> [u8; FRAME_HEADER_LEN] {
        let w0 = ((self.version as u16 & 0x3) << 14)
            | ((self.spacecraft_id & 0x3FF) << 4)
            | ((self.vcid as u16 & 0x7) << 1)
            | self.ocf_flag as u16;
        let w2 = ((self.secondary_header_flag as u16) << 15)
            | ((self.sync_flag as u16) << 14)
            | ((self.packet_order_flag as u16) << 13)
            | ((self.segment_length_id as u16 & 0x3) << 11)
            | (self.first_header_pointer & 0x7FF);
        let mut out = [0u8; FRAME_HEADER_LEN];
        out[..2].copy_from_slice(&w0.to_be_bytes());
        out[2] = self.mc_frame_count;
        out[3] = self.vc_frame_count;
        out[4..].copy_from_slice(&w2.to_be_bytes());
        out
    }
}

/// A parsed TM frame borrowed from a buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TmFrame<'a> {
    pub header: FrameHeader,
    /// Transfer frame data field (after any frame secondary header).
    pub data: &'a [u8],
    pub ocf: Option<u32>,
    /// `(computed, received)` FECF, when present.
    pub fecf: Option<(u16, u16)>,
}

impl<'a> TmFrame<'a> {
    /// True when there is no FECF or it matches.
    pub fn crc_ok(&self) -> bool {
        self.fecf.is_none_or(|(c, r)| c == r)
    }

    /// The normalized view the packet extractor consumes.
    pub fn view(&self) -> VcFrameView<'a> {
        let (idle, first_header_pointer) = match self.header.first_header_pointer {
            FHP_IDLE => (true, None),
            FHP_NO_PACKET_START => (false, None),
            n => (false, Some(n)),
        };
        VcFrameView {
            vcid: self.header.vcid,
            vc_frame_count: Some(self.header.vc_frame_count as u64),
            count_wrap: 256,
            first_header_pointer,
            idle,
            data: self.data,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Buffer shorter than the configured frame length.
    Truncated { needed: usize, available: usize },
    /// Transfer frame version is not 0 (TM).
    BadVersion(u8),
    /// Config is inconsistent (frame too short for header and trailer).
    BadConfig,
    /// OCF flag in the header disagrees with the configured layout.
    OcfMismatch,
    /// Frame secondary header runs past the data field.
    BadSecondaryHeader,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, available } => {
                write!(
                    f,
                    "truncated frame: need {needed} octets, {available} available"
                )
            }
            Self::BadVersion(v) => write!(f, "transfer frame version {v} is not 0 (TM)"),
            Self::BadConfig => f.write_str("frame length too short for header and trailer"),
            Self::OcfMismatch => f.write_str("OCF flag disagrees with the configured frame layout"),
            Self::BadSecondaryHeader => f.write_str("frame secondary header overruns data field"),
        }
    }
}

/// Octets after the data field: OCF (4) and FECF (2) as configured.
pub fn trailer_len(cfg: &TmFrameConfig) -> usize {
    (if cfg.ocf { 4 } else { 0 }) + (if cfg.fecf { 2 } else { 0 })
}

impl<'a> TmFrame<'a> {
    /// Parses one frame of `cfg.length` octets from the start of `buf`
    /// (ASM already removed).
    pub fn parse(buf: &'a [u8], cfg: &TmFrameConfig) -> Result<Self, FrameError> {
        let len = cfg.length as usize;
        if len < FRAME_HEADER_LEN + trailer_len(cfg) {
            return Err(FrameError::BadConfig);
        }
        if buf.len() < len {
            return Err(FrameError::Truncated {
                needed: len,
                available: buf.len(),
            });
        }
        let frame = &buf[..len];
        let header = FrameHeader::parse(frame).ok_or(FrameError::BadConfig)?;
        if header.version != 0 {
            return Err(FrameError::BadVersion(header.version));
        }
        if header.ocf_flag != cfg.ocf {
            return Err(FrameError::OcfMismatch);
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
        let mut start = FRAME_HEADER_LEN;
        if header.secondary_header_flag {
            let id = *frame.get(start).ok_or(FrameError::BadSecondaryHeader)?;
            let sh_len = (id & 0x3F) as usize + 1;
            start += sh_len;
            if start > end {
                return Err(FrameError::BadSecondaryHeader);
            }
        }
        Ok(Self {
            header,
            data: &frame[start..end],
            ocf,
            fecf,
        })
    }
}

/// Finds the next attached sync marker at or after `from`.
pub fn find_asm(buf: &[u8], from: usize) -> Option<usize> {
    buf.get(from..)?
        .windows(ASM.len())
        .position(|w| w == ASM)
        .map(|p| p + from)
}

/// Something the packet extractor noticed on a virtual channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcEvent {
    /// A complete space packet (idle packets included).
    Packet(Vec<u8>),
    /// The VC frame count jumped; partial data was dropped.
    FrameGap {
        vcid: u8,
        expected: u64,
        received: u64,
    },
    /// Octets dropped while resynchronising on the first header pointer.
    Discarded { vcid: u8, octets: usize },
}

/// The per-frame facts the packet extractor needs, normalized across the
/// data link protocols FlightZen reads (TM 132.0-B, AOS 732.0-B).
#[derive(Debug, Clone, Copy)]
pub struct VcFrameView<'a> {
    pub vcid: u8,
    /// Virtual channel frame count, protocol width (u8 TM/TC, u24 AOS,
    /// up-to-56-bit USLP). `None` for frames that carry none — USLP
    /// truncated frames and zero-length counters.
    pub vc_frame_count: Option<u64>,
    /// Modulus of the frame count — the value after the maximum.
    pub count_wrap: u64,
    /// Offset into `data` where the next packet starts; `None` when no
    /// packet header begins in this frame — or, for TC (which has no
    /// pointer), when the segment header's sequence flags mark a
    /// continuation (`00`/`10`).
    pub first_header_pointer: Option<u16>,
    /// The whole data field is idle fill (TM FHP_IDLE, AOS VCID 63) or
    /// carries no packets at all (TC VCID 63 or a control-command frame).
    pub idle: bool,
    /// The frame's packet zone.
    pub data: &'a [u8],
}

#[derive(Debug, Clone, Default)]
struct VcState {
    buf: Vec<u8>,
    last_count: Option<u64>,
    count_wrap: u64,
    synced: bool,
}

/// Reassembles space packets from transfer frames, one buffer per virtual
/// channel, using the first header pointer to (re)synchronise. Protocol
/// differences (pointer location, count width, idle signalling, and for
/// TC the segment-header sequence flags mapped onto the pointer's
/// continuation semantics) are normalized into [`VcFrameView`] by the
/// frame types.
#[derive(Debug, Clone, Default)]
pub struct PacketExtractor {
    vcs: BTreeMap<u8, VcState>,
}

impl PacketExtractor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one frame (call only for frames whose FECF passed).
    pub fn push(&mut self, frame: &VcFrameView<'_>, out: &mut Vec<VcEvent>) {
        let vcid = frame.vcid;
        let st = self.vcs.entry(vcid).or_default();
        st.count_wrap = frame.count_wrap;
        if let Some(count) = frame.vc_frame_count {
            if let Some(last) = st.last_count {
                let expected = if last + 1 >= st.count_wrap {
                    0
                } else {
                    last + 1
                };
                if expected != count {
                    out.push(VcEvent::FrameGap {
                        vcid,
                        expected,
                        received: count,
                    });
                    if !st.buf.is_empty() {
                        out.push(VcEvent::Discarded {
                            vcid,
                            octets: st.buf.len(),
                        });
                    }
                    st.buf.clear();
                    st.synced = false;
                }
            }
            st.last_count = Some(count);
        }

        let data = frame.data;
        if frame.idle {
            return;
        }
        let Some(fhp) = frame.first_header_pointer else {
            if st.synced {
                st.buf.extend_from_slice(data);
                drain(st, out);
            }
            return;
        };
        let fhp = fhp as usize;
        if fhp > data.len() {
            // Corrupt pointer: drop everything and wait for the next one.
            if !st.buf.is_empty() {
                out.push(VcEvent::Discarded {
                    vcid,
                    octets: st.buf.len(),
                });
            }
            st.buf.clear();
            st.synced = false;
            return;
        }
        if st.synced {
            st.buf.extend_from_slice(&data[..fhp]);
            drain(st, out);
            if !st.buf.is_empty() {
                // The previous packet did not end where the pointer says the
                // next one starts.
                out.push(VcEvent::Discarded {
                    vcid,
                    octets: st.buf.len(),
                });
                st.buf.clear();
            }
        } else if fhp > 0 {
            out.push(VcEvent::Discarded { vcid, octets: fhp });
        }
        st.synced = true;
        st.buf.extend_from_slice(&data[fhp..]);
        drain(st, out);
    }
}

fn drain(st: &mut VcState, out: &mut Vec<VcEvent>) {
    let mut start = 0;
    while st.buf.len() - start >= PRIMARY_HEADER_LEN {
        let h = match PrimaryHeader::parse(&st.buf[start..]) {
            Ok(h) => h,
            Err(_) => {
                // Garbage where a header should be: resync on next pointer.
                st.synced = false;
                start = st.buf.len();
                break;
            }
        };
        let len = h.packet_len();
        if st.buf.len() - start < len {
            break;
        }
        out.push(VcEvent::Packet(st.buf[start..start + len].to_vec()));
        start += len;
    }
    st.buf.drain(..start);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    const CFG: TmFrameConfig = TmFrameConfig {
        length: 32,
        ocf: false,
        fecf: true,
        asm: false,
    };

    fn frame(vc_count: u8, fhp: u16, payload: &[u8]) -> Vec<u8> {
        let h = FrameHeader {
            version: 0,
            spacecraft_id: 0x1AB,
            vcid: 1,
            ocf_flag: false,
            mc_frame_count: vc_count,
            vc_frame_count: vc_count,
            secondary_header_flag: false,
            sync_flag: false,
            packet_order_flag: false,
            segment_length_id: 3,
            first_header_pointer: fhp,
        };
        let mut f = h.encode().to_vec();
        f.extend_from_slice(payload);
        f.resize(30, 0);
        let c = crc16_ccitt(&f);
        f.extend_from_slice(&c.to_be_bytes());
        f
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
    fn header_roundtrip_and_crc() {
        let f = frame(7, 0, &[]);
        let t = TmFrame::parse(&f, &CFG).unwrap();
        assert_eq!(t.header.spacecraft_id, 0x1AB);
        assert_eq!(t.header.vcid, 1);
        assert_eq!(t.header.vc_frame_count, 7);
        assert!(t.crc_ok());
        assert_eq!(t.data.len(), 24);
        let mut bad = f.clone();
        bad[10] ^= 1;
        assert!(!TmFrame::parse(&bad, &CFG).unwrap().crc_ok());
    }

    #[test]
    fn packets_span_frames() {
        // 24-octet data fields; a 30-octet packet spans two frames, followed
        // by a 10-octet packet then idle fill.
        let a = pkt(0x10, 24);
        let b = pkt(0x11, 4);
        let mut stream = a.clone();
        stream.extend_from_slice(&b);
        let f1 = frame(0, 0, &stream[..24]);
        // In frame 2 the next packet header starts at offset 6.
        let mut rest = stream[24..].to_vec();
        rest.extend(pkt(0x7FF, 4)); // idle fill packet
        let f2 = frame(1, 6, &rest);
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        for f in [&f1, &f2] {
            ex.push(&TmFrame::parse(f, &CFG).unwrap().view(), &mut ev);
        }
        assert_eq!(ev[0], VcEvent::Packet(a));
        assert_eq!(ev[1], VcEvent::Packet(b));
    }

    #[test]
    fn gap_resyncs() {
        let a = pkt(0x10, 24);
        let f1 = frame(0, 0, &a[..24]);
        let f3 = frame(2, 6, &[a[24..].to_vec(), pkt(0x12, 2)].concat());
        let mut ex = PacketExtractor::new();
        let mut ev = Vec::new();
        ex.push(&TmFrame::parse(&f1, &CFG).unwrap().view(), &mut ev);
        ex.push(&TmFrame::parse(&f3, &CFG).unwrap().view(), &mut ev);
        assert_eq!(
            ev[0],
            VcEvent::FrameGap {
                vcid: 1,
                expected: 1,
                received: 2
            }
        );
        assert_eq!(
            ev[1],
            VcEvent::Discarded {
                vcid: 1,
                octets: 24
            }
        );
        assert_eq!(ev[2], VcEvent::Discarded { vcid: 1, octets: 6 });
        assert_eq!(ev[3], VcEvent::Packet(pkt(0x12, 2)));
    }

    #[test]
    fn asm_search() {
        let b = vec![0, 1, 0x1A, 0xCF, 0xFC, 0x1D, 9];
        assert_eq!(find_asm(&b, 0), Some(2));
        assert_eq!(find_asm(&b, 3), None);
        assert_eq!(find_asm(&b, 100), None);
    }
}
