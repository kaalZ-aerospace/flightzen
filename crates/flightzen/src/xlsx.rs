//! XLSX / ODS sheet reading via `calamine` (feature `xlsx`).

use calamine::{open_workbook_auto, Data, Reader};

fn cell(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        // Spreadsheets store integers as floats; show 16.0 as 16.
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::Float(f) => format!("{f}"),
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// Reads one sheet (the named one, or the first) as rows of strings.
pub fn read(path: &str, sheet: Option<&str>) -> Result<Vec<Vec<String>>, String> {
    let mut wb = open_workbook_auto(path).map_err(|e| e.to_string())?;
    let names = wb.sheet_names().to_vec();
    let name = match sheet {
        Some(s) => {
            if !names.iter().any(|n| n == s) {
                return Err(format!(
                    "no sheet named `{s}` (sheets: {})",
                    names.join(", ")
                ));
            }
            s.to_string()
        }
        None => names.first().cloned().ok_or("workbook has no sheets")?,
    };
    let range = wb.worksheet_range(&name).map_err(|e| e.to_string())?;
    Ok(range.rows().map(|r| r.iter().map(cell).collect()).collect())
}
