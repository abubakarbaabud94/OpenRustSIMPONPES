//! Backups of the data folder. A backup is a zip with a consistent copy of the
//! database. Photos never change once saved, so the automatic backups do not
//! put them in the zip but copy each one once to `backups/uploads`; only the
//! full backup, made to be downloaded, holds them all.

mod archive;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::json;
use sqlx::SqlitePool;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};
use tokio::sync::{Mutex, MutexGuard};

use crate::config::DataDir;
use crate::finance::clock::Zone;
use crate::finance::settings;
use crate::{audit, db, setup};

const PREFIX: &str = "openrustsimponpes-";
const KEEP_DAYS: usize = 30;
const KEEP_OTHERS: usize = 5;

const LAST_ERROR_KEY: &str = "backup_last_error";
const SECOND_FOLDER_KEY: &str = "backup_second_folder";
const SECOND_ERROR_KEY: &str = "backup_second_error";

/// One backup at a time: the scheduler and a button must not write the same
/// files. One program holds a data folder, so a lock inside it is enough.
static BUSY: Mutex<()> = Mutex::const_new(());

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
    /// Why the latest automatic backup failed.
    pub last_error: Option<String>,
    /// Why the latest copy to the second folder failed.
    pub second_error: Option<String>,
    pub second_folder: Option<String>,
}

/// Why a second folder is not accepted. The messages are shown to the admin.
#[derive(Debug)]
pub enum FolderError {
    NotAbsolute,
    InsideData,
    Missing,
    NotWritable(io::Error),
    Internal(anyhow::Error),
}

impl std::fmt::Display for FolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FolderError::NotAbsolute => {
                "Tulis jalur lengkap foldernya, misalnya D:\\backup atau /media/usb/backup."
            }
            FolderError::InsideData => "Folder kedua tidak boleh berada di dalam folder data.",
            FolderError::Missing => "Folder itu tidak ada. Buat dulu, lalu simpan lagi.",
            FolderError::NotWritable(_) => "Folder itu tidak bisa ditulis.",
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
/// `backups/`, copied to the second folder and the old ones removed; a full
/// backup is written to the temporary folder for the caller to remove.
pub async fn create(
    pool: &SqlitePool,
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
) -> anyhow::Result<PathBuf> {
    create_locked(pool, data_dir, kind, now, BUSY.lock().await).await
}

/// [`create`] for a database that may be older than this program: it is opened
/// as it is, not migrated.
pub async fn create_without_migrating(
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
) -> anyhow::Result<PathBuf> {
    let pool = db::open_unmigrated(data_dir).await?;
    let made = create(&pool, data_dir, kind, now).await;
    pool.close().await;
    made
}

/// Makes the daily backup, unless today has one or the program is not set up.
pub async fn run_daily(
    pool: &SqlitePool,
    data_dir: &DataDir,
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    if !setup::is_done(pool).await? {
        return Ok(());
    }
    let today = now.to_offset(zone(pool).await.offset()).date();
    let guard = BUSY.lock().await;
    // If the folder cannot be read, making the backup says why.
    let done = list(data_dir).is_ok_and(|entries| {
        entries
            .iter()
            .any(|entry| entry.kind == Kind::Harian && entry.created.date() == today)
    });
    if !done {
        create_locked(pool, data_dir, Kind::Harian, now, guard).await?;
    }
    Ok(())
}

pub async fn status(pool: &SqlitePool) -> anyhow::Result<Status> {
    let data_dir = data_dir_of(pool).await?;
    let last_ok = list(&data_dir).ok().and_then(|entries| {
        let daily = entries.into_iter().find(|entry| entry.kind == Kind::Harian);
        daily.map(|entry| entry.created)
    });
    Ok(Status {
        last_ok,
        last_error: settings::get(pool, LAST_ERROR_KEY).await?,
        second_error: settings::get(pool, SECOND_ERROR_KEY).await?,
        second_folder: settings::get(pool, SECOND_FOLDER_KEY).await?,
    })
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
        tokio::task::spawn_blocking(move || check_folder(&path, &data_dir.root))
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

fn check_folder(folder: &Path, data_root: &Path) -> Result<(), FolderError> {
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
    let probe = real.join(format!("{PREFIX}tulis-{:032x}", rand::random::<u128>()));
    let written = fs::write(&probe, b"ok");
    let removed = fs::remove_file(&probe);
    written.and(removed).map_err(FolderError::NotWritable)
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
) -> anyhow::Result<PathBuf> {
    let made = make(pool, data_dir, kind, now, guard).await;
    // A failed download is told to whoever asked for it, and a good one says
    // nothing about the backups that are kept.
    if kind == Kind::Lengkap {
        return made.map(|made| made.path);
    }
    match made {
        Ok(made) => {
            record(pool, LAST_ERROR_KEY, None).await;
            record(pool, SECOND_ERROR_KEY, made.second_error.as_deref()).await;
            Ok(made.path)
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
        eprintln!("failed to record the backup status: {problem:?}");
    }
}

struct Made {
    path: PathBuf,
    second_error: Option<String>,
}

async fn make(
    pool: &SqlitePool,
    data_dir: &DataDir,
    kind: Kind,
    now: OffsetDateTime,
    guard: MutexGuard<'static, ()>,
) -> anyhow::Result<Made> {
    let local = now.to_offset(zone(pool).await.offset());
    let second = match kind {
        Kind::Lengkap => None,
        _ => settings::get(pool, SECOND_FOLDER_KEY)
            .await
            .ok()
            .flatten()
            .map(PathBuf::from),
    };
    fs::create_dir_all(&data_dir.tmp)
        .with_context(|| format!("gagal membuat folder {}", data_dir.tmp.display()))?;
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
    let local = PrimitiveDateTime::new(local.date(), local.time());
    let (made, _guard) = tokio::task::spawn_blocking(move || {
        let made = store(
            &data_dir,
            kind,
            local,
            &database.0,
            &manifest,
            second.as_deref(),
        );
        (made, guard)
    })
    .await?;
    made
}

/// The file work of a backup whose database copy is made.
fn store(
    data_dir: &DataDir,
    kind: Kind,
    local: PrimitiveDateTime,
    database: &Path,
    manifest: &[u8],
    second: Option<&Path>,
) -> anyhow::Result<Made> {
    let full = kind == Kind::Lengkap;
    let folder = if full {
        &data_dir.tmp
    } else {
        &data_dir.backups
    };
    fs::create_dir_all(folder)
        .with_context(|| format!("gagal membuat folder {}", folder.display()))?;
    // Before the backup is listed, so that a listed one has its photos.
    if !full {
        archive::mirror(&data_dir.uploads, folder)?;
    }

    // Two in the same second must not have the same name.
    let mut created = local;
    let mut name = file_name(kind, created);
    while folder.join(&name).exists() {
        created += time::Duration::SECOND;
        name = file_name(kind, created);
    }
    let path = folder.join(&name);
    let temporary = archive::Scratch(folder.join(temporary_name(kind)));
    let uploads = full.then_some(data_dir.uploads.as_path());
    archive::write_zip(&temporary.0, database, manifest, uploads)
        .and_then(|()| Ok(fs::rename(&temporary.0, &path)?))
        .with_context(|| format!("gagal menulis file backup di {}", folder.display()))?;
    archive::sync_folder(folder)?;
    if full {
        return Ok(Made {
            path,
            second_error: None,
        });
    }
    // In case `backups` was only just made.
    archive::sync_folder(&data_dir.root)?;
    prune(folder, kind, &name, local.date());

    let second_error = second.and_then(|second| {
        copy_to_second(&data_dir.uploads, &path, second, kind, &name, local.date())
            .err()
            .map(|error| format!("{error:#}"))
    });
    if let Some(error) = &second_error {
        eprintln!("failed to copy the backup to the second folder: {error}");
    }
    Ok(Made { path, second_error })
}

fn copy_to_second(
    uploads: &Path,
    backup: &Path,
    second: &Path,
    kind: Kind,
    name: &str,
    today: Date,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        second.is_dir(),
        "Folder backup kedua tidak ditemukan: {}",
        second.display()
    );
    archive::mirror(uploads, second)?;
    let temporary = archive::Scratch(second.join(temporary_name(kind)));
    archive::copy_file(backup, &second.join(name), &temporary)
        .with_context(|| format!("gagal menyalin backup ke {}", second.display()))?;
    archive::sync_folder(second)?;
    prune(second, kind, name, today);
    Ok(())
}

/// Removes the old backups of one kind, now that `made` is safely stored. Daily
/// backups are kept by day: all of today's, the last of each earlier day, for 30
/// days with a backup. Of the other kinds the 5 newest stay.
fn prune(folder: &Path, kind: Kind, made: &str, today: Date) {
    let entries = match list_folder(folder) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("failed to remove old backups: {error:?}");
            return;
        }
    };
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
            eprintln!("failed to remove the old backup {}: {error}", entry.name);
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
        let metadata = item.metadata()?;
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

/// `openrustsimponpes-YYYYMMDD-HHMMSS-<kind>.zip`.
fn file_name(kind: Kind, at: PrimitiveDateTime) -> String {
    format!(
        "{PREFIX}{:04}{:02}{:02}-{:02}{:02}{:02}-{}.zip",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second(),
        kind.as_str()
    )
}

/// The same for every backup of a kind, so that what a power cut leaves behind
/// is overwritten by the next one.
fn temporary_name(kind: Kind) -> String {
    format!("{PREFIX}{}.tmp", kind.as_str())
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
    let kind = [Kind::Harian, Kind::Migrasi, Kind::Pemulihan, Kind::Lengkap]
        .into_iter()
        .find(|known| known.as_str() == kind)?;
    Some((PrimitiveDateTime::new(date, time), kind))
}
