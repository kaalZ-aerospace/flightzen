//! Spreadsheet ICD import (CSV here; XLSX rows come from the CLI).
//!
//! Many teams keep their interface control document as a spreadsheet with one
//! row per parameter. This module turns such rows into a [`Dictionary`]. XTCE
//! files are imported by [`crate::xtce`].
//!
//! ## Columns
//!
//! Header names are case-insensitive; spaces and dashes count as `_`. Aliases
//! are in brackets.
//!
//! | Column | Meaning |
//! | :--- | :--- |
//! | `packet` [`packet_name`, `command`, `tc`] | Packet or command name (required) |
//! | `kind` [`direction`] | `tm` (default) or `tc` |
//! | `apid` | Decimal or `0x` hex (required on a packet's first row) |
//! | `service`, `subservice` | PUS type and subtype |
//! | `secondary_header` | `none`, `pus_tm_v2`, `pus_tc_v2`, `custom` |
//! | `rate_hz` | Packet rate |
//! | `name` [`parameter`, `field`, `arg`, `mnemonic`] | Parameter / argument name (required) |
//! | `offset_bits` [`bit_offset`] or `offset_bytes` [`byte_offset`] | Position in application data |
//! | `type` [`data_type`] | `u16`, `uint16`, `int8`, `float32`, `double`, `bool`, ... |
//! | `endianness` | `big` / `little` |
//! | `unit` [`units`] | Engineering unit |
//! | `calibration` | `poly:c0,c1,...`, `table:raw=eng;raw=eng`, or a calibration name |
//! | `warn_lo` / `warn_hi` / `alarm_lo` / `alarm_hi` | Limits |
//! | `range_min` / `range_max` [`min`, `max`] | Argument range |
//! | `enum` [`states`] | `0=OFF;1=ON` |
//! | `description` [`desc`] | Free text |

use crate::model::*;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// An import error, with the 1-based spreadsheet row (header is row 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IcdError {
    pub row: usize,
    pub message: String,
}

impl fmt::Display for IcdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "row {}: {}", self.row, self.message)
    }
}

/// Parses RFC 4180 CSV (quoted fields, `""` escapes, CRLF or LF). A leading
/// UTF-8 BOM is ignored.
pub fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, IcdError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut at_start = true;
    let mut line = 1;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if at_start => {
                quoted = true;
                at_start = false;
            }
            ',' => {
                row.push(core::mem::take(&mut field));
                at_start = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                row.push(core::mem::take(&mut field));
                rows.push(core::mem::take(&mut row));
                at_start = true;
                line += 1;
            }
            '"' => {
                return Err(IcdError {
                    row: line,
                    message: "stray quote inside an unquoted field".into(),
                })
            }
            _ => {
                field.push(c);
                at_start = false;
            }
        }
    }
    if quoted {
        return Err(IcdError {
            row: line,
            message: "unterminated quoted field".into(),
        });
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

/// Mission-level settings a spreadsheet does not carry.
#[derive(Debug, Clone, PartialEq)]
pub struct MissionInfo {
    pub name: String,
    pub version: Version,
    pub endianness: Endianness,
    pub time_code: Option<TimeCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Kind,
    Packet,
    Apid,
    Service,
    Subservice,
    SecondaryHeader,
    RateHz,
    Name,
    OffsetBits,
    OffsetBytes,
    Type,
    Endianness,
    Unit,
    Calibration,
    WarnLo,
    WarnHi,
    AlarmLo,
    AlarmHi,
    RangeMin,
    RangeMax,
    Enum,
    Description,
}

fn column(h: &str) -> Option<Col> {
    let n: String = h
        .trim()
        .chars()
        .map(|c| match c {
            ' ' | '-' => '_',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    Some(match n.as_str() {
        "kind" | "direction" => Col::Kind,
        "packet" | "packet_name" | "command" | "tc" => Col::Packet,
        "apid" => Col::Apid,
        "service" | "pus_service" => Col::Service,
        "subservice" | "pus_subservice" => Col::Subservice,
        "secondary_header" => Col::SecondaryHeader,
        "rate_hz" | "rate" => Col::RateHz,
        "name" | "parameter" | "field" | "arg" | "argument" | "mnemonic" => Col::Name,
        "offset_bits" | "bit_offset" => Col::OffsetBits,
        "offset_bytes" | "byte_offset" => Col::OffsetBytes,
        "type" | "data_type" | "datatype" => Col::Type,
        "endianness" | "byte_order" => Col::Endianness,
        "unit" | "units" => Col::Unit,
        "calibration" | "cal" => Col::Calibration,
        "warn_lo" | "warn_low" => Col::WarnLo,
        "warn_hi" | "warn_high" => Col::WarnHi,
        "alarm_lo" | "alarm_low" => Col::AlarmLo,
        "alarm_hi" | "alarm_high" => Col::AlarmHi,
        "range_min" | "min" => Col::RangeMin,
        "range_max" | "max" => Col::RangeMax,
        "enum" | "states" | "enumeration" => Col::Enum,
        "description" | "desc" => Col::Description,
        _ => return None,
    })
}

/// Normalises common ICD spellings of types to FlightZen types.
pub fn normalize_type(s: &str) -> Option<DataType> {
    let l = s.trim().to_ascii_lowercase();
    if let Some(t) = DataType::parse(&l) {
        return Some(t);
    }
    let alias = match l.as_str() {
        "bool" | "boolean" | "bit" | "flag" => "u1",
        "float" | "float32" | "single" | "real32" => "f32",
        "double" | "float64" | "real64" => "f64",
        "byte" | "uchar" => "u8",
        _ => {
            for (pre, to) in [
                ("uint", "u"),
                ("int", "i"),
                ("unsigned", "u"),
                ("signed", "i"),
            ] {
                if let Some(n) = l.strip_prefix(pre) {
                    let n = n.trim_start_matches(['_', ' ']).trim_end_matches("_t");
                    return DataType::parse(&format!("{to}{n}"));
                }
            }
            return None;
        }
    };
    DataType::parse(alias)
}

fn parse_int(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()
    } else {
        s.parse().ok()
    }
}

fn parse_f64(s: &str) -> Option<f64> {
    s.trim().parse().ok()
}

fn parse_calibration(s: &str) -> Result<CalibrationRef, String> {
    let s = s.trim();
    if let Some(body) = s.strip_prefix("poly:") {
        let coeffs: Option<Vec<f64>> = body.split(',').map(parse_f64).collect();
        return coeffs
            .map(|coeffs| CalibrationRef::Inline(Calibration::Poly { coeffs }))
            .ok_or_else(|| format!("bad polynomial `{s}` (use poly:c0,c1,...)"));
    }
    if let Some(body) = s.strip_prefix("table:") {
        let mut points = Vec::new();
        for p in body.split(';').filter(|p| !p.trim().is_empty()) {
            let (r, e) = p
                .split_once('=')
                .ok_or_else(|| format!("bad table point `{p}` (use raw=eng)"))?;
            match (parse_f64(r), parse_f64(e)) {
                (Some(r), Some(e)) => points.push([r, e]),
                _ => return Err(format!("bad table point `{p}`")),
            }
        }
        return Ok(CalibrationRef::Inline(Calibration::Table { points }));
    }
    if s.contains(':') {
        return Err(format!(
            "unknown calibration `{s}` (poly:..., table:..., or a name)"
        ));
    }
    Ok(CalibrationRef::Named(s.to_string()))
}

fn parse_enum(s: &str) -> Result<Vec<EnumEntry>, String> {
    let mut out = Vec::new();
    for item in s.split([';', '|']).filter(|i| !i.trim().is_empty()) {
        let (r, l) = item
            .split_once('=')
            .ok_or_else(|| format!("bad enum entry `{item}` (use 0=OFF;1=ON)"))?;
        let raw = parse_int(r).ok_or_else(|| format!("enum value `{r}` is not an integer"))?;
        out.push(EnumEntry {
            raw,
            label: l.trim().to_string(),
        });
    }
    Ok(out)
}

/// A `# flattened:` marker emitted by `import --flatten`: field `member`
/// of packet or command `owner` (`"packet:Name"`/`"command:Name"`) was
/// inlined from record type `ty` (span `span_bits`) at container path
/// `path` — `.`-joined member names with `[i]` for array elements.
/// `fmt --migrate` folds marked runs back into `[[type]]` records.
#[derive(Debug, Clone, PartialEq)]
pub struct FlattenMark {
    /// `"packet:Name"` / `"command:Name"` — which container the leaf
    /// field belongs to in the emitted TOML.
    pub owner: String,
    /// The flattened member's name (`Status_Mode`, `sa_0_voltage`).
    pub member: String,
    /// The `[[type]]` name the leaf's innermost container would get.
    pub ty: String,
    /// The record member chain to that container, `.`-joined with `[i]`
    /// on array elements (`Status`, `Outer.Inner`, `Kz_eps_Batt`,
    /// `sa[0]`). `fmt --migrate` rebuilds the type tree from it; the
    /// leaf name inside the record is the flattened member name minus
    /// `path` with `.`→`_` plus a trailing `_`.
    pub path: String,
    /// The container's wire span in bits.
    pub span_bits: u64,
}

/// Result of an import: the dictionary plus non-fatal notes (ignored columns).
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub dictionary: Dictionary,
    pub notes: Vec<String>,
    /// `# flattened:` markers, empty unless `--flatten` inlined records.
    pub markers: Vec<FlattenMark>,
}

/// Converts spreadsheet rows (first row = header) into a dictionary.
pub fn import_rows(rows: &[Vec<String>], mission: MissionInfo) -> Result<Imported, IcdError> {
    let Some((header, body)) = rows.split_first() else {
        return Err(IcdError {
            row: 1,
            message: "empty sheet".into(),
        });
    };
    let mut cols: Vec<Option<Col>> = Vec::new();
    let mut notes = Vec::new();
    for h in header {
        let c = column(h);
        if c.is_none() && !h.trim().is_empty() {
            notes.push(format!("ignored column `{}`", h.trim()));
        }
        if let Some(c) = c {
            if cols.contains(&Some(c)) {
                return Err(IcdError {
                    row: 1,
                    message: format!("column `{}` appears twice", h.trim()),
                });
            }
        }
        cols.push(c);
    }
    for need in [Col::Packet, Col::Name, Col::Type] {
        if !cols.contains(&Some(need)) {
            return Err(IcdError {
                row: 1,
                message: format!("missing required column {need:?}").to_ascii_lowercase(),
            });
        }
    }
    if !cols.contains(&Some(Col::OffsetBits)) && !cols.contains(&Some(Col::OffsetBytes)) {
        return Err(IcdError {
            row: 1,
            message: "missing column offset_bits (or offset_bytes)".into(),
        });
    }

    let mut packets: Vec<Packet> = Vec::new();
    let mut commands: Vec<Command> = Vec::new();
    for (i, r) in body.iter().enumerate() {
        let row_no = i + 2;
        if r.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        let e = |m: String| IcdError {
            row: row_no,
            message: m,
        };
        let get = |c: Col| -> Option<&str> {
            let idx = cols.iter().position(|x| *x == Some(c))?;
            r.get(idx).map(|s| s.trim()).filter(|s| !s.is_empty())
        };
        let req = |c: Col, what: &str| get(c).ok_or_else(|| e(format!("missing {what}")));
        let int_in = |c: Col, what: &str, max: i64| -> Result<Option<i64>, IcdError> {
            match get(c) {
                None => Ok(None),
                Some(s) => match parse_int(s) {
                    Some(v) if (0..=max).contains(&v) => Ok(Some(v)),
                    _ => Err(e(format!("{what} `{s}` must be an integer 0..={max}"))),
                },
            }
        };
        let f64_of = |c: Col, what: &str| -> Result<Option<f64>, IcdError> {
            match get(c) {
                None => Ok(None),
                Some(s) => parse_f64(s)
                    .map(Some)
                    .ok_or_else(|| e(format!("{what} `{s}` is not a number"))),
            }
        };
        let pair = |lo: Col, hi: Col, what: &str| -> Result<Option<[f64; 2]>, IcdError> {
            match (f64_of(lo, what)?, f64_of(hi, what)?) {
                (None, None) => Ok(None),
                (Some(a), Some(b)) => Ok(Some([a, b])),
                _ => Err(e(format!("{what} needs both low and high"))),
            }
        };

        let is_tc = match get(Col::Kind).map(|s| s.to_ascii_lowercase()) {
            None => false,
            Some(k) if k == "tm" || k == "telemetry" => false,
            Some(k) if k == "tc" || k == "telecommand" || k == "command" => true,
            Some(k) => return Err(e(format!("kind `{k}` must be tm or tc"))),
        };
        let pname = req(Col::Packet, "packet name")?.to_string();
        let name = sanitize_name(req(Col::Name, "parameter name")?);
        let ty_s = req(Col::Type, "type")?;
        let ty = normalize_type(ty_s).ok_or_else(|| e(format!("unknown type `{ty_s}`")))?;
        let offset_bits = match (
            int_in(Col::OffsetBits, "offset_bits", u32::MAX as i64)?,
            int_in(Col::OffsetBytes, "offset_bytes", (u32::MAX / 8) as i64)?,
        ) {
            (Some(b), _) => b as u32,
            (None, Some(b)) => (b * 8) as u32,
            (None, None) => return Err(e("missing offset".into())),
        };
        let endianness = match get(Col::Endianness).map(|s| s.to_ascii_lowercase()) {
            None => None,
            Some(s) if s == "big" || s == "be" => Some(Endianness::Big),
            Some(s) if s == "little" || s == "le" => Some(Endianness::Little),
            Some(s) => return Err(e(format!("endianness `{s}` must be big or little"))),
        };
        let calibration = get(Col::Calibration)
            .map(parse_calibration)
            .transpose()
            .map_err(e)?;
        let enumeration = get(Col::Enum)
            .map(parse_enum)
            .transpose()
            .map_err(e)?
            .unwrap_or_default();
        let unit = get(Col::Unit).map(ToString::to_string);
        let description = get(Col::Description).map(ToString::to_string);
        let apid = int_in(Col::Apid, "apid", 0x7FF)?.map(|v| v as u16);
        let service = int_in(Col::Service, "service", 255)?.map(|v| v as u8);
        let subservice = int_in(Col::Subservice, "subservice", 255)?.map(|v| v as u8);
        let sh = match get(Col::SecondaryHeader) {
            None => None,
            Some(s) => Some(
                SecondaryHeader::parse(&s.to_ascii_lowercase())
                    .ok_or_else(|| e(format!("unknown secondary_header `{s}`")))?,
            ),
        };

        if is_tc {
            let idx = match commands.iter().position(|c| c.name == pname) {
                Some(i) => i,
                None => {
                    let apid = apid.ok_or_else(|| {
                        e(format!("first row of command `{pname}` needs an apid"))
                    })?;
                    commands.push(Command {
                        name: pname.clone(),
                        apid,
                        service,
                        subservice,
                        id: None,
                        secondary_header: sh.unwrap_or(SecondaryHeader::PusTcV2),
                        description: None,
                        args: Vec::new(),
                    });
                    commands.len() - 1
                }
            };
            let c = &mut commands[idx];
            if apid.is_some_and(|a| a != c.apid) {
                return Err(e(format!("apid differs from earlier rows of `{pname}`")));
            }
            c.args.push(Argument {
                name,
                offset_bits,
                ty,
                type_ref: None,
                endianness,
                length: None,
                terminator: None,
                if_: None,
                calibration,
                unit,
                range: pair(Col::RangeMin, Col::RangeMax, "range")?,
                enumeration,
                default: None,
                description,
            });
        } else {
            let idx = match packets.iter().position(|p| p.name == pname) {
                Some(i) => i,
                None => {
                    let apid = apid
                        .ok_or_else(|| e(format!("first row of packet `{pname}` needs an apid")))?;
                    let default_sh = if service.is_some() && mission.time_code.is_some() {
                        SecondaryHeader::PusTmV2
                    } else {
                        SecondaryHeader::None
                    };
                    packets.push(Packet {
                        name: pname.clone(),
                        apid,
                        secondary_header: sh.unwrap_or(default_sh),
                        service,
                        subservice,
                        id: None,
                        rate_hz: f64_of(Col::RateHz, "rate_hz")?,
                        length_bytes: None,
                        crc: false,
                        description: None,
                        fields: Vec::new(),
                    });
                    packets.len() - 1
                }
            };
            let p = &mut packets[idx];
            if apid.is_some_and(|a| a != p.apid) {
                return Err(e(format!("apid differs from earlier rows of `{pname}`")));
            }
            let warn = pair(Col::WarnLo, Col::WarnHi, "warn limits")?;
            let alarm = pair(Col::AlarmLo, Col::AlarmHi, "alarm limits")?;
            p.fields.push(Field {
                name,
                offset_bits,
                ty,
                type_ref: None,
                endianness,
                length: None,
                terminator: None,
                if_: None,
                expr: None,
                calibration,
                unit,
                limits: if warn.is_some() || alarm.is_some() {
                    Some(Limits { warn, alarm })
                } else {
                    None
                },
                enumeration,
                description,
            });
        }
    }
    Ok(Imported {
        dictionary: Dictionary {
            imports: Vec::new(),
            mission: Mission {
                name: mission.name,
                version: mission.version,
                endianness: mission.endianness,
                time_code: mission.time_code,
                spacecraft_id: None,
                frame: None,
                description: None,
            },
            calibrations: Vec::new(),
            types: Vec::new(),
            packets,
            commands,
            signature: None,
        },
        notes,
        markers: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn mi() -> MissionInfo {
        MissionInfo {
            name: "ICD".into(),
            version: Version::new(0, 1, 0),
            endianness: Endianness::Big,
            time_code: None,
        }
    }

    #[test]
    fn csv_quoting() {
        let rows = parse_csv("a,b,c\r\n\"x, y\",\"say \"\"hi\"\"\",\n1,2,3").unwrap();
        assert_eq!(
            rows,
            vec![
                vec!["a", "b", "c"],
                vec!["x, y", "say \"hi\"", ""],
                vec!["1", "2", "3"]
            ]
        );
        assert!(parse_csv("\"open").is_err());
    }

    #[test]
    fn imports_rows() {
        let csv = "Packet,APID,Parameter,Byte Offset,Data Type,Units,Calibration,Warn Lo,Warn Hi,States,Notes\n\
                   EPS_HK,0x64,batt_voltage,0,uint16,V,\"poly:0,0.001\",6.8,8.4,,x\n\
                   EPS_HK,,heater,2,bool,,,,,0=OFF;1=ON,\n\
                   tc_row_skipped_as_tm,0x65,flag,0,u8,,,,,,\n";
        let rows = parse_csv(csv).unwrap();
        let imp = import_rows(&rows, mi()).unwrap();
        assert_eq!(imp.notes, vec!["ignored column `Notes`"]);
        let d = imp.dictionary;
        assert_eq!(d.packets.len(), 2);
        let f = &d.packets[0].fields;
        assert_eq!(f[0].ty, DataType::Uint(16));
        assert_eq!(f[1].offset_bits, 16);
        assert_eq!(f[1].ty, DataType::Uint(1));
        assert_eq!(f[1].enumeration[1].label, "ON");
        assert_eq!(f[0].limits.unwrap().warn, Some([6.8, 8.4]));
    }

    #[test]
    fn row_errors() {
        let rows = parse_csv("packet,apid,name,offset_bits,type\nA,,x,0,u8\n").unwrap();
        let e = import_rows(&rows, mi()).unwrap_err();
        assert_eq!(e.row, 2);
        let rows = parse_csv("packet,apid,name,offset_bits,type\nA,1,x,0,u99\n").unwrap();
        assert!(import_rows(&rows, mi())
            .unwrap_err()
            .message
            .contains("type"));
    }

    #[test]
    fn type_aliases() {
        assert_eq!(normalize_type("UINT16"), Some(DataType::Uint(16)));
        assert_eq!(normalize_type("int8_t"), Some(DataType::Int(8)));
        assert_eq!(normalize_type("double"), Some(DataType::F64));
        assert_eq!(normalize_type("char"), None);
    }
}
