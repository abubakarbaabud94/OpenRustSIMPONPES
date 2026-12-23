//! Importing santri and wali data from CSV and Excel files.

pub mod parse;
pub mod routes;
pub mod validate;

use std::collections::HashMap;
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
    /// An .xlsx that unpacks to far more than a spreadsheet would.
    ArchiveTooLarge,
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
            Self::ArchiveTooLarge => {
                "Isi file Excel terlalu besar setelah dibuka. Simpan ulang file lalu coba lagi."
            }
        })
    }
}

impl std::error::Error for ImportError {}

/// Something a column of the file can be imported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Nis,
    Name,
    Gender,
    BirthDate,
    Address,
    Class,
    Room,
    Halaqah,
    EntryDate,
    GuardianName,
    Relation,
    Wa,
}

/// Which column (by index) each field is read from.
pub type Mapping = HashMap<Field, usize>;

impl Field {
    pub const ALL: [Field; 12] = [
        Field::Nis,
        Field::Name,
        Field::Gender,
        Field::BirthDate,
        Field::Address,
        Field::Class,
        Field::Room,
        Field::Halaqah,
        Field::EntryDate,
        Field::GuardianName,
        Field::Relation,
        Field::Wa,
    ];

    /// The name in forms and in `import_mappings`.
    pub fn key(self) -> &'static str {
        match self {
            Field::Nis => "nis",
            Field::Name => "nama",
            Field::Gender => "jenis_kelamin",
            Field::BirthDate => "tanggal_lahir",
            Field::Address => "alamat",
            Field::Class => "kelas",
            Field::Room => "kamar",
            Field::Halaqah => "halaqah",
            Field::EntryDate => "tanggal_masuk",
            Field::GuardianName => "nama_wali",
            Field::Relation => "hubungan_wali",
            Field::Wa => "wa_wali",
        }
    }

    /// Shown to the user, and used as header in the template file.
    pub fn label(self) -> &'static str {
        match self {
            Field::Nis => "NIS",
            Field::Name => "Nama",
            Field::Gender => "Jenis kelamin",
            Field::BirthDate => "Tanggal lahir",
            Field::Address => "Alamat",
            Field::Class => "Kelas",
            Field::Room => "Kamar",
            Field::Halaqah => "Halaqah",
            Field::EntryDate => "Tanggal masuk",
            Field::GuardianName => "Nama wali",
            Field::Relation => "Hubungan wali",
            Field::Wa => "WA wali",
        }
    }

    pub fn required(self) -> bool {
        matches!(self, Field::Nis | Field::Name | Field::Gender)
    }

    /// Header names that mean this field, as returned by [`plain`].
    fn aliases(self) -> &'static [&'static str] {
        match self {
            Field::Nis => &[
                "nis",
                "noinduk",
                "nomorinduk",
                "noinduksantri",
                "nomorinduksantri",
            ],
            Field::Name => &["nama", "namasantri", "namalengkap"],
            Field::Gender => &["jeniskelamin", "jk", "lp", "kelamin", "gender"],
            Field::BirthDate => &["tanggallahir", "tgllahir"],
            Field::Address => &["alamat"],
            Field::Class => &["kelas"],
            Field::Room => &["kamar", "asrama"],
            Field::Halaqah => &["halaqah", "halaqoh", "halakah"],
            Field::EntryDate => &["tanggalmasuk", "tglmasuk"],
            Field::GuardianName => &["namawali", "wali", "namaorangtua", "namaortu"],
            Field::Relation => &["hubunganwali", "hubungan"],
            Field::Wa => &[
                "wawali", "nohp", "wa", "whatsapp", "hpwali", "nowa", "nomorwa", "nomorhp",
                "nohpwali", "nowawali",
            ],
        }
    }
}

/// A header without case, spaces and punctuation.
fn plain(header: &str) -> String {
    header
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The mapping suggested by the header names; the first fitting column wins.
pub fn guess(headers: &[String]) -> Mapping {
    let headers: Vec<String> = headers.iter().map(|header| plain(header)).collect();
    Field::ALL
        .into_iter()
        .filter_map(|field| {
            let column = headers
                .iter()
                .position(|header| field.aliases().contains(&header.as_str()))?;
            Some((field, column))
        })
        .collect()
}
