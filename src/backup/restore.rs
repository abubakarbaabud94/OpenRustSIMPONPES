//! Putting a backup back. It goes in three parts, so that the data in use is
//! never touched by a file that turns out to be bad:
//!
//! 1. [`stage`] unpacks the backup into `data/restore`, checks its database and
//!    makes it ready. The current data stays as it is.
//! 2. [`confirm`] writes the marker `data/restore/siap`, after which the server
//!    is restarted.
//! 3. [`apply_pending`] runs before the database is opened. With the marker it
//!    backs up the current database and puts the staged one in its place;
//!    without it, it only throws away what was staged.
//!
//! The power may fail at any moment of the third part. The marker is still
//! there then, so the next start does all steps again; `apply.rs` says of each
//! why that is harmless.

mod apply;
mod stage;

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, SqlitePool};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Mutex;

use super::{archive, local_time};
use crate::config::DataDir;
use crate::finance::clock::Zone;
use crate::finance::settings;
use crate::{audit, db};

pub(crate) use apply::apply_after;
pub use apply::{Applied, Moment, apply_pending, apply_with};
pub use stage::stage;
pub(super) use stage::stage_named;
use stage::{close_staged, open_staged, seal};

// The files in `data/restore`.
const DATABASE: &str = "data.db";
const PHOTOS: &str = "uploads";
/// What was staged, see [`Staged`]. Written last, so it means "complete".
const RECORD: &str = "ringkasan.json";
/// The admin has confirmed. Only its being there counts.
const MARKER: &str = "siap";
/// The marker, renamed: the restore is being cancelled and must not be done.
const CANCELLED: &str = "batal";
/// Names the backup made of the current database for this restore.
const KEPT: &str = "cadangan";

/// In the data folder: what the admin must know of the latest restore. A file,
/// as a restore that failed may leave no database to write it in.
const NOTICE: &str = "pemulihan.txt";
/// SQLite's own files next to a database. A new database must never lie next
/// to those of an old one: SQLite would write their content into it.
const SIDES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// When the restore was confirmed. Stays when the notice of it is dismissed.
const RESTORED_AT_KEY: &str = "backup_restored_at";
/// When the restored backup was made.
const RESTORED_FROM_KEY: &str = "backup_restored_from";

/// One at a time works in `data/restore`.
static WORK: LazyLock<Arc<Mutex<()>>> = LazyLock::new(Arc::default);

/// What is in a staged backup.
#[derive(Debug, Clone)]
pub struct Summary {
    pub created: OffsetDateTime,
    pub app_version: String,
    pub pondok: String,
    pub santri: i64,
    /// Payments and setoran that were not cancelled.
    pub payments: i64,
    pub setoran: i64,
    /// In the backup file itself.
    pub photos: usize,
}

/// Why a backup is not accepted. The messages are shown to the admin.
#[derive(Debug)]
pub enum RestoreError {
    NotAZip,
    DamagedZip,
    /// Lacks this file, so it is no backup.
    Lacks(&'static str),
    /// Holds something that is in no backup.
    Strange(String),
    TooLarge,
    /// For the demo, which takes less.
    TooLargeForDemo,
    DamagedDatabase,
    /// Triggers or views, which this program does not use.
    ForeignSchema,
    /// Not a database of this program, or one that was never set up.
    NotOurs,
    Newer,
    OtherMigrations,
    /// Says that it was made at an impossible time.
    BadDate,
    /// Made in the demo, and this is the real program.
    FromDemo,
    /// The other way round.
    NotFromDemo,
    DiskFull,
    /// Another restore is confirmed and only waits for the restart.
    Confirmed,
    /// Nothing is staged, or something else than what the admin looked at.
    Gone,
    Stopping,
    /// Confirming failed, but the marker may still be there.
    StillConfirmed(anyhow::Error),
    Internal(anyhow::Error),
}

/// Told by [`confirm`], see [`RestoreError::StillConfirmed`].
#[derive(Debug)]
struct MarkerStays;

impl std::fmt::Display for MarkerStays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("penanda pemulihan tidak bisa disimpan dan tidak bisa dihapus")
    }
}

impl std::error::Error for MarkerStays {}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RestoreError::NotAZip => {
                "Ini bukan file backup. Pilih file openrustsimponpes-….zip dari halaman Backup."
            }
            RestoreError::DamagedZip => {
                "File zip ini rusak atau tidak lengkap. Salin atau unduh ulang, atau pakai \
                 backup lain."
            }
            RestoreError::Lacks(name) => {
                return write!(
                    f,
                    "Tidak ada {name} di dalam zip ini, jadi ini bukan backup \
                     OpenRustSIMPONPES. Pilih file lain."
                );
            }
            RestoreError::Strange(name) => {
                return write!(
                    f,
                    "Zip ini berisi file yang tidak dikenal: {name}. Pakai file backup asli, \
                     jangan yang sudah dibungkus ulang."
                );
            }
            RestoreError::TooLarge => {
                "Isi backup ini terlalu besar (lebih dari 40 GB). Pakai backup lain."
            }
            RestoreError::TooLargeForDemo => {
                "Isi backup ini terlalu besar untuk mode demo (lebih dari 100 MB). Pakai backup \
                 lain."
            }
            RestoreError::DamagedDatabase => {
                "Database di dalam backup ini rusak. Pakai backup lain, misalnya dari hari \
                 sebelumnya."
            }
            RestoreError::ForeignSchema => {
                "Database di dalam backup ini sudah diubah program lain (ada trigger atau \
                 view). Pakai backup lain."
            }
            RestoreError::NotOurs => {
                "Database di dalam zip ini bukan data pondok dari OpenRustSIMPONPES. Pilih \
                 file lain."
            }
            RestoreError::Newer => {
                "Backup ini dibuat oleh versi program yang lebih baru. Perbarui program di PC \
                 ini dulu, lalu pulihkan lagi."
            }
            RestoreError::OtherMigrations => {
                "Susunan database di dalam backup ini berbeda dari program ini. Pakai program \
                 yang membuat backup itu, atau pakai backup lain."
            }
            RestoreError::DiskFull => {
                "Tempat di disk tidak cukup. Hapus file yang tidak perlu di PC server, lalu \
                 coba lagi."
            }
            RestoreError::Confirmed => {
                "Pemulihan lain sudah dikonfirmasi. Tunggu sampai program selesai dimulai ulang."
            }
            RestoreError::Gone => {
                "Backup yang disiapkan sudah tidak ada atau sudah diganti. Pilih backup lagi."
            }
            RestoreError::Stopping => "Program sedang berhenti. Coba lagi setelah program jalan.",
            RestoreError::BadDate => {
                "Tanggal di dalam backup ini tidak masuk akal. Pakai backup lain."
            }
            RestoreError::FromDemo => "Backup ini berasal dari mode demo.",
            RestoreError::NotFromDemo => {
                "Ini backup data asli. Mode demo hanya menerima backup demo."
            }
            RestoreError::StillConfirmed(_) => {
                "Pemulihan gagal dimulai dan belum tentu batal. Data mungkin tetap dipulihkan \
                 saat program dimulai ulang. Jangan mengisi data baru; tutup program di PC \
                 server, lalu buka lagi."
            }
            RestoreError::Internal(_) => {
                "Backup gagal disiapkan. Data sekarang tidak berubah. Coba lagi."
            }
        })
    }
}

impl std::error::Error for RestoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RestoreError::StillConfirmed(error) | RestoreError::Internal(error) => {
                Some(error.as_ref())
            }
            _ => None,
        }
    }
}

impl From<anyhow::Error> for RestoreError {
    fn from(error: anyhow::Error) -> Self {
        // First: what the disk lacks does not matter if the restore still comes.
        if error.is::<MarkerStays>() {
            return RestoreError::StillConfirmed(error);
        }
        let full = error.chain().any(|cause| {
            let io = cause.downcast_ref::<io::Error>();
            let sql = cause.downcast_ref::<sqlx::Error>();
            io.is_some_and(is_full) || sql.and_then(code).is_some_and(|code| code & 0xff == FULL)
        });
        if full {
            RestoreError::DiskFull
        } else {
            RestoreError::Internal(error)
        }
    }
}

impl From<sqlx::Error> for RestoreError {
    fn from(error: sqlx::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

impl From<io::Error> for RestoreError {
    fn from(error: io::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

fn is_full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded
    )
}

// Result codes of SQLite; an extended code has the plain one in its low byte.
const ERROR: i32 = 1;
const BUSY: i32 = 5;
const LOCKED: i32 = 6;
const CORRUPT: i32 = 11;
const FULL: i32 = 13;
const NOTADB: i32 = 26;
/// Reading failed: a bad sector, a file that ends too early, or a file system
/// that found itself damaged.
const UNREADABLE: [i32; 3] = [266, 522, 8458];

fn code(error: &sqlx::Error) -> Option<i32> {
    error.as_database_error()?.code()?.parse().ok()
}

fn is_busy(error: &sqlx::Error) -> bool {
    code(error).is_some_and(|code| [BUSY, LOCKED].contains(&(code & 0xff)))
}

/// Whether the content of the database is what is wrong, and not the disk
/// being full, the file being in use or the like.
fn is_damage(error: &sqlx::Error) -> bool {
    code(error).is_some_and(|code| {
        [CORRUPT, NOTADB].contains(&(code & 0xff)) || UNREADABLE.contains(&code)
    })
}

/// What is known about the staged backup.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Staged {
    /// Tells this staging from another one.
    pub id: String,
    /// The backup file as the admin knows it.
    pub name: String,
    /// The zone of the pondok in the backup.
    zone: String,
    created: String,
    pub app_version: String,
    pub pondok: String,
    pub santri: i64,
    pub payments: i64,
    pub setoran: i64,
    pub photos: usize,
    /// The logo that the profile names, relative to `uploads`; may be empty.
    logo: String,
}

impl Staged {
    pub(super) fn zone(&self) -> Zone {
        self.zone.parse().unwrap_or(Zone::Wib)
    }

    pub(super) fn created(&self) -> Option<OffsetDateTime> {
        OffsetDateTime::parse(&self.created, &Rfc3339).ok()
    }
}

/// Runs work on files where it may block.
async fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(work).await?
}

/// Removes `data/restore`.
async fn clear(data_dir: &DataDir) -> anyhow::Result<()> {
    let folder = data_dir.restore.clone();
    in_background(move || match fs::remove_dir_all(&folder) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("gagal menghapus {}", folder.display()))
        }
        _ => Ok(()),
    })
    .await
}

/// Writes a small file so that it survives a power cut.
fn write_file(folder: &Path, name: &str, content: &[u8]) -> anyhow::Result<()> {
    let path = folder.join(name);
    let write = || {
        let mut file = File::create(&path)?;
        file.write_all(content)?;
        file.sync_all()
    };
    write().with_context(|| format!("gagal menulis {}", path.display()))?;
    archive::sync_folder(folder)
}

/// The path of a file that SQLite keeps next to a database.
fn beside(database: &Path, side: &str) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(side);
    path.into()
}

/// The backup that is staged, if any. One whose restore was cancelled is not:
/// it only could not be removed yet.
pub(super) async fn staged(data_dir: &DataDir) -> anyhow::Result<Option<Staged>> {
    let (path, cancelled) = (
        data_dir.restore.join(RECORD),
        data_dir.restore.join(CANCELLED),
    );
    in_background(move || match fs::read(&path) {
        _ if cancelled.try_exists()? => Ok(None),
        Ok(record) => Ok(serde_json::from_slice(&record).ok()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("gagal membaca {}", path.display())),
    })
    .await
}

/// Whether a restore is confirmed and waits for the restart.
pub(super) fn is_confirmed(data_dir: &DataDir) -> bool {
    data_dir.restore.join(MARKER).exists()
}

/// Marks the staged backup to be put in place at the next start. Fails if none
/// is staged. The pages use [`confirm_as`], which also looks at who does it.
pub fn confirm(data_dir: &DataDir) -> anyhow::Result<()> {
    confirm_with(data_dir, archive::sync_folder)
}

fn confirm_with(
    data_dir: &DataDir,
    sync: impl Fn(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let folder = &data_dir.restore;
    anyhow::ensure!(
        folder.join(RECORD).try_exists()?
            && folder.join(DATABASE).try_exists()?
            && !folder.join(CANCELLED).try_exists()?,
        "tidak ada backup yang disiapkan"
    );
    // All that was staged is on the disk already, so the marker never says more
    // than is true. Only its being there counts, so it has nothing to sync.
    let marker = folder.join(MARKER);
    let written = File::create(&marker)
        .with_context(|| format!("gagal menulis {}", marker.display()))
        // Closed first: Windows may keep the name of an open file.
        .map(drop)
        .and_then(|()| sync(folder));
    let Err(error) = written else {
        return Ok(());
    };
    // It may be there all the same, and would then replace the data at the next
    // start, although the admin is told that nothing happened.
    let removed = remove_if_there(&marker).and_then(|()| archive::sync_folder(folder));
    match removed {
        Ok(()) => Err(error),
        Err(removing) => {
            say_error!("failed to remove the marker of the restore: {removing:?}");
            Err(error.context(MarkerStays))
        }
    }
}

fn remove_if_there(path: &Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("gagal menghapus {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Called before the database is opened for use. A backup that an earlier try
/// to restore made of it will then lack what is entered from now on, so another
/// try must make a new one.
pub(crate) fn database_opens(data_dir: &DataDir) -> anyhow::Result<()> {
    let note = data_dir.restore.join(KEPT);
    if !note.try_exists()? {
        return Ok(());
    }
    remove_if_there(&note)?;
    archive::sync_folder(&data_dir.restore)
}

/// [`confirm`] by the user called `username`, of the staging `id`. Doing it a
/// second time changes nothing.
pub(super) async fn confirm_as(
    data_dir: &DataDir,
    id: &str,
    username: &str,
) -> Result<(), RestoreError> {
    let _guard = WORK.lock().await;
    let staged = staged(data_dir).await?.ok_or(RestoreError::Gone)?;
    if staged.id != id {
        return Err(RestoreError::Gone);
    }
    if is_confirmed(data_dir) {
        return Ok(());
    }
    let database = data_dir.restore.join(DATABASE);
    let mut conn = open_staged(&database).await?;
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = conn.begin().await?;
    settings::set_in(&mut tx, RESTORED_AT_KEY, &now).await?;
    // Into the log that will be there afterwards. It may not know the user, or
    // know somebody else by that id.
    let actor: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE username = ?")
        .bind(username)
        .fetch_optional(&mut *tx)
        .await?;
    let detail = json!({ "file": staged.name, "dibuat": staged.created, "oleh": username });
    audit::log(&mut *tx, actor, "restore", "backup", None, detail).await?;
    tx.commit().await?;
    close_staged(conn).await?;
    let data_dir = data_dir.clone();
    in_background(move || {
        seal(&database)?;
        confirm(&data_dir)
    })
    .await?;
    Ok(())
}

/// Throws away what is staged, unless it is confirmed.
pub(crate) async fn discard(data_dir: &DataDir) -> Result<(), RestoreError> {
    let _guard = WORK.lock().await;
    if is_confirmed(data_dir) {
        return Err(RestoreError::Confirmed);
    }
    Ok(clear(data_dir).await?)
}

/// Keeps what the pages are to tell of this restore, in place of the last one.
fn tell(data_dir: &DataDir, lines: &[String]) -> anyhow::Result<()> {
    if lines.is_empty() {
        forget(data_dir)
    } else {
        write_file(&data_dir.root, NOTICE, lines.join("\n").as_bytes())
    }
}

fn forget(data_dir: &DataDir) -> anyhow::Result<()> {
    remove_if_there(&data_dir.root.join(NOTICE))
}

/// What the pages tell about the latest restore until it is dismissed.
#[derive(Default)]
pub struct Notice {
    /// When the backup that is in use now was made, in the pondok's time.
    pub restored: Option<time::PrimitiveDateTime>,
    pub problems: Vec<String>,
}

impl Notice {
    /// Never fails: the pages that show it must still open.
    pub async fn read(pool: &SqlitePool, data_dir: &DataDir) -> Notice {
        let restored = settings::get(pool, RESTORED_FROM_KEY).await;
        let restored = restored.unwrap_or_else(|error| {
            say_error!("failed to read the restore notice: {error:?}");
            None
        });
        let restored = restored.and_then(|at| OffsetDateTime::parse(&at, &Rfc3339).ok());
        let zone = super::zone(pool).await;
        let path = data_dir.root.join(NOTICE);
        let problems = tokio::fs::read_to_string(&path).await.unwrap_or_default();
        Notice {
            restored: restored.map(|at| local_time(at, zone)),
            problems: problems.lines().map(str::to_owned).collect(),
        }
    }
}

/// When the data in use was restored, if it was.
pub(super) async fn restored_at(pool: &SqlitePool) -> anyhow::Result<Option<OffsetDateTime>> {
    let stored = settings::get(pool, RESTORED_AT_KEY).await?;
    Ok(stored.and_then(|at| OffsetDateTime::parse(&at, &Rfc3339).ok()))
}

/// Stops showing the [`Notice`]. The activity log keeps the restore.
pub(super) async fn dismiss(pool: &SqlitePool, data_dir: &DataDir) -> anyhow::Result<()> {
    let mut conn = pool.acquire().await?;
    super::delete(&mut conn, RESTORED_FROM_KEY).await?;
    let data_dir = data_dir.clone();
    in_background(move || forget(&data_dir)).await
}

#[cfg(test)]
mod tests {
    use tokio_util::sync::CancellationToken;

    use super::*;

    /// A data folder in which something is staged.
    fn staged_folder(root: &Path) -> DataDir {
        let data_dir = DataDir::new(root.to_path_buf());
        fs::create_dir_all(&data_dir.restore).unwrap();
        for name in [RECORD, DATABASE] {
            fs::write(data_dir.restore.join(name), "{}").unwrap();
        }
        data_dir
    }

    #[test]
    fn a_confirmation_that_failed_does_not_count() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = staged_folder(tmp.path());
        let failed = confirm_with(&data_dir, |_| anyhow::bail!("disk rusak"));
        let error = RestoreError::from(failed.unwrap_err());
        assert!(!is_confirmed(&data_dir), "the admin was told it failed");
        assert!(error.to_string().contains("tidak berubah"), "{error}");
    }

    #[test]
    fn a_confirmation_that_cannot_be_undone_is_told() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = staged_folder(tmp.path());
        // A folder with something in it cannot be removed as a file.
        let failed = confirm_with(&data_dir, |folder| {
            let marker = folder.join(MARKER);
            fs::remove_file(&marker)?;
            fs::create_dir(&marker)?;
            fs::write(marker.join("x"), "x")?;
            anyhow::bail!("disk rusak")
        });
        let error = RestoreError::from(failed.unwrap_err());
        assert!(is_confirmed(&data_dir));
        let told = error.to_string();
        assert!(told.contains("dipulihkan saat program dimulai"), "{told}");
        assert!(!told.contains("tidak berubah"), "{told}");
    }

    /// Work of the server cycle before this one, which ended meanwhile.
    #[tokio::test]
    async fn late_work_does_not_remove_a_newer_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = staged_folder(tmp.path());
        let ended = CancellationToken::new();
        ended.cancel();
        let zip = tmp.path().join("a.zip");
        fs::write(&zip, "bukan zip").unwrap();
        let result = stage_named(&data_dir, zip, "a.zip".to_owned(), false, ended).await;
        assert!(matches!(result, Err(RestoreError::Stopping)), "{result:?}");
        assert!(data_dir.restore.join(RECORD).exists());
    }

    #[tokio::test]
    async fn a_disk_that_sqlite_finds_full_is_told_as_such() {
        let mut conn = sqlx::SqliteConnection::connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE t(x); PRAGMA max_page_count = 2")
            .execute(&mut conn)
            .await
            .unwrap();
        let error = sqlx::query("INSERT INTO t VALUES (zeroblob(100000))")
            .execute(&mut conn)
            .await
            .unwrap_err();
        let error = anyhow::Error::from(error).context("x");
        assert!(matches!(RestoreError::from(error), RestoreError::DiskFull));
    }

    #[test]
    fn a_full_disk_is_told_as_such() {
        let error = anyhow::Error::from(io::Error::from(ErrorKind::StorageFull)).context("x");
        assert!(matches!(RestoreError::from(error), RestoreError::DiskFull));
        let error = io::Error::from(ErrorKind::PermissionDenied);
        assert!(matches!(
            RestoreError::from(error),
            RestoreError::Internal(_)
        ));
    }
}
