//! The sheets: one prayer of one day, for the boys or the girls.

use std::collections::HashMap;

use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};
use time::{Date, Duration, OffsetDateTime};

use super::{Part, Prayer, Status, settings};
use crate::auth::CurrentUser;
use crate::{audit, db};

/// How far back an officer may take or change a sheet; admins have no limit.
pub const OFFICER_DAYS: i64 = 7;
const ENTITY: &str = "attendance_sheet";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub date: Date,
    pub prayer: Prayer,
    pub part: Part,
}

/// Why a sheet was not stored.
#[derive(Debug)]
pub enum SheetError {
    NotAllowed,
    Future,
    /// Too long ago for an officer.
    TooOld,
    /// This prayer is not taken.
    NotTaken,
    /// A mark that the page does not offer.
    BadMark,
    /// Nobody of the list is on it.
    Empty,
    /// Somebody stored it since it was opened.
    Changed,
    NotFound,
    Internal(anyhow::Error),
}

impl SheetError {
    /// The message for the user, if it is about what they did.
    pub fn message(&self) -> Option<&'static str> {
        Some(match self {
            SheetError::Future => "Tanggalnya belum tiba",
            SheetError::TooOld => {
                "Sudah lewat 7 hari, jadi hanya admin yang bisa mencatat atau membetulkannya"
            }
            SheetError::NotTaken => "Salat ini tidak diabsen. Admin bisa mengaturnya di Pengaturan",
            SheetError::Empty => "Tidak ada santri di lembar ini",
            SheetError::Changed => {
                "Belum tersimpan: lembar ini baru saja disimpan orang lain. Muat ulang untuk \
                 melihatnya, lalu tandai lagi yang belum ada"
            }
            SheetError::NotAllowed
            | SheetError::BadMark
            | SheetError::NotFound
            | SheetError::Internal(_) => return None,
        })
    }
}

impl From<sqlx::Error> for SheetError {
    fn from(error: sqlx::Error) -> Self {
        SheetError::Internal(error.into())
    }
}

impl From<anyhow::Error> for SheetError {
    fn from(error: anyhow::Error) -> Self {
        SheetError::Internal(error)
    }
}

/// One santri on a sheet.
pub struct Line {
    pub santri_id: i64,
    pub nis: String,
    pub name: String,
    pub room: Option<String>,
    pub status: Status,
}

pub struct Sheet {
    /// 0 while nobody has stored it.
    pub version: i64,
    /// Who stored it last, and when.
    pub saved: Option<(String, String)>,
    /// By room, those without one last; then by name.
    pub lines: Vec<Line>,
}

#[derive(sqlx::FromRow)]
struct Row {
    santri_id: i64,
    nis: String,
    name: String,
    room: Option<String>,
    status: i64,
}

fn lines(rows: Vec<Row>) -> anyhow::Result<Vec<Line>> {
    rows.into_iter()
        .map(|row| {
            Ok(Line {
                santri_id: row.santri_id,
                nis: row.nis,
                name: row.name,
                room: row.room,
                status: Status::from_i64(row.status)
                    .ok_or_else(|| anyhow::anyhow!("unknown attendance status {}", row.status))?,
            })
        })
        .collect()
}

async fn stored(conn: &mut SqliteConnection, key: Key) -> anyhow::Result<Option<(i64, i64)>> {
    Ok(sqlx::query_as(
        "SELECT id, version FROM attendance_sheets WHERE held_on = ? AND prayer = ? AND part = ?",
    )
    .bind(key.date.to_string())
    .bind(key.prayer.as_str())
    .bind(key.part.as_str())
    .fetch_optional(conn)
    .await?)
}

/// The sheet as stored, or a new one on which everybody is present.
pub async fn open(pool: &SqlitePool, key: Key) -> anyhow::Result<Sheet> {
    // One transaction, so that the version belongs to the lines.
    let mut tx = pool.begin().await?;
    let Some((id, version)) = stored(&mut tx, key).await? else {
        let rows = sqlx::query_as(
            "SELECT s.id AS santri_id, s.nis, s.full_name AS name, r.name AS room, 0 AS status \
             FROM santri s LEFT JOIN rooms r ON r.id = s.room_id \
             WHERE s.status = 'aktif' AND s.gender = ? \
             ORDER BY r.name IS NULL, r.name, s.full_name COLLATE NOCASE, s.id",
        )
        .bind(key.part.as_str())
        .fetch_all(&mut *tx)
        .await?;
        return Ok(Sheet {
            version: 0,
            saved: None,
            lines: lines(rows)?,
        });
    };
    let saved = sqlx::query_as(
        "SELECT u.full_name, h.updated_at FROM attendance_sheets h \
         JOIN users u ON u.id = h.updated_by WHERE h.id = ?",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let rows = sqlx::query_as(
        "SELECT s.id AS santri_id, s.nis, s.full_name AS name, r.name AS room, e.status \
         FROM attendance_entries e JOIN santri s ON s.id = e.santri_id \
         LEFT JOIN rooms r ON r.id = e.room_id WHERE e.sheet_id = ? \
         ORDER BY r.name IS NULL, r.name, s.full_name COLLATE NOCASE, s.id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Sheet {
        version,
        saved: Some(saved),
        lines: lines(rows)?,
    })
}

/// Whether the user may store this sheet today.
pub fn check(user: &CurrentUser, key: Key, today: Date) -> Result<(), SheetError> {
    if !user.attendance.contains(&key.part) {
        return Err(SheetError::NotAllowed);
    }
    if key.date > today {
        return Err(SheetError::Future);
    }
    if !user.is_admin() && key.date < today - Duration::days(OFFICER_DAYS) {
        return Err(SheetError::TooOld);
    }
    Ok(())
}

/// Stores what was marked on the page: `version` is that of the sheet it showed,
/// `marks` holds everybody on it. A new sheet gets those of them who are active
/// santri of the part; on one that exists only the marks change.
pub async fn save(
    pool: &SqlitePool,
    user: &CurrentUser,
    key: Key,
    version: i64,
    marks: &HashMap<i64, Status>,
    today: Date,
) -> Result<(), SheetError> {
    check(user, key, today)?;
    let offered = |mark: &Status| Status::choices(key.part).any(|choice| choice == *mark);
    if !marks.values().all(offered) {
        return Err(SheetError::BadMark);
    }
    let taken = settings::prayers(pool).await?.contains(&key.prayer);
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (action, sheet, changed) = match stored(&mut tx, key).await? {
        None if !taken => return Err(SheetError::NotTaken),
        // Opened before an admin deleted it.
        None if version != 0 => return Err(SheetError::Changed),
        None => {
            let listed: Vec<(i64, Option<i64>)> = sqlx::query_as(
                "SELECT id, room_id FROM santri WHERE status = 'aktif' AND gender = ? ORDER BY id",
            )
            .bind(key.part.as_str())
            .fetch_all(&mut *tx)
            .await?;
            let listed: Vec<(i64, Option<i64>, Status)> = listed
                .into_iter()
                .filter_map(|(id, room)| Some((id, room, *marks.get(&id)?)))
                .collect();
            if listed.is_empty() {
                return Err(SheetError::Empty);
            }
            let sheet = sqlx::query(
                "INSERT INTO attendance_sheets(held_on, prayer, part, created_by, created_at, \
                 updated_by, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?5)",
            )
            .bind(key.date.to_string())
            .bind(key.prayer.as_str())
            .bind(key.part.as_str())
            .bind(user.id)
            .bind(&now)
            .execute(&mut *tx)
            .await?
            .last_insert_rowid();
            for (santri, room, status) in &listed {
                sqlx::query(
                    "INSERT INTO attendance_entries(sheet_id, santri_id, room_id, status) \
                     VALUES (?, ?, ?, ?)",
                )
                .bind(sheet)
                .bind(santri)
                .bind(room)
                .bind(status.as_i64())
                .execute(&mut *tx)
                .await?;
            }
            ("create", sheet, listed.len())
        }
        Some((sheet, current)) => {
            let before: Vec<(i64, i64)> = sqlx::query_as(
                "SELECT santri_id, status FROM attendance_entries WHERE sheet_id = ?",
            )
            .bind(sheet)
            .fetch_all(&mut *tx)
            .await?;
            let changes: Vec<(i64, i64)> = before
                .into_iter()
                .filter_map(|(id, old)| {
                    let new = marks.get(&id)?.as_i64();
                    (new != old).then_some((id, new))
                })
                .collect();
            // As after a second click on the button.
            if changes.is_empty() {
                return Ok(());
            }
            if current != version {
                return Err(SheetError::Changed);
            }
            for (santri, status) in &changes {
                sqlx::query(
                    "UPDATE attendance_entries SET status = ? WHERE sheet_id = ? AND santri_id = ?",
                )
                .bind(status)
                .bind(sheet)
                .bind(santri)
                .execute(&mut *tx)
                .await?;
            }
            sqlx::query(
                "UPDATE attendance_sheets SET version = version + 1, updated_by = ?, \
                 updated_at = ? WHERE id = ?",
            )
            .bind(user.id)
            .bind(&now)
            .bind(sheet)
            .execute(&mut *tx)
            .await?;
            ("update", sheet, changes.len())
        }
    };
    log(&mut tx, user, action, sheet, key, changed).await?;
    tx.commit().await?;
    Ok(())
}

/// Neither names nor reasons: only how many santri it was about.
async fn log(
    conn: &mut SqliteConnection,
    user: &CurrentUser,
    action: &str,
    sheet: i64,
    key: Key,
    santri: usize,
) -> anyhow::Result<()> {
    let detail = json!({
        "date": key.date.to_string(),
        "prayer": key.prayer.as_str(),
        "part": key.part.slug(),
        "santri": santri,
    });
    audit::log(conn, Some(user.id), action, ENTITY, Some(sheet), detail).await
}

/// Takes a sheet of the wrong day or prayer away again. For admins.
pub async fn delete(pool: &SqlitePool, user: &CurrentUser, key: Key) -> Result<(), SheetError> {
    if !user.is_admin() {
        return Err(SheetError::NotAllowed);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (sheet, _) = stored(&mut tx, key).await?.ok_or(SheetError::NotFound)?;
    let entries = sqlx::query("DELETE FROM attendance_entries WHERE sheet_id = ?")
        .bind(sheet)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query("DELETE FROM attendance_sheets WHERE id = ?")
        .bind(sheet)
        .execute(&mut *tx)
        .await?;
    log(&mut tx, user, "delete", sheet, key, entries as usize).await?;
    tx.commit().await?;
    Ok(())
}

/// Those who were excused at the latest prayer stored in the 24 hours before.
pub struct Excused {
    pub date: Date,
    pub prayer: Prayer,
    pub marks: HashMap<i64, Status>,
}

pub async fn excused_before(pool: &SqlitePool, key: Key) -> anyhow::Result<Option<Excused>> {
    let Some(yesterday) = key.date.previous_day() else {
        return Ok(None);
    };
    let sheets: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, held_on, prayer FROM attendance_sheets \
         WHERE part = ? AND held_on IN (?, ?)",
    )
    .bind(key.part.as_str())
    .bind(key.date.to_string())
    .bind(yesterday.to_string())
    .fetch_all(pool)
    .await?;
    let latest = sheets
        .into_iter()
        .filter_map(|(id, held_on, prayer)| {
            let prayer = Prayer::parse(&prayer)?;
            let same_day = held_on == key.date.to_string();
            (same_day == (prayer < key.prayer)).then_some((same_day, prayer, id))
        })
        .max();
    let Some((same_day, prayer, id)) = latest else {
        return Ok(None);
    };
    let rows: Vec<(i64, i64)> =
        sqlx::query_as("SELECT santri_id, status FROM attendance_entries WHERE sheet_id = ?")
            .bind(id)
            .fetch_all(pool)
            .await?;
    let marks: HashMap<i64, Status> = rows
        .into_iter()
        .filter_map(|(id, status)| Some((id, Status::from_i64(status)?)))
        .filter(|(_, status)| status.is_excused())
        .collect();
    Ok((!marks.is_empty()).then_some(Excused {
        date: if same_day { key.date } else { yesterday },
        prayer,
        marks,
    }))
}
