//! Server side sessions. The database only ever holds a hash of the token.

use anyhow::Context;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use super::{CurrentUser, Role};
use crate::absensi::settings;
use crate::db;

pub const IDLE_LIMIT: Duration = Duration::days(7);
pub const ABSOLUTE_LIMIT: Duration = Duration::days(30);
/// `last_seen_at` is rewritten at most this often.
const TOUCH_INTERVAL: Duration = Duration::minutes(1);

#[derive(sqlx::FromRow)]
struct SessionRow {
    user_id: i64,
    username: String,
    full_name: String,
    created_at: String,
    last_seen_at: String,
}

/// Starts a session and returns the token to put in the cookie, or `None` if the
/// user is no longer active or `password_hash` is no longer theirs.
///
/// Checked in the insert itself: a password reset or deactivation that happens
/// while a login is verifying the password must not be outlived by its session.
pub async fn create(
    pool: &SqlitePool,
    user_id: i64,
    password_hash: &str,
) -> anyhow::Result<Option<String>> {
    let token = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let inserted = sqlx::query(
        "INSERT INTO sessions(token_hash, user_id, created_at, last_seen_at) \
         SELECT ?1, id, ?3, ?4 FROM users WHERE id = ?2 AND active = 1 AND password_hash = ?5",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(&now)
    .bind(&now)
    .bind(password_hash)
    .execute(pool)
    .await?
    .rows_affected();
    Ok((inserted > 0).then_some(token))
}

/// The user owning a session that is still valid. Expired sessions are deleted.
pub async fn lookup(pool: &SqlitePool, token: &str) -> anyhow::Result<Option<CurrentUser>> {
    let hash = token_hash(token);
    let row: Option<SessionRow> = sqlx::query_as(
        "SELECT u.id AS user_id, u.username, u.full_name, s.created_at, s.last_seen_at \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = ? AND u.active = 1",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };

    let now = OffsetDateTime::now_utc();
    let idle = now - parse(&row.last_seen_at)?;
    if idle >= IDLE_LIMIT || now - parse(&row.created_at)? >= ABSOLUTE_LIMIT {
        destroy(pool, token).await?;
        return Ok(None);
    }
    if idle >= TOUCH_INTERVAL {
        let touched = sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE token_hash = ?")
            .bind(db::timestamp(now)?)
            .bind(&hash)
            .execute(pool)
            .await;
        // Not worth failing the request for, e.g. during a long import; a later
        // request tries again.
        if let Err(error) = touched {
            say_error!("warning: failed to update session last_seen_at: {error}");
        }
    }

    let roles: Vec<String> =
        sqlx::query_scalar("SELECT role FROM user_roles WHERE user_id = ? ORDER BY role")
            .bind(row.user_id)
            .fetch_all(pool)
            .await?;
    let roles: Vec<Role> = roles
        .iter()
        .map(|role| role.parse())
        .collect::<Result<_, _>>()?;
    Ok(Some(CurrentUser {
        attendance: settings::parts_of(pool, row.user_id, &roles).await?,
        id: row.user_id,
        username: row.username,
        full_name: row.full_name,
        roles,
    }))
}

/// Deletes the expired sessions of all users.
pub async fn purge_expired(pool: &SqlitePool) -> anyhow::Result<()> {
    let now = OffsetDateTime::now_utc();
    // Stored timestamps share one format, so they compare as text.
    sqlx::query("DELETE FROM sessions WHERE last_seen_at <= ? OR created_at <= ?")
        .bind(db::timestamp(now - IDLE_LIMIT)?)
        .bind(db::timestamp(now - ABSOLUTE_LIMIT)?)
        .execute(pool)
        .await?;
    Ok(())
}

/// Ends a session. Unknown tokens are ignored.
pub async fn destroy(pool: &SqlitePool, token: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash(token))
        .execute(pool)
        .await?;
    Ok(())
}

fn token_hash(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

fn parse(timestamp: &str) -> anyhow::Result<OffsetDateTime> {
    OffsetDateTime::parse(timestamp, &Rfc3339)
        .with_context(|| format!("invalid session timestamp: {timestamp}"))
}
