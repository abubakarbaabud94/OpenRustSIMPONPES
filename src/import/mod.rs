//! Importing santri and wali data from CSV and Excel files.

pub mod parse;

use std::fmt;

/// Why an uploaded file could not be read. `Display` is shown to the user.
#[derive(Debug)]
pub enum ImportError {
    TooLarge,
    Unsupported,
    LegacyExcel,
    Unreadable,
    NoHeader,
    TooManyCells,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "File terlalu besar (maksimal 5 MB)",
            Self::Unsupported => "Format file tidak didukung. Gunakan CSV atau Excel (.xlsx)",
            Self::LegacyExcel => {
                "File Excel lama (.xls) tidak didukung. Simpan ulang sebagai .xlsx lalu unggah lagi."
            }
            Self::Unreadable => {
                "File tidak bisa dibaca. Pastikan formatnya CSV atau Excel (.xlsx)."
            }
            Self::NoHeader => "File kosong atau tidak punya baris judul.",
            Self::TooManyCells => {
                "File terlalu besar untuk diimpor (maksimal 10.000 baris dan 100 kolom)"
            }
        })
    }
}

impl std::error::Error for ImportError {}
