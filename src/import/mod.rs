//! Importing santri and wali data from CSV and Excel files.

pub mod parse;

use std::fmt;

/// Why an uploaded file could not be read. `Display` is shown to the user.
#[derive(Debug)]
pub enum ImportError {
    TooLarge,
    Unsupported,
    Unreadable,
    NoHeader,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "File terlalu besar (maksimal 5 MB)",
            Self::Unsupported => "Format file tidak didukung. Gunakan CSV atau Excel (.xlsx)",
            Self::Unreadable => {
                "File tidak bisa dibaca. Pastikan formatnya CSV atau Excel (.xlsx)."
            }
            Self::NoHeader => "File kosong atau tidak punya baris judul.",
        })
    }
}

impl std::error::Error for ImportError {}
