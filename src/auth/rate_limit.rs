//! Limits on failed logins, per username and per client address.
//!
//! [`check`] counts an allowed attempt as a failure right away, and [`record`]
//! takes that back if the login succeeds. Otherwise many requests sent at once
//! would all pass the check before any of their failures was written.

use std::net::{IpAddr, SocketAddr};

use anyhow::Context;
use axum::http::HeaderMap;
use sqlx::{SqliteConnection, SqlitePool};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use crate::db;

const MAX_PER_USERNAME: u32 = 5;
const MAX_PER_IP: u32 = 20;
/// Both the period in which failures add up and how long a lock lasts.
const WINDOW: Duration = Duration::minutes(15);
/// Attempts older than this are deleted on the next login attempt.
const KEEP: Duration = Duration::days(1);

/// Whether the connection itself comes from this machine (127.0.0.0/8, ::1 or
/// IPv4-mapped loopback). No request header is consulted; unknown peers do not
/// count.
pub fn is_loopback_peer(peer: Option<SocketAddr>) -> bool {
    peer.is_some_and(|addr| addr.ip().to_canonical().is_loopback())
}

/// The address attempts are counted against. `CF-Connecting-IP` is believed only
/// from a loopback peer, where cloudflared runs; anyone on the LAN can send it.
pub fn client_ip(peer: Option<SocketAddr>, headers: &HeaderMap) -> String {
    let Some(peer) = peer.map(|addr| addr.ip().to_canonical()) else {
        return "unknown".to_owned();
    };
    headers
        .get("CF-Connecting-IP")
        .filter(|_| peer.is_loopback())
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer)
        .to_string()
}

/// Whether a login may be tried now. An allowed attempt is stored as a failure;
/// refused ones are not stored, so they do not extend the lock.
pub async fn check(pool: &SqlitePool, username: &str, ip: &str) -> anyhow::Result<bool> {
    // Takes the write lock first, so that concurrent checks cannot interleave.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = OffsetDateTime::now_utc();
    sqlx::query("DELETE FROM login_attempts WHERE attempted_at < ?")
        .bind(db::timestamp(now - KEEP)?)
        .execute(&mut *tx)
        .await?;
    if username_locked(&mut tx, username, now).await? || ip_locked(&mut tx, ip, now).await? {
        tx.commit().await?;
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO login_attempts(username, ip, success, attempted_at) VALUES (?, ?, 0, ?)",
    )
    .bind(username)
    .bind(ip)
    .bind(db::timestamp(now)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Stores the outcome of an attempt that [`check`] allowed.
pub async fn record(
    pool: &SqlitePool,
    username: &str,
    ip: &str,
    success: bool,
) -> anyhow::Result<()> {
    if !success {
        // Already counted by `check`.
        return Ok(());
    }
    sqlx::query(
        "UPDATE login_attempts SET success = 1 WHERE id = \
         (SELECT MAX(id) FROM login_attempts WHERE username = ? AND ip = ? AND success = 0)",
    )
    .bind(username)
    .bind(ip)
    .execute(pool)
    .await?;
    Ok(())
}

/// A successful login clears the failures of its username.
async fn username_locked(
    conn: &mut SqliteConnection,
    username: &str,
    now: OffsetDateTime,
) -> anyhow::Result<bool> {
    // NOCASE, as in `users.username`.
    let newest: Vec<String> = sqlx::query_scalar(
        "SELECT attempted_at FROM login_attempts \
         WHERE username = ?1 COLLATE NOCASE AND success = 0 AND id > \
         (SELECT COALESCE(MAX(id), 0) FROM login_attempts \
          WHERE username = ?1 COLLATE NOCASE AND success = 1) \
         ORDER BY id DESC LIMIT ?2",
    )
    .bind(username)
    .bind(MAX_PER_USERNAME)
    .fetch_all(conn)
    .await?;
    locked(&newest, MAX_PER_USERNAME, now)
}

/// Successful logins do not clear an address, or one valid account would allow
/// unlimited guessing at all the others.
async fn ip_locked(
    conn: &mut SqliteConnection,
    ip: &str,
    now: OffsetDateTime,
) -> anyhow::Result<bool> {
    let newest: Vec<String> = sqlx::query_scalar(
        "SELECT attempted_at FROM login_attempts \
         WHERE ip = ? AND success = 0 ORDER BY id DESC LIMIT ?",
    )
    .bind(ip)
    .bind(MAX_PER_IP)
    .fetch_all(conn)
    .await?;
    locked(&newest, MAX_PER_IP, now)
}

/// Locked while the newest failure is recent and it was the `max`th one within
/// the window. `newest` holds at most `max` failure times, newest first.
fn locked(newest: &[String], max: u32, now: OffsetDateTime) -> anyhow::Result<bool> {
    if newest.len() < max as usize {
        return Ok(false);
    }
    let (Some(last), Some(first)) = (newest.first(), newest.last()) else {
        return Ok(false);
    };
    let parse = |value: &str| {
        OffsetDateTime::parse(value, &Rfc3339)
            .with_context(|| format!("invalid login attempt timestamp: {value}"))
    };
    let last = parse(last)?;
    Ok(now - last < WINDOW && last - parse(first)? <= WINDOW)
}
