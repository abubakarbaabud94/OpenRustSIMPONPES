//! The pondok's local calendar. Local time is always UTC now plus the configured
//! zone: the system's own offset is never read.

use std::str::FromStr;

use time::{Date, OffsetDateTime, UtcOffset};

/// An Indonesian time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Wib,
    Wita,
    Wit,
}

impl Zone {
    pub fn offset(self) -> UtcOffset {
        let hours = match self {
            Zone::Wib => 7,
            Zone::Wita => 8,
            Zone::Wit => 9,
        };
        UtcOffset::from_hms(hours, 0, 0).expect("valid offset")
    }

    /// The value stored in the `zone` setting.
    pub fn as_str(self) -> &'static str {
        match self {
            Zone::Wib => "WIB",
            Zone::Wita => "WITA",
            Zone::Wit => "WIT",
        }
    }
}

impl FromStr for Zone {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        [Zone::Wib, Zone::Wita, Zone::Wit]
            .into_iter()
            .find(|zone| zone.as_str() == value)
            .ok_or_else(|| anyhow::anyhow!("unknown zone: {value}"))
    }
}

/// Today's date in the zone.
pub fn local_today(zone: Zone) -> Date {
    local_date_of(OffsetDateTime::now_utc(), zone)
}

/// The date in the zone at that moment.
pub fn local_date_of(time: OffsetDateTime, zone: Zone) -> Date {
    time.to_offset(zone.offset()).date()
}

/// The billing period of a date, `YYYY-MM`.
pub fn period_of(date: Date) -> String {
    format!("{:04}-{:02}", date.year(), u8::from(date.month()))
}

const MONTHS: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

/// (year, month 1-12) of a `YYYY-MM` text.
fn parse_period(period: &str) -> Option<(u16, u8)> {
    let (year, month) = period.split_once('-')?;
    let digits = |part: &str, len| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(year, 4) || !digits(month, 2) {
        return None;
    }
    let month = month.parse().ok().filter(|m| (1..=12).contains(m))?;
    Some((year.parse().ok()?, month))
}

/// Whether this is a period written as `YYYY-MM`.
pub fn valid_period(period: &str) -> bool {
    parse_period(period).is_some()
}

/// `"2027-01"` -> `"Januari 2027"`. Text that is not a period is returned as is.
pub fn period_label(period: &str) -> String {
    match parse_period(period) {
        Some((year, month)) => format!("{} {year}", MONTHS[usize::from(month - 1)]),
        None => period.to_owned(),
    }
}

/// The period after this one. Text that is not a period is returned as is, so a
/// caller stepping through periods must start from a valid one.
pub fn next_period(period: &str) -> String {
    match parse_period(period) {
        Some((year, 12)) => format!("{:04}-01", year + 1),
        Some((year, month)) => format!("{year:04}-{:02}", month + 1),
        None => period.to_owned(),
    }
}
