//! SQLite connection pool and embedded migrations.

use std::time::Duration;

use anyhow::Context;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{SqliteConnection, SqlitePool};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime, UtcOffset};

use crate::backup::{self, Kind, restore};
use crate::config::DataDir;

static MIGRATOR: Migrator = sqlx::migrate!();

/// Opens (or creates) the database of the data folder and applies pending
/// migrations. A database with data in it is backed up first.
pub async fn connect(data_dir: &DataDir) -> anyhow::Result<SqlitePool> {
    restore::database_opens(data_dir)?;
    if data_dir.db_path.exists() && needs_migration(data_dir).await? {
        backup::create_without_migrating(data_dir, Kind::Migrasi, OffsetDateTime::now_utc())
            .await
            .context("Backup sebelum migrasi gagal, jadi database tidak diubah.")?;
    }
    let pool = open(
        data_dir,
        options(data_dir)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal),
    )
    .await?;
    MIGRATOR
        .run(&pool)
        .await
        .context("gagal menjalankan migrasi database")?;
    Ok(pool)
}

/// Creates the database of a folder that is thrown away if anything goes wrong:
/// nothing is synced, and no log is left beside it. One connection does all, so
/// code that needs a second one inside a transaction hangs.
pub(crate) async fn create_unsafe(data_dir: &DataDir) -> anyhow::Result<SqlitePool> {
    let options = options(data_dir)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Memory)
        .synchronous(SqliteSynchronous::Off);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    MIGRATOR.run(&pool).await?;
    Ok(pool)
}

/// Applies the pending migrations to a database that nobody else uses, opened
/// with `options`, and closes it.
pub(crate) async fn migrate_alone(options: SqliteConnectOptions) -> anyhow::Result<()> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let migrated = MIGRATOR.run(&pool).await;
    pool.close().await;
    migrated.context("gagal menjalankan migrasi database")
}

/// The version and checksum of every migration of this program.
pub(crate) fn migrations() -> impl Iterator<Item = (i64, &'static [u8])> {
    MIGRATOR
        .iter()
        .map(|migration| (migration.version, migration.checksum.as_ref()))
}

/// The tables and indexes of a database, as they were created. Leaves out those
/// of SQLite and of the library that migrates, which are not ours to name.
pub(crate) async fn schema(
    conn: &mut SqliteConnection,
) -> anyhow::Result<Vec<(String, String, String)>> {
    Ok(sqlx::query_as(
        "SELECT type, name, COALESCE(sql, '') FROM sqlite_master \
         WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND tbl_name <> '_sqlx_migrations' \
         ORDER BY type, name",
    )
    .fetch_all(conn)
    .await?)
}

/// [`schema`] of a new database, as the migrations of this program make it.
pub(crate) async fn fresh_schema() -> anyhow::Result<Vec<(String, String, String)>> {
    let pool = SqlitePoolOptions::new()
        // The database is gone with its only connection.
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    MIGRATOR.run(&pool).await?;
    let schema = schema(&mut *pool.acquire().await?).await;
    pool.close().await;
    schema
}

/// Opens the existing database as it is, without migrating it.
pub async fn open_unmigrated(data_dir: &DataDir) -> anyhow::Result<SqlitePool> {
    open(data_dir, options(data_dir)).await
}

/// Opens the existing database for reading only, and leaves all its files as
/// they are.
pub(crate) async fn open_read_only(data_dir: &DataDir) -> anyhow::Result<SqlitePool> {
    let mut log = data_dir.db_path.clone().into_os_string();
    log.push("-wal");
    // Without a log nothing else is needed, and SQLite would make a new one.
    let has_log = std::fs::metadata(log).is_ok_and(|log| log.len() > 0);
    open(
        data_dir,
        options(data_dir).read_only(true).immutable(!has_log),
    )
    .await
}

fn options(data_dir: &DataDir) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(&data_dir.db_path)
        .foreign_keys(true)
        .busy_timeout(Duration::from_millis(5000))
}

async fn open(data_dir: &DataDir, options: SqliteConnectOptions) -> anyhow::Result<SqlitePool> {
    SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .with_context(|| format!("gagal membuka database {}", data_dir.db_path.display()))
}

/// Whether there are migrations to apply to a database that was migrated
/// before. Fails for a database of a newer program, without touching it.
async fn needs_migration(data_dir: &DataDir) -> anyhow::Result<bool> {
    let pool = open_unmigrated(data_dir).await?;
    let applied = async {
        let migrated: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = '_sqlx_migrations')",
        )
        .fetch_one(&pool)
        .await?;
        if !migrated {
            return Ok(Vec::new());
        }
        sqlx::query_scalar::<_, i64>("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(&pool)
            .await
    }
    .await;
    pool.close().await;
    let applied = applied.context("gagal membaca versi database")?;
    let latest = MIGRATOR.iter().map(|migration| migration.version).max();
    anyhow::ensure!(
        applied.iter().max().copied() <= latest,
        "Database ini dibuat oleh versi program yang lebih baru. Pakai program versi terbaru."
    );
    Ok(!applied.is_empty()
        && MIGRATOR
            .iter()
            .any(|migration| !applied.contains(&migration.version)))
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
