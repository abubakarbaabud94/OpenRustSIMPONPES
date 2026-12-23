//! Checks the rows of a file against the chosen columns and the database.

use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

use sqlx::{SqliteConnection, SqlitePool};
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

/// The Excel serial numbers taken as a date, and the years any date may be in.
/// Outside them a number is more likely a year or a typing error.
const SERIALS: RangeInclusive<u32> = 10_958..=73_051;
const YEARS: RangeInclusive<i32> = 1930..=2099;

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
    /// The row in the spreadsheet, or the line of a CSV file.
    pub row_no: usize,
    pub values: Values,
    pub errors: Vec<String>,
    /// Worth a look, but does not stop the row from being saved.
    pub note: Option<String>,
}

impl RowResult {
    pub fn is_ready(&self) -> bool {
        self.errors.is_empty()
    }
}

/// What [`check`] compares the file with.
pub struct Existing {
    /// Every NIS.
    pub nis: HashSet<String>,
    /// The guardian's name by WA number.
    pub guardians: HashMap<String, String>,
}

pub async fn existing(conn: &mut SqliteConnection) -> anyhow::Result<Existing> {
    let nis: Vec<String> = sqlx::query_scalar("SELECT nis FROM santri")
        .fetch_all(&mut *conn)
        .await?;
    let guardians: Vec<(String, String)> =
        sqlx::query_as("SELECT wa_number, full_name FROM guardians WHERE wa_number IS NOT NULL")
            .fetch_all(conn)
            .await?;
    Ok(Existing {
        nis: nis.into_iter().collect(),
        guardians: guardians.into_iter().collect(),
    })
}

pub async fn validate(
    table: &RawTable,
    mapping: &Mapping,
    pool: &SqlitePool,
) -> anyhow::Result<Vec<RowResult>> {
    let existing = existing(&mut *pool.acquire().await?).await?;
    Ok(check(table, mapping, &existing))
}

/// [`validate`] against what was read from the database already.
pub fn check(table: &RawTable, mapping: &Mapping, existing: &Existing) -> Vec<RowResult> {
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
    let mut results: Vec<RowResult> = table
        .rows
        .iter()
        .zip(&table.row_numbers)
        .map(|(row, &row_no)| {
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
            if existing.nis.contains(&nis) {
                refuse(NIS_TAKEN);
            }
            let full_name = value(Field::Name);
            if full_name.is_empty() {
                refuse(NAME_REQUIRED);
            }
            let typed_gender = value(Field::Gender);
            let gender = parse_gender(&typed_gender).unwrap_or_else(|| {
                refuse(if typed_gender.is_empty() {
                    GENDER_REQUIRED
                } else {
                    BAD_GENDER
                });
                ""
            });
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
                let typed = value(Field::Relation);
                let relation = if typed.is_empty() {
                    None
                } else {
                    let found = parse_relation(&typed);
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
                row_no,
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
                note: None,
            }
        })
        .collect();
    add_notes(&mut results, &existing.guardians);
    results
}

/// Points out the rows whose guardian will be saved under another name, as
/// their number is taken: a sign that the number may be wrong.
fn add_notes(results: &mut [RowResult], known: &HashMap<String, String>) {
    let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
    // The first row to be saved with each new number names its guardian.
    let mut first: HashMap<String, (usize, String)> = HashMap::new();
    for row in results.iter_mut().filter(|row| row.is_ready()) {
        let Some(guardian) = &row.values.guardian else {
            continue;
        };
        let Some(wa) = &guardian.wa_number else {
            continue;
        };
        if let Some(name) = known.get(wa) {
            if !same(name, &guardian.full_name) {
                row.note = Some(format!(
                    "Nomor WA sudah milik wali {name}; santri akan dihubungkan ke wali tersebut."
                ));
            }
        } else if let Some((row_no, name)) = first.get(wa) {
            if !same(name, &guardian.full_name) {
                row.note = Some(format!(
                    "Nomor WA sama dengan baris {row_no} ({name}); keduanya akan memakai satu \
                     data wali."
                ));
            }
        } else {
            first.insert(wa.clone(), (row.row_no, guardian.full_name.clone()));
        }
    }
}

/// `L` or `P` from the ways it is written in school spreadsheets.
fn parse_gender(value: &str) -> Option<&'static str> {
    match value.trim().to_lowercase().as_str() {
        "l" | "laki-laki" | "laki laki" | "lk" | "pria" | "ikhwan" | "putra" => Some("L"),
        "p" | "perempuan" | "pr" | "wanita" | "akhwat" | "putri" => Some("P"),
        _ => None,
    }
}

/// One of [`RELATIONS`] from the ways it is written.
fn parse_relation(value: &str) -> Option<&'static str> {
    let [father, mother, other] = RELATIONS;
    match value.trim().to_lowercase().as_str() {
        "ayah" | "bapak" | "abi" | "abah" => Some(father),
        "ibu" | "umi" | "ummi" | "mama" => Some(mother),
        "wali lain" | "orang tua" | "ortu" | "wali" | "lainnya" => Some(other),
        _ => None,
    }
}

/// `YYYY-MM-DD`, `DD/MM/YYYY`, `DD-MM-YYYY` or an Excel serial number, as
/// `YYYY-MM-DD`.
fn parse_date(value: &str) -> Option<String> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if digits(value) {
        let days = value.parse().ok().filter(|d| SERIALS.contains(d))?;
        // Day 0 of the Excel calendar, which counts a 29 February 1900.
        let start = Date::from_calendar_date(1899, Month::December, 30).ok()?;
        let date = start.checked_add(Duration::days(i64::from(days)))?;
        return in_years(date.to_string());
    }
    if db::valid_date(value) {
        return in_years(value.to_owned());
    }
    let separator = if value.contains('/') { '/' } else { '-' };
    let mut parts = value.split(separator);
    let (day, month, year) = (parts.next()?, parts.next()?, parts.next()?);
    let fits = |part: &str| digits(part) && part.len() <= 2;
    if parts.next().is_some() || !fits(day) || !fits(month) || !digits(year) || year.len() != 4 {
        return None;
    }
    let date = format!("{year}-{month:0>2}-{day:0>2}");
    db::valid_date(&date).then_some(date).and_then(in_years)
}

/// A `YYYY-MM-DD` date, if its year is one that is accepted.
fn in_years(date: String) -> Option<String> {
    let year = date.get(..4)?.parse().ok()?;
    YEARS.contains(&year).then_some(date)
}
