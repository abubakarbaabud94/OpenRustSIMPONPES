//! Reference data: classes, rooms, halaqahs and academic years. Every change
//! made by a user is stored together with its activity log entry.

pub mod routes;

use anyhow::ensure;
use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};

use crate::audit;
use crate::auth::Role;

/// The kinds that santri are placed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MasterKind {
    Class,
    Room,
    Halaqah,
}

/// Everything managed by these pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Placement(MasterKind),
    AcademicYear,
}

impl Kind {
    fn table(self) -> &'static str {
        match self {
            Kind::Placement(MasterKind::Class) => "classes",
            Kind::Placement(MasterKind::Room) => "rooms",
            Kind::Placement(MasterKind::Halaqah) => "halaqahs",
            Kind::AcademicYear => "academic_years",
        }
    }

    /// The name in the activity log.
    fn entity(self) -> &'static str {
        match self {
            Kind::Placement(MasterKind::Class) => "class",
            Kind::Placement(MasterKind::Room) => "room",
            Kind::Placement(MasterKind::Halaqah) => "halaqah",
            Kind::AcademicYear => "academic_year",
        }
    }

    /// The column of `santri` that points at this kind, if any.
    fn santri_column(self) -> Option<&'static str> {
        match self {
            Kind::Placement(MasterKind::Class) => Some("class_id"),
            Kind::Placement(MasterKind::Room) => Some("room_id"),
            Kind::Placement(MasterKind::Halaqah) => Some("halaqah_id"),
            Kind::AcademicYear => None,
        }
    }

    /// Selects the columns of [`Record`].
    fn select(self) -> &'static str {
        match self {
            Kind::Placement(MasterKind::Class) => {
                "SELECT t.id, t.name, NULL AS start_date, NULL AS end_date, 0 AS active, \
                 NULL AS ustadz_user_id, NULL AS ustadz_name FROM classes t"
            }
            Kind::Placement(MasterKind::Room) => {
                "SELECT t.id, t.name, NULL AS start_date, NULL AS end_date, 0 AS active, \
                 NULL AS ustadz_user_id, NULL AS ustadz_name FROM rooms t"
            }
            Kind::Placement(MasterKind::Halaqah) => {
                "SELECT t.id, t.name, NULL AS start_date, NULL AS end_date, 0 AS active, \
                 t.ustadz_user_id, u.full_name AS ustadz_name \
                 FROM halaqahs t LEFT JOIN users u ON u.id = t.ustadz_user_id"
            }
            Kind::AcademicYear => {
                "SELECT t.id, t.name, t.start_date, t.end_date, t.active, \
                 NULL AS ustadz_user_id, NULL AS ustadz_name FROM academic_years t"
            }
        }
    }
}

/// One stored row. The fields that the kind does not have are empty.
#[derive(sqlx::FromRow)]
pub struct Record {
    pub id: i64,
    pub name: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub active: bool,
    pub ustadz_user_id: Option<i64>,
    pub ustadz_name: Option<String>,
}

/// What to store, already checked by the caller except for `ustadz_user_id`
/// and the uniqueness of the name. Only the fields of the kind are used.
#[derive(Default)]
pub struct Input {
    pub name: String,
    pub start_date: String,
    pub end_date: String,
    pub active: bool,
    pub ustadz_user_id: Option<i64>,
}

/// Why a change was refused.
#[derive(Debug)]
pub enum ChangeError {
    NotFound,
    NameTaken,
    InvalidUstadz,
    /// The number of santri still placed in the row.
    InUse(i64),
    /// Up to three of the fee types that are limited to the class.
    UsedByFees(Vec<String>),
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for ChangeError {
    fn from(error: sqlx::Error) -> Self {
        // The name is the only unique column that is written here.
        match error.as_database_error() {
            Some(db) if db.is_unique_violation() => ChangeError::NameTaken,
            _ => ChangeError::Internal(error.into()),
        }
    }
}

impl From<anyhow::Error> for ChangeError {
    fn from(error: anyhow::Error) -> Self {
        ChangeError::Internal(error)
    }
}

/// All rows: academic years newest first, the others by name.
pub async fn list(pool: &SqlitePool, kind: Kind) -> anyhow::Result<Vec<Record>> {
    let order = match kind {
        Kind::AcademicYear => "t.start_date DESC, t.name",
        Kind::Placement(_) => "t.name COLLATE NOCASE",
    };
    let sql = format!("{} ORDER BY {order}", kind.select());
    Ok(sqlx::query_as(AssertSqlSafe(sql)).fetch_all(pool).await?)
}

pub async fn find(pool: &SqlitePool, kind: Kind, id: i64) -> anyhow::Result<Option<Record>> {
    let sql = format!("{} WHERE t.id = ?", kind.select());
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

async fn names(pool: &SqlitePool, kind: MasterKind) -> anyhow::Result<Vec<(i64, String)>> {
    let rows = list(pool, Kind::Placement(kind)).await?;
    Ok(rows.into_iter().map(|row| (row.id, row.name)).collect())
}

/// (id, name) of all classes.
pub async fn list_classes(pool: &SqlitePool) -> anyhow::Result<Vec<(i64, String)>> {
    names(pool, MasterKind::Class).await
}

/// (id, name) of all rooms.
pub async fn list_rooms(pool: &SqlitePool) -> anyhow::Result<Vec<(i64, String)>> {
    names(pool, MasterKind::Room).await
}

/// (id, name) of all halaqahs.
pub async fn list_halaqahs(pool: &SqlitePool) -> anyhow::Result<Vec<(i64, String)>> {
    names(pool, MasterKind::Halaqah).await
}

/// The id of the row with this name, ignoring case, which is added if there is
/// none. Writes no activity log entry: the caller logs the whole operation.
pub async fn find_or_create(
    pool: &SqlitePool,
    kind: MasterKind,
    name: &str,
) -> anyhow::Result<i64> {
    // Takes the write lock first, so that the name cannot be added in between.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (id, _) = find_or_create_in(&mut tx, kind, name).await?;
    tx.commit().await?;
    Ok(id)
}

/// [`find_or_create`] as part of the caller's transaction, which should be
/// started with `BEGIN IMMEDIATE`. Also tells whether the row was added.
pub async fn find_or_create_in(
    conn: &mut SqliteConnection,
    kind: MasterKind,
    name: &str,
) -> anyhow::Result<(i64, bool)> {
    let name = name.trim();
    ensure!(!name.is_empty(), "Nama wajib diisi");
    let table = Kind::Placement(kind).table();
    let sql = format!("SELECT id FROM {table} WHERE name = ?");
    let found: Option<i64> = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(name)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(id) = found {
        return Ok((id, false));
    }
    let sql = format!("INSERT INTO {table}(name) VALUES (?)");
    let id = sqlx::query(AssertSqlSafe(sql))
        .bind(name)
        .execute(conn)
        .await?
        .last_insert_rowid();
    Ok((id, true))
}

/// Adds a row (`id` is `None`) or changes one, and returns its id. Saving an
/// active academic year makes all others inactive.
pub async fn save(
    pool: &SqlitePool,
    actor: i64,
    kind: Kind,
    id: Option<i64>,
    input: &Input,
) -> Result<i64, ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(ustadz) = input.ustadz_user_id
        && kind == Kind::Placement(MasterKind::Halaqah)
        && !is_active_ustadz(&mut tx, ustadz).await?
        && !is_stored_ustadz(&mut tx, id, ustadz).await?
    {
        return Err(ChangeError::InvalidUstadz);
    }
    let saved = write(&mut tx, kind, id, input).await?;
    let mut detail = json!({ "name": input.name });
    match kind {
        Kind::AcademicYear => {
            if input.active {
                sqlx::query("UPDATE academic_years SET active = 0 WHERE id <> ?")
                    .bind(saved)
                    .execute(&mut *tx)
                    .await?;
            }
            detail["start_date"] = json!(input.start_date);
            detail["end_date"] = json!(input.end_date);
            detail["active"] = json!(input.active);
        }
        Kind::Placement(MasterKind::Halaqah) => {
            detail["ustadz_user_id"] = json!(input.ustadz_user_id);
        }
        Kind::Placement(_) => {}
    }
    let action = if id.is_some() { "update" } else { "create" };
    audit::log(
        &mut *tx,
        Some(actor),
        action,
        kind.entity(),
        Some(saved),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(saved)
}

/// Deletes a row that no santri is placed in. A class must not be in the scope of
/// a fee type either.
pub async fn delete(pool: &SqlitePool, actor: i64, kind: Kind, id: i64) -> Result<(), ChangeError> {
    // The write lock is held from the count to the delete.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let table = kind.table();
    let sql = format!("SELECT name FROM {table} WHERE id = ?");
    let name: String = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ChangeError::NotFound)?;
    if let Some(column) = kind.santri_column() {
        let sql = format!("SELECT COUNT(*) FROM santri WHERE {column} = ?");
        let used: i64 = sqlx::query_scalar(AssertSqlSafe(sql))
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if used > 0 {
            return Err(ChangeError::InUse(used));
        }
    }
    // Deleting would drop the class from the scope, and a fee type without any
    // class applies to all of them.
    if kind == Kind::Placement(MasterKind::Class) {
        let fees: Vec<String> = sqlx::query_scalar(
            "SELECT f.name FROM fee_types f \
             JOIN fee_type_classes c ON c.fee_type_id = f.id \
             WHERE c.class_id = ? ORDER BY f.name LIMIT 3",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        if !fees.is_empty() {
            return Err(ChangeError::UsedByFees(fees));
        }
    }
    let sql = format!("DELETE FROM {table} WHERE id = ?");
    sqlx::query(AssertSqlSafe(sql))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let detail = json!({ "name": name });
    audit::log(
        &mut *tx,
        Some(actor),
        "delete",
        kind.entity(),
        Some(id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn write(
    conn: &mut SqliteConnection,
    kind: Kind,
    id: Option<i64>,
    input: &Input,
) -> Result<i64, ChangeError> {
    let table = kind.table();
    // The name is always the first value, the id of a changed row the last.
    let sql = match (kind, id) {
        (Kind::AcademicYear, None) => {
            "INSERT INTO academic_years(name, start_date, end_date, active) VALUES (?, ?, ?, ?)"
                .to_owned()
        }
        (Kind::AcademicYear, Some(_)) => {
            "UPDATE academic_years SET name = ?, start_date = ?, end_date = ?, active = ? \
             WHERE id = ?"
                .to_owned()
        }
        (Kind::Placement(MasterKind::Halaqah), None) => {
            "INSERT INTO halaqahs(name, ustadz_user_id) VALUES (?, ?)".to_owned()
        }
        (Kind::Placement(MasterKind::Halaqah), Some(_)) => {
            "UPDATE halaqahs SET name = ?, ustadz_user_id = ? WHERE id = ?".to_owned()
        }
        (Kind::Placement(_), None) => format!("INSERT INTO {table}(name) VALUES (?)"),
        (Kind::Placement(_), Some(_)) => format!("UPDATE {table} SET name = ? WHERE id = ?"),
    };
    let mut query = sqlx::query(AssertSqlSafe(sql)).bind(&input.name);
    match kind {
        Kind::AcademicYear => {
            query = query
                .bind(&input.start_date)
                .bind(&input.end_date)
                .bind(input.active);
        }
        Kind::Placement(MasterKind::Halaqah) => query = query.bind(input.ustadz_user_id),
        Kind::Placement(_) => {}
    }
    if let Some(id) = id {
        query = query.bind(id);
    }
    let result = query.execute(conn).await?;
    match id {
        None => Ok(result.last_insert_rowid()),
        Some(_) if result.rows_affected() == 0 => Err(ChangeError::NotFound),
        Some(id) => Ok(id),
    }
}

/// Whether the halaqah already has this ustadz, who may then stay even if no
/// longer active.
async fn is_stored_ustadz(
    conn: &mut SqliteConnection,
    halaqah: Option<i64>,
    ustadz: i64,
) -> anyhow::Result<bool> {
    let found = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM halaqahs WHERE id = ? AND ustadz_user_id = ?)",
    )
    .bind(halaqah)
    .bind(ustadz)
    .fetch_one(conn)
    .await?;
    Ok(found)
}

async fn is_active_ustadz(conn: &mut SqliteConnection, id: i64) -> anyhow::Result<bool> {
    let found = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u JOIN user_roles r ON r.user_id = u.id \
         WHERE u.id = ? AND u.active = 1 AND r.role = ?)",
    )
    .bind(id)
    .bind(Role::Ustadz.as_str())
    .fetch_one(conn)
    .await?;
    Ok(found)
}
