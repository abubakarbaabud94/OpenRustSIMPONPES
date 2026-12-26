//! Attendance at the congregational prayers (absensi jamaah).

pub mod lembar;
pub mod rekap;
pub mod routes;
pub mod settings;

use crate::auth::CurrentUser;
use crate::error::AppError;

/// Boys and girls pray apart, so each has sheets and officers of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Putra,
    Putri,
}

impl Part {
    pub const ALL: [Part; 2] = [Part::Putra, Part::Putri];

    /// As stored, also in `santri.gender`.
    pub fn as_str(self) -> &'static str {
        match self {
            Part::Putra => "L",
            Part::Putri => "P",
        }
    }

    /// In addresses.
    pub fn slug(self) -> &'static str {
        match self {
            Part::Putra => "putra",
            Part::Putri => "putri",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Part::Putra => "Putra",
            Part::Putri => "Putri",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.as_str() == value)
    }

    pub fn from_slug(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.slug() == value)
    }
}

/// In the order of a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Prayer {
    Tahajud,
    Subuh,
    Duha,
    Zuhur,
    Asar,
    Magrib,
    Isya,
}

impl Prayer {
    pub const ALL: [Prayer; 7] = [
        Prayer::Tahajud,
        Prayer::Subuh,
        Prayer::Duha,
        Prayer::Zuhur,
        Prayer::Asar,
        Prayer::Magrib,
        Prayer::Isya,
    ];

    /// As stored and in addresses.
    pub fn as_str(self) -> &'static str {
        match self {
            Prayer::Tahajud => "tahajud",
            Prayer::Subuh => "subuh",
            Prayer::Duha => "duha",
            Prayer::Zuhur => "zuhur",
            Prayer::Asar => "asar",
            Prayer::Magrib => "magrib",
            Prayer::Isya => "isya",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Prayer::Tahajud => "Tahajud",
            Prayer::Subuh => "Subuh",
            Prayer::Duha => "Duha",
            Prayer::Zuhur => "Zuhur",
            Prayer::Asar => "Asar",
            Prayer::Magrib => "Magrib",
            Prayer::Isya => "Isya",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.as_str() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Hadir,
    Masbuk,
    Izin,
    Sakit,
    Haid,
    Alpa,
}

impl Status {
    pub const ALL: [Status; 6] = [
        Status::Hadir,
        Status::Masbuk,
        Status::Izin,
        Status::Sakit,
        Status::Haid,
        Status::Alpa,
    ];

    pub fn as_i64(self) -> i64 {
        self as i64
    }

    pub fn from_i64(value: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.as_i64() == value)
    }

    /// In forms.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Hadir => "hadir",
            Status::Masbuk => "masbuk",
            Status::Izin => "izin",
            Status::Sakit => "sakit",
            Status::Haid => "haid",
            Status::Alpa => "alpa",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Hadir => "Hadir",
            Status::Masbuk => "Masbuk",
            Status::Izin => "Izin",
            Status::Sakit => "Sakit",
            Status::Haid => "Haid",
            Status::Alpa => "Alpa",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.as_str() == value)
    }

    /// Those that can be chosen for a part.
    pub fn choices(part: Part) -> impl Iterator<Item = Status> {
        Self::ALL
            .into_iter()
            .filter(move |item| part == Part::Putri || *item != Status::Haid)
    }

    /// Away with a reason, which counts neither for nor against a santri.
    pub fn is_excused(self) -> bool {
        matches!(self, Status::Izin | Status::Sakit | Status::Haid)
    }

    pub fn is_away(self) -> bool {
        self.is_excused() || self == Status::Alpa
    }
}

/// Open to admins and to the officers of at least one part.
pub fn require_attendance(user: &CurrentUser) -> Result<(), AppError> {
    if user.is_attendance() {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

pub fn require_part(user: &CurrentUser, part: Part) -> Result<(), AppError> {
    if user.attendance.contains(&part) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}
