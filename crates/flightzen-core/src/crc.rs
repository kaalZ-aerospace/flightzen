//! CRC-16-CCITT (CCSDS 132.0-B FECF and PUS packet error control).
//!
//! Polynomial 0x1021, initial value 0xFFFF, no reflection, no final XOR
//! (a.k.a. CRC-16/CCITT-FALSE). Check value for `"123456789"` is `0x29B1`.

const fn table() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x1021
            } else {
                c << 1
            };
            b += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static TABLE: [u16; 256] = table();

/// Computes CRC-16-CCITT over `data`.
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFF, |crc, &b| {
        (crc << 8) ^ TABLE[((crc >> 8) as u8 ^ b) as usize]
    })
}

/// Checks a buffer whose last two octets are its big-endian CRC.
/// Returns `(computed, received)`.
pub fn check_trailing(buf: &[u8]) -> Option<(u16, u16)> {
    if buf.len() < 2 {
        return None;
    }
    let (body, tail) = buf.split_at(buf.len() - 2);
    Some((crc16_ccitt(body), u16::from_be_bytes([tail[0], tail[1]])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_value() {
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
        assert_eq!(crc16_ccitt(b""), 0xFFFF);
    }

    #[test]
    fn residue_property() {
        let mut v = b"FlightZen".to_vec();
        let c = crc16_ccitt(&v);
        v.extend_from_slice(&c.to_be_bytes());
        // Appending the CRC yields a zero remainder.
        assert_eq!(crc16_ccitt(&v), 0);
        let (a, b) = check_trailing(&v).unwrap();
        assert_eq!(a, b);
    }
}
