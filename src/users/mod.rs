//! User accounts. Every change is stored together with its activity log entry,
//! and no change may leave the pondok without an active admin.

pub mod routes;

use anyhow::Context;
use serde_json::json;
use sqlx::{SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use crate::auth::Role;
use crate::{audit, db};

const ENTITY: &str = "user";

/// Shown when [`valid_username`] refuses a name.
pub const BAD_USERNAME: &str = "Username hanya boleh huruf kecil, angka, titik, garis bawah, \
                                atau tanda hubung (3–32 karakter)";

pub struct User {
    pub id: i64,
    pub username: String,
    pub full_name: String,
    pub active: bool,
    pub roles: Vec<Role>,
}

/// Why a change was refused.
#[derive(Debug)]
pub enum ChangeError {
    NotFound,
    UsernameTaken,
    LastAdmin,
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for ChangeError {
    fn from(error: sqlx::Error) -> Self {
        ChangeError::Internal(error.into())
    }
}

impl From<anyhow::Error> for ChangeError {
    fn from(error: anyhow::Error) -> Self {
        ChangeError::Internal(error)
    }
}

#[derive(sqlx::FromRow)]
struct UserRow {
    id: i64,
    username: String,
    full_name: String,
    active: bool,
    /// Comma separated.
    roles: Option<String>,
}

impl TryFrom<UserRow> for User {
    type Error = anyhow::Error;

    fn try_from(row: UserRow) -> anyhow::Result<User> {
        let mut roles = row
            .roles
            .iter()
            .flat_map(|roles| roles.split(','))
            .map(str::parse::<Role>)
            .collect::<Result<Vec<_>, _>>()
            .context("invalid role in database")?;
        roles.sort_by_key(|role| role.as_str());
        Ok(User {
            id: row.id,
            username: row.username,
            full_name: row.full_name,
            active: row.active,
            roles,
        })
    }
}

/// All users, the active ones first.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<User>> {
    let rows: Vec<UserRow> = sqlx::query_as(
        "SELECT u.id, u.username, u.full_name, u.active, group_concat(r.role) AS roles \
         FROM users u LEFT JOIN user_roles r ON r.user_id = u.id \
         GROUP BY u.id ORDER BY u.active DESC, u.username",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(User::try_from).collect()
}

pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<User>> {
    let row: Option<UserRow> = sqlx::query_as(
        "SELECT u.id, u.username, u.full_name, u.active, group_concat(r.role) AS roles \
         FROM users u LEFT JOIN user_roles r ON r.user_id = u.id \
         WHERE u.id = ? GROUP BY u.id",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    row.map(User::try_from).transpose()
}

/// (id, full name) of the active ustadz, for the choice on a halaqah.
pub async fn list_ustadz(pool: &SqlitePool) -> anyhow::Result<Vec<(i64, String)>> {
    let rows = sqlx::query_as(
        "SELECT u.id, u.full_name FROM users u JOIN user_roles r ON r.user_id = u.id \
         WHERE r.role = ? AND u.active = 1 ORDER BY u.full_name COLLATE NOCASE, u.id",
    )
    .bind(Role::Ustadz.as_str())
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 3 to 32 of `a-z 0-9 . _ -`. Expects the username already lowercased.
pub fn valid_username(username: &str) -> bool {
    (3..=32).contains(&username.len())
        && username
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

pub async fn create(
    pool: &SqlitePool,
    actor: i64,
    username: &str,
    full_name: &str,
    password_hash: &str,
    roles: &[Role],
) -> Result<i64, ChangeError> {
    // Takes the write lock first, so that the name cannot be taken in between.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE username = ?)")
        .bind(username)
        .fetch_one(&mut *tx)
        .await?;
    if taken {
        return Err(ChangeError::UsernameTaken);
    }
    let id = sqlx::query(
        "INSERT INTO users(username, full_name, password_hash, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(username)
    .bind(full_name)
    .bind(password_hash)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    insert_roles(&mut tx, id, roles).await?;
    let detail = json!({
        "username": username,
        "full_name": full_name,
        "roles": role_names(roles),
    });
    audit::log(&mut *tx, Some(actor), "create", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(id)
}

/// Changes the name and replaces the roles.
pub async fn update(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    full_name: &str,
    roles: &[Role],
) -> Result<(), ChangeError> {
    // The write lock is held from the check to the change, so that two admins
    // cannot remove each other at the same time.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let username = username_of(&mut tx, id).await?;
    if !roles.contains(&Role::Admin) && is_last_admin(&mut tx, id).await? {
        return Err(ChangeError::LastAdmin);
    }
    sqlx::query("UPDATE users SET full_name = ? WHERE id = ?")
        .bind(full_name)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM user_roles WHERE user_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    insert_roles(&mut tx, id, roles).await?;
    let detail = json!({
        "username": username,
        "full_name": full_name,
        "roles": role_names(roles),
    });
    audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(())
}

/// Sets a new password and ends all sessions of the user.
pub async fn reset_password(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    password_hash: &str,
) -> Result<(), ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let username = username_of(&mut tx, id).await?;
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(password_hash)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    delete_sessions(&mut tx, id).await?;
    let detail = json!({ "username": username });
    audit::log(
        &mut *tx,
        Some(actor),
        "reset_password",
        ENTITY,
        Some(id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Deactivates the user and ends all their sessions.
pub async fn deactivate(pool: &SqlitePool, actor: i64, id: i64) -> Result<(), ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let username = username_of(&mut tx, id).await?;
    if is_last_admin(&mut tx, id).await? {
        return Err(ChangeError::LastAdmin);
    }
    let changed = sqlx::query("UPDATE users SET active = 0 WHERE id = ? AND active = 1")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    delete_sessions(&mut tx, id).await?;
    // Nothing to log when the form is sent twice.
    if changed > 0 {
        let detail = json!({ "username": username });
        audit::log(
            &mut *tx,
            Some(actor),
            "deactivate",
            ENTITY,
            Some(id),
            detail,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Lets a deactivated user log in again. Their old sessions stay gone.
pub async fn activate(pool: &SqlitePool, actor: i64, id: i64) -> Result<(), ChangeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let username = username_of(&mut tx, id).await?;
    let changed = sqlx::query("UPDATE users SET active = 1 WHERE id = ? AND active = 0")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // Nothing to do when the form is sent twice.
    if changed > 0 {
        delete_sessions(&mut tx, id).await?;
        let detail = json!({ "username": username, "active": true });
        audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn username_of(conn: &mut SqliteConnection, id: i64) -> Result<String, ChangeError> {
    sqlx::query_scalar("SELECT username FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(ChangeError::NotFound)
}

/// Whether the user is an active admin and there is no other one.
async fn is_last_admin(conn: &mut SqliteConnection, id: i64) -> anyhow::Result<bool> {
    let last = sqlx::query_scalar(
        "WITH admins AS (SELECT u.id FROM users u JOIN user_roles r ON r.user_id = u.id \
         WHERE r.role = ?1 AND u.active = 1) \
         SELECT EXISTS(SELECT 1 FROM admins WHERE id = ?2) \
         AND NOT EXISTS(SELECT 1 FROM admins WHERE id <> ?2)",
    )
    .bind(Role::Admin.as_str())
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(last)
}

async fn insert_roles(conn: &mut SqliteConnection, id: i64, roles: &[Role]) -> anyhow::Result<()> {
    for role in roles {
        sqlx::query("INSERT INTO user_roles(user_id, role) VALUES (?, ?)")
            .bind(id)
            .bind(role.as_str())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn delete_sessions(conn: &mut SqliteConnection, id: i64) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

fn role_names(roles: &[Role]) -> Vec<&'static str> {
    roles.iter().map(|role| role.as_str()).collect()
}
