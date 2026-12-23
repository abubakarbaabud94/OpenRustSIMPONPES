//! SQLite connection pool and embedded migrations.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime, UtcOffset};

/// Opens (or creates) the database and applies pending migrations.
pub async fn connect(path: &Path) -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_millis(5000));
    let pool = SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .with_context(|| format!("gagal membuka database {}", path.display()))?;
    sqlx::migrate!()
        .run(&pool)
        .await
        .context("gagal menjalankan migrasi database")?;
    Ok(pool)
}

/// How times are stored: RFC 3339 UTC text, whole seconds.
pub fn timestamp(time: OffsetDateTime) -> anyhow::Result<String> {
    time.to_offset(UtcOffset::UTC)
        .replace_nanosecond(0)?
        .format(&Rfc3339)
        .context("gagal memformat waktu")
}

/// Whether this is a real date written exactly as `YYYY-MM-DD`, which is how
/// dates are stored. The parser alone also accepts other forms.
pub fn valid_date(value: &str) -> bool {
    Date::parse(value, &Iso8601::DATE).is_ok_and(|date| date.to_string() == value)
}
