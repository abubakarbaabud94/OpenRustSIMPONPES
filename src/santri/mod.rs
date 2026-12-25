//! Santri records and who may see them. Every change is stored together with
//! its activity log entry.

pub mod routes;

use std::collections::HashMap;

use serde_json::json;
use sqlx::sqlite::SqliteQueryResult;
use sqlx::{AssertSqlSafe, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use crate::auth::{CurrentUser, Role};
use crate::{audit, db};

const ENTITY: &str = "santri";

pub const PAGE_SIZE: u32 = 50;

/// The values of `santri.status`; new santri get the first one.
pub const STATUSES: [&str; 3] = ["aktif", "lulus", "keluar"];

const SELECT: &str = "SELECT s.id, s.nis, s.full_name, s.gender, s.birth_date, s.address, \
    s.class_id, s.room_id, s.halaqah_id, s.status, s.entry_date, s.created_at, s.updated_at, \
    c.name AS class_name, r.name AS room_name, h.name AS halaqah_name \
    FROM santri s \
    LEFT JOIN classes c ON c.id = s.class_id \
    LEFT JOIN rooms r ON r.id = s.room_id \
    LEFT JOIN halaqahs h ON h.id = s.halaqah_id";

/// One santri with the names of where they are placed.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Santri {
    pub id: i64,
    pub nis: String,
    pub full_name: String,
    /// `L` or `P`.
    pub gender: String,
    pub birth_date: Option<String>,
    pub address: Option<String>,
    pub class_id: Option<i64>,
    pub room_id: Option<i64>,
    pub halaqah_id: Option<i64>,
    pub status: String,
    pub entry_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub class_name: Option<String>,
    pub room_name: Option<String>,
    pub halaqah_name: Option<String>,
}

/// What [`search`] looks for. An absent or empty value does not filter.
#[derive(Debug, Clone, Default)]
pub struct SantriFilter {
    /// Part of the name (ignoring case) or of the NIS.
    pub q: Option<String>,
    pub class_id: Option<i64>,
    pub room_id: Option<i64>,
    pub halaqah_id: Option<i64>,
    pub status: Option<String>,
    /// Counted from 1; 0 means the first page too.
    pub page: u32,
    /// List the active santri before the others, instead of by name only.
    pub active_first: bool,
}

/// What to store. The caller has checked the text values; the ids and the
/// uniqueness of the NIS are checked by [`save`].
#[derive(Debug, Clone)]
pub struct Input {
    pub nis: String,
    pub full_name: String,
    pub gender: String,
    pub birth_date: Option<String>,
    pub address: Option<String>,
    pub class_id: Option<i64>,
    pub room_id: Option<i64>,
    pub halaqah_id: Option<i64>,
    pub status: String,
    pub entry_date: Option<String>,
}

/// Why a change was refused.
#[derive(Debug)]
pub enum ChangeError {
    NotFound,
    NisTaken,
    UnknownClass,
    UnknownRoom,
    UnknownHalaqah,
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for ChangeError {
    fn from(error: sqlx::Error) -> Self {
        // The NIS is the only unique column that is written here.
        match error.as_database_error() {
            Some(db) if db.is_unique_violation() => ChangeError::NisTaken,
            _ => ChangeError::Internal(error.into()),
        }
    }
}

impl From<anyhow::Error> for ChangeError {
    fn from(error: anyhow::Error) -> Self {
        ChangeError::Internal(error)
    }
}

/// Limits a query on `santri s` to what the user may see: admin and bendahara
/// see everyone, an ustadz the santri of their own halaqahs.
fn push_access(query: &mut QueryBuilder<Sqlite>, user: &CurrentUser) {
    if user.has(Role::Admin) || user.has(Role::Bendahara) {
        return;
    }
    if user.has(Role::Ustadz) {
        query
            .push(" AND s.halaqah_id IN (SELECT id FROM halaqahs WHERE ustadz_user_id = ")
            .push_bind(user.id)
            .push(")");
    } else {
        query.push(" AND 0");
    }
}

/// A `LIKE` pattern (with `ESCAPE '\'`) for text containing `value` literally.
pub(crate) fn contains_pattern(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

fn push_conditions(query: &mut QueryBuilder<Sqlite>, user: &CurrentUser, filter: &SantriFilter) {
    query.push(" WHERE 1");
    push_access(query, user);
    let q = filter.q.as_deref().map(str::trim).unwrap_or_default();
    if !q.is_empty() {
        let pattern = contains_pattern(q);
        query
            .push(" AND (s.full_name LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR s.nis LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
    for (column, id) in [
        (" AND s.class_id = ", filter.class_id),
        (" AND s.room_id = ", filter.room_id),
        (" AND s.halaqah_id = ", filter.halaqah_id),
    ] {
        if let Some(id) = id {
            query.push(column).push_bind(id);
        }
    }
    if let Some(status) = filter.status.as_deref().filter(|status| !status.is_empty()) {
        query.push(" AND s.status = ").push_bind(status.to_owned());
    }
}

/// One page of the santri the user may see, by name, and how many match in all.
pub async fn search(
    pool: &SqlitePool,
    user: &CurrentUser,
    filter: &SantriFilter,
) -> anyhow::Result<(Vec<Santri>, u64)> {
    let mut count = QueryBuilder::new("SELECT COUNT(*) FROM santri s");
    push_conditions(&mut count, user, filter);
    let total: i64 = count.build_query_scalar().fetch_one(pool).await?;

    let mut query = QueryBuilder::new(SELECT);
    push_conditions(&mut query, user, filter);
    let offset = i64::from(filter.page.max(1) - 1) * i64::from(PAGE_SIZE);
    query.push(" ORDER BY ");
    if filter.active_first {
        query.push("s.status <> 'aktif', ");
    }
    query
        .push("s.full_name COLLATE NOCASE, s.id LIMIT ")
        .push_bind(PAGE_SIZE)
        .push(" OFFSET ")
        .push_bind(offset);
    let rows = query.build_query_as().fetch_all(pool).await?;
    Ok((rows, total.try_into()?))
}

/// Whether the user may see this santri; `false` if there is no such santri.
/// Must be asked every time a single santri is opened.
pub async fn visible_to(
    pool: &SqlitePool,
    user: &CurrentUser,
    santri_id: i64,
) -> anyhow::Result<bool> {
    let mut query = QueryBuilder::new("SELECT COUNT(*) FROM santri s WHERE s.id = ");
    query.push_bind(santri_id);
    push_access(&mut query, user);
    let found: i64 = query.build_query_scalar().fetch_one(pool).await?;
    Ok(found > 0)
}

/// Like [`push_access`], for hafalan: admins see everyone, an ustadz the santri
/// now in their own halaqahs. The bendahara role grants nothing here.
pub(crate) fn push_hafalan_access(query: &mut QueryBuilder<Sqlite>, user: &CurrentUser) {
    if user.has(Role::Admin) {
        return;
    }
    if user.has(Role::Ustadz) {
        query
            .push(" AND s.halaqah_id IN (SELECT id FROM halaqahs WHERE ustadz_user_id = ")
            .push_bind(user.id)
            .push(")");
    } else {
        query.push(" AND 0");
    }
}

pub(crate) async fn visible_for_hafalan_in(
    conn: &mut SqliteConnection,
    user: &CurrentUser,
    santri_id: i64,
) -> anyhow::Result<bool> {
    let mut query = QueryBuilder::new("SELECT COUNT(*) FROM santri s WHERE s.id = ");
    query.push_bind(santri_id);
    push_hafalan_access(&mut query, user);
    let found: i64 = query.build_query_scalar().fetch_one(conn).await?;
    Ok(found > 0)
}

/// Whether the user may see this santri's hafalan and record setoran for them;
/// `false` if there is no such santri. Narrower than [`visible_to`].
pub async fn visible_for_hafalan(
    pool: &SqlitePool,
    user: &CurrentUser,
    santri_id: i64,
) -> anyhow::Result<bool> {
    let mut conn = pool.acquire().await?;
    visible_for_hafalan_in(&mut conn, user, santri_id).await
}

/// The ids of the halaqahs this user teaches.
pub async fn halaqah_ids_of(pool: &SqlitePool, user_id: i64) -> anyhow::Result<Vec<i64>> {
    Ok(
        sqlx::query_scalar("SELECT id FROM halaqahs WHERE ustadz_user_id = ?")
            .bind(user_id)
            .fetch_all(pool)
            .await?,
    )
}

/// The active santri whose hafalan the user may see, grouped by halaqah name
/// (`None`, listed last, for those without one) and sorted by name.
pub async fn in_halaqahs_of(
    pool: &SqlitePool,
    user: &CurrentUser,
) -> anyhow::Result<Vec<(Option<String>, Vec<Santri>)>> {
    let mut query = QueryBuilder::new(SELECT);
    query.push(" WHERE s.status = 'aktif'");
    push_hafalan_access(&mut query, user);
    query.push(" ORDER BY h.name IS NULL, h.name COLLATE NOCASE, s.full_name COLLATE NOCASE, s.id");
    let rows: Vec<Santri> = query.build_query_as().fetch_all(pool).await?;
    let mut groups: Vec<(Option<String>, Vec<Santri>)> = Vec::new();
    for one in rows {
        match groups.last_mut() {
            Some((name, members)) if *name == one.halaqah_name => members.push(one),
            _ => groups.push((one.halaqah_name.clone(), vec![one])),
        }
    }
    Ok(groups)
}

/// Looks a santri up without regard to who asks: see [`visible_to`].
pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Santri>> {
    let sql = format!("{SELECT} WHERE s.id = ?");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

async fn exists(conn: &mut SqliteConnection, table: &'static str, id: i64) -> anyhow::Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id = ?)");
    Ok(sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(id)
        .fetch_one(conn)
        .await?)
}

/// Inserts (`id` is `None`) or updates the row, without any check.
async fn write_in(
    conn: &mut SqliteConnection,
    id: Option<i64>,
    input: &Input,
    now: &str,
) -> sqlx::Result<SqliteQueryResult> {
    // Both statements take the values in this order, followed by one more.
    let sql = match id {
        None => {
            "INSERT INTO santri(nis, full_name, gender, birth_date, address, class_id, room_id, \
             halaqah_id, status, entry_date, updated_at, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        }
        Some(_) => {
            "UPDATE santri SET nis = ?, full_name = ?, gender = ?, birth_date = ?, address = ?, \
             class_id = ?, room_id = ?, halaqah_id = ?, status = ?, entry_date = ?, \
             updated_at = ? WHERE id = ?"
        }
    };
    let query = sqlx::query(sql)
        .bind(&input.nis)
        .bind(&input.full_name)
        .bind(&input.gender)
        .bind(&input.birth_date)
        .bind(&input.address)
        .bind(input.class_id)
        .bind(input.room_id)
        .bind(input.halaqah_id)
        .bind(&input.status)
        .bind(&input.entry_date)
        .bind(now);
    let query = match id {
        None => query.bind(now),
        Some(id) => query.bind(id),
    };
    query.execute(conn).await
}

/// Adds a santri as part of the caller's transaction and returns the id. The
/// caller has checked everything and writes the activity log entry.
pub async fn insert_in(conn: &mut SqliteConnection, input: &Input) -> anyhow::Result<i64> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let result = write_in(conn, None, input, &now).await?;
    Ok(result.last_insert_rowid())
}

/// Adds a santri (`id` is `None`) or changes one, and returns the id.
pub async fn save(
    pool: &SqlitePool,
    actor: i64,
    id: Option<i64>,
    input: &Input,
) -> Result<i64, ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (table, wanted, unknown) in [
        ("classes", input.class_id, ChangeError::UnknownClass),
        ("rooms", input.room_id, ChangeError::UnknownRoom),
        ("halaqahs", input.halaqah_id, ChangeError::UnknownHalaqah),
    ] {
        if let Some(wanted) = wanted
            && !exists(&mut tx, table, wanted).await?
        {
            return Err(unknown);
        }
    }
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let result = write_in(&mut tx, id, input, &now).await?;
    let saved = match id {
        None => result.last_insert_rowid(),
        Some(_) if result.rows_affected() == 0 => return Err(ChangeError::NotFound),
        Some(id) => id,
    };
    let detail = json!({
        "nis": input.nis,
        "full_name": input.full_name,
        "class_id": input.class_id,
        "room_id": input.room_id,
        "halaqah_id": input.halaqah_id,
        "status": input.status,
    });
    let action = if id.is_some() { "update" } else { "create" };
    audit::log(&mut *tx, Some(actor), action, ENTITY, Some(saved), detail).await?;
    tx.commit().await?;
    Ok(saved)
}

/// What became of the santri ticked for another class.
#[derive(Debug, Default)]
pub struct Moved {
    pub moved: usize,
    /// Left where they are, because they are no longer in the class that the
    /// page showed: it was an old one.
    pub changed: usize,
}

/// Puts all the santri in the class, or none of them if the class or one of the
/// santri does not exist. Those already in it are left alone, and so are those
/// who are not in the class any more that they were `shown` in.
pub async fn move_class(
    pool: &SqlitePool,
    actor: i64,
    ids: &[i64],
    class_id: i64,
    shown: &HashMap<i64, Option<i64>>,
) -> Result<Moved, ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if !exists(&mut tx, "classes", class_id).await? {
        return Err(ChangeError::UnknownClass);
    }
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut result = Moved::default();
    for &id in ids {
        let (nis, from): (String, Option<i64>) =
            sqlx::query_as("SELECT nis, class_id FROM santri WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(ChangeError::NotFound)?;
        if from == Some(class_id) {
            continue;
        }
        if shown.get(&id).is_some_and(|shown| *shown != from) {
            result.changed += 1;
            continue;
        }
        result.moved += 1;
        sqlx::query("UPDATE santri SET class_id = ?, updated_at = ? WHERE id = ?")
            .bind(class_id)
            .bind(&now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let detail = json!({ "nis": nis, "class_id": class_id, "previous_class_id": from });
        audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
    }
    tx.commit().await?;
    Ok(result)
}
