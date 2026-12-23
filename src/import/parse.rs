//! Turns an uploaded CSV or Excel file into a table of text cells.

use std::borrow::Cow;
use std::io::Cursor;
use std::path::Path;

use calamine::{Data, Reader};
use sha2::{Digest, Sha256};

use super::ImportError;

/// Largest file accepted for import.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

const BOM: char = '\u{feff}';

/// The contents of an imported file. Every row has exactly one cell per header,
/// cells are trimmed, and rows without any value are left out. Header names may
/// be empty or repeated, so columns are identified by index.
#[derive(Debug, Clone)]
pub struct RawTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl RawTable {
    /// Identifies a file layout, so a column mapping can be remembered: the
    /// SHA-256 (hex) of the trimmed, lowercased headers joined with `|`.
    pub fn signature(&self) -> String {
        let joined = self
            .headers
            .iter()
            .map(|header| header.trim().to_lowercase())
            .collect::<Vec<_>>()
            .join("|");
        Sha256::digest(joined.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// Reads an uploaded file; the extension of `filename` selects the format.
pub fn read(bytes: &[u8], filename: &str) -> Result<RawTable, ImportError> {
    if bytes.len() > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let extension = Path::new(filename)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("csv") => read_csv(bytes),
        Some("xlsx" | "xls") => read_excel(bytes),
        _ => Err(ImportError::Unsupported),
    }
}

/// The first row with a value is the header row.
fn table(rows: impl IntoIterator<Item = Vec<String>>) -> Result<RawTable, ImportError> {
    let mut rows = rows
        .into_iter()
        .filter(|row| row.iter().any(|cell| !cell.is_empty()));
    let headers = rows.next().ok_or(ImportError::NoHeader)?;
    let rows = rows
        .map(|mut row| {
            row.resize(headers.len(), String::new());
            row
        })
        // Again: the only values of a row may have been beyond the last header.
        .filter(|row| row.iter().any(|cell| !cell.is_empty()))
        .collect();
    Ok(RawTable { headers, rows })
}

fn read_csv(bytes: &[u8]) -> Result<RawTable, ImportError> {
    // Text never contains NUL: this is a binary file with the wrong name.
    if bytes.contains(&0) {
        return Err(ImportError::Unreadable);
    }
    let text = decode(bytes);
    let text = text.strip_prefix(BOM).unwrap_or(&text);
    let (delimiter, text) = header_line(text);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let rows = reader
        .records()
        .map(|record| {
            record.map(|record| record.iter().map(|cell| cell.trim().to_owned()).collect())
        })
        .collect::<Result<Vec<Vec<String>>, _>>()
        .map_err(|_| ImportError::Unreadable)?;
    table(rows)
}

/// UTF-8, or else Windows-1252, which Excel on Windows uses when saving CSV.
fn decode(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => {
            encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0
        }
    }
}

/// Finds the header line, which is the first one that is more than blank or
/// separators. Returns the delimiter (`;` when that line has more of them than
/// commas, otherwise `,`) and the text from that line on. Separators inside
/// quoted fields are not counted.
fn header_line(text: &str) -> (u8, &str) {
    let (mut commas, mut semicolons) = (0, 0);
    let (mut quoted, mut field_start, mut has_name) = (false, true, false);
    let mut start = 0;
    for (at, c) in text.char_indices() {
        if quoted {
            quoted = c != '"';
            has_name |= quoted;
            // A quote right after the closing one continues the field.
            field_start = !quoted;
            continue;
        }
        match c {
            '\n' | '\r' if has_name => break,
            '\n' | '\r' => (commas, semicolons, start) = (0, 0, at + 1),
            ',' => commas += 1,
            ';' => semicolons += 1,
            '"' if field_start => quoted = true,
            c => has_name |= !c.is_whitespace(),
        }
        field_start = matches!(c, ',' | ';' | '\n' | '\r');
    }
    let delimiter = if semicolons > commas { b';' } else { b',' };
    (delimiter, if has_name { &text[start..] } else { "" })
}

/// Reads the first worksheet.
fn read_excel(bytes: &[u8]) -> Result<RawTable, ImportError> {
    let mut workbook = calamine::open_workbook_auto_from_rs(Cursor::new(bytes))
        .map_err(|_| ImportError::Unreadable)?;
    let range = workbook
        .worksheet_range_at(0)
        .ok_or(ImportError::NoHeader)?
        .map_err(|_| ImportError::Unreadable)?;
    table(range.rows().map(|row| row.iter().map(cell_text).collect()))
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty | Data::Error(_) => String::new(),
        Data::String(text) | Data::DurationIso(text) => text.trim().to_owned(),
        Data::Int(number) => number.to_string(),
        // `Display` for f64 writes whole numbers without ".0" or an exponent.
        Data::Float(number) => number.to_string(),
        Data::Bool(true) => "TRUE".to_owned(),
        Data::Bool(false) => "FALSE".to_owned(),
        Data::DateTime(value) if value.is_duration() => value.as_f64().to_string(),
        Data::DateTime(value) => {
            let (year, month, day, ..) = value.to_ymd_hms_milli();
            format!("{year:04}-{month:02}-{day:02}")
        }
        // "YYYY-MM-DDTHH:MM:SS": keep the date part.
        Data::DateTimeIso(text) => text.split('T').next().unwrap_or_default().to_owned(),
    }
}
