//! Checks the rows of a file against the chosen columns and the database.

use std::collections::{HashMap, HashSet};

use sqlx::{SqliteExecutor, SqlitePool};
use time::{Date, Duration, Month};

use super::parse::RawTable;
use super::{Field, Mapping};
use crate::db;
use crate::santri::routes::{NAME_REQUIRED, NIS_REQUIRED, NIS_TAKEN};
use crate::wali::{RELATIONS, phone};

const NIS_REPEATED: &str = "NIS ganda di dalam file";
const GENDER_REQUIRED: &str = "Jenis kelamin wajib diisi";
const BAD_GENDER: &str = "Jenis kelamin tidak dikenal (isi L atau P)";
const BAD_BIRTH_DATE: &str = "Tanggal lahir tidak valid";
const BAD_ENTRY_DATE: &str = "Tanggal masuk tidak valid";
const BAD_RELATION: &str = "Hubungan wali tidak dikenal (isi Ayah, Ibu, atau Wali lain)";
const BAD_WA: &str = "Nomor WA tidak valid";

/// The largest Excel serial number taken as a date (in the year 2119).
const MAX_SERIAL: u32 = 80_000;

/// The guardian named by a row.
#[derive(Debug, Clone)]
pub struct GuardianValues {
    pub full_name: String,
    /// Normalized.
    pub wa_number: Option<String>,
    pub relation: &'static str,
}

/// What a row says, in the stored form. Only meaningful without errors.
#[derive(Debug, Clone, Default)]
pub struct Values {
    pub nis: String,
    pub full_name: String,
    pub gender: String,
    pub birth_date: Option<String>,
    pub address: Option<String>,
    pub class: Option<String>,
    pub room: Option<String>,
    pub halaqah: Option<String>,
    pub entry_date: Option<String>,
    pub guardian: Option<GuardianValues>,
}

#[derive(Debug, Clone)]
pub struct RowResult {
    /// The row in the spreadsheet: the header is row 1.
    pub row_no: usize,
    pub values: Values,
    pub errors: Vec<String>,
}

impl RowResult {
    pub fn is_ready(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Every NIS in the database.
pub async fn existing_nis<'e>(
    executor: impl SqliteExecutor<'e>,
) -> anyhow::Result<HashSet<String>> {
    let nis: Vec<String> = sqlx::query_scalar("SELECT nis FROM santri")
        .fetch_all(executor)
        .await?;
    Ok(nis.into_iter().collect())
}

pub async fn validate(
    table: &RawTable,
    mapping: &Mapping,
    pool: &SqlitePool,
) -> anyhow::Result<Vec<RowResult>> {
    Ok(check(table, mapping, &existing_nis(pool).await?))
}

/// [`validate`] against NIS that were read already.
pub fn check(table: &RawTable, mapping: &Mapping, existing: &HashSet<String>) -> Vec<RowResult> {
    let cell = |row: &'_ [String], field| -> String {
        mapping
            .get(&field)
            .and_then(|&column| row.get(column))
            .map(|value| value.trim().to_owned())
            .unwrap_or_default()
    };
    let mut times_in_file: HashMap<String, usize> = HashMap::new();
    for row in &table.rows {
        *times_in_file.entry(cell(row, Field::Nis)).or_default() += 1;
    }
    table
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let value = |field| cell(row, field);
            let mut errors = Vec::new();
            let mut refuse = |message: &str| errors.push(message.to_owned());
            let text = |field| Some(value(field)).filter(|v| !v.is_empty());

            let nis = value(Field::Nis);
            if nis.is_empty() {
                refuse(NIS_REQUIRED);
            } else if times_in_file[&nis] > 1 {
                refuse(NIS_REPEATED);
            }
            if existing.contains(&nis) {
                refuse(NIS_TAKEN);
            }
            let full_name = value(Field::Name);
            if full_name.is_empty() {
                refuse(NAME_REQUIRED);
            }
            let gender = match value(Field::Gender).to_lowercase().as_str() {
                "l" | "laki-laki" | "putra" => "L",
                "p" | "perempuan" | "putri" => "P",
                "" => {
                    refuse(GENDER_REQUIRED);
                    ""
                }
                _ => {
                    refuse(BAD_GENDER);
                    ""
                }
            };
            let mut date = |field, message| {
                let typed = text(field)?;
                let date = parse_date(&typed);
                if date.is_none() {
                    refuse(message);
                }
                date
            };
            let birth_date = date(Field::BirthDate, BAD_BIRTH_DATE);
            let entry_date = date(Field::EntryDate, BAD_ENTRY_DATE);
            let wa_number = text(Field::Wa).and_then(|typed| {
                let number = phone::normalize(&typed).ok();
                if number.is_none() {
                    refuse(BAD_WA);
                }
                number
            });
            // Without a name or a number there is no guardian to speak of.
            let guardian_name = text(Field::GuardianName);
            let guardian = (guardian_name.is_some() || wa_number.is_some()).then(|| {
                let typed = value(Field::Relation).to_lowercase();
                let relation = if typed.is_empty() {
                    None
                } else {
                    let found = RELATIONS.into_iter().find(|r| r.to_lowercase() == typed);
                    if found.is_none() {
                        refuse(BAD_RELATION);
                    }
                    found
                };
                GuardianValues {
                    full_name: guardian_name.unwrap_or_else(|| format!("Wali {full_name}")),
                    wa_number,
                    // "Wali lain" claims the least.
                    relation: relation.unwrap_or(RELATIONS[2]),
                }
            });

            RowResult {
                row_no: index + 2,
                values: Values {
                    nis,
                    full_name,
                    gender: gender.to_owned(),
                    birth_date,
                    address: text(Field::Address),
                    class: text(Field::Class),
                    room: text(Field::Room),
                    halaqah: text(Field::Halaqah),
                    entry_date,
                    guardian,
                },
                errors,
            }
        })
        .collect()
}

/// `YYYY-MM-DD`, `DD/MM/YYYY`, `DD-MM-YYYY` or an Excel serial number, as
/// `YYYY-MM-DD`.
fn parse_date(value: &str) -> Option<String> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if digits(value) {
        let days = value
            .parse()
            .ok()
            .filter(|d| (1..=MAX_SERIAL).contains(d))?;
        // Day 0 of the Excel calendar, which counts a 29 February 1900.
        let start = Date::from_calendar_date(1899, Month::December, 30).ok()?;
        return Some(
            start
                .checked_add(Duration::days(i64::from(days)))?
                .to_string(),
        );
    }
    if db::valid_date(value) {
        return Some(value.to_owned());
    }
    let separator = if value.contains('/') { '/' } else { '-' };
    let mut parts = value.split(separator);
    let (day, month, year) = (parts.next()?, parts.next()?, parts.next()?);
    let fits = |part: &str| digits(part) && part.len() <= 2;
    if parts.next().is_some() || !fits(day) || !fits(month) || !digits(year) || year.len() != 4 {
        return None;
    }
    let date = format!("{year}-{month:0>2}-{day:0>2}");
    db::valid_date(&date).then_some(date)
}
