//! Setoran: recording, cancelling and reading them, and what the form starts
//! with. A setoran is never deleted, only cancelled, and both changes are stored
//! together with their activity log entry.
//!
//! A stored row whose ayat are not a valid Quran range is logged and skipped.

use serde_json::json;
use sqlx::{AssertSqlSafe, SqlitePool};
use time::{Date, Month, OffsetDateTime};

use super::settings;
use crate::auth::CurrentUser;
use crate::finance::{clock, settings as app_settings};
use crate::quran::{self, Ayah, Range};
use crate::{audit, db, santri};

const ENTITY: &str = "setoran";
pub const PAGE_SIZE: u32 = 20;
/// The longest note and cancellation reason, in characters.
const MAX_TEXT_CHARS: usize = 200;

pub struct NewSetoran {
    pub santri_id: i64,
    pub recorded_on: Date,
    pub type_id: i64,
    pub range: Range,
    pub grade_id: i64,
    pub note: Option<String>,
    pub form_token: Option<String>,
}

/// Why a setoran was not stored or cancelled.
#[derive(Debug)]
pub enum SetoranError {
    NotFound,
    Forbidden,
    UnknownType,
    UnknownGrade,
    FutureDate,
    DateTooOld,
    NoteTooLong,
    ReasonRequired,
    ReasonTooLong,
    AlreadyCancelled,
    /// The form token was used by the setoran with this id.
    Duplicate(i64),
    Internal(anyhow::Error),
}

impl SetoranError {
    /// The message for the form, if the form can fix it.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            SetoranError::UnknownType => Some("Pilih jenis setoran"),
            SetoranError::UnknownGrade => Some("Pilih nilai"),
            SetoranError::FutureDate => Some("Tanggal setoran tidak boleh setelah hari ini"),
            SetoranError::DateTooOld => Some("Tanggal setoran tidak boleh sebelum 1 Januari 2000"),
            SetoranError::NoteTooLong => Some("Catatan maksimal 200 karakter"),
            SetoranError::ReasonRequired => Some("Alasan pembatalan wajib diisi"),
            SetoranError::ReasonTooLong => Some("Alasan pembatalan maksimal 200 karakter"),
            SetoranError::AlreadyCancelled => Some("Setoran ini sudah dibatalkan"),
            SetoranError::NotFound
            | SetoranError::Forbidden
            | SetoranError::Duplicate(_)
            | SetoranError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for SetoranError {
    fn from(error: sqlx::Error) -> Self {
        SetoranError::Internal(error.into())
    }
}

impl From<anyhow::Error> for SetoranError {
    fn from(error: anyhow::Error) -> Self {
        SetoranError::Internal(error)
    }
}

/// Stores a setoran recorded by `actor`, who must be allowed to see the santri,
/// and returns its id.
pub async fn record(
    pool: &SqlitePool,
    actor: &CurrentUser,
    new: NewSetoran,
) -> Result<i64, SetoranError> {
    let today = clock::local_today(app_settings::zone(pool).await?);
    record_on(pool, actor, new, today).await
}

/// [`record`] as if it were done on `today`.
pub(crate) async fn record_on(
    pool: &SqlitePool,
    actor: &CurrentUser,
    new: NewSetoran,
    today: Date,
) -> Result<i64, SetoranError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if !santri::visible_for_hafalan_in(&mut tx, actor, new.santri_id).await? {
        return Err(SetoranError::Forbidden);
    }
    // Before the rest: what was valid when first sent need not be any more.
    if let Some(token) = &new.form_token {
        let existing: Option<i64> =
            sqlx::query_scalar("SELECT id FROM setoran WHERE form_token = ?")
                .bind(token)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(id) = existing {
            return Err(SetoranError::Duplicate(id));
        }
    }
    if new.recorded_on > today {
        return Err(SetoranError::FutureDate);
    }
    if Date::from_calendar_date(2000, Month::January, 1).is_ok_and(|first| new.recorded_on < first)
    {
        return Err(SetoranError::DateTooOld);
    }
    let note = new.note.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.chars().count() > MAX_TEXT_CHARS) {
        return Err(SetoranError::NoteTooLong);
    }
    let kind: String =
        sqlx::query_scalar("SELECT name FROM setoran_types WHERE id = ? AND active = 1")
            .bind(new.type_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(SetoranError::UnknownType)?;
    let grade: String =
        sqlx::query_scalar("SELECT name FROM setoran_grades WHERE id = ? AND active = 1")
            .bind(new.grade_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(SetoranError::UnknownGrade)?;
    let (start, end) = (new.range.start, new.range.end);
    let id = sqlx::query(
        "INSERT INTO setoran(santri_id, recorded_on, ustadz_user_id, type_id, start_surah, \
         start_ayah, end_surah, end_ayah, grade_id, note, form_token, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(new.santri_id)
    .bind(new.recorded_on.to_string())
    .bind(actor.id)
    .bind(new.type_id)
    .bind(start.surah)
    .bind(start.ayah)
    .bind(end.surah)
    .bind(end.ayah)
    .bind(new.grade_id)
    .bind(note)
    .bind(&new.form_token)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    let detail = json!({
        "santri_id": new.santri_id,
        "range": new.range.label(),
        "type": kind,
        "grade": grade,
    });
    audit::log(&mut *tx, Some(actor.id), "create", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(id)
}

/// Cancels a setoran. Only its recorder or an admin may, and only while they may
/// see the santri.
pub async fn cancel(
    pool: &SqlitePool,
    actor: &CurrentUser,
    id: i64,
    reason: &str,
) -> Result<(), SetoranError> {
    let reason = reason.trim();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (santri_id, recorder, status): (i64, i64, String) =
        sqlx::query_as("SELECT santri_id, ustadz_user_id, status FROM setoran WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(SetoranError::NotFound)?;
    if !santri::visible_for_hafalan_in(&mut tx, actor, santri_id).await?
        || !(actor.is_admin() || actor.id == recorder)
    {
        return Err(SetoranError::Forbidden);
    }
    if status == "batal" {
        return Err(SetoranError::AlreadyCancelled);
    }
    if reason.is_empty() {
        return Err(SetoranError::ReasonRequired);
    }
    if reason.chars().count() > MAX_TEXT_CHARS {
        return Err(SetoranError::ReasonTooLong);
    }
    sqlx::query(
        "UPDATE setoran SET status = 'batal', cancel_reason = ?, cancelled_by = ?, \
         cancelled_at = ? WHERE id = ?",
    )
    .bind(reason)
    .bind(actor.id)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    let detail = json!({ "santri_id": santri_id, "reason": reason });
    audit::log(&mut *tx, Some(actor.id), "cancel", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(())
}

/// The four ayah columns of a row.
#[derive(sqlx::FromRow)]
pub(super) struct Span {
    start_surah: i64,
    start_ayah: i64,
    end_surah: i64,
    end_ayah: i64,
}

impl Span {
    /// The range of setoran `id`; `None`, and a line in the log, if the stored
    /// ayat are not one.
    pub(super) fn range(&self, id: i64) -> Option<Range> {
        let ayah = |surah: i64, ayah: i64| {
            Some(Ayah {
                surah: surah.try_into().ok()?,
                ayah: ayah.try_into().ok()?,
            })
        };
        let found = ayah(self.start_surah, self.start_ayah)
            .zip(ayah(self.end_surah, self.end_ayah))
            .and_then(|(start, end)| quran::range(start, end).ok());
        if found.is_none() {
            say_error!("setoran {id}: invalid ayah range, skipped");
        }
        found
    }
}

/// What the form for a santri's next setoran starts with.
pub struct Suggestion {
    /// The type used last, if still active; else the first active one that adds
    /// to the hafalan, if any, else the first active one.
    pub type_id: Option<i64>,
    /// The first ayah; `None` once the order is finished.
    pub start: Option<Ayah>,
    pub finished: bool,
}

#[derive(sqlx::FromRow)]
struct Previous {
    id: i64,
    #[sqlx(flatten)]
    span: Span,
    counts: bool,
}

pub async fn suggestion(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Suggestion> {
    let types = settings::types(pool, false).await?;
    let used: Option<i64> = sqlx::query_scalar(
        "SELECT type_id FROM setoran WHERE santri_id = ? AND status = 'sah' \
         ORDER BY recorded_on DESC, id DESC LIMIT 1",
    )
    .bind(santri_id)
    .fetch_optional(pool)
    .await?;
    let type_id = used
        .filter(|used| types.iter().any(|t| t.id == *used))
        .or_else(|| {
            let adding = types.iter().find(|t| t.adds);
            adding.or_else(|| types.first()).map(|t| t.id)
        });

    // A few rows, in case the latest one cannot be read.
    let previous: Vec<Previous> = sqlx::query_as(
        "SELECT s.id, s.start_surah, s.start_ayah, s.end_surah, s.end_ayah, g.counts \
         FROM setoran s \
         JOIN setoran_types t ON t.id = s.type_id \
         JOIN setoran_grades g ON g.id = s.grade_id \
         WHERE s.santri_id = ? AND s.status = 'sah' AND t.adds = 1 \
         ORDER BY s.recorded_on DESC, s.id DESC LIMIT 20",
    )
    .bind(santri_id)
    .fetch_all(pool)
    .await?;
    let order = settings::order(pool).await?;
    let last = previous
        .iter()
        .find_map(|row| Some((row.span.range(row.id)?, row.counts)));
    let start = match last {
        Some((range, true)) => quran::next_after_range(order, &range),
        // Not good enough: the same again.
        Some((range, false)) => Some(range.start),
        None => Some(quran::first(order)),
    };
    Ok(Suggestion {
        type_id,
        start,
        finished: start.is_none(),
    })
}

/// A stored setoran with the names that go with it.
pub struct Setoran {
    pub id: i64,
    pub santri_id: i64,
    pub santri_name: String,
    pub nis: String,
    pub recorded_on: String,
    pub ustadz_user_id: i64,
    pub ustadz_name: String,
    pub type_name: String,
    pub range: Range,
    pub grade_name: String,
    pub note: Option<String>,
    pub cancelled: bool,
    pub cancel_reason: Option<String>,
    pub cancelled_by_name: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    santri_id: i64,
    santri_name: String,
    nis: String,
    recorded_on: String,
    ustadz_user_id: i64,
    ustadz_name: String,
    type_name: String,
    #[sqlx(flatten)]
    span: Span,
    grade_name: String,
    note: Option<String>,
    status: String,
    cancel_reason: Option<String>,
    cancelled_by_name: Option<String>,
}

impl Row {
    fn into_setoran(self) -> Option<Setoran> {
        Some(Setoran {
            range: self.span.range(self.id)?,
            id: self.id,
            santri_id: self.santri_id,
            santri_name: self.santri_name,
            nis: self.nis,
            recorded_on: self.recorded_on,
            ustadz_user_id: self.ustadz_user_id,
            ustadz_name: self.ustadz_name,
            type_name: self.type_name,
            grade_name: self.grade_name,
            note: self.note,
            cancelled: self.status == "batal",
            cancel_reason: self.cancel_reason,
            cancelled_by_name: self.cancelled_by_name,
        })
    }
}

const SELECT: &str = "SELECT s.id, s.santri_id, p.full_name AS santri_name, p.nis, \
    s.recorded_on, s.ustadz_user_id, u.full_name AS ustadz_name, t.name AS type_name, \
    s.start_surah, s.start_ayah, s.end_surah, s.end_ayah, g.name AS grade_name, s.note, \
    s.status, s.cancel_reason, c.full_name AS cancelled_by_name \
    FROM setoran s \
    JOIN santri p ON p.id = s.santri_id \
    JOIN users u ON u.id = s.ustadz_user_id \
    JOIN setoran_types t ON t.id = s.type_id \
    JOIN setoran_grades g ON g.id = s.grade_id \
    LEFT JOIN users c ON c.id = s.cancelled_by";

/// Looks a setoran up without regard to who asks.
pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Setoran>> {
    let sql = format!("{SELECT} WHERE s.id = ?");
    let row: Option<Row> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row.and_then(Row::into_setoran))
}

/// One page (counted from 1) of a santri's setoran, newest first, cancelled ones
/// included, and how many there are in all.
pub async fn for_santri(
    pool: &SqlitePool,
    santri_id: i64,
    page: u32,
) -> anyhow::Result<(Vec<Setoran>, u64)> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM setoran WHERE santri_id = ?")
        .bind(santri_id)
        .fetch_one(pool)
        .await?;
    let sql = format!(
        "{SELECT} WHERE s.santri_id = ? ORDER BY s.recorded_on DESC, s.id DESC LIMIT ? OFFSET ?"
    );
    let rows: Vec<Row> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(santri_id)
        .bind(PAGE_SIZE)
        .bind(i64::from(page.max(1) - 1) * i64::from(PAGE_SIZE))
        .fetch_all(pool)
        .await?;
    let found = rows.into_iter().filter_map(Row::into_setoran).collect();
    Ok((found, total.try_into()?))
}

/// The date of the latest valid setoran of each of these santri that has one.
pub async fn last_dates(
    pool: &SqlitePool,
    santri_ids: &[i64],
) -> anyhow::Result<std::collections::HashMap<i64, String>> {
    if santri_ids.is_empty() {
        return Ok(Default::default());
    }
    // A subquery per santri reads one index entry, not their whole history.
    let mut query = sqlx::QueryBuilder::new(
        "SELECT p.id, (SELECT recorded_on FROM setoran s WHERE s.santri_id = p.id \
         AND s.status = 'sah' ORDER BY s.recorded_on DESC LIMIT 1) \
         FROM santri p WHERE p.id IN (",
    );
    let mut ids = query.separated(", ");
    for &id in santri_ids {
        ids.push_bind(id);
    }
    query.push(")");
    let rows: Vec<(i64, Option<String>)> = query.build_query_as().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, date)| Some((id, date?)))
        .collect())
}
