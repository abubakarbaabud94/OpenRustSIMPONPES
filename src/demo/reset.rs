//! Puts the example data back while the program runs. The new data is made
//! beside the old; only taking it over keeps others waiting, for a moment.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use sqlx::{AssertSqlSafe, Connection, SqliteConnection};
use time::{Date, OffsetDateTime};

use super::{SyncFolder, Work, move_photos, seed};
use crate::app::AppState;
use crate::backup::{self, archive, restore};
use crate::finance::bills::Refused;

const RUNNING: &str = "Reset sedang berjalan. Tunggu sebentar.";
const IN_USE: &str = "Demo sedang dipakai orang lain, jadi datanya belum dikembalikan. \
     Coba lagi sebentar lagi.";
/// How long to wait until nobody else is being served, which takes longest while
/// a large backup is made. They are not kept waiting meanwhile.
const WAIT: Duration = Duration::from_secs(15);
/// The tables that hold data.
const TABLES: &str = "sqlite_master WHERE type = 'table' AND name <> '_sqlx_migrations' \
     AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'";

/// Replaces everything in the demo by the example data of `today`, all or
/// nothing. Everybody is logged out by it. A [`Refused`] error holds a message
/// for the user.
pub async fn reset(state: &AppState, today: Date) -> anyhow::Result<()> {
    reset_checked(state, today, archive::sync_folder, || Ok(())).await
}

/// [`reset`] that is given up if `sync_folder`, which makes the names of the new
/// photos survive a power cut, or `before_commit` after it fails, for tests.
#[doc(hidden)]
pub async fn reset_checked(
    state: &AppState,
    today: Date,
    sync_folder: SyncFolder,
    before_commit: impl FnOnce() -> anyhow::Result<()> + Send,
) -> anyhow::Result<()> {
    let demo = state.demo.as_ref().context("bukan mode demo")?;
    let _running = demo.resetting.try_lock().map_err(|_| Refused(RUNNING))?;
    let work = Work::new(&state.data_dir);
    seed::build(&work.0, today).await?;

    // From here on no request, no message being sent and no backup sees half of
    // it. Both or none are taken: who holds one may be waiting for the other.
    // The hourly work needs no such care, as the new data leaves it nothing to
    // do and each thing it does is a transaction.
    let deadline = Instant::now() + WAIT;
    let alone = loop {
        if let (Ok(alone), Some(backups)) = (demo.using.try_write(), backup::hold_off()) {
            break (alone, backups);
        }
        if Instant::now() >= deadline {
            return Err(Refused(IN_USE).into());
        }
        demo.waiting.notify_waiters();
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    let uploads = state.data_dir.uploads.clone();
    let (from, to) = (work.0.uploads.clone(), uploads.clone());
    // Their names are new, so they are in nobody's way before the data is there.
    // They are safe on the disk before the data, and that before the old ones go.
    let (photos, moved) =
        tokio::task::spawn_blocking(move || move_photos(&from, &to, sync_folder)).await?;
    let swapped = match moved {
        Ok(()) => swap(state, &work.0.db_path, before_commit).await,
        Err(error) => Err(error),
    };
    let done = swapped.is_ok();
    // The old ones are not needed any more, or else the new ones are not.
    tokio::task::spawn_blocking(move || {
        remove_photos(&uploads, |name| photos.contains(name) != done);
    })
    .await?;
    swapped?;
    demo.sim.forget_photos();
    // The new data is in place, so nothing below can undo the reset.
    if let Err(error) = clean_up(state, &work.0.root).await {
        say_error!("failed to clean up after the reset: {error:?}");
    }
    drop(alone);
    // Without one, the admin would be warned for up to an hour.
    let made = backup::run_daily(&state.pool, &state.data_dir, OffsetDateTime::now_utc()).await;
    if let Err(error) = made {
        say_error!("failed to back up after the reset: {error:?}");
    }
    Ok(())
}

/// Gives the disk back what the old data took: backups, a backup that waits to
/// be restored, other files, and the unused room in the database.
async fn clean_up(state: &AppState, work: &Path) -> anyhow::Result<()> {
    if let Err(error) = restore::discard(&state.data_dir).await {
        say_error!("failed to discard a backup to restore: {error:?}");
    }
    let (data_dir, work) = (state.data_dir.clone(), work.to_path_buf());
    tokio::task::spawn_blocking(move || {
        for folder in [&data_dir.backups, &data_dir.tmp] {
            empty(folder, &work);
        }
    })
    .await?;
    // Emptied tables leave the file as large as it was. The smaller database goes
    // through the log, which is put in the file and cut off at once.
    let mut conn = state.pool.acquire().await?;
    sqlx::query("VACUUM").execute(&mut *conn).await?;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Removes everything in `folder` but `keep`.
fn empty(folder: &Path, keep: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let removed = match entry.file_type() {
            _ if path == keep => Ok(()),
            Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path),
            _ => std::fs::remove_file(&path),
        };
        // A download may end just now and remove its file.
        if let Err(error) = removed
            && error.kind() != ErrorKind::NotFound
        {
            say_error!("failed to delete {}: {error}", path.display());
        }
    }
}

async fn swap(
    state: &AppState,
    source: &Path,
    before_commit: impl FnOnce() -> anyhow::Result<()> + Send,
) -> anyhow::Result<()> {
    // A connection of its own, so that none in the pool is left with other
    // settings. The references are checked once, when all rows are there.
    let options = state.pool.connect_options();
    let options = options.as_ref().clone().foreign_keys(false);
    let mut conn = SqliteConnection::connect_with(&options).await?;
    let swapped = swap_in(&mut conn, source, before_commit).await;
    if let Err(error) = conn.close().await {
        say_error!("failed to close a connection: {error}");
    }
    swapped
}

async fn swap_in(
    conn: &mut SqliteConnection,
    source: &Path,
    before_commit: impl FnOnce() -> anyhow::Result<()> + Send,
) -> anyhow::Result<()> {
    let source = source.to_str().context("nama folder tidak didukung")?;
    sqlx::query("ATTACH DATABASE ? AS contoh")
        .bind(source)
        .execute(&mut *conn)
        .await?;
    let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
    let tables: Vec<String> =
        sqlx::query_scalar(AssertSqlSafe(format!("SELECT name FROM main.{TABLES}")))
            .fetch_all(&mut *tx)
            .await?;
    for table in tables {
        let by_key: bool = sqlx::query_scalar(
            "SELECT wr FROM pragma_table_list WHERE schema = 'main' AND name = ?",
        )
        .bind(&table)
        .fetch_one(&mut *tx)
        .await?;
        // The order of the rows says which guardian of a santri came first. A
        // table WITHOUT ROWID has no other order than that of its key.
        let order = if by_key { "" } else { "ORDER BY rowid" };
        let sql = format!(
            "DELETE FROM main.{table}; \
             INSERT INTO main.{table} SELECT * FROM contoh.{table} {order}"
        );
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .with_context(|| format!("gagal mengisi {table}"))?;
    }
    let lost: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
        .fetch_one(&mut *tx)
        .await?;
    anyhow::ensure!(lost == 0, "data contoh tidak lengkap");
    before_commit()?;
    tx.commit().await?;
    Ok(())
}

/// Removes everything in `uploads` whose name is `unwanted`, and the folders that
/// are empty then. What cannot be removed, as when it is open on Windows, stays
/// until the next reset.
pub(super) fn remove_photos(uploads: &Path, unwanted: impl Fn(&OsString) -> bool) {
    let (mut folders, mut below) = (vec![uploads.to_path_buf()], Vec::new());
    while let Some(folder) = folders.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                say_error!("failed to read {}: {error}", folder.display());
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                below.push(path.clone());
                folders.push(path);
            } else if unwanted(&entry.file_name())
                && let Err(error) = std::fs::remove_file(&path)
            {
                say_error!("failed to delete {}: {error}", path.display());
            }
        }
    }
    // The inner ones first. One with something in it stays.
    for folder in below.iter().rev() {
        let _ = std::fs::remove_dir(folder);
    }
}
