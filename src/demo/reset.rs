//! Puts the example data back while the program runs. The new data is made
//! beside the old; only taking it over keeps others waiting, for a moment.

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use sqlx::{AssertSqlSafe, Connection, SqliteConnection};
use time::Date;

use super::{SyncFolder, Work, move_photos, seed};
use crate::app::AppState;
use crate::backup::{self, archive};
use crate::finance::bills::Refused;

const RUNNING: &str = "Reset sedang berjalan. Tunggu sebentar.";
const IN_USE: &str = "Demo sedang dipakai orang lain, jadi datanya belum dikembalikan. \
     Coba lagi sebentar lagi.";
/// How long to wait until nobody else is being served. They are not kept waiting
/// meanwhile.
const WAIT: Duration = Duration::from_secs(5);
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
    let _alone = loop {
        if let (Ok(alone), Some(backups)) = (demo.using.try_write(), backup::hold_off()) {
            break (alone, backups);
        }
        if Instant::now() >= deadline {
            return Err(Refused(IN_USE).into());
        }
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
    if done {
        demo.sim.forget_photos();
    }
    swapped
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
        // The order of the rows says which guardian of a santri came first.
        let sql = format!(
            "DELETE FROM main.{table}; \
             INSERT INTO main.{table} SELECT * FROM contoh.{table} ORDER BY rowid"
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

/// Removes everything in `uploads` whose name is `unwanted`. What cannot be
/// removed, as when it is open on Windows, stays until the next reset.
pub(super) fn remove_photos(uploads: &Path, unwanted: impl Fn(&OsString) -> bool) {
    let mut folders = vec![uploads.to_path_buf()];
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
                folders.push(path);
            } else if unwanted(&entry.file_name())
                && let Err(error) = std::fs::remove_file(&path)
            {
                say_error!("failed to delete {}: {error}", path.display());
            }
        }
    }
}
