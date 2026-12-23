//! Setoran types, grades and the memorisation order. Types and grades are never
//! deleted, only deactivated, and one of each always stays active. Every change
//! is stored together with its activity log entry.

use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};

use crate::audit;
use crate::finance::settings as app_settings;
use crate::quran::Order;

/// The longest name of a type or grade, in characters.
const MAX_NAME_CHARS: usize = 40;
const ORDER_KEY: &str = "hafalan_order";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SetoranType {
    pub id: i64,
    pub name: String,
    /// Whether it adds to the santri's hafalan.
    pub adds: bool,
    pub active: bool,
    pub position: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Grade {
    pub id: i64,
    pub name: String,
    /// Whether a setoran with this grade is counted in the total.
    pub counts: bool,
    pub active: bool,
    pub position: i64,
}

/// A ready-made set of setoran types; only the first adds to the hafalan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Dua,
    Tiga,
}

impl Preset {
    pub fn parse(text: &str) -> Option<Preset> {
        match text {
            "dua" => Some(Preset::Dua),
            "tiga" => Some(Preset::Tiga),
            _ => None,
        }
    }

    fn types(self) -> &'static [(&'static str, bool)] {
        match self {
            Preset::Dua => &[("Ziyadah", true), ("Murajaah", false)],
            Preset::Tiga => &[("Sabaq", true), ("Sabqi", false), ("Manzil", false)],
        }
    }
}

/// Why a setting was not stored.
#[derive(Debug)]
pub enum SettingsError {
    NotFound,
    NameRequired,
    NameTooLong,
    NameTaken,
    LastType,
    LastGrade,
    PresetChosen,
    Internal(anyhow::Error),
}

impl SettingsError {
    /// The message for the form, if the form can fix it.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            SettingsError::NameRequired => Some("Nama wajib diisi"),
            SettingsError::NameTooLong => Some("Nama paling banyak 40 karakter"),
            SettingsError::NameTaken => Some("Nama ini sudah dipakai"),
            SettingsError::LastType => Some("Minimal satu jenis setoran harus aktif"),
            SettingsError::LastGrade => Some("Minimal satu nilai harus aktif"),
            SettingsError::PresetChosen => Some("Susunan jenis sudah dipilih"),
            SettingsError::NotFound | SettingsError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for SettingsError {
    fn from(error: sqlx::Error) -> Self {
        // The name is the only unique column.
        match error.as_database_error() {
            Some(db) if db.is_unique_violation() => SettingsError::NameTaken,
            _ => SettingsError::Internal(error.into()),
        }
    }
}

impl From<anyhow::Error> for SettingsError {
    fn from(error: anyhow::Error) -> Self {
        SettingsError::Internal(error)
    }
}

/// Types and grades have the same shape; only the flag column differs.
struct Table {
    name: &'static str,
    flag: &'static str,
    entity: &'static str,
    last_active: fn() -> SettingsError,
}

const TYPES: Table = Table {
    name: "setoran_types",
    flag: "adds",
    entity: "setoran_type",
    last_active: || SettingsError::LastType,
};

const GRADES: Table = Table {
    name: "setoran_grades",
    flag: "counts",
    entity: "setoran_grade",
    last_active: || SettingsError::LastGrade,
};

/// The setoran types in their order.
pub async fn types(pool: &SqlitePool, include_inactive: bool) -> anyhow::Result<Vec<SetoranType>> {
    Ok(sqlx::query_as(
        "SELECT id, name, adds, active, position FROM setoran_types \
         WHERE active = 1 OR ? ORDER BY position, id",
    )
    .bind(include_inactive)
    .fetch_all(pool)
    .await?)
}

/// The grades in their order.
pub async fn grades(pool: &SqlitePool, include_inactive: bool) -> anyhow::Result<Vec<Grade>> {
    Ok(sqlx::query_as(
        "SELECT id, name, counts, active, position FROM setoran_grades \
         WHERE active = 1 OR ? ORDER BY position, id",
    )
    .bind(include_inactive)
    .fetch_all(pool)
    .await?)
}

/// Adds a row at the end of the list, with its log entry, and returns its id.
async fn insert(
    conn: &mut SqliteConnection,
    table: &Table,
    actor: i64,
    name: &str,
    flag: bool,
    active: bool,
) -> Result<i64, SettingsError> {
    let Table {
        name: table_name,
        flag: column,
        ..
    } = table;
    let sql = format!(
        "INSERT INTO {table_name}(name, {column}, active, position) \
         SELECT ?, ?, ?, COALESCE(MAX(position), 0) + 1 FROM {table_name}"
    );
    let id = sqlx::query(AssertSqlSafe(sql))
        .bind(name)
        .bind(flag)
        .bind(active)
        .execute(&mut *conn)
        .await?
        .last_insert_rowid();
    log(conn, table, actor, "create", id, name, flag, active).await?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
async fn log(
    conn: &mut SqliteConnection,
    table: &Table,
    actor: i64,
    action: &str,
    id: i64,
    name: &str,
    flag: bool,
    active: bool,
) -> anyhow::Result<()> {
    let mut detail = json!({ "name": name, "active": active });
    detail[table.flag] = flag.into();
    audit::log(conn, Some(actor), action, table.entity, Some(id), detail).await
}

/// Gives the pondok its first setoran types. Refused once there are any.
pub async fn apply_preset(
    pool: &SqlitePool,
    actor: i64,
    preset: Preset,
) -> Result<(), SettingsError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let chosen: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM setoran_types)")
        .fetch_one(&mut *tx)
        .await?;
    if chosen {
        return Err(SettingsError::PresetChosen);
    }
    for &(name, adds) in preset.types() {
        insert(&mut tx, &TYPES, actor, name, adds, true).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn save(
    pool: &SqlitePool,
    table: &Table,
    actor: i64,
    id: Option<i64>,
    name: &str,
    flag: bool,
    active: bool,
) -> Result<i64, SettingsError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(SettingsError::NameRequired);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(SettingsError::NameTooLong);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let id = match id {
        None => insert(&mut tx, table, actor, name, flag, active).await?,
        Some(id) => {
            let sql = format!(
                "UPDATE {} SET name = ?, {} = ?, active = ? WHERE id = ?",
                table.name, table.flag
            );
            let changed = sqlx::query(AssertSqlSafe(sql))
                .bind(name)
                .bind(flag)
                .bind(active)
                .bind(id)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            if changed == 0 {
                return Err(SettingsError::NotFound);
            }
            log(&mut tx, table, actor, "update", id, name, flag, active).await?;
            id
        }
    };
    // Checked after the write; an error drops the transaction, undoing it.
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM {} WHERE active = 1)",
        table.name
    );
    let any_active: bool = sqlx::query_scalar(AssertSqlSafe(sql))
        .fetch_one(&mut *tx)
        .await?;
    if !any_active {
        return Err((table.last_active)());
    }
    tx.commit().await?;
    Ok(id)
}

/// Adds a setoran type (`id` is `None`) or changes one, and returns its id.
pub async fn save_type(
    pool: &SqlitePool,
    actor: i64,
    id: Option<i64>,
    name: &str,
    adds: bool,
    active: bool,
) -> Result<i64, SettingsError> {
    save(pool, &TYPES, actor, id, name, adds, active).await
}

/// Adds a grade (`id` is `None`) or changes one, and returns its id.
pub async fn save_grade(
    pool: &SqlitePool,
    actor: i64,
    id: Option<i64>,
    name: &str,
    counts: bool,
    active: bool,
) -> Result<i64, SettingsError> {
    save(pool, &GRADES, actor, id, name, counts, active).await
}

/// The memorisation order; `Maju` when not set or invalid.
pub async fn order(pool: &SqlitePool) -> anyhow::Result<Order> {
    Ok(app_settings::get(pool, ORDER_KEY)
        .await?
        .and_then(|value| Order::parse(&value))
        .unwrap_or(Order::Maju))
}

pub async fn set_order(pool: &SqlitePool, actor: i64, order: Order) -> anyhow::Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    app_settings::set_in(&mut tx, ORDER_KEY, order.as_str()).await?;
    let detail = json!({ ORDER_KEY: order.as_str() });
    audit::log(&mut *tx, Some(actor), "update", "setting", None, detail).await?;
    tx.commit().await?;
    Ok(())
}
