//! Putting a confirmed backup in the place of the current data, before the
//! database is opened. Each step says why it may be done again, as the power
//! may fail after any of them.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use sqlx::sqlite::{SqliteConnectOptions, SqliteLockingMode};
use sqlx::{Connection, SqliteConnection, SqlitePool};
use time::OffsetDateTime;
use tokio::time::timeout;

use super::{
    DATABASE, ERROR, MARKER, PHOTOS, SIDES, WORK, archive, beside, clear, code, in_background,
    is_busy, is_damage, staged, tell, write_file,
};
use crate::backup::archive::PhotoProblems;
use crate::backup::{Kind, create_without_migrating, local_time, stamp};
use crate::config::DataDir;

/// How long the old database may stay in use by work of before the restart.
const RELEASE_WAIT: Duration = Duration::from_secs(30);
const AGAIN_AFTER: Duration = Duration::from_millis(250);
/// Names the backup made of the current database for this restore.
const KEPT: &str = "cadangan";
/// What SQLite had next to the old database.
const OLD: &str = "lama";
const IN_USE: &str = "database masih dipakai pekerjaan lain. Tunggu beberapa menit, lalu coba lagi";
/// How the folder with the files of a damaged database is called.
const RAW_PREFIX: &str = "rusak-";

/// A backup that was put in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// What is in `backups/` of the data from before: a backup, or the folder
    /// with the files of a damaged database. Empty if there was nothing.
    pub kept: String,
}

/// A moment at which the power may fail, for tests.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    BackupMade,
    BackupRemembered,
    FirstPhotoBack,
    PhotosBack,
    OldDatabaseClosed,
    OldFilesAside,
    DatabaseReplaced,
    MarkerRemoved,
}

impl Moment {
    pub const ALL: [Moment; 8] = [
        Moment::BackupMade,
        Moment::BackupRemembered,
        Moment::FirstPhotoBack,
        Moment::PhotosBack,
        Moment::OldDatabaseClosed,
        Moment::OldFilesAside,
        Moment::DatabaseReplaced,
        Moment::MarkerRemoved,
    ];
}

/// Why applying ended early.
enum Ended {
    /// The restore is not possible; the old data stays.
    Cancelled(anyhow::Error),
    /// The test wanted the power to fail here.
    PowerCut,
}

impl From<anyhow::Error> for Ended {
    fn from(error: anyhow::Error) -> Self {
        Ended::Cancelled(error)
    }
}

struct Run<'a> {
    data_dir: &'a DataDir,
    now: OffsetDateTime,
    wait: Duration,
    /// Of the server cycle before this one.
    old_pool: Option<&'a SqlitePool>,
    power_cut: Option<Moment>,
}

/// Puts a confirmed backup in place, or throws away an unconfirmed one. Only
/// for the program that holds the lock on the data folder, before it opens the
/// database.
///
/// `None` if there is nothing to restore, or if the restore was cancelled: then
/// the old data is still there, the reason is kept for [`Notice`], and it is
/// not tried again.
pub async fn apply_pending(
    data_dir: &DataDir,
    now: OffsetDateTime,
) -> anyhow::Result<Option<Applied>> {
    apply_with(data_dir, now, RELEASE_WAIT, None, None).await
}

/// [`apply_pending`] after a restart within the program. `old_pool`, which is
/// closed, may still have connections that are in use.
pub(crate) async fn apply_after(
    data_dir: &DataDir,
    now: OffsetDateTime,
    old_pool: Option<&SqlitePool>,
) -> anyhow::Result<Option<Applied>> {
    apply_with(data_dir, now, RELEASE_WAIT, old_pool, None).await
}

/// [`apply_after`] with another wait for the old database, and which leaves
/// everything as it is at `power_cut`, for tests.
#[doc(hidden)]
pub async fn apply_with(
    data_dir: &DataDir,
    now: OffsetDateTime,
    wait: Duration,
    old_pool: Option<&SqlitePool>,
    power_cut: Option<Moment>,
) -> anyhow::Result<Option<Applied>> {
    let _guard = WORK.lock().await;
    if !data_dir.restore.join(MARKER).try_exists()? {
        // Never confirmed, or a restore that was done but for the cleaning up.
        clear(data_dir).await?;
        return Ok(None);
    }
    let run = Run {
        data_dir,
        now,
        wait,
        old_pool,
        power_cut,
    };
    match run.all_steps().await {
        Ok(applied) => Ok(Some(applied)),
        Err(Ended::PowerCut) => Ok(None),
        Err(Ended::Cancelled(error)) => {
            eprintln!("Pemulihan dibatalkan: {error:?}");
            cancel(data_dir, &error).await?;
            Ok(None)
        }
    }
}

impl Run<'_> {
    fn reach(&self, moment: Moment) -> Result<(), Ended> {
        if self.power_cut == Some(moment) {
            return Err(Ended::PowerCut);
        }
        Ok(())
    }

    async fn all_steps(&self) -> Result<Applied, Ended> {
        let data_dir = self.data_dir;
        let mut notice = Vec::new();
        // Before the backup, so that it has what late work still wrote. This is
        // known for sure, also if the database is too damaged for SQLite to
        // look at its locks.
        if let Some(pool) = self.old_pool
            && timeout(self.wait, pool.close()).await.is_err()
        {
            return Err(anyhow::anyhow!(IN_USE).into());
        }

        // The staged database goes into place in one move. Once it is no longer
        // here that has happened: what is in place now is not to be backed up,
        // and must not be replaced again.
        let database = data_dir.restore.join(DATABASE);
        let replaced = !database.try_exists().map_err(anyhow::Error::from)?;

        // Remembered on the disk: a second run makes no second backup, which
        // would push out an older one. If the power fails between the backup
        // and the note, there are two of the same data, which harms nothing.
        let kept = match self.remembered().await? {
            Some(kept) => kept,
            None if replaced => String::new(),
            None => {
                let kept = self.keep_current().await?;
                self.reach(Moment::BackupMade)?;
                let (folder, note) = (data_dir.restore.clone(), kept.clone());
                in_background(move || write_file(&folder, KEPT, format!("{note}\n").as_bytes()))
                    .await?;
                kept
            }
        };
        self.reach(Moment::BackupRemembered)?;
        if kept.starts_with(RAW_PREFIX) {
            notice.push(raw_notice(&kept));
        }

        // Only photos that are missing are put in, each under its name only
        // when it is complete, so a second run goes on with the rest. They come
        // before the database: it must not point at photos that are not there.
        notice.extend(self.photos_back().await?);
        self.reach(Moment::PhotosBack)?;

        if !replaced {
            // Emptying the log into the old database changes nothing in it, and
            // a second run finds the log empty.
            if self.release_old().await? == Release::Damaged && !kept.starts_with(RAW_PREFIX) {
                notice.push(raw_notice(&self.copy_raw().await?));
            }
            self.reach(Moment::OldDatabaseClosed)?;
            self.replace().await?;
        }

        // From here on the restore is done and can no longer be cancelled: what
        // fails is only told. The marker goes first. Without it a new start
        // cleans up; with it, it comes back here.
        let data_dir = data_dir.clone();
        let finished = in_background(move || {
            let told = tell(&data_dir, &notice);
            remove_marker(&data_dir)?;
            told
        })
        .await;
        if let Err(error) = finished {
            eprintln!("failed to finish the restore: {error:?}");
        }
        self.reach(Moment::MarkerRemoved)?;
        if let Err(error) = clear(self.data_dir).await {
            eprintln!("failed to clean up after the restore: {error:?}");
        }
        Ok(Applied { kept })
    }

    async fn remembered(&self) -> anyhow::Result<Option<String>> {
        let path = self.data_dir.restore.join(KEPT);
        in_background(move || match fs::read_to_string(&path) {
            // Without its end it was cut short, and says nothing.
            Ok(note) => Ok(note.strip_suffix('\n').map(str::to_owned)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        })
        .await
    }

    /// Backs up the current database. A damaged one, which is the main reason
    /// to restore, cannot be: its files are copied as they are.
    async fn keep_current(&self) -> anyhow::Result<String> {
        let path = self.data_dir.db_path.clone();
        let nothing = in_background(move || {
            for file in std::iter::once(path.clone()).chain(SIDES.map(|side| beside(&path, side))) {
                if file.try_exists()? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
        .await?;
        if nothing {
            return Ok(String::new());
        }
        // Looked at first, without writing: even opening it for the backup
        // could change what may still be saved from a damaged database.
        if is_damaged(&self.data_dir.db_path).await {
            return self.copy_raw().await;
        }
        let made = create_without_migrating(self.data_dir, Kind::Pemulihan, self.now).await;
        match made {
            Ok(path) => Ok(path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()),
            Err(error) => {
                let damaged = error
                    .chain()
                    .filter_map(|cause| cause.downcast_ref())
                    .any(is_damage);
                if damaged {
                    return self.copy_raw().await;
                }
                Err(error.context("backup data sekarang gagal dibuat"))
            }
        }
    }

    /// Copies the files of the current database to `backups/rusak-<time>`, and
    /// returns the name of that folder.
    async fn copy_raw(&self) -> anyhow::Result<String> {
        let zone = staged(self.data_dir).await?.unwrap_or_default().zone();
        let mut at = local_time(self.now, zone);
        let data_dir = self.data_dir.clone();
        in_background(move || {
            // Gets its real name when it is complete, so that a copy that was
            // cut short is not taken for one.
            let temporary = data_dir.backups.join(format!("{RAW_PREFIX}sementara"));
            let mut copy = || {
                if temporary.try_exists()? {
                    fs::remove_dir_all(&temporary)?;
                }
                fs::create_dir(&temporary)?;
                for side in std::iter::once("").chain(SIDES) {
                    let from = beside(&data_dir.db_path, side);
                    if from.try_exists()? {
                        archive::write_synced(&from, &temporary.join(format!("{DATABASE}{side}")))?;
                    }
                }
                archive::sync_folder(&temporary)?;
                let mut name = format!("{RAW_PREFIX}{}", stamp(at));
                while data_dir.backups.join(&name).try_exists()? {
                    at += time::Duration::SECOND;
                    name = format!("{RAW_PREFIX}{}", stamp(at));
                }
                fs::rename(&temporary, data_dir.backups.join(&name))?;
                archive::sync_folder(&data_dir.backups)?;
                anyhow::Ok(name)
            };
            let copied = copy();
            if copied.is_err() {
                let _ = fs::remove_dir_all(&temporary);
            }
            copied.context("database sekarang rusak, dan salinannya gagal dibuat")
        })
        .await
    }

    /// Returns what to tell about photos that could not be put back. They do
    /// not stop the restore, as they do not stop a backup.
    async fn photos_back(&self) -> Result<Option<String>, Ended> {
        let data_dir = self.data_dir.clone();
        let cut = self.power_cut == Some(Moment::FirstPhotoBack);
        let most = if cut { 1 } else { usize::MAX };
        let problems = in_background(move || {
            let mut problems = PhotoProblems::default();
            let staged = data_dir.restore.join(PHOTOS);
            archive::bring_back(&staged, &data_dir.uploads, true, most, &mut problems);
            if !cut {
                let mirror = data_dir.backups.join(PHOTOS);
                archive::bring_back(&mirror, &data_dir.uploads, false, most, &mut problems);
            }
            Ok(problems)
        })
        .await?;
        self.reach(Moment::FirstPhotoBack)?;
        Ok(problems.told("dikembalikan").map(|problem| {
            format!("{problem}. Bereskan penyebabnya, lalu pulihkan lagi dari file yang sama.")
        }))
    }

    /// Waits until nothing uses the old database any more, and empties its log
    /// into it. Work from before the restart may still hold it; if that wrote
    /// on after the swap, it would damage the restored database.
    async fn release_old(&self) -> Result<Release, Ended> {
        let deadline = Instant::now() + self.wait;
        let path = &self.data_dir.db_path;
        if !path.try_exists().map_err(anyhow::Error::from)? {
            return Ok(Release::Free);
        }
        loop {
            let error = match take_alone(path).await {
                Ok(true) => return Ok(Release::Free),
                Ok(false) => None,
                Err(error) if is_damage(&error) => return Ok(Release::Damaged),
                Err(error) if is_busy(&error) => None,
                Err(error) => Some(error),
            };
            if let Some(error) = error {
                let error = anyhow::Error::from(error);
                return Err(error.context("database lama tidak bisa ditutup").into());
            }
            if Instant::now() >= deadline {
                return Err(anyhow::anyhow!(IN_USE).into());
            }
            tokio::time::sleep(AGAIN_AFTER).await;
        }
    }

    /// Puts the staged database in the place of the old one, which nobody uses.
    async fn replace(&self) -> Result<(), Ended> {
        // First the old log goes, for good: if after a power cut it were still
        // there next to the new database, SQLite would write it into that one.
        // Put aside and not removed, for a restore that is cancelled after all.
        // A second run finds nothing to put aside.
        let data_dir = self.data_dir.clone();
        in_background(move || {
            let aside = data_dir.restore.join(OLD);
            fs::create_dir_all(&aside)?;
            for side in SIDES {
                move_if_there(
                    &beside(&data_dir.db_path, side),
                    &aside.join(format!("{DATABASE}{side}")),
                )?;
            }
            archive::sync_folder(&aside)?;
            archive::sync_folder(&data_dir.restore)?;
            archive::sync_folder(&data_dir.root)
        })
        .await
        .context("file database lama tidak bisa dipindahkan")?;
        self.reach(Moment::OldFilesAside)?;

        // One move: after a power cut either the old or the new database is
        // there, whole. If it is the new one, a second run leaves this out.
        let (data_dir, wait) = (self.data_dir.clone(), self.wait);
        in_background(move || {
            let deadline = Instant::now() + wait;
            let from = data_dir.restore.join(DATABASE);
            // On Windows a virus scanner may hold the file for a moment.
            while let Err(error) = fs::rename(&from, &data_dir.db_path) {
                if Instant::now() >= deadline {
                    return Err(error).context("database lama tidak bisa diganti");
                }
                std::thread::sleep(AGAIN_AFTER);
            }
            for folder in [&data_dir.root, &data_dir.restore] {
                if let Err(error) = archive::sync_folder(folder) {
                    eprintln!("{error:#}");
                }
            }
            Ok(())
        })
        .await?;
        self.reach(Moment::DatabaseReplaced)
    }
}

fn raw_notice(folder: &str) -> String {
    format!(
        "Database lama rusak, jadi file aslinya disimpan apa adanya di folder backups/{folder}."
    )
}

#[derive(PartialEq, Eq)]
enum Release {
    Free,
    Damaged,
}

fn move_if_there(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether the content of a database is damaged, or not that of this program.
/// Changes nothing. What cannot be told counts as not damaged: the backup will
/// find out.
async fn is_damaged(database: &Path) -> bool {
    // Without opening it, as SQLite would remove the log of an empty file. If
    // there is only the log, that is what is left of a damaged database.
    match fs::metadata(database) {
        Ok(metadata) if metadata.len() == 0 => return true,
        Err(error) if error.kind() == ErrorKind::NotFound => return true,
        _ => {}
    }
    let check = async {
        let options = SqliteConnectOptions::new()
            .filename(database)
            .read_only(true);
        let mut conn = SqliteConnection::connect_with(&options).await?;
        let problems: Vec<String> = sqlx::query_scalar("PRAGMA quick_check")
            .fetch_all(&mut conn)
            .await?;
        // Missing in an empty file, which is also what a bad disk may leave.
        sqlx::query("SELECT MAX(version) FROM _sqlx_migrations")
            .execute(&mut conn)
            .await?;
        conn.close().await?;
        Ok::<_, sqlx::Error>(problems != ["ok"])
    };
    match check.await {
        Ok(damaged) => damaged,
        Err(error) => {
            eprintln!("failed to check the current database: {error}");
            is_damage(&error) || code(&error) == Some(ERROR)
        }
    }
}

/// Opens the database as its only user, empties the log into it, turns the log
/// off and closes it. False, or a "busy" error, if somebody else has it open:
/// with a log, whoever has the database open holds a lock on it all the time.
/// The pools of before are closed for new connections, so none comes after.
async fn take_alone(database: &Path) -> Result<bool, sqlx::Error> {
    let options = SqliteConnectOptions::new()
        .filename(database)
        .locking_mode(SqliteLockingMode::Exclusive)
        .busy_timeout(Duration::ZERO);
    let mut conn = SqliteConnection::connect_with(&options).await?;
    sqlx::query("BEGIN EXCLUSIVE").execute(&mut conn).await?;
    sqlx::query("COMMIT").execute(&mut conn).await?;
    let (busy, _, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut conn)
        .await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode = DELETE")
        .fetch_one(&mut conn)
        .await?;
    conn.close().await?;
    Ok(busy == 0 && mode == "delete")
}

/// Ends a restore that is not possible: the old data is as it was, and the
/// marker is gone, so that the next start does not try the same again.
async fn cancel(data_dir: &DataDir, error: &anyhow::Error) -> anyhow::Result<()> {
    let reason = format!("Pemulihan dibatalkan. Data lama tetap dipakai. Sebabnya: {error:#}.");
    let lines = [reason];
    let work = data_dir.clone();
    let (told, lines) = in_background(move || {
        // Too late to cancel: the restored database is in place, and the old
        // log must not come next to it.
        if !work.restore.join(DATABASE).try_exists()? {
            remove_marker(&work)?;
            return Ok((Ok(()), lines));
        }
        for side in SIDES {
            let (to, name) = (beside(&work.db_path, side), format!("{DATABASE}{side}"));
            if !to.try_exists()? {
                move_if_there(&work.restore.join(OLD).join(name), &to)?;
            }
        }
        archive::sync_folder(&work.root)?;
        // Before the marker is removed, so that a power cut does not hide it.
        let told = tell(&work, &lines);
        remove_marker(&work)?;
        Ok((told, lines))
    })
    .await?;
    if let Err(error) = clear(data_dir).await {
        eprintln!("failed to clean up after the restore: {error:?}");
    }
    if told.is_err() {
        // The disk may have been full until now.
        let data_dir = data_dir.clone();
        in_background(move || tell(&data_dir, &lines)).await?;
    }
    Ok(())
}

fn remove_marker(data_dir: &DataDir) -> anyhow::Result<()> {
    match fs::remove_file(data_dir.restore.join(MARKER)) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).context("penanda pemulihan tidak bisa dihapus")
        }
        _ => archive::sync_folder(&data_dir.restore),
    }
}
