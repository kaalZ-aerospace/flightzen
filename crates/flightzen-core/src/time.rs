//! CCSDS 301.0-B time codes (CUC and CDS), decoded to TAI nanoseconds.
//!
//! Invariant: FlightZen never reads the wall clock. Every time value comes from
//! packet bytes plus the dictionary epoch, so decoding is deterministic.
//! Internal time is TAI nanoseconds since 1958-01-01T00:00:00 TAI (the CCSDS
//! TAI epoch). Since both the epoch and the onboard count are TAI, no
//! leap-second table is needed here; UTC conversion happens only at a UI.

use crate::model::{Epoch, TimeCode};
use alloc::string::String;
use alloc::vec::Vec;

const NS_PER_S: i128 = 1_000_000_000;
const NS_PER_DAY: i128 = 86_400 * NS_PER_S;

/// Days from 1970-01-01 to the given proleptic Gregorian date.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

const DAYS_1958_TO_1970: i64 = 4383;

/// Parses `YYYY-MM-DDThh:mm:ss[.fffffffff] TAI`. Only the TAI time scale is
/// accepted, so the conversion is exact.
pub fn parse_epoch(text: &str) -> Option<Epoch> {
    let body = text.strip_suffix(" TAI")?;
    let b = body.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |r: core::ops::Range<usize>| -> Option<u32> {
        let s = body.get(r)?;
        if !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || d == 0 || d > days_in_month(y, mo) || h > 23 || mi > 59 || s > 59
    {
        return None;
    }
    let mut frac_ns: i128 = 0;
    if b.len() > 19 {
        if b[19] != b'.' || b.len() == 20 || b.len() > 29 {
            return None;
        }
        let digits = &body[20..];
        if !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut v: i128 = digits.parse().ok()?;
        for _ in digits.len()..9 {
            v *= 10;
        }
        frac_ns = v;
    }
    let days = days_from_civil(y as i64, mo, d) + DAYS_1958_TO_1970;
    let ns = days as i128 * NS_PER_DAY
        + (h as i128 * 3600 + mi as i128 * 60 + s as i128) * NS_PER_S
        + frac_ns;
    Some(Epoch {
        text: String::from(text),
        tai_ns_since_1958: ns,
    })
}

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) => 29,
        _ => 28,
    }
}

/// Proleptic Gregorian date for days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Formats TAI nanoseconds since 1958 as `YYYY-MM-DDThh:mm:ss.fffffffff TAI`.
/// This is a TAI calendar date: no leap seconds are applied (it is not UTC).
pub fn format_tai(tai_ns_since_1958: i128) -> String {
    let days = tai_ns_since_1958.div_euclid(NS_PER_DAY);
    let rem = tai_ns_since_1958.rem_euclid(NS_PER_DAY);
    let (y, m, d) = civil_from_days(days as i64 - DAYS_1958_TO_1970);
    let secs = rem / NS_PER_S;
    let ns = rem % NS_PER_S;
    alloc::format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ns:09} TAI",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// Raw onboard time read from a secondary header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnboardTime {
    /// Nanoseconds since the mission epoch (always non-negative).
    pub since_epoch_ns: i128,
    /// TAI nanoseconds since 1958-01-01.
    pub tai_ns: i128,
}

/// Decodes a time code from `bytes` (exactly `tc.len()` octets).
pub fn decode(tc: &TimeCode, bytes: &[u8]) -> Option<OnboardTime> {
    if bytes.len() != tc.len() {
        return None;
    }
    let be = |b: &[u8]| b.iter().fold(0u128, |a, &x| (a << 8) | x as u128);
    let since = match *tc {
        TimeCode::Cuc {
            coarse_octets,
            fine_octets,
            ..
        } => {
            let c = coarse_octets as usize;
            let coarse = be(&bytes[..c]) as i128;
            let fine = be(&bytes[c..]) as i128;
            let scale = 1i128 << (8 * fine_octets as u32);
            coarse * NS_PER_S + fine * NS_PER_S / scale
        }
        TimeCode::Cds {
            day_octets,
            submillis_octets,
            ..
        } => {
            let d = day_octets as usize;
            let day = be(&bytes[..d]) as i128;
            let ms = be(&bytes[d..d + 4]) as i128;
            let sub = be(&bytes[d + 4..]) as i128;
            let sub_ns = match submillis_octets {
                0 => 0,
                2 => sub * 1_000, // microseconds of millisecond
                4 => sub / 1_000, // picoseconds of millisecond
                _ => return None,
            };
            day * NS_PER_DAY + ms * 1_000_000 + sub_ns
        }
    };
    Some(OnboardTime {
        since_epoch_ns: since,
        tai_ns: tc.epoch().tai_ns_since_1958 + since,
    })
}

/// Encodes `since_epoch_ns` into `tc`'s wire octets — the inverse of
/// [`decode`]. Values past the field's range wrap around its width.
pub fn encode(tc: &TimeCode, since_epoch_ns: i128) -> Vec<u8> {
    let mut out = alloc::vec![0u8; tc.len()];
    let put = |buf: &mut [u8], v: u128| {
        let b = v.to_be_bytes();
        buf.copy_from_slice(&b[b.len() - buf.len()..]);
    };
    match *tc {
        TimeCode::Cuc {
            coarse_octets,
            fine_octets,
            ..
        } => {
            let (co, fo) = (coarse_octets as usize, fine_octets as usize);
            let coarse = since_epoch_ns.div_euclid(NS_PER_S);
            let scale = 1i128 << (8 * fo as u32);
            let fine = since_epoch_ns.rem_euclid(NS_PER_S) * scale / NS_PER_S;
            put(&mut out[..co], coarse as u128);
            put(&mut out[co..], fine as u128);
        }
        TimeCode::Cds {
            day_octets,
            submillis_octets,
            ..
        } => {
            let d = day_octets as usize;
            let day = since_epoch_ns.div_euclid(NS_PER_DAY);
            let rem = since_epoch_ns.rem_euclid(NS_PER_DAY);
            let ms = rem / 1_000_000;
            let sub_ns = rem % 1_000_000;
            let sub = match submillis_octets {
                2 => sub_ns / 1_000,      // microseconds of millisecond
                4 => sub_ns * 1_000,      // picoseconds of millisecond
                _ => 0,
            };
            put(&mut out[..d], day as u128);
            put(&mut out[d..d + 4], ms as u128);
            if submillis_octets > 0 {
                put(&mut out[d + 4..], sub as u128);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_2000() {
        let e = parse_epoch("2000-01-01T00:00:00 TAI").unwrap();
        // 1958-01-01 to 2000-01-01 is 15340 days.
        assert_eq!(e.tai_ns_since_1958, 15_340 * NS_PER_DAY);
        assert_eq!(
            parse_epoch("1958-01-01T00:00:00.5 TAI")
                .unwrap()
                .tai_ns_since_1958,
            500_000_000
        );
        for bad in [
            "2000-01-01T00:00:00",
            "2000-01-01T00:00:00 UTC",
            "2000-02-30T00:00:00 TAI",
            "2000-01-01 00:00:00 TAI",
            "2000-01-01T00:00:00. TAI",
        ] {
            assert!(parse_epoch(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn format_roundtrips_epoch() {
        for t in [
            "1958-01-01T00:00:00 TAI",
            "2000-01-01T00:00:00 TAI",
            "2026-12-16T09:30:15.25 TAI",
            "2400-02-29T23:59:59.999999999 TAI",
        ] {
            let e = parse_epoch(t).unwrap();
            let f = format_tai(e.tai_ns_since_1958);
            assert_eq!(
                parse_epoch(&f).unwrap().tai_ns_since_1958,
                e.tai_ns_since_1958,
                "{f}"
            );
        }
        assert_eq!(format_tai(0), "1958-01-01T00:00:00.000000000 TAI");
        assert_eq!(format_tai(-1), "1957-12-31T23:59:59.999999999 TAI");
    }

    #[test]
    fn cuc_and_cds() {
        let epoch = parse_epoch("2000-01-01T00:00:00 TAI").unwrap();
        let cuc = TimeCode::Cuc {
            coarse_octets: 4,
            fine_octets: 2,
            epoch: epoch.clone(),
        };
        let t = decode(&cuc, &[0, 0, 0, 10, 0x80, 0]).unwrap();
        assert_eq!(t.since_epoch_ns, 10_500_000_000);
        let cds = TimeCode::Cds {
            day_octets: 2,
            submillis_octets: 2,
            epoch,
        };
        let t = decode(&cds, &[0, 1, 0, 0, 0, 5, 0, 7]).unwrap();
        assert_eq!(t.since_epoch_ns, NS_PER_DAY + 5_000_000 + 7_000);
        assert!(decode(&cds, &[0; 3]).is_none());
    }
}
