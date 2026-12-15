//! Unit vocabulary and dimension vectors — the model behind warn-level
//! dimensional lint (FZ021).
//!
//! A `unit` string parses to a [`Dims`] vector over the seven SI base
//! dimensions plus data (`bit`/`B`/`kB`…). SI powers compose through
//! `*`, `·`, `.` or whitespace (`kg*m/s^2`, `A.m2`, `N m`), exponents
//! ride `^n` or a bare digit suffix (`s^-1`, `cm3`, `deg2`), and SI
//! prefixes resolve by longest match (`nT`, `kWh`, `mrad`). The raw
//! scale is deliberately ignored — dimensional analysis only.
//!
//! "Known unit" is a closed vocabulary: strings outside it report
//! `None`, which the linter turns into a warning, not a guess.

use crate::model::{ArithOp, Expr};
use core::fmt;

/// Dimension exponents over `[mass, length, time, current, temperature,
/// amount, luminous, data]` — `V` is `[1, 2, -3, -1, 0, 0, 0, 0]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dims(pub [i8; 8]);

const DIM0: [i8; 8] = [0; 8];

#[allow(clippy::too_many_arguments)]
const fn dims(m: i8, l: i8, t: i8, i: i8, th: i8, n: i8, j: i8, d: i8) -> [i8; 8] {
    [m, l, t, i, th, n, j, d]
}

impl Dims {
    pub const DIMLESS: Dims = Dims(DIM0);

    /// `a ^ n`: exponents scale (negative via `s^-2`).
    fn pow(self, n: i8) -> Dims {
        let mut d = self.0;
        for x in &mut d {
            *x = x.saturating_mul(n);
        }
        Dims(d)
    }

    /// No dimension — a count, a flag, a percentage, an angle.
    pub fn is_dimless(self) -> bool {
        self == Self::DIMLESS
    }

    /// The preferred vocabulary name for exactly these dimensions
    /// (`Hz`, `m/s`, `N`) — `None` for compositions nobody names.
    pub fn name(self) -> Option<&'static str> {
        NAMES.iter().find(|(_, d)| *d == self.0).map(|(n, _)| *n)
    }
}

/// `a * b` in dimensional arithmetic: exponents add.
impl core::ops::Mul for Dims {
    type Output = Dims;

    fn mul(self, rhs: Dims) -> Dims {
        let mut d = self.0;
        for (x, y) in d.iter_mut().zip(rhs.0) {
            *x = x.saturating_add(y);
        }
        Dims(d)
    }
}

/// `a / b`: exponents subtract.
impl core::ops::Div for Dims {
    type Output = Dims;

    fn div(self, rhs: Dims) -> Dims {
        let mut d = self.0;
        for (x, y) in d.iter_mut().zip(rhs.0) {
            *x = x.saturating_sub(y);
        }
        Dims(d)
    }
}

impl fmt::Display for Dims {
    /// `Hz`-style preferred name when one exists, else a composition:
    /// `kg*m^2*s^-3*A^-1`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(n) = self.name() {
            return f.write_str(n);
        }
        const BASES: [&str; 8] = ["kg", "m", "s", "A", "K", "mol", "cd", "B"];
        let mut first = true;
        for (i, e) in self.0.iter().enumerate() {
            if *e == 0 {
                continue;
            }
            if !first {
                f.write_str("*")?;
            }
            first = false;
            f.write_str(BASES[i])?;
            if *e != 1 {
                write!(f, "^{e}")?;
            }
        }
        if first {
            f.write_str("1")?;
        }
        Ok(())
    }
}

/// `(name, dims)` — the closed vocabulary, in preferred order for
/// `Dims::name` reverse lookup (`Hz` beats `rpm` for T⁻¹). Prefixed
/// forms are listed explicitly where common; `unit_dims` also strips a
/// leading SI prefix as a fallback.
const NAMES: &[(&str, [i8; 8])] = &[
    // Dimensionless labels — counts, enumerations, flags, angles.
    ("1", DIM0),
    ("count", DIM0),
    ("counts", DIM0),
    ("dn", DIM0),
    ("DN", DIM0),
    ("ADU", DIM0),
    ("raw", DIM0),
    ("step", DIM0),
    ("fr", DIM0),
    ("frame", DIM0),
    ("frames", DIM0),
    ("packet", DIM0),
    ("packets", DIM0),
    ("word", DIM0),
    ("LSB", DIM0),
    ("lsb", DIM0),
    ("enum", DIM0),
    ("flag", DIM0),
    ("bool", DIM0),
    ("%", DIM0),
    ("ppm", DIM0),
    ("ppb", DIM0),
    ("dB", DIM0),
    ("dBm", DIM0),
    ("dBW", DIM0),
    ("rad", DIM0),
    ("mrad", DIM0),
    ("urad", DIM0),
    ("sr", DIM0),
    ("deg", DIM0),
    ("arcmin", DIM0),
    ("arcsec", DIM0),
    ("mas", DIM0),
    ("px", DIM0),
    ("pixel", DIM0),
    ("sample", DIM0),
    // Data.
    ("B", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("byte", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("octet", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("bit", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("b", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("kbit", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("kB", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("MB", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("GB", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    ("TB", dims(0, 0, 0, 0, 0, 0, 0, 1)),
    // Length.
    ("m", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("km", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("cm", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("mm", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("um", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("µm", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("μm", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("nm", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    ("AU", dims(0, 1, 0, 0, 0, 0, 0, 0)),
    // Time.
    ("s", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("ms", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("us", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("µs", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("μs", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("ns", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("min", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("h", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("hr", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("d", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("day", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    ("yr", dims(0, 0, 1, 0, 0, 0, 0, 0)),
    // Mass.
    ("kg", dims(1, 0, 0, 0, 0, 0, 0, 0)),
    ("g", dims(1, 0, 0, 0, 0, 0, 0, 0)),
    ("mg", dims(1, 0, 0, 0, 0, 0, 0, 0)),
    ("ug", dims(1, 0, 0, 0, 0, 0, 0, 0)),
    ("t", dims(1, 0, 0, 0, 0, 0, 0, 0)),
    // Current.
    ("A", dims(0, 0, 0, 1, 0, 0, 0, 0)),
    ("mA", dims(0, 0, 0, 1, 0, 0, 0, 0)),
    ("uA", dims(0, 0, 0, 1, 0, 0, 0, 0)),
    ("µA", dims(0, 0, 0, 1, 0, 0, 0, 0)),
    ("μA", dims(0, 0, 0, 1, 0, 0, 0, 0)),
    ("kA", dims(0, 0, 0, 1, 0, 0, 0, 0)),
    // Temperature.
    ("K", dims(0, 0, 0, 0, 1, 0, 0, 0)),
    ("mK", dims(0, 0, 0, 0, 1, 0, 0, 0)),
    ("degC", dims(0, 0, 0, 0, 1, 0, 0, 0)),
    ("°C", dims(0, 0, 0, 0, 1, 0, 0, 0)),
    ("degF", dims(0, 0, 0, 0, 1, 0, 0, 0)),
    // Amount, luminous intensity.
    ("mol", dims(0, 0, 0, 0, 0, 1, 0, 0)),
    ("cd", dims(0, 0, 0, 0, 0, 0, 1, 0)),
    // Frequency and rate.
    ("Hz", dims(0, 0, -1, 0, 0, 0, 0, 0)),
    ("kHz", dims(0, 0, -1, 0, 0, 0, 0, 0)),
    ("MHz", dims(0, 0, -1, 0, 0, 0, 0, 0)),
    ("GHz", dims(0, 0, -1, 0, 0, 0, 0, 0)),
    ("rpm", dims(0, 0, -1, 0, 0, 0, 0, 0)),
    ("rps", dims(0, 0, -1, 0, 0, 0, 0, 0)),
    ("bps", dims(0, 0, -1, 0, 0, 0, 0, 1)),
    ("kbps", dims(0, 0, -1, 0, 0, 0, 0, 1)),
    ("Mbps", dims(0, 0, -1, 0, 0, 0, 0, 1)),
    ("Gbps", dims(0, 0, -1, 0, 0, 0, 0, 1)),
    ("Bps", dims(0, 0, -1, 0, 0, 0, 0, 1)),
    ("kBps", dims(0, 0, -1, 0, 0, 0, 0, 1)),
    // Force, pressure, energy, power.
    ("N", dims(1, 1, -2, 0, 0, 0, 0, 0)),
    ("mN", dims(1, 1, -2, 0, 0, 0, 0, 0)),
    ("kN", dims(1, 1, -2, 0, 0, 0, 0, 0)),
    ("Pa", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("hPa", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("kPa", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("MPa", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("bar", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("mbar", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("psi", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("atm", dims(1, -1, -2, 0, 0, 0, 0, 0)),
    ("J", dims(1, 2, -2, 0, 0, 0, 0, 0)),
    ("kJ", dims(1, 2, -2, 0, 0, 0, 0, 0)),
    ("MJ", dims(1, 2, -2, 0, 0, 0, 0, 0)),
    ("Wh", dims(1, 2, -2, 0, 0, 0, 0, 0)),
    ("kWh", dims(1, 2, -2, 0, 0, 0, 0, 0)),
    ("W", dims(1, 2, -3, 0, 0, 0, 0, 0)),
    ("mW", dims(1, 2, -3, 0, 0, 0, 0, 0)),
    ("kW", dims(1, 2, -3, 0, 0, 0, 0, 0)),
    ("MW", dims(1, 2, -3, 0, 0, 0, 0, 0)),
    // Charge, potential, capacitance, resistance, flux, inductance.
    ("C", dims(0, 0, 1, 1, 0, 0, 0, 0)),
    ("Ah", dims(0, 0, 1, 1, 0, 0, 0, 0)),
    ("mAh", dims(0, 0, 1, 1, 0, 0, 0, 0)),
    ("V", dims(1, 2, -3, -1, 0, 0, 0, 0)),
    ("mV", dims(1, 2, -3, -1, 0, 0, 0, 0)),
    ("kV", dims(1, 2, -3, -1, 0, 0, 0, 0)),
    ("F", dims(-1, -2, 4, 2, 0, 0, 0, 0)),
    ("mF", dims(-1, -2, 4, 2, 0, 0, 0, 0)),
    ("uF", dims(-1, -2, 4, 2, 0, 0, 0, 0)),
    ("µF", dims(-1, -2, 4, 2, 0, 0, 0, 0)),
    ("μF", dims(-1, -2, 4, 2, 0, 0, 0, 0)),
    ("pF", dims(-1, -2, 4, 2, 0, 0, 0, 0)),
    ("Ohm", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("ohm", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("Ω", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("kOhm", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("kΩ", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("MOhm", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("MΩ", dims(1, 2, -3, -2, 0, 0, 0, 0)),
    ("S", dims(-1, -2, 3, 2, 0, 0, 0, 0)),
    ("mS", dims(-1, -2, 3, 2, 0, 0, 0, 0)),
    ("Wb", dims(1, 2, -2, -1, 0, 0, 0, 0)),
    ("mWb", dims(1, 2, -2, -1, 0, 0, 0, 0)),
    ("T", dims(1, 0, -2, -1, 0, 0, 0, 0)),
    ("mT", dims(1, 0, -2, -1, 0, 0, 0, 0)),
    ("uT", dims(1, 0, -2, -1, 0, 0, 0, 0)),
    ("µT", dims(1, 0, -2, -1, 0, 0, 0, 0)),
    ("μT", dims(1, 0, -2, -1, 0, 0, 0, 0)),
    ("nT", dims(1, 0, -2, -1, 0, 0, 0, 0)),
    ("H", dims(1, 2, -2, -2, 0, 0, 0, 0)),
    ("mH", dims(1, 2, -2, -2, 0, 0, 0, 0)),
    // Acceleration — `g` stays the gram; gee takes a distinct spelling.
    ("gee", dims(0, 1, -2, 0, 0, 0, 0, 0)),
    ("gn", dims(0, 1, -2, 0, 0, 0, 0, 0)),
];

/// SI prefix letters the fallback strips before a table retry
/// (`nT` → `T`, `kWh` → `Wh`, `mrad` → `rad`).
const PREFIXES: &[char] = &[
    'Y', 'Z', 'E', 'P', 'T', 'G', 'M', 'k', 'h', 'd', 'c', 'm', 'u', 'µ', 'μ', 'n', 'p', 'f',
];

/// One factor in a unit expression: a name plus an exponent
/// (`m2` → `m`², `s^-1` → `s`⁻¹).
fn factor(tok: &str) -> Option<(&str, i8)> {
    let (name, exp) = match tok.find('^') {
        Some(c) => (&tok[..c], tok[c + 1..].parse::<i8>().ok()?),
        None => {
            let digits = tok
                .char_indices()
                .rev()
                .take_while(|(_, c)| c.is_ascii_digit())
                .map(|(i, _)| i)
                .min();
            match digits {
                Some(i) => (&tok[..i], tok[i..].parse::<i8>().ok()?),
                None => (tok, 1),
            }
        }
    };
    if name.is_empty() || exp == 0 {
        return None;
    }
    Some((name, exp))
}

/// Dimensions of a single unit name: exact table match, then one
/// leading SI prefix stripped before a retry (`nT`, `mrad`, `dK`).
fn unit_dims(name: &str) -> Option<Dims> {
    if let Some((_, d)) = NAMES.iter().find(|(n, _)| *n == name) {
        return Some(Dims(*d));
    }
    let mut chars = name.chars();
    let first = chars.next()?;
    if PREFIXES.contains(&first) {
        let rest = chars.as_str();
        if let Some((_, d)) = NAMES.iter().find(|(n, _)| *n == rest) {
            return Some(Dims(*d));
        }
    }
    None
}

/// Parses a `unit` string into its dimension vector: factors joined by
/// `*`, `·`, `×`, `.` or whitespace, `/` inverting the one factor that
/// follows it (`m/s^2`, `kg m`). `None` for anything outside the
/// vocabulary.
pub fn parse(s: &str) -> Option<Dims> {
    let is_sep = |c: char| c.is_ascii_whitespace() || matches!(c, '*' | '·' | '×' | '.' | '/');
    let mut d = Dims::DIMLESS;
    let mut any = false;
    // The last significant separator before the current token — only
    // `/` inverts; whitespace alone never does. `expect` tracks "a
    // separator was consumed, a factor must follow" — doubled or
    // trailing separators are malformed.
    let mut sig: Option<char> = None;
    let mut expect = false;
    let mut start: Option<usize> = None;
    for (i, c) in s.char_indices().chain([(s.len(), ' ')]) {
        if is_sep(c) {
            if let Some(st) = start.take() {
                let tok = &s[st..i];
                // Whole-token match first so `1` (dimensionless) is not
                // mistaken for an exponent.
                let f = match unit_dims(tok) {
                    Some(d) => d,
                    None => {
                        let (name, exp) = factor(tok)?;
                        unit_dims(name)?.pow(exp)
                    }
                };
                d = if sig == Some('/') { d / f } else { d * f };
                any = true;
                expect = false;
            } else if !c.is_ascii_whitespace() && (expect || !any) {
                return None;
            }
            if !c.is_ascii_whitespace() {
                sig = Some(c);
                expect = true;
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    (any && !expect).then_some(d)
}

/// The dimension an `expr` computes: `*`/`/` compose, `+`/`-` unify
/// equal dimensions with a bare-literal side adopting the other's
/// (`rate + 5` is `rate`'s). `Err` carries the offending operator and
/// both operand dimensions of the first `+`/`-` mismatch.
pub fn eval_dims(
    e: &Expr,
    get: &mut impl FnMut(&str) -> Dims,
) -> Result<Dims, (ArithOp, Dims, Dims)> {
    dims_of(e, get).map(|(d, _)| d)
}

/// `(dims, pure)` — `pure` marks a subtree that evaluates without
/// members (a literal or literal arithmetic), which `+`/`-` treat as
/// polymorphic.
fn dims_of(
    e: &Expr,
    get: &mut impl FnMut(&str) -> Dims,
) -> Result<(Dims, bool), (ArithOp, Dims, Dims)> {
    match e {
        Expr::Lit(_) => Ok((Dims::DIMLESS, true)),
        Expr::Member(n) => Ok((get(n), false)),
        Expr::Bin(op, a, b) => {
            let (da, pa) = dims_of(a, get)?;
            let (db, pb) = dims_of(b, get)?;
            let pure = pa && pb;
            match op {
                ArithOp::Mul => Ok((da * db, pure)),
                ArithOp::Div => Ok((da / db, pure)),
                ArithOp::Add | ArithOp::Sub => {
                    if da == db {
                        Ok((da, pure))
                    } else if pa {
                        Ok((db, false))
                    } else if pb {
                        Ok((da, false))
                    } else {
                        Err((*op, da, db))
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn d(v: [i8; 8]) -> Option<Dims> {
        Some(Dims(v))
    }

    #[test]
    fn parse_base_derived_and_prefixed() {
        assert_eq!(parse("m"), d(dims(0, 1, 0, 0, 0, 0, 0, 0)));
        assert_eq!(parse("s"), d(dims(0, 0, 1, 0, 0, 0, 0, 0)));
        assert_eq!(parse("V"), d(dims(1, 2, -3, -1, 0, 0, 0, 0)));
        assert_eq!(parse("N"), d(dims(1, 1, -2, 0, 0, 0, 0, 0)));
        // Composed forms: `*`, `.`, whitespace, `/`, `^`, bare exponents.
        assert_eq!(parse("m/s"), d(dims(0, 1, -1, 0, 0, 0, 0, 0)));
        assert_eq!(parse("kg*m/s^2"), d(dims(1, 1, -2, 0, 0, 0, 0, 0)));
        assert_eq!(parse("kg m s^-2"), d(dims(1, 1, -2, 0, 0, 0, 0, 0)));
        assert_eq!(parse("A.m2"), d(dims(0, 2, 0, 1, 0, 0, 0, 0)));
        assert_eq!(parse("cm3"), d(dims(0, 3, 0, 0, 0, 0, 0, 0)));
        assert_eq!(parse("deg/s"), d(dims(0, 0, -1, 0, 0, 0, 0, 0)));
        assert_eq!(parse("rad/s"), d(dims(0, 0, -1, 0, 0, 0, 0, 0)));
        // Prefixes resolve by longest match; `nT` is nanotesla, `mT`
        // milli — `T` is tesla, `min` is minutes not m·in.
        assert_eq!(parse("nT"), d(dims(1, 0, -2, -1, 0, 0, 0, 0)));
        assert_eq!(parse("min"), d(dims(0, 0, 1, 0, 0, 0, 0, 0)));
        assert_eq!(parse("ms"), d(dims(0, 0, 1, 0, 0, 0, 0, 0)));
        assert_eq!(parse("kWh"), d(dims(1, 2, -2, 0, 0, 0, 0, 0)));
        assert_eq!(parse("mrad"), d(DIM0));
        // Dimensionless labels and data.
        assert_eq!(parse("1"), d(DIM0));
        assert_eq!(parse("%"), d(DIM0));
        assert_eq!(parse("deg2"), d(DIM0));
        assert_eq!(parse("count"), d(DIM0));
        assert_eq!(parse("LSB"), d(DIM0));
        assert_eq!(parse("B"), d(dims(0, 0, 0, 0, 0, 0, 0, 1)));
        assert_eq!(parse("kB"), d(dims(0, 0, 0, 0, 0, 0, 0, 1)));
        assert_eq!(parse("Mbps"), d(dims(0, 0, -1, 0, 0, 0, 0, 1)));
        for bad in ["", " ", "quat", "m/s^", "u8", "x9", "*", "m *", "m//s"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn dims_display_prefers_vocabulary_names() {
        assert_eq!(parse("V").unwrap().to_string(), "V");
        assert_eq!(parse("Hz").unwrap().to_string(), "Hz");
        assert_eq!(parse("m/s").unwrap().to_string(), "m*s^-1");
        assert_eq!(parse("kg*m/s^2").unwrap().to_string(), "N");
        assert_eq!(Dims::DIMLESS.to_string(), "1");
    }

    #[test]
    fn eval_dims_compose_and_unify() {
        let e = |s: &str| Expr::parse(s).unwrap();
        let mut get = |n: &str| match n {
            "rate" => parse("Hz").unwrap(),
            "volts" => parse("V").unwrap(),
            _ => Dims::DIMLESS,
        };
        assert_eq!(
            eval_dims(&e("rate * volts"), &mut get),
            Ok(parse("Hz").unwrap() * parse("V").unwrap())
        );
        assert_eq!(eval_dims(&e("rate / rate"), &mut get), Ok(Dims::DIMLESS));
        // A bare literal adopts the other side's dimensions.
        assert_eq!(
            eval_dims(&e("rate + 5"), &mut get),
            Ok(parse("Hz").unwrap())
        );
        assert_eq!(
            eval_dims(&e("rate + (0 - 3)"), &mut get),
            Ok(parse("Hz").unwrap())
        );
        // Equal dimensions unify.
        assert_eq!(
            eval_dims(&e("rate - 3"), &mut get),
            Ok(parse("Hz").unwrap())
        );
        // Mismatched operands report the operator and both sides.
        assert_eq!(
            eval_dims(&e("rate + volts"), &mut get),
            Err((ArithOp::Add, parse("Hz").unwrap(), parse("V").unwrap()))
        );
    }
}
