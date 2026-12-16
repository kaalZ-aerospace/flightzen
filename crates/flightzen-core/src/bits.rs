//! Bit codec: read and write MSB-first bit fields.
//!
//! CCSDS numbers bits MSB-first: bit 0 is the most significant bit of the
//! first octet. Little-endian fields must be octet-aligned and a whole number
//! of octets wide; the octets are reversed, then read MSB-first.

use crate::model::{DataType, Endianness};
use alloc::string::String;

/// A raw value read from the wire.
#[derive(Debug, Clone, PartialEq)]
pub enum Raw {
    Uint(u64),
    Int(i64),
    Float(f64),
    /// Decoded text of a `string[N]` field (content up to the first NUL).
    Text(String),
    /// Octet blob of a `bytes[N]` field, rendered `0x…` uppercase hex.
    Bytes(String),
}

impl Raw {
    /// Numeric view; `NaN` for text (which never calibrates).
    pub fn as_f64(&self) -> f64 {
        match self {
            Self::Uint(u) => *u as f64,
            Self::Int(i) => *i as f64,
            Self::Float(f) => *f,
            Self::Text(_) | Self::Bytes(_) => f64::NAN,
        }
    }
    /// Integer view used for enum lookup.
    pub fn as_i128(&self) -> Option<i128> {
        match self {
            Self::Uint(u) => Some(*u as i128),
            Self::Int(i) => Some(*i as i128),
            Self::Float(_) | Self::Text(_) | Self::Bytes(_) => None,
        }
    }
}

/// Why a field could not be read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitError {
    /// The field runs past the end of the buffer.
    OutOfBounds,
    /// Width is 0 or more than 64 bits.
    BadWidth,
    /// Little-endian field is not octet-aligned or not a whole number of octets.
    Misaligned,
    /// Value does not fit in the field.
    Overflow,
}

/// Reads `width` bits (1..=64) starting at `offset` bits, MSB-first, big-endian.
pub fn read_bits(buf: &[u8], offset: u64, width: u32) -> Result<u64, BitError> {
    if width == 0 || width > 64 {
        return Err(BitError::BadWidth);
    }
    let end = offset
        .checked_add(width as u64)
        .ok_or(BitError::OutOfBounds)?;
    if end > (buf.len() as u64) * 8 {
        return Err(BitError::OutOfBounds);
    }
    let mut v: u128 = 0;
    let first = (offset / 8) as usize;
    let last = ((end - 1) / 8) as usize;
    for &b in &buf[first..=last] {
        v = (v << 8) | b as u128;
    }
    let total = ((last - first + 1) * 8) as u64;
    let shift = total - (offset % 8) - width as u64;
    let mask = if width == 64 {
        u64::MAX as u128
    } else {
        (1u128 << width) - 1
    };
    Ok(((v >> shift) & mask) as u64)
}

/// Writes `width` bits of `value` at `offset`, MSB-first, big-endian.
pub fn write_bits(buf: &mut [u8], offset: u64, width: u32, value: u64) -> Result<(), BitError> {
    if width == 0 || width > 64 {
        return Err(BitError::BadWidth);
    }
    if width < 64 && value >> width != 0 {
        return Err(BitError::Overflow);
    }
    let end = offset
        .checked_add(width as u64)
        .ok_or(BitError::OutOfBounds)?;
    if end > (buf.len() as u64) * 8 {
        return Err(BitError::OutOfBounds);
    }
    for i in 0..width as u64 {
        let bit = (value >> (width as u64 - 1 - i)) & 1;
        let pos = offset + i;
        let byte = (pos / 8) as usize;
        let mask = 0x80u8 >> (pos % 8);
        if bit == 1 {
            buf[byte] |= mask;
        } else {
            buf[byte] &= !mask;
        }
    }
    Ok(())
}

fn swap_octets(v: u64, width: u32) -> u64 {
    let n = (width / 8) as usize;
    let bytes = v.to_be_bytes();
    let mut out = [0u8; 8];
    for i in 0..n {
        out[8 - n + i] = bytes[7 - i];
    }
    u64::from_be_bytes(out)
}

fn check_le(offset: u64, width: u32) -> Result<(), BitError> {
    if !offset.is_multiple_of(8) || !width.is_multiple_of(8) {
        return Err(BitError::Misaligned);
    }
    Ok(())
}

/// Reads a typed value. Arrays are not readable as a whole — callers read
/// element by element — and text fields must be octet-aligned.
pub fn read(buf: &[u8], offset: u64, ty: DataType, endian: Endianness) -> Result<Raw, BitError> {
    if let DataType::Text(octets) = ty {
        check_le(offset, octets as u32 * 8)?;
        return Ok(Raw::Text(decode_text(octets_at(buf, offset, octets)?)));
    }
    if let DataType::Bytes(octets) = ty {
        check_le(offset, octets as u32 * 8)?;
        return Ok(Raw::Bytes(alloc::format!(
            "0x{}",
            crate::hex::encode(octets_at(buf, offset, octets)?)
        )));
    }
    if ty == DataType::Record {
        return Err(BitError::BadWidth);
    }
    let width = ty.bits();
    let mut v = read_bits(buf, offset, width)?;
    if endian == Endianness::Little && width > 8 {
        check_le(offset, width)?;
        v = swap_octets(v, width);
    }
    Ok(match ty {
        DataType::Uint(_) => Raw::Uint(v),
        DataType::Int(n) => {
            let shift = 64 - n as u32;
            Raw::Int(((v << shift) as i64) >> shift)
        }
        DataType::F32 => Raw::Float(f32::from_bits(v as u32) as f64),
        DataType::F64 => Raw::Float(f64::from_bits(v)),
        DataType::Array(..) | DataType::Text(_) | DataType::Bytes(_) | DataType::Record => {
            return Err(BitError::BadWidth)
        }
    })
}

/// The `octets` bytes at bit `offset` (must be octet-aligned).
fn octets_at(buf: &[u8], offset: u64, octets: u16) -> Result<&[u8], BitError> {
    let start = (offset / 8) as usize;
    buf.get(start..start + octets as usize)
        .ok_or(BitError::OutOfBounds)
}

/// Field octets as text: up to the first NUL, lossy UTF-8.
fn decode_text(octets: &[u8]) -> String {
    let end = octets.iter().position(|&b| b == 0).unwrap_or(octets.len());
    String::from_utf8_lossy(&octets[..end]).into_owned()
}

/// Writes a typed value. Integers must fit the field; floats are stored as-is.
/// Text is written as its bytes truncated or NUL-padded to the field length;
/// arrays are written element by element by the caller.
pub fn write(
    buf: &mut [u8],
    offset: u64,
    ty: DataType,
    endian: Endianness,
    raw: Raw,
) -> Result<(), BitError> {
    if let DataType::Text(octets) = ty {
        check_le(offset, octets as u32 * 8)?;
        let Raw::Text(s) = raw else {
            return Err(BitError::Overflow);
        };
        let n = (s.len()).min(octets as usize);
        let dst = buf
            .get_mut((offset / 8) as usize..(offset / 8) as usize + octets as usize)
            .ok_or(BitError::OutOfBounds)?;
        dst.fill(0);
        dst[..n].copy_from_slice(&s.as_bytes()[..n]);
        return Ok(());
    }
    if let DataType::Bytes(octets) = ty {
        check_le(offset, octets as u32 * 8)?;
        let Raw::Bytes(h) = raw else {
            return Err(BitError::Overflow);
        };
        let raw_bytes = crate::hex::decode(h.strip_prefix("0x").unwrap_or(&h))
            .map_err(|_| BitError::Overflow)?;
        let n = raw_bytes.len().min(octets as usize);
        let dst = buf
            .get_mut((offset / 8) as usize..(offset / 8) as usize + octets as usize)
            .ok_or(BitError::OutOfBounds)?;
        dst.fill(0);
        dst[..n].copy_from_slice(&raw_bytes[..n]);
        return Ok(());
    }
    if ty == DataType::Record {
        return Err(BitError::BadWidth);
    }
    let width = ty.bits();
    let mut v = match (ty, raw) {
        (DataType::Uint(_), Raw::Uint(u)) => u,
        (DataType::Int(n), Raw::Int(i)) => {
            let half = 1i128 << (n - 1);
            if (i as i128) < -half || (i as i128) >= half {
                return Err(BitError::Overflow);
            }
            if n == 64 {
                i as u64
            } else {
                (i as u64) & ((1u64 << n) - 1)
            }
        }
        (DataType::F32, Raw::Float(f)) => (f as f32).to_bits() as u64,
        (DataType::F64, Raw::Float(f)) => f.to_bits(),
        _ => return Err(BitError::Overflow),
    };
    if endian == Endianness::Little && width > 8 {
        check_le(offset, width)?;
        v = swap_octets(v, width);
    }
    write_bits(buf, offset, width, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_msb_first() {
        let b = [0b1010_1100, 0xFF, 0x01];
        assert_eq!(read_bits(&b, 0, 1), Ok(1));
        assert_eq!(read_bits(&b, 1, 3), Ok(0b010));
        assert_eq!(read_bits(&b, 4, 8), Ok(0b1100_1111));
        assert_eq!(read_bits(&b, 0, 24), Ok(0xACFF01));
        assert_eq!(read_bits(&b, 20, 5), Err(BitError::OutOfBounds));
    }

    #[test]
    fn read_64_unaligned() {
        let b = [0xFFu8; 9];
        assert_eq!(read_bits(&b, 3, 64), Ok(u64::MAX));
    }

    #[test]
    fn signed_and_little() {
        let b = [0xFF, 0xFE];
        assert_eq!(
            read(&b, 0, DataType::Int(16), Endianness::Big),
            Ok(Raw::Int(-2))
        );
        assert_eq!(
            read(&b, 0, DataType::Uint(16), Endianness::Little),
            Ok(Raw::Uint(0xFEFF))
        );
        assert_eq!(
            read(&b, 4, DataType::Int(4), Endianness::Big),
            Ok(Raw::Int(-1))
        );
        assert_eq!(
            read(&b, 4, DataType::Uint(8), Endianness::Little),
            Ok(Raw::Uint(0xFF))
        );
        assert_eq!(
            read(&[0; 3], 4, DataType::Uint(16), Endianness::Little),
            Err(BitError::Misaligned)
        );
    }

    #[test]
    fn write_then_read() {
        let mut b = [0u8; 4];
        write(
            &mut b,
            3,
            DataType::Int(12),
            Endianness::Big,
            Raw::Int(-100),
        )
        .unwrap();
        assert_eq!(
            read(&b, 3, DataType::Int(12), Endianness::Big),
            Ok(Raw::Int(-100))
        );
        assert_eq!(
            write(&mut b, 0, DataType::Uint(3), Endianness::Big, Raw::Uint(8)),
            Err(BitError::Overflow)
        );
    }
}
