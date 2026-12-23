//! Turns an uploaded CSV or Excel file into a table of text cells.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek};
use std::path::Path;

use calamine::{Data, Reader, Xls, XlsError, XlsOptions, Xlsx, XlsxError};
use sha2::{Digest, Sha256};

use super::ImportError;

/// Largest file accepted for import.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

/// Largest table accepted. Both are checked before anything proportional to
/// them is allocated, as a small file can describe a huge table.
pub const MAX_ROWS: usize = 10_000;
pub const MAX_COLUMNS: usize = 100;
/// Most text accepted in all cells together: spreadsheets store a repeated
/// text once, so the file size does not bound it.
const MAX_TEXT_BYTES: usize = 20 * 1024 * 1024;
/// Cells calamine may allocate for the sheets of an .xls file: a full table
/// (`(MAX_ROWS + 1) * MAX_COLUMNS`) and some room for other sheets.
const MAX_XLS_CELLS: usize = 1_100_000;

const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";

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
fn table(
    rows: impl IntoIterator<Item = Result<Vec<String>, ImportError>>,
) -> Result<RawTable, ImportError> {
    let mut headers: Option<Vec<String>> = None;
    let mut data = Vec::new();
    let mut text_bytes = 0;
    for row in rows {
        let mut row = row?;
        count_text(&mut text_bytes, row.iter().map(String::len).sum())?;
        // Values beyond the last header are dropped.
        let width = headers.as_ref().map_or(row.len(), Vec::len);
        if row.iter().take(width).all(String::is_empty) {
            continue;
        }
        if headers.is_none() {
            if width > MAX_COLUMNS {
                return Err(ImportError::TooManyCells);
            }
            headers = Some(row);
        } else if data.len() == MAX_ROWS {
            return Err(ImportError::TooManyCells);
        } else {
            row.resize(width, String::new());
            data.push(row);
        }
    }
    let headers = headers.ok_or(ImportError::NoHeader)?;
    Ok(RawTable {
        headers,
        rows: data,
    })
}

fn read_csv(bytes: &[u8]) -> Result<RawTable, ImportError> {
    // Text never contains NUL: this is a binary file with the wrong name.
    if bytes.contains(&0) {
        return Err(ImportError::Unreadable);
    }
    let text = decode(bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes));
    let (delimiter, text) = header_line(&text);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    table(reader.records().map(|record| {
        let record = record.map_err(|_| ImportError::Unreadable)?;
        Ok(record.iter().map(|cell| cell.trim().to_owned()).collect())
    }))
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

/// Reads the first worksheet. The content, not the extension, tells .xlsx from
/// .xls; other spreadsheet formats are not accepted.
fn read_excel(bytes: &[u8]) -> Result<RawTable, ImportError> {
    if let Ok(workbook) = Xlsx::new(Cursor::new(bytes)) {
        return read_xlsx(workbook);
    }
    // `Xls` builds a dense grid for every sheet as soon as the file is opened,
    // so the limit has to be given to it.
    let mut options = XlsOptions::default();
    options.max_cells = MAX_XLS_CELLS;
    let mut workbook =
        Xls::new_with_options(Cursor::new(bytes), options).map_err(|error| match error {
            XlsError::CellLimitExceeded { .. } => ImportError::TooManyCells,
            _ => ImportError::Unreadable,
        })?;
    let range = workbook
        .worksheet_range_at(0)
        .ok_or(ImportError::NoHeader)?
        .map_err(|_| ImportError::Unreadable)?;
    // Within that limit the grid may still be larger than a table may be.
    if let Some((row, column)) = range.end() {
        check_position(row, column)?;
    }
    table(
        range
            .rows()
            .map(|row| Ok(row.iter().map(cell_text).collect())),
    )
}

/// Walks the cells one by one: calamine's own `worksheet_range` allocates the
/// whole rectangle between the outermost cells, however far apart they are.
fn read_xlsx<R: Read + Seek>(mut workbook: Xlsx<R>) -> Result<RawTable, ImportError> {
    let name = workbook
        .sheet_names()
        .into_iter()
        .next()
        .ok_or(ImportError::NoHeader)?;
    let mut reader = match workbook.worksheet_cells_reader(&name) {
        Ok(reader) => reader,
        Err(XlsxError::NotAWorksheet(_)) => return Err(ImportError::NoHeader),
        Err(_) => return Err(ImportError::Unreadable),
    };

    let mut cells = BTreeMap::new();
    let mut text_bytes = 0;
    while let Some(cell) = reader.next_cell().map_err(|_| ImportError::Unreadable)? {
        let (row, column) = cell.get_position();
        let text = cell_text(&cell.get_value().clone().into());
        // Formatting alone can reach far beyond the data.
        if text.is_empty() {
            continue;
        }
        check_position(row, column)?;
        count_text(&mut text_bytes, text.len())?;
        cells.insert((row, column), text);
    }

    // The table spans the columns that hold a value.
    let columns = cells.keys().map(|&(_, column)| column);
    let first = columns.clone().min().unwrap_or(0);
    let width = columns.max().map_or(0, |last| (last - first) as usize + 1);
    let mut rows = BTreeMap::new();
    for ((row, column), text) in cells {
        rows.entry(row)
            .or_insert_with(|| vec![String::new(); width])[(column - first) as usize] = text;
    }
    table(rows.into_values().map(Ok))
}

/// Rejects a worksheet position (zero-based) outside the header row plus
/// `MAX_ROWS` rows, or outside `MAX_COLUMNS` columns.
fn check_position(row: u32, column: u32) -> Result<(), ImportError> {
    if row as usize > MAX_ROWS || column as usize >= MAX_COLUMNS {
        return Err(ImportError::TooManyCells);
    }
    Ok(())
}

/// Adds to the running size of the cell texts, up to `MAX_TEXT_BYTES`.
fn count_text(total: &mut usize, bytes: usize) -> Result<(), ImportError> {
    *total = total.saturating_add(bytes);
    if *total > MAX_TEXT_BYTES {
        return Err(ImportError::TooManyCells);
    }
    Ok(())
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
