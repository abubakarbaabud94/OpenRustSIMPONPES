//! Putting a confirmed backup in the place of the current data, before the
//! database is opened. Each step says why it may be done again, as the power
//! may fail after any of them.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection, SqlitePool};
use time::OffsetDateTime;
use tokio::sync::MutexGuard;
use tokio::time::timeout;

use super::{
    CANCELLED, DATABASE, ERROR, KEPT, MARKER, PHOTOS, SIDES, WORK, archive, beside, clear,
    close_staged, code, in_background, is_busy, is_damage, open_staged, remove_if_there, seal,
    staged, tell, write_file,
};
use crate::backup::archive::PhotoProblems;
use crate::backup::{
    BUSY, Kind, REPLACED_KEY, create_unmigrated_locked, list_in_background, local_time, stamp,
};
use crate::config::DataDir;
use crate::finance::settings;

/// How long the old database may stay in use by work of before the restart.
const RELEASE_WAIT: Duration = Duration::from_secs(30);
const AGAIN_AFTER: Duration = Duration::from_millis(250);
/// Why the restore is cancelled, for whoever finishes that.
const REASON: &str = "alasan";
/// What SQLite had next to the old database.
const OLD: &str = "lama";
/// How long another backup may go on. One can hang for good, as when the drive
/// of the second folder does not answer.
const BACKUP_WAIT: Duration = Duration::from_secs(30);
const BACKUP_RUNS: &str = "backup lain masih berjalan, mungkin macet di folder kedua. Kosongkan Folder kedua di halaman \
     Backup, nyalakan ulang PC server, lalu pulihkan lagi";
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
    OldBackupsNamed,
    OldFilesAside,
    DatabaseReplaced,
    MarkerRemoved,
}

impl Moment {
    pub const ALL: [Moment; 9] = [
        Moment::BackupMade,
        Moment::BackupRemembered,
        Moment::FirstPhotoBack,
        Moment::PhotosBack,
        Moment::OldDatabaseClosed,
        Moment::OldBackupsNamed,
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
    /// For another backup to end.
    backup_wait: Duration,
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
/// not tried again. An error means that the restore could neither be done nor be
/// cancelled for good: it may still come at a later start, and would then
/// replace what was entered meanwhile. So the database must not be used.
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
    Run {
        data_dir,
        now,
        wait,
        backup_wait: BACKUP_WAIT,
        old_pool,
        power_cut,
    }
    .apply()
    .await
}

impl Run<'_> {
    async fn apply(&self) -> anyhow::Result<Option<Applied>> {
        let data_dir = self.data_dir;
        let _guard = WORK.lock().await;
        let marked = data_dir.restore.join(MARKER).try_exists();
        if !marked.context("folder data/restore tidak bisa dibaca")? {
            if data_dir.restore.join(CANCELLED).try_exists()? {
                finish_cancelling(data_dir, self.wait).await?;
                return Ok(None);
            }
            // Never confirmed, or a restore that was done but for the cleaning up.
            // Without the marker it does nothing, so it may also stay.
            if let Err(error) = clear(data_dir).await {
                say_error!("failed to remove what was staged: {error:?}");
            }
            return Ok(None);
        }
        match self.all_steps().await {
            Ok(applied) => Ok(Some(applied)),
            Err(Ended::PowerCut) => Ok(None),
            Err(Ended::Cancelled(error)) => {
                say_error!("Pemulihan dibatalkan: {error:?}");
                cancel(data_dir, &error, self.wait).await?;
                Ok(None)
            }
        }
    }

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
            if kept.starts_with(RAW_PREFIX) {
                self.save_log().await?;
            }
            // Emptying the log into the old database changes nothing in it, and
            // a second run finds the log empty.
            if self.release_old().await? == Release::Damaged && !kept.starts_with(RAW_PREFIX) {
                notice.push(raw_notice(&self.copy_raw().await?));
            }
            self.reach(Moment::OldDatabaseClosed)?;
            // So that none is added after they are named.
            let _guard = self.no_backup().await?;
            self.name_old_backups().await?;
            self.reach(Moment::OldBackupsNamed)?;
            self.replace().await?;
        }

        // Only now, as it replaces a file: a restore that is cancelled must
        // leave the old one. A second run copies it again.
        notice.extend(self.logo_back().await?);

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
            say_error!("failed to finish the restore: {error:?}");
        }
        self.reach(Moment::MarkerRemoved)?;
        if let Err(error) = clear(self.data_dir).await {
            say_error!("failed to clean up after the restore: {error:?}");
        }
        Ok(Applied { kept })
    }

    /// Waits until no backup is being made, and keeps it so.
    async fn no_backup(&self) -> anyhow::Result<MutexGuard<'static, ()>> {
        timeout(self.backup_wait, BUSY.lock())
            .await
            .map_err(|_| anyhow::anyhow!(BACKUP_RUNS))
    }

    /// Writes into the staged database which daily backups are of the data that
    /// it replaces. A second run does it again.
    async fn name_old_backups(&self) -> anyhow::Result<()> {
        let listed = list_in_background(self.data_dir).await;
        let names: Vec<String> = listed
            .unwrap_or_else(|error| {
                // Not worth keeping the old data for.
                say_error!("failed to list the backups from before the restore: {error:?}");
                Vec::new()
            })
            .into_iter()
            .filter(|entry| entry.kind == Kind::Harian)
            .map(|entry| entry.name)
            .collect();
        let database = self.data_dir.restore.join(DATABASE);
        let write = async {
            let mut conn = open_staged(&database).await?;
            let written = settings::set_in(&mut conn, REPLACED_KEY, &names.join("\n")).await;
            // Whatever came of it, as Windows cannot move a file that is open.
            close_staged(conn).await?;
            written?;
            in_background(move || seal(&database)).await
        };
        write
            .await
            .context("backup yang disiapkan tidak bisa ditulis")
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
        let guard = self.no_backup().await?;
        let made = create_unmigrated_locked(self.data_dir, Kind::Pemulihan, self.now, guard).await;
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
        let logo = self.logo().await?;
        let cut = self.power_cut == Some(Moment::FirstPhotoBack);
        let most = if cut { 1 } else { usize::MAX };
        let problems = in_background(move || {
            let mut problems = PhotoProblems::default();
            let staged = data_dir.restore.join(PHOTOS);
            archive::bring_back(&staged, &data_dir.uploads, true, most, &logo, &mut problems);
            if !cut {
                let mirror = data_dir.backups.join(PHOTOS);
                archive::bring_back(
                    &mirror,
                    &data_dir.uploads,
                    false,
                    most,
                    &logo,
                    &mut problems,
                );
            }
            Ok(problems)
        })
        .await?;
        self.reach(Moment::FirstPhotoBack)?;
        Ok(photo_notice(&problems))
    }

    /// The logo of the restored profile, relative to `uploads`; may be empty.
    async fn logo(&self) -> anyhow::Result<String> {
        Ok(staged(self.data_dir).await?.unwrap_or_default().logo)
    }

    /// [`Run::photos_back`] for the logo.
    async fn logo_back(&self) -> anyhow::Result<Option<String>> {
        let (data_dir, logo) = (self.data_dir.clone(), self.logo().await?);
        if logo.is_empty() {
            return Ok(None);
        }
        in_background(move || {
            let mut problems = PhotoProblems::default();
            let staged = data_dir.restore.join(PHOTOS);
            archive::replace_logo(&staged, &data_dir.uploads, &logo, &mut problems);
            Ok(photo_notice(&problems))
        })
        .await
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

    /// Copies the log of a damaged database aside. SQLite removes a log that it
    /// cannot use as soon as the database is opened, and a restore that is
    /// cancelled must bring it back. A second run keeps the first copy.
    async fn save_log(&self) -> anyhow::Result<()> {
        let data_dir = self.data_dir.clone();
        in_background(move || {
            let aside = data_dir.restore.join(OLD);
            fs::create_dir_all(&aside)?;
            for side in SIDES {
                let from = beside(&data_dir.db_path, side);
                let to = aside.join(format!("{DATABASE}{side}"));
                if from.try_exists()? && !to.try_exists()? {
                    // Gets its name when it is complete.
                    let temporary = aside.join("sementara");
                    archive::write_synced(&from, &temporary)?;
                    fs::rename(&temporary, &to)?;
                }
            }
            archive::sync_folder(&aside)?;
            archive::sync_folder(&data_dir.restore)
        })
        .await
        .context("log database lama tidak bisa disalin")
    }

    /// Puts the staged database in the place of the old one, which nobody uses.
    async fn replace(&self) -> Result<(), Ended> {
        // First the old log goes, for good: if after a power cut it were still
        // there next to the new database, SQLite would write it into that one.
        // Put aside and not removed, for a restore that is cancelled after all,
        // unless a copy is there already. A second run finds nothing to do.
        let (data_dir, wait) = (self.data_dir.clone(), self.wait);
        in_background(move || {
            let deadline = Instant::now() + wait;
            let aside = data_dir.restore.join(OLD);
            fs::create_dir_all(&aside)?;
            for side in SIDES {
                let from = beside(&data_dir.db_path, side);
                let to = aside.join(format!("{DATABASE}{side}"));
                if to.try_exists()? {
                    if_there(deadline, || fs::remove_file(&from))?;
                } else {
                    if_there(deadline, || fs::rename(&from, &to))?;
                }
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
            let from = data_dir.restore.join(DATABASE);
            patiently(Instant::now() + wait, || {
                fs::rename(&from, &data_dir.db_path)
            })
            .context("database lama tidak bisa diganti")?;
            for folder in [&data_dir.root, &data_dir.restore] {
                if let Err(error) = archive::sync_folder(folder) {
                    say_error!("{error:#}");
                }
            }
            Ok(())
        })
        .await?;
        self.reach(Moment::DatabaseReplaced)
    }
}

fn photo_notice(problems: &PhotoProblems) -> Option<String> {
    problems.told("dikembalikan").map(|problem| {
        format!("{problem}. Bereskan penyebabnya, lalu pulihkan lagi dari file yang sama.")
    })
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

/// Moves or removes a file. On Windows a virus scanner may hold it for a moment,
/// so that is tried again until `deadline`.
fn patiently(deadline: Instant, act: impl Fn() -> io::Result<()>) -> io::Result<()> {
    loop {
        match act() {
            Err(error) if error.kind() != ErrorKind::NotFound && Instant::now() < deadline => {
                std::thread::sleep(AGAIN_AFTER);
            }
            ended => return ended,
        }
    }
}

/// [`patiently`] for a file that may be missing.
fn if_there(deadline: Instant, act: impl Fn() -> io::Result<()>) -> io::Result<()> {
    match patiently(deadline, act) {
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
        let looked = look_for_damage(&mut conn).await;
        conn.close().await?;
        looked
    };
    match check.await {
        Ok(damaged) => damaged,
        Err(error) => {
            say_error!("failed to check the current database: {error}");
            is_damage(&error) || code(&error) == Some(ERROR)
        }
    }
}

async fn look_for_damage(conn: &mut SqliteConnection) -> Result<bool, sqlx::Error> {
    let problems: Vec<String> = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_all(&mut *conn)
        .await?;
    // Missing in an empty file, which is also what a bad disk may leave.
    sqlx::query("SELECT MAX(version) FROM _sqlx_migrations")
        .execute(conn)
        .await?;
    Ok(problems != ["ok"])
}

/// Opens the database as its only user, empties the log into it, turns the log
/// off and closes it. False, or a "busy" error, if somebody else has it open:
/// with a log, whoever has the database open holds a lock on it all the time.
/// The pools of before are closed for new connections, so none comes after.
///
/// Returns only when the connection is really closed, also after an error.
/// Closing removes the file of the log, by its name: done later, that would be
/// the log of the restored database. So nothing that reads the file, and could
/// fail, may be among the options: then sqlx closes without telling when.
async fn take_alone(database: &Path) -> Result<bool, sqlx::Error> {
    let options = SqliteConnectOptions::new()
        .filename(database)
        .busy_timeout(Duration::ZERO);
    let mut conn = SqliteConnection::connect_with(&options).await?;
    let emptied = empty_log(&mut conn).await;
    conn.close().await?;
    emptied
}

async fn empty_log(conn: &mut SqliteConnection) -> Result<bool, sqlx::Error> {
    for sql in [
        "PRAGMA locking_mode = EXCLUSIVE",
        "BEGIN EXCLUSIVE",
        "COMMIT",
    ] {
        sqlx::query(sql).execute(&mut *conn).await?;
    }
    let (busy, _, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut *conn)
        .await?;
    let mode: String = sqlx::query_scalar("PRAGMA journal_mode = DELETE")
        .fetch_one(conn)
        .await?;
    Ok(busy == 0 && mode == "delete")
}

/// Ends a restore that is not possible. An error means that it may still come.
async fn cancel(data_dir: &DataDir, error: &anyhow::Error, wait: Duration) -> anyhow::Result<()> {
    let (work, reason) = (data_dir.clone(), format!("{error:#}."));
    let too_late = in_background(move || {
        let folder = &work.restore;
        if !folder.join(DATABASE).try_exists()? {
            // Too late to cancel: the restored database is in place. If the
            // marker stays, the next start finds that too, so that harms nothing.
            if let Err(error) = remove_marker(&work) {
                say_error!("failed to finish the restore: {error:?}");
            }
            return Ok(true);
        }
        // Shown only when it is true, so kept here until then. On a full disk
        // the restore is cancelled without it.
        if let Err(error) = write_file(folder, REASON, reason.as_bytes()) {
            say_error!("{error:?}");
        }
        // First of all the restore is made harmless, in one move: from then on
        // no start does it any more, whatever fails after this.
        fs::rename(folder.join(MARKER), folder.join(CANCELLED))?;
        archive::sync_folder(folder)?;
        Ok(false)
    })
    .await
    .context(
        "Pemulihan gagal dan belum bisa dibatalkan. Program tidak dijalankan, supaya data baru \
         tidak hilang. Pastikan disk tidak penuh dan folder data/restore bisa ditulis, lalu \
         jalankan program lagi",
    )?;
    if too_late {
        return Ok(());
    }
    finish_cancelling(data_dir, wait).await
}

/// Puts everything back as it was before the restore that was cancelled. Doing
/// it a second time changes nothing.
async fn finish_cancelling(data_dir: &DataDir, wait: Duration) -> anyhow::Result<()> {
    let work = data_dir.clone();
    in_background(move || {
        let deadline = Instant::now() + wait;
        for side in SIDES {
            let to = beside(&work.db_path, side);
            let aside = work.restore.join(OLD).join(format!("{DATABASE}{side}"));
            // Moved, so that none stays: put back at a later start, it would be
            // older than the database. Nobody used the database since it was put
            // aside, so what may be in its place is worth nothing.
            if aside.is_file() {
                patiently(deadline, || fs::rename(&aside, &to))?;
            }
        }
        archive::sync_folder(&work.root)
    })
    .await
    .context(
        "Pemulihan dibatalkan, tetapi file database lama belum bisa dikembalikan dari folder \
         data/restore/lama. Program tidak dijalankan. Pastikan folder data bisa ditulis, lalu \
         jalankan program lagi",
    )?;

    // From here on the old data is in use again, and only telling it is left.
    let reason = tokio::fs::read_to_string(data_dir.restore.join(REASON))
        .await
        .unwrap_or_else(|_| "sebabnya tidak tercatat.".to_owned());
    let lines = [format!(
        "Pemulihan dibatalkan. Data lama tetap dipakai. Sebabnya: {reason}"
    )];
    let (work, first) = (data_dir.clone(), lines.clone());
    let told = in_background(move || tell(&work, &first)).await;
    if let Err(error) = clear(data_dir).await {
        say_error!("failed to clean up after the restore: {error:?}");
    }
    if told.is_err() {
        // The disk may have been full until now.
        let work = data_dir.clone();
        if let Err(error) = in_background(move || tell(&work, &lines)).await {
            say_error!("failed to keep why the restore was cancelled: {error:?}");
        }
    }
    Ok(())
}

fn remove_marker(data_dir: &DataDir) -> anyhow::Result<()> {
    remove_if_there(&data_dir.restore.join(MARKER))?;
    archive::sync_folder(&data_dir.restore)
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;
    use crate::backup::create;
    use crate::backup::restore::{confirm, stage};
    use crate::db;

    const NOW: OffsetDateTime = datetime!(2026-03-01 03:00 UTC);

    async fn classes(data_dir: &DataDir) -> i64 {
        let pool = db::connect(data_dir).await.unwrap();
        let count = sqlx::query_scalar("SELECT COUNT(*) FROM classes")
            .fetch_one(&pool)
            .await
            .unwrap();
        pool.close().await;
        count
    }

    #[tokio::test]
    async fn a_backup_that_hangs_cancels_the_restore() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::new(tmp.path().join("data"));
        data_dir.ensure().unwrap();
        let pool = db::connect(&data_dir).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO pondok_profile(id, name, created_at) \
             VALUES (1, 'Uji', '2026-01-01T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let zip = create(&pool, &data_dir, Kind::Lengkap, NOW).await.unwrap();
        sqlx::raw_sql("INSERT INTO classes(name) VALUES ('Baru')")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        let run = Run {
            data_dir: &data_dir,
            now: NOW,
            wait: RELEASE_WAIT,
            backup_wait: Duration::from_millis(100),
            old_pool: None,
            power_cut: None,
        };

        let hanging = BUSY.lock().await;
        stage(&data_dir, &zip).await.unwrap();
        confirm(&data_dir).unwrap();
        let applied = timeout(Duration::from_secs(20), run.apply()).await;
        assert_eq!(applied.expect("not without end").unwrap(), None);
        let told = fs::read_to_string(data_dir.root.join("pemulihan.txt")).unwrap();
        assert!(told.contains("Data lama tetap dipakai"), "{told}");
        assert!(told.contains("backup lain masih berjalan"), "{told}");
        assert!(!data_dir.restore.exists(), "it does not come back");
        assert_eq!(classes(&data_dir).await, 1);

        // Later it works.
        drop(hanging);
        stage(&data_dir, &zip).await.unwrap();
        confirm(&data_dir).unwrap();
        assert!(run.apply().await.unwrap().is_some());
        assert_eq!(classes(&data_dir).await, 0);
    }

    /// On Windows a virus scanner may hold a file for a moment.
    #[test]
    fn a_file_that_cannot_be_moved_yet_is_tried_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("data.db-wal"), tmp.path().join("lama"));
        fs::write(&from, "log").unwrap();
        // Stands in the way of the new name.
        fs::create_dir(&to).unwrap();
        fs::write(to.join("x"), "x").unwrap();
        let blocked = to.clone();
        let move_it = |wait| if_there(Instant::now() + wait, || fs::rename(&from, &to));
        let freed = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            fs::remove_dir_all(blocked).unwrap();
        });
        move_it(Duration::from_secs(20)).unwrap();
        freed.join().unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "log");

        // What is not there needs no moving, and what never works ends.
        let started = Instant::now();
        move_it(Duration::from_secs(20)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        fs::write(&from, "log").unwrap();
        fs::remove_file(&to).unwrap();
        fs::create_dir(&to).unwrap();
        assert!(move_it(Duration::from_millis(300)).is_err());
    }
}
