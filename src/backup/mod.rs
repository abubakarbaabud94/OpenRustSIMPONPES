//! Backups of the data folder. A backup is a zip with a consistent copy of the
//! database. Photos never change once saved, so the automatic backups do not
//! put them in the zip but copy each one once to `backups/uploads`; only the
//! full backup, made to be downloaded, holds them all.

pub(crate) mod archive;
pub mod restore;
pub mod routes;

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::json;
use sqlx::SqlitePool;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};
use tokio::sync::{Mutex, MutexGuard};

use crate::config::DataDir;
use crate::finance::clock::Zone;
use crate::finance::settings;
use crate::{audit, db, demo, setup};

const PREFIX: &str = "openrustsimponpes-";
const KEEP_DAYS: usize = 30;
const KEEP_OTHERS: usize = 5;

const LAST_ERROR_KEY: &str = "backup_last_error";
pub(crate) const SECOND_FOLDER_KEY: &str = "backup_second_folder";
const SECOND_ERROR_KEY: &str = "backup_second_error";
const SECOND_ID_KEY: &str = "backup_second_id";
const PHOTO_ERROR_KEY: &str = "backup_photo_error";
/// The names of the daily backups that were there at the last restore, one a
/// line: they hold the data from before it. Written down then, as the time in a
/// name cannot tell: the clock may have been wrong, or the zone another.
const REPLACED_KEY: &str = "backup_before_restore";

/// The file in the second folder that says whose it is.
const MARKER_FILE: &str = ".openrustsimponpes-backup";
const SECOND_NOT_FOUND: &str =
    "Folder backup kedua tidak ditemukan. Pasang flashdisk-nya, atau simpan ulang foldernya.";
/// How far ahead of the clock a daily backup may be dated and still count: the
/// clock is set back a little now and then, and a name may be a second ahead.
const CLOCK_SLACK: time::Duration = time::Duration::minutes(5);
/// Without a daily backup for longer than this, the admin is warned.
const OVERDUE_AFTER: time::Duration = time::Duration::hours(48);

/// One backup at a time: the scheduler and a button must not write the same
/// files. One program holds a data folder, so a lock inside it is enough.
static BUSY: Mutex<()> = Mutex::const_new(());

/// Keeps every backup waiting while the result is held; `None` if one is being
/// made.
pub(crate) fn hold_off() -> Option<MutexGuard<'static, ()>> {
    BUSY.try_lock().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Made every day.
    Harian,
    /// Made before the database is migrated.
    Migrasi,
    /// Made before a restore.
    Pemulihan,
    /// With all photos, made to be downloaded. Not kept by the program.
    Lengkap,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Harian, Kind::Migrasi, Kind::Pemulihan, Kind::Lengkap];

    /// How it is written in file names and the manifest.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Harian => "harian",
            Kind::Migrasi => "migrasi",
            Kind::Pemulihan => "pemulihan",
            Kind::Lengkap => "lengkap",
        }
    }
}

/// One backup file.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    /// In the pondok's local time.
    pub created: PrimitiveDateTime,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct Status {
    /// When the newest daily backup was made, in local time.
    pub last_ok: Option<PrimitiveDateTime>,
    /// The data comes from a backup.
    pub restored: bool,
    /// Why the latest automatic backup failed.
    pub last_error: Option<String>,
    /// Why the latest copy to the second folder failed.
    pub second_error: Option<String>,
    pub second_folder: Option<String>,
    /// Which photos could not be put in a backup.
    pub photo_error: Option<String>,
    /// Set when there has been no daily backup for too long: the day of the
    /// last one, or of the restore or the installation if there is none since.
    pub overdue_since: Option<Date>,
    /// The daily backups dated well ahead of the clock, newest first: the clock is
    /// behind, or was ahead when they were made.
    pub from_future: Vec<String>,
    /// Part of the above could not be read, and is left empty.
    pub unreadable: bool,
}

/// Why a second folder is not accepted. The messages are shown to the admin.
#[derive(Debug)]
pub enum FolderError {
    NotAbsolute,
    InsideData,
    /// Where the demo removes old backups, and a reset everything.
    InsideDemo,
    Missing,
    NotWritable(io::Error),
    OtherInstallation,
    Internal(anyhow::Error),
}

impl std::fmt::Display for FolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FolderError::NotAbsolute => {
                "Tulis jalur lengkap foldernya, misalnya D:\\backup atau /media/usb/backup."
            }
            FolderError::InsideData => "Folder kedua tidak boleh berada di dalam folder data.",
            FolderError::InsideDemo => "Folder kedua tidak boleh berada di dalam folder demo.",
            FolderError::Missing => "Folder itu tidak ada. Buat dulu, lalu simpan lagi.",
            FolderError::NotWritable(_) => "Folder itu tidak bisa ditulis.",
            FolderError::OtherInstallation => {
                "Folder ini sudah dipakai pemasangan lain. Pilih folder lain."
            }
            FolderError::Internal(_) => "Folder gagal disimpan.",
        })
    }
}

impl std::error::Error for FolderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FolderError::NotWritable(error) => Some(error),
            FolderError::Internal(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

/// Makes a backup and returns its path. The automatic kinds are stored in
/// `backups/` and the old ones removed; all but the one before a restore are
/// copied to the second folder. A full backup is written to the temporary folder
/// for the caller to remove.
pub async fn create(
    pool: &SqlitePool,
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
) -> anyhow::Result<PathBuf> {
    create_locked(pool, data_dir, kind, now, BUSY.lock().await)
        .await
        .map(Made::keep)
}

/// [`create`] of a full backup, which is removed when the result is dropped,
/// also if nobody waits for it any more.
async fn create_full(
    pool: &SqlitePool,
    data_dir: &DataDir,
    now: OffsetDateTime,
) -> anyhow::Result<archive::Scratch> {
    let made = create_locked(pool, data_dir, Kind::Lengkap, now, BUSY.lock().await).await?;
    made.scratch.context("backup lengkap tidak tersedia")
}

/// [`create`] for a database that may be older than this program: it is opened
/// as it is, not migrated.
pub async fn create_without_migrating(
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
) -> anyhow::Result<PathBuf> {
    create_unmigrated_locked(data_dir, kind, now, BUSY.lock().await).await
}

async fn create_unmigrated_locked(
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
    guard: MutexGuard<'static, ()>,
) -> anyhow::Result<PathBuf> {
    let pool = db::open_unmigrated(data_dir).await?;
    let made = create_locked(&pool, data_dir, kind, now, guard).await;
    pool.close().await;
    made.map(Made::keep)
}

/// Makes the daily backup, unless today has one or the program is not set up.
/// With one, only a copy that the second folder missed is made. One of the data
/// from before a restore does not count.
pub async fn run_daily(
    pool: &SqlitePool,
    data_dir: &DataDir,
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    if !setup::is_done(pool).await? {
        return Ok(());
    }
    let local = local_time(now, zone(pool).await);
    let guard = BUSY.lock().await;
    // Without the list it cannot be told what is there: making a backup every
    // hour would fill the disk.
    let mut entries = list_in_background(data_dir).await?;
    let replaced = replaced(pool).await;
    entries.retain(|entry| !replaced.contains(&entry.name));
    match newest_daily(entries, local) {
        Some(entry) if entry.created.date() == local.date() => {
            retry_second(pool, data_dir, entry.name, replaced, local.date(), guard).await
        }
        _ => create_locked(pool, data_dir, Kind::Harian, now, guard)
            .await
            .map(drop),
    }
}

pub async fn status(pool: &SqlitePool) -> anyhow::Result<Status> {
    let data_dir = data_dir_of(pool).await?;
    let zone = zone(pool).await;
    let local = local_time(OffsetDateTime::now_utc(), zone);
    let mut unreadable = false;
    let stored = settings::get(pool, LAST_ERROR_KEY).await;
    let mut last_error = readable(stored, &mut unreadable);
    let mut entries = match list_in_background(&data_dir).await {
        Ok(entries) => entries,
        Err(error) => {
            last_error = Some(format!("{error:#}"));
            Vec::new()
        }
    };
    let ahead = local.saturating_add(time::Duration::DAY);
    let from_future: Vec<String> = entries
        .iter()
        .filter(|entry| entry.kind == Kind::Harian && entry.created > ahead)
        .map(|entry| entry.name.clone())
        .collect();
    let replaced = replaced(pool).await;
    entries.retain(|entry| !replaced.contains(&entry.name));
    let has_daily = entries.iter().any(|entry| entry.kind == Kind::Harian);
    let last_ok = newest_daily(entries, local).map(|entry| entry.created);
    let restored = restore::restored_at(pool).await;
    let restored = readable(restored, &mut unreadable).map(|at| local_time(at, zone));
    let since = match last_ok {
        Some(made) => Some(made),
        // All are dated in the future: the clock is what is wrong, and no day
        // can be told since which there was none.
        None if has_daily => None,
        None if restored.is_some() => restored,
        None => readable(installed_at(pool, zone).await, &mut unreadable),
    };
    let overdue_since = since
        .filter(|since| local - *since > OVERDUE_AFTER)
        .map(PrimitiveDateTime::date);
    let second_error = settings::get(pool, SECOND_ERROR_KEY).await;
    let second_folder = settings::get(pool, SECOND_FOLDER_KEY).await;
    let photo_error = settings::get(pool, PHOTO_ERROR_KEY).await;
    Ok(Status {
        last_ok,
        restored: restored.is_some(),
        last_error,
        second_error: readable(second_error, &mut unreadable),
        second_folder: readable(second_folder, &mut unreadable),
        photo_error: readable(photo_error, &mut unreadable),
        overdue_since,
        from_future,
        unreadable,
    })
}

/// A value of the status. One that cannot be read, as when it is damaged, must
/// not hide the others: it is logged and marked.
fn readable<T>(read: anyhow::Result<Option<T>>, unreadable: &mut bool) -> Option<T> {
    read.unwrap_or_else(|error| {
        say_error!("failed to read the backup status: {error:?}");
        *unreadable = true;
        None
    })
}

/// When the setup wizard was completed, in local time.
async fn installed_at(pool: &SqlitePool, zone: Zone) -> anyhow::Result<Option<PrimitiveDateTime>> {
    let stored: Option<String> =
        sqlx::query_scalar("SELECT created_at FROM pondok_profile WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(stored
        .and_then(|stored| OffsetDateTime::parse(&stored, &Rfc3339).ok())
        .map(|at| local_time(at, zone)))
}

async fn list_in_background(data_dir: &DataDir) -> anyhow::Result<Vec<Entry>> {
    let data_dir = data_dir.clone();
    tokio::task::spawn_blocking(move || list(&data_dir)).await?
}

/// The newest daily backup of a list that is sorted so. One dated in the future
/// was made while the clock was wrong and says nothing about today.
fn newest_daily(entries: Vec<Entry>, now: PrimitiveDateTime) -> Option<Entry> {
    let latest = now.saturating_add(CLOCK_SLACK);
    entries
        .into_iter()
        .find(|entry| entry.kind == Kind::Harian && entry.created <= latest)
}

/// The names in [`REPLACED_KEY`]. If they cannot be read, every backup counts:
/// one that is made anew every hour would fill the disk.
async fn replaced(pool: &SqlitePool) -> HashSet<String> {
    let names = settings::get(pool, REPLACED_KEY)
        .await
        .unwrap_or_else(|error| {
            say_error!("failed to read which backups are from before the restore: {error:?}");
            None
        });
    let names = names.unwrap_or_default();
    names.lines().map(str::to_owned).collect()
}

fn local_time(now: OffsetDateTime, zone: Zone) -> PrimitiveDateTime {
    let local = now.to_offset(zone.offset());
    PrimitiveDateTime::new(local.date(), local.time())
}

/// The second folder, and the id that its marker must hold.
pub struct Second {
    folder: PathBuf,
    id: Option<String>,
}

impl Second {
    /// As it is set. There may be another folder now, or none.
    pub fn path(&self) -> &Path {
        &self.folder
    }

    /// The real place of the folder, once its marker has shown that it is ours.
    pub fn verified(&self) -> anyhow::Result<PathBuf> {
        let real = self.folder.canonicalize().context(SECOND_NOT_FOUND)?;
        anyhow::ensure!(
            self.is_marked(&real),
            "Folder itu tidak bertanda sebagai folder backup pondok ini. Simpan ulang foldernya \
             di halaman Backup."
        );
        Ok(real)
    }

    /// The marker tells our folder from another one and from the empty folder
    /// that is left where a drive was.
    fn is_marked(&self, folder: &Path) -> bool {
        fs::read(folder.join(MARKER_FILE))
            .ok()
            .zip(self.id.as_ref())
            .is_some_and(|(held, id)| held.trim_ascii() == id.as_bytes())
    }
}

/// `None` if no second folder is set, which a database too old to have settings
/// cannot have. Any other failure to read it is an error.
pub(crate) async fn second_folder(pool: &SqlitePool) -> anyhow::Result<Option<Second>> {
    let has_settings: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'app_settings')",
    )
    .fetch_one(pool)
    .await?;
    if !has_settings {
        return Ok(None);
    }
    let Some(folder) = settings::get(pool, SECOND_FOLDER_KEY).await? else {
        return Ok(None);
    };
    Ok(Some(Second {
        folder: folder.into(),
        id: settings::get(pool, SECOND_ID_KEY).await?,
    }))
}

/// The second folder as set in the database of the data folder, if there is one.
/// For a program that is not the server: the database is only read, whatever its
/// version.
pub async fn configured_second_folder(data_dir: &DataDir) -> anyhow::Result<Option<Second>> {
    if !data_dir.db_path.exists() {
        return Ok(None);
    }
    let pool = db::open_read_only(data_dir).await?;
    let second = second_folder(&pool).await;
    pool.close().await;
    second
}

fn unreadable_setting(error: anyhow::Error) -> String {
    format!("Pengaturan folder backup kedua tidak bisa dibaca: {error:#}")
}

/// Brings the second folder up to date with today's backup, if it is not.
async fn retry_second(
    pool: &SqlitePool,
    data_dir: &DataDir,
    name: String,
    replaced: HashSet<String>,
    today: Date,
    guard: MutexGuard<'static, ()>,
) -> anyhow::Result<()> {
    let second = match second_folder(pool).await {
        Ok(Some(second)) => second,
        Ok(None) => return Ok(()),
        Err(error) => {
            record(pool, SECOND_ERROR_KEY, Some(&unreadable_setting(error))).await;
            return Ok(());
        }
    };
    let failed = settings::get(pool, SECOND_ERROR_KEY).await?.is_some();
    let data_dir = data_dir.clone();
    let (copied, _guard) = tokio::task::spawn_blocking(move || {
        let copied = (failed || !second.folder.join(&name).is_file()).then(|| {
            let backup = data_dir.backups.join(&name);
            copy_to_second(
                &data_dir.uploads,
                &backup,
                &second,
                Kind::Harian,
                &name,
                &replaced,
                today,
            )
        });
        (copied, guard)
    })
    .await?;
    if let Some(error) = copied {
        record(pool, SECOND_ERROR_KEY, error.as_deref()).await;
    }
    Ok(())
}

/// The backups in `backups/`, newest first.
pub fn list(data_dir: &DataDir) -> anyhow::Result<Vec<Entry>> {
    list_folder(&data_dir.backups)
}

/// Sets the folder that gets a copy of every automatic backup; blank for none.
pub async fn set_second_folder(
    pool: &SqlitePool,
    actor: i64,
    folder: &str,
) -> Result<(), FolderError> {
    let folder = folder.trim().to_owned();
    if !folder.is_empty() {
        let data_dir = data_dir_of(pool).await.map_err(FolderError::Internal)?;
        let path = PathBuf::from(&folder);
        let id = installation_id(pool).await.map_err(FolderError::Internal)?;
        tokio::task::spawn_blocking(move || claim_folder(&path, &data_dir.root, &id))
            .await
            .map_err(|error| FolderError::Internal(error.into()))??;
    }
    let save = async {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        if folder.is_empty() {
            delete(&mut tx, SECOND_FOLDER_KEY).await?;
        } else {
            settings::set_in(&mut tx, SECOND_FOLDER_KEY, &folder).await?;
        }
        // It was about the folder before.
        delete(&mut tx, SECOND_ERROR_KEY).await?;
        let detail = json!({ "folder_kedua": folder });
        audit::log(&mut *tx, Some(actor), "update", "backup", None, detail).await?;
        tx.commit().await?;
        anyhow::Ok(())
    };
    save.await.map_err(FolderError::Internal)
}

/// The random id of this installation, made once. It goes where the database
/// goes, so a pondok restored onto a new PC keeps its second folder.
async fn installation_id(pool: &SqlitePool) -> anyhow::Result<String> {
    sqlx::query("INSERT OR IGNORE INTO app_settings(key, value) VALUES (?, ?)")
        .bind(SECOND_ID_KEY)
        .bind(format!("{:032x}", rand::random::<u128>()))
        .execute(pool)
        .await?;
    settings::get(pool, SECOND_ID_KEY)
        .await?
        .context("id pemasangan tidak tersimpan")
}

/// Checks a second folder and marks it as ours.
fn claim_folder(folder: &Path, data_root: &Path, id: &str) -> Result<(), FolderError> {
    if !folder.is_absolute() {
        return Err(FolderError::NotAbsolute);
    }
    if !folder.is_dir() {
        return Err(FolderError::Missing);
    }
    // Compared without links and `..`, which could hide where it is.
    let real = folder.canonicalize().map_err(FolderError::NotWritable)?;
    let root = data_root
        .canonicalize()
        .map_err(|error| FolderError::Internal(error.into()))?;
    if real.starts_with(root) {
        return Err(FolderError::InsideData);
    }
    if demo::holds(&real) {
        return Err(FolderError::InsideDemo);
    }
    let probe = real.join(format!("{PREFIX}tulis-{:032x}", rand::random::<u128>()));
    let written = fs::write(&probe, b"ok");
    let removed = fs::remove_file(&probe);
    written.and(removed).map_err(FolderError::NotWritable)?;

    let marker = real.join(MARKER_FILE);
    match fs::read(&marker) {
        Ok(held) if held.trim_ascii() == id.as_bytes() => return Ok(()),
        Ok(_) => {
            if !list_folder(&real)
                .map_err(FolderError::Internal)?
                .is_empty()
            {
                return Err(FolderError::OtherInstallation);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(FolderError::NotWritable(error)),
    }
    let temporary = archive::Scratch(real.join(archive::temporary_name(archive::MARKER)));
    write_marker(&temporary.0, &marker, id).map_err(FolderError::NotWritable)
}

fn write_marker(temporary: &Path, marker: &Path, id: &str) -> io::Result<()> {
    let mut file = fs::File::create(temporary)?;
    io::Write::write_all(&mut file, id.as_bytes())?;
    file.sync_all()?;
    archive::publish(temporary, marker, archive::sync_folder).map_err(io::Error::other)
}

async fn delete(conn: &mut sqlx::SqliteConnection, key: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM app_settings WHERE key = ?")
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

/// The data folder, known from where the database of the pool is.
async fn data_dir_of(pool: &SqlitePool) -> anyhow::Result<DataDir> {
    let file: String =
        sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main'")
            .fetch_one(pool)
            .await?;
    let root = Path::new(&file)
        .parent()
        .context("folder data tidak diketahui")?;
    Ok(DataDir::new(root.to_path_buf()))
}

/// The pondok's time zone; WIB also for a database too old to have settings.
async fn zone(pool: &SqlitePool) -> Zone {
    settings::zone(pool).await.unwrap_or(Zone::Wib)
}

/// [`create`] while holding the lock. The lock goes along with the file work, so
/// that it is held until that ends even if nobody waits for the result.
async fn create_locked(
    pool: &SqlitePool,
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
    guard: MutexGuard<'static, ()>,
) -> anyhow::Result<Made> {
    let made = make(pool, data_dir, kind, now, guard).await;
    // A failed download is told to whoever asked for it, and a good one says
    // nothing about the backups that are kept.
    if kind == Kind::Lengkap {
        let made = made?;
        // Its lacking photos are worth knowing; only a mirror run clears it.
        if let Some(error) = &made.photo_error {
            record(pool, PHOTO_ERROR_KEY, Some(error)).await;
        }
        return Ok(made);
    }
    match made {
        Ok(made) => {
            record(pool, LAST_ERROR_KEY, None).await;
            // This one did not go there, so nothing new is known of it.
            if kind != Kind::Pemulihan {
                record(pool, SECOND_ERROR_KEY, made.second_error.as_deref()).await;
            }
            record(pool, PHOTO_ERROR_KEY, made.photo_error.as_deref()).await;
            Ok(made)
        }
        Err(error) => {
            record(pool, LAST_ERROR_KEY, Some(&format!("{error:#}"))).await;
            Err(error)
        }
    }
}

/// Stores or clears an error. A database that cannot take it, as when the disk
/// is full, must not turn the result of the backup into another one.
async fn record(pool: &SqlitePool, key: &str, error: Option<&str>) {
    let write = async {
        let mut conn = pool.acquire().await?;
        match error {
            Some(error) => settings::set_in(&mut conn, key, error).await,
            None => delete(&mut conn, key).await,
        }
    };
    if let Err(problem) = write.await {
        say_error!("failed to record the backup status: {problem:?}");
    }
}

struct Made {
    path: PathBuf,
    /// Removes a full backup that is not kept. Made along with the file, so
    /// that it is removed even if the result is never taken.
    scratch: Option<archive::Scratch>,
    second_error: Option<String>,
    photo_error: Option<String>,
}

impl Made {
    /// The path of a file that stays; the caller removes it if need be.
    fn keep(mut self) -> PathBuf {
        if let Some(mut scratch) = self.scratch.take() {
            // Removing no path does nothing.
            scratch.0 = PathBuf::new();
        }
        self.path
    }
}

async fn make(
    pool: &SqlitePool,
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
    guard: MutexGuard<'static, ()>,
) -> anyhow::Result<Made> {
    let local = local_time(now, zone(pool).await);
    let (second, unreadable) = match kind {
        // The one before a restore is made before the program starts, and a drive
        // that hangs must not keep it from starting.
        Kind::Lengkap | Kind::Pemulihan => (None, None),
        _ => match second_folder(pool).await {
            Ok(second) => (second, None),
            Err(error) => (None, Some(unreadable_setting(error))),
        },
    };
    let replaced = match kind {
        Kind::Harian => replaced(pool).await,
        _ => HashSet::new(),
    };
    let tmp = data_dir.tmp.clone();
    tokio::task::spawn_blocking(move || {
        fs::create_dir_all(&tmp).with_context(|| format!("gagal membuat folder {}", tmp.display()))
    })
    .await??;
    let name = format!("backup-{:032x}.db", rand::random::<u128>());
    let database = archive::Scratch(data_dir.tmp.join(name));
    let migration = archive::snapshot(pool, &database.0).await?;
    let manifest = serde_json::to_vec(&json!({
        "app": "openrustsimponpes",
        "app_version": env!("CARGO_PKG_VERSION"),
        "created_at": db::timestamp(now)?,
        "migration": migration,
        "kind": kind.as_str(),
    }))?;
    let data_dir = data_dir.clone();
    let (made, _guard) = tokio::task::spawn_blocking(move || {
        let made = store(
            &data_dir,
            kind,
            local,
            &database.0,
            &manifest,
            second.as_ref(),
            &replaced,
        );
        (made, guard)
    })
    .await?;
    made.map(|mut made| {
        made.second_error = unreadable.or(made.second_error);
        made
    })
}

/// The file work of a backup whose database copy is made.
fn store(
    data_dir: &DataDir,
    kind: Kind,
    local: PrimitiveDateTime,
    database: &Path,
    manifest: &[u8],
    second: Option<&Second>,
    replaced: &HashSet<String>,
) -> anyhow::Result<Made> {
    let full = kind == Kind::Lengkap;
    let folder = if full {
        &data_dir.tmp
    } else {
        &data_dir.backups
    };
    fs::create_dir_all(folder)
        .with_context(|| format!("gagal membuat folder {}", folder.display()))?;
    archive::remove_leftovers(folder);
    let mut problems = archive::PhotoProblems::default();
    // Before the backup is listed, so that a listed one has its photos.
    if !full {
        archive::mirror(&data_dir.uploads, folder, &mut problems);
    }

    // Two in the same second must not have the same name.
    let mut created = local;
    let mut name = file_name(kind, created);
    while folder.join(&name).exists() {
        created += time::Duration::SECOND;
        name = file_name(kind, created);
    }
    let path = folder.join(&name);
    let temporary = archive::Scratch(folder.join(archive::temporary_name(kind.as_str())));
    let uploads = full.then_some(data_dir.uploads.as_path());
    archive::write_zip(&temporary.0, database, manifest, uploads, &mut problems)
        .and_then(|()| archive::publish(&temporary.0, &path, archive::sync_folder))
        .with_context(|| format!("gagal menulis file backup di {}", folder.display()))?;
    let photo_error = problems.message();
    if full {
        return Ok(Made {
            scratch: Some(archive::Scratch(path.clone())),
            path,
            second_error: None,
            photo_error,
        });
    }
    // In case `backups` was only just made.
    if let Err(error) = archive::sync_folder(&data_dir.root) {
        say_error!("{error:#}");
    }
    prune(folder, kind, &name, replaced, local.date());

    let second_error = second.and_then(|second| {
        copy_to_second(
            &data_dir.uploads,
            &path,
            second,
            kind,
            &name,
            replaced,
            local.date(),
        )
    });
    Ok(Made {
        path,
        scratch: None,
        second_error,
        photo_error,
    })
}

/// Copies a backup and the photos to the second folder. Returns what went
/// wrong: the zip is copied even if photos could not be.
fn copy_to_second(
    uploads: &Path,
    backup: &Path,
    second: &Second,
    kind: Kind,
    name: &str,
    replaced: &HashSet<String>,
    today: Date,
) -> Option<String> {
    let folder = &second.folder;
    // Without the marker nothing is written.
    if !second.is_marked(folder) {
        say_error!("{SECOND_NOT_FOUND}");
        return Some(SECOND_NOT_FOUND.to_owned());
    }
    archive::remove_leftovers(folder);
    let mut problems = archive::PhotoProblems::default();
    archive::mirror(uploads, folder, &mut problems);

    let copy = || {
        let target = folder.join(name);
        let size = fs::metadata(backup)?.len();
        if !fs::metadata(&target).is_ok_and(|metadata| metadata.len() == size) {
            let temporary = archive::Scratch(folder.join(archive::temporary_name(kind.as_str())));
            archive::write_synced(backup, &temporary.0)?;
            archive::publish(&temporary.0, &target, archive::sync_folder)?;
        }
        anyhow::Ok(())
    };
    let error = match copy() {
        Ok(()) => {
            prune(folder, kind, name, replaced, today);
            problems.message()
        }
        Err(error) => Some(format!(
            "gagal menyalin backup ke {}: {error:#}",
            folder.display()
        )),
    };
    if let Some(error) = &error {
        say_error!("failed to copy the backup to the second folder: {error}");
    }
    error
}

/// Removes the old backups of one kind, now that `made` is safely stored. Daily
/// backups are kept by day: all of today's, the last of each earlier day, for 30
/// days with a backup. One of the data from before a restore, named in
/// `replaced`, is the last of its day only if there is no other. Of the other
/// kinds the 5 newest stay.
fn prune(folder: &Path, kind: Kind, made: &str, replaced: &HashSet<String>, today: Date) {
    let entries = match list_folder(folder) {
        Ok(entries) => entries,
        Err(error) => {
            say_error!("failed to remove old backups: {error:?}");
            return;
        }
    };
    let of_now = |entry: &&Entry| entry.kind == kind && !replaced.contains(&entry.name);
    let renewed: HashSet<Date> = entries
        .iter()
        .filter(of_now)
        .map(|entry| entry.created.date())
        .collect();
    let old = entries
        .into_iter()
        .filter(|entry| entry.kind == kind && entry.name != made);
    // `made` is one of those kept.
    let mut kept = 1;
    let mut last_day = today;
    for entry in old {
        let keep = if kind == Kind::Harian {
            let day = entry.created.date();
            if day == today {
                true
            } else if replaced.contains(&entry.name) && renewed.contains(&day) {
                false
            } else if day != last_day && kept < KEEP_DAYS {
                last_day = day;
                kept += 1;
                true
            } else {
                false
            }
        } else {
            kept += 1;
            kept <= KEEP_OTHERS
        };
        if !keep && let Err(error) = fs::remove_file(folder.join(&entry.name)) {
            say_error!("failed to remove the old backup {}: {error}", entry.name);
        }
    }
}

/// The backups in a folder, newest first. Other files are not listed.
fn list_folder(folder: &Path) -> anyhow::Result<Vec<Entry>> {
    let read = match fs::read_dir(folder) {
        Ok(read) => read,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("gagal membaca {}", folder.display()));
        }
    };
    let mut entries = Vec::new();
    for item in read {
        let item = item?;
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        let Some((created, kind)) = parse_name(&name) else {
            continue;
        };
        let metadata = match item.metadata() {
            Ok(metadata) => metadata,
            // Removed while the folder was read.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.is_file() {
            entries.push(Entry {
                name,
                kind,
                created,
                bytes: metadata.len(),
            });
        }
    }
    entries.sort_by(|a, b| (b.created, &b.name).cmp(&(a.created, &a.name)));
    Ok(entries)
}

/// `YYYYMMDD-HHMMSS`.
fn stamp(at: PrimitiveDateTime) -> String {
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

/// `openrustsimponpes-YYYYMMDD-HHMMSS-<kind>.zip`.
fn file_name(kind: Kind, at: PrimitiveDateTime) -> String {
    format!("{PREFIX}{}-{}.zip", stamp(at), kind.as_str())
}

/// The time and kind in a name written exactly as [`file_name`] writes it.
fn parse_name(name: &str) -> Option<(PrimitiveDateTime, Kind)> {
    let rest = name.strip_prefix(PREFIX)?.strip_suffix(".zip")?;
    let (date, rest) = rest.split_once('-')?;
    let (time, kind) = rest.split_once('-')?;
    let digits = |text: &str, len| text.len() == len && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(date, 8) || !digits(time, 6) {
        return None;
    }
    let two = |text: &str, at: usize| text[at..at + 2].parse::<u8>().ok();
    let month = Month::try_from(two(date, 4)?).ok()?;
    let date = Date::from_calendar_date(date[..4].parse().ok()?, month, two(date, 6)?).ok()?;
    let time = Time::from_hms(two(time, 0)?, two(time, 2)?, two(time, 4)?).ok()?;
    let kind = Kind::ALL.into_iter().find(|known| known.as_str() == kind)?;
    Some((PrimitiveDateTime::new(date, time), kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_while_zipping_leaves_the_old_backups_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::new(tmp.path().join("data"));
        data_dir.ensure().unwrap();
        let day = |day: i64| {
            let at = time::macros::datetime!(2026-03-01 10:00);
            at + time::Duration::days(day)
        };
        let old: Vec<String> = (0..30).map(|i| file_name(Kind::Harian, day(i))).collect();
        for name in &old {
            fs::write(data_dir.backups.join(name), "lama").unwrap();
        }
        // The zip is begun, then its database cannot be read.
        let missing = data_dir.tmp.join("tidak-ada.db");

        let made = store(
            &data_dir,
            Kind::Harian,
            day(30),
            &missing,
            b"{}",
            None,
            &HashSet::new(),
        );

        let error = made.err().expect("fails");
        assert!(format!("{error:#}").contains("tidak-ada.db"), "{error:#}");
        let mut listed: Vec<String> = list(&data_dir)
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        listed.sort();
        assert_eq!(listed, old);
        let files = fs::read_dir(&data_dir.backups).unwrap().count();
        assert_eq!(files, 31, "the 30 backups and uploads/");
    }

    /// So that a stop while the zip is written, after which nobody takes the
    /// result, leaves no file.
    #[tokio::test]
    async fn a_full_backup_that_nobody_takes_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::new(tmp.path().join("data"));
        data_dir.ensure().unwrap();
        let database = data_dir.root.join("salinan.db");
        fs::write(&database, "isi").unwrap();
        let at = time::macros::datetime!(2026-03-01 10:00);

        let made = store(
            &data_dir,
            Kind::Lengkap,
            at,
            &database,
            b"{}",
            None,
            &HashSet::new(),
        )
        .unwrap();
        drop(made);

        assert_eq!(fs::read_dir(&data_dir.tmp).unwrap().count(), 0);
    }
}
