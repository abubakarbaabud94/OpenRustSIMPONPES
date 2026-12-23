//! Application settings, stored as text in `app_settings`.

use sqlx::{SqliteConnection, SqlitePool};

use super::clock::Zone;

const DEFAULT_BILLING_DAY: u8 = 1;

/// The stored value, or `None` if it was never set.
pub async fn get(pool: &SqlitePool, key: &str) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
            .bind(key)
            .fetch_optional(pool)
            .await?,
    )
}

/// Stores a value, replacing the old one. Takes a connection so that it can be
/// part of a transaction.
pub async fn set_in(conn: &mut SqliteConnection, key: &str, value: &str) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO app_settings(key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(conn)
    .await?;
    Ok(())
}

/// The pondok's time zone; WIB when not set or invalid.
pub async fn zone(pool: &SqlitePool) -> anyhow::Result<Zone> {
    Ok(get(pool, "zone")
        .await?
        .and_then(|value| value.parse().ok())
        .unwrap_or(Zone::Wib))
}

/// The day of the month (1-28) on which monthly bills are created; 1 when not
/// set or invalid.
pub async fn billing_day(pool: &SqlitePool) -> anyhow::Result<u8> {
    Ok(get(pool, "billing_day")
        .await?
        .and_then(|value| value.parse().ok())
        .filter(|day| (1..=28).contains(day))
        .unwrap_or(DEFAULT_BILLING_DAY))
}
