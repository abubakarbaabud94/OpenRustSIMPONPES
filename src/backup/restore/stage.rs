//! Unpacking a backup into `data/restore`, checking it, and making its database
//! ready. The backup may come from anywhere, so nothing in it is trusted.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;
use zip::ZipArchive;

use super::{
    DATABASE, FULL, MARKER, PHOTOS, RECORD, RESTORED_AT_KEY, RESTORED_FROM_KEY, RestoreError,
    SIDES, Staged, Summary, WORK, archive, beside, clear, code, in_background, write_file,
};
use crate::backup::archive::PhotoProblems;
use crate::backup::{LAST_ERROR_KEY, PHOTO_ERROR_KEY, REPLACED_KEY, SECOND_ERROR_KEY};
use crate::config::DataDir;
use crate::demo::limits;
use crate::finance::settings;
use crate::wa::{outbox, settings as wa_settings};
use crate::{db, demo, setup};

/// The most that a backup may unpack to.
const MAX_UNPACKED: u64 = 40 * 1024 * 1024 * 1024;
/// What unpacking may take.
struct Limit {
    bytes: u64,
    /// What each file and each folder on its way counts besides its content.
    each: u64,
}

const LIMIT: Limit = Limit {
    bytes: MAX_UNPACKED,
    each: 0,
};
const LIMIT_IN_DEMO: Limit = Limit {
    bytes: limits::MAX_UNPACKED,
    each: limits::MIN_FILE,
};
const MAX_MANIFEST: u64 = 64 * 1024;
/// The years that can be shown in every time zone; at the ends the calculation
/// would panic. Not stricter: a PC with an empty clock battery starts years back,
/// and its backups may be the only ones there are.
const YEARS: RangeInclusive<i32> = 1970..=9998;

#[derive(Deserialize)]
struct Manifest {
    app: String,
    app_version: String,
    created_at: String,
}

/// Unpacks a backup into `data/restore` and checks it. It takes the place of
/// one that was staged before, unless that one is confirmed. Not for the demo.
pub async fn stage(data_dir: &DataDir, zip: &Path) -> Result<Summary, RestoreError> {
    let name = zip.file_name().unwrap_or_default().to_string_lossy();
    let (name, zip) = (name.into_owned(), zip.to_path_buf());
    stage_named(data_dir, zip, name, false, CancellationToken::new()).await
}

/// [`stage`] of a file that the admin knows as `name`, by the demo or the real
/// program, given up when `stop` is cancelled.
pub(in crate::backup) async fn stage_named(
    data_dir: &DataDir,
    zip: PathBuf,
    name: String,
    demo: bool,
    stop: CancellationToken,
) -> Result<Summary, RestoreError> {
    let guard = Arc::new(WORK.clone().lock_owned().await);
    // Work that an earlier server cycle left behind may only get here now. What
    // is staged by then is not its to replace.
    if stop.is_cancelled() {
        return Err(RestoreError::Stopping);
    }
    if data_dir.restore.join(MARKER).try_exists()? {
        return Err(RestoreError::Confirmed);
    }
    let staged = stage_locked(data_dir, zip, name, demo, stop, guard.clone()).await;
    // Why the backup was refused matters more than a failure to clean up: what is
    // left cannot be confirmed, and goes at the next start.
    if staged.is_err()
        && let Err(error) = clear(data_dir).await
    {
        eprintln!("failed to remove a refused backup: {error:?}");
    }
    staged
}

async fn stage_locked(
    data_dir: &DataDir,
    zip: PathBuf,
    name: String,
    demo: bool,
    stop: CancellationToken,
    guard: Arc<OwnedMutexGuard<()>>,
) -> Result<Summary, RestoreError> {
    clear(data_dir).await?;
    let folder = data_dir.restore.clone();
    let limit = if demo { LIMIT_IN_DEMO } else { LIMIT };
    // The lock goes along, so that it is held as long as files are written.
    let (manifest, photos) = in_background(move || {
        let _guard = guard;
        Ok(unpack(&zip, &folder, &limit, &stop))
    })
    .await?
    .map_err(|error| match error {
        RestoreError::TooLarge if demo => RestoreError::TooLargeForDemo,
        error => error,
    })?;
    let created =
        OffsetDateTime::parse(&manifest.created_at, &Rfc3339).map_err(|_| RestoreError::NotOurs)?;
    if !YEARS.contains(&created.year()) {
        return Err(RestoreError::BadDate);
    }
    let mut staged = Staged {
        id: format!("{:032x}", rand::random::<u128>()),
        name,
        created: manifest.created_at,
        app_version: manifest.app_version,
        photos,
        ..Staged::default()
    };
    prepare(&data_dir.restore.join(DATABASE), demo, &mut staged).await?;

    let summary = Summary {
        created,
        app_version: staged.app_version.clone(),
        pondok: staged.pondok.clone(),
        santri: staged.santri,
        payments: staged.payments,
        setoran: staged.setoran,
        photos,
    };
    let record = serde_json::to_vec(&staged).map_err(anyhow::Error::from)?;
    let data_dir = data_dir.clone();
    let logo = staged.logo;
    in_background(move || {
        take_logo(&data_dir, &logo);
        seal(&data_dir.restore.join(DATABASE))?;
        write_file(&data_dir.restore, RECORD, &record)?;
        archive::sync_folder(&data_dir.root)
    })
    .await?;
    Ok(summary)
}

/// Where an entry of the zip goes.
enum Target {
    Database,
    Manifest,
    /// Relative to `uploads`.
    Photo(PathBuf),
    Folder,
}

/// `None` for a name that is in no backup, or that could lead elsewhere.
fn target(name: &str) -> Option<Target> {
    match name {
        "data.db" => return Some(Target::Database),
        "manifest.json" => return Some(Target::Manifest),
        "uploads/" => return Some(Target::Folder),
        _ => {}
    }
    let below = name.strip_prefix("uploads/")?;
    let (below, folder) = match below.strip_suffix('/') {
        Some(below) => (below, true),
        None => (below, false),
    };
    let plain = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part.contains(['\\', ':'])
            && !part.contains(char::is_control)
    };
    below.split('/').all(plain).then(|| {
        if folder {
            Target::Folder
        } else {
            Target::Photo(below.split('/').collect())
        }
    })
}

/// The logo that a profile names, relative to `uploads`. Only what can be one:
/// it will replace the file of that name, which must not be a photo.
fn logo(path: &str) -> Option<&str> {
    path.strip_prefix("uploads/")
        .filter(|name| archive::is_logo(name))
}

/// Takes the logo from the photos next to the automatic backups if the backup
/// has none itself. Now and not at the restore: the backup made on the way puts
/// the logo of the current data there.
fn take_logo(data_dir: &DataDir, logo: &str) {
    let staged = data_dir.restore.join(PHOTOS);
    if logo.is_empty() || staged.join(logo).is_file() {
        return;
    }
    let mut problems = PhotoProblems::default();
    // One that cannot be read is logged, and the logo stays as it is.
    let mirror = data_dir.backups.join(PHOTOS);
    archive::replace_logo(&mirror, &staged, logo, &mut problems);
}

/// Unpacks a backup into the new folder `folder` and syncs it. Returns its
/// manifest and how many photos there are.
fn unpack(
    zip: &Path,
    folder: &Path,
    limit: &Limit,
    stop: &CancellationToken,
) -> Result<(Manifest, usize), RestoreError> {
    let mut file = File::open(zip)?;
    let mut start = [0; 2];
    if file.read_exact(&mut start).is_err() || &start != b"PK" {
        return Err(RestoreError::NotAZip);
    }
    let damaged = |error: zip::result::ZipError| {
        eprintln!("failed to read the backup: {error}");
        RestoreError::DamagedZip
    };
    let mut zip = ZipArchive::new(file).map_err(damaged)?;
    if zip.has_duplicate_names() {
        return Err(RestoreError::DamagedZip);
    }
    // Everything is looked at before anything is written.
    let (mut targets, mut has_database, mut has_manifest) = (Vec::new(), false, false);
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(damaged)?;
        let name = entry.name().map_err(damaged)?.into_owned();
        let target = target(&name).filter(|_| !entry.is_symlink());
        let Some(target) = target else {
            return Err(RestoreError::Strange(name.chars().take(100).collect()));
        };
        has_database |= matches!(target, Target::Database);
        has_manifest |= matches!(target, Target::Manifest);
        targets.push(target);
    }
    if !has_database {
        return Err(RestoreError::Lacks("data.db"));
    }
    if !has_manifest {
        return Err(RestoreError::Lacks("manifest.json"));
    }

    let uploads = folder.join(PHOTOS);
    fs::create_dir_all(&uploads)?;
    let mut changed = BTreeSet::from([folder.to_path_buf(), uploads.clone()]);
    let (mut manifest, mut photos, mut left) = (Vec::new(), 0, limit.bytes);
    for (index, target) in targets.into_iter().enumerate() {
        let mut entry = zip.by_index(index).map_err(damaged)?;
        let path = match target {
            Target::Folder => continue,
            Target::Manifest => {
                (&mut entry)
                    .take(MAX_MANIFEST)
                    .read_to_end(&mut manifest)
                    .map_err(|_| RestoreError::DamagedZip)?;
                continue;
            }
            Target::Database => folder.join(DATABASE),
            Target::Photo(relative) => {
                let cost = limit.each * relative.components().count() as u64;
                left = left.checked_sub(cost).ok_or(RestoreError::TooLarge)?;
                let below = archive::make_folders(&uploads, &relative, &mut changed)?;
                changed.insert(below);
                photos += 1;
                uploads.join(relative)
            }
        };
        copy_entry(&mut entry, &path, &mut left, stop)?;
    }
    for folder in changed {
        archive::sync_folder(&folder)?;
    }
    let manifest: Manifest =
        serde_json::from_slice(&manifest).map_err(|_| RestoreError::NotOurs)?;
    if manifest.app != "openrustsimponpes" {
        return Err(RestoreError::NotOurs);
    }
    Ok((manifest, photos))
}

/// Writes an entry to a new file. What it really unpacks to is counted, as the
/// sizes in the zip may be wrong.
fn copy_entry(
    entry: &mut impl Read,
    path: &Path,
    left: &mut u64,
    stop: &CancellationToken,
) -> Result<(), RestoreError> {
    let mut file = File::create_new(path)?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        if stop.is_cancelled() {
            return Err(RestoreError::Stopping);
        }
        // Also fails at the end, if the content does not match its checksum.
        let read = match entry.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                eprintln!("failed to unpack the backup: {error}");
                return Err(RestoreError::DamagedZip);
            }
        };
        if read == 0 {
            file.sync_all()?;
            return Ok(());
        }
        *left = left
            .checked_sub(read as u64)
            .ok_or(RestoreError::TooLarge)?;
        file.write_all(&buffer[..read])?;
    }
}

/// Opens the database in `data/restore`, which comes from outside: nothing
/// that its schema may name is trusted.
pub(super) async fn open_staged(database: &Path) -> Result<SqliteConnection, sqlx::Error> {
    SqliteConnection::connect_with(&staged_options(database)).await
}

fn staged_options(database: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(database)
        .foreign_keys(true)
        .pragma("trusted_schema", "OFF")
}

/// Checks the unpacked database, migrates it and sets what must be different
/// after a restore. Migrating here and not after the swap means that a backup
/// that cannot be migrated is refused while the current data is untouched.
async fn prepare(database: &Path, demo: bool, staged: &mut Staged) -> Result<(), RestoreError> {
    let mut conn = open_staged(database).await.map_err(unreadable)?;
    let checked = check(&mut conn).await;
    // Also if it is refused: Windows cannot remove a file that is still open.
    let closed = conn.close().await;
    checked?;
    closed?;
    db::migrate_alone(staged_options(database)).await?;
    let mut conn = open_staged(database).await?;
    let changed = change(&mut conn, demo, staged).await;
    // Whatever came of it, see above.
    let closed = close_staged(conn).await;
    changed?;
    Ok(closed?)
}

/// The changes of [`prepare`] to the migrated database.
async fn change(
    conn: &mut SqliteConnection,
    demo: bool,
    staged: &mut Staged,
) -> Result<(), RestoreError> {
    // Changed outside this program, it could fail at any later moment.
    if db::schema(conn).await? != db::fresh_schema().await? {
        return Err(RestoreError::OtherMigrations);
    }
    // Only now is there surely a table to ask.
    match (demo::is_marked_in(conn).await?, demo) {
        (true, false) => return Err(RestoreError::FromDemo),
        (false, true) => return Err(RestoreError::NotFromDemo),
        _ => {}
    }

    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = conn.begin().await?;
    // Whoever was logged in then must log in again.
    sqlx::query("DELETE FROM sessions")
        .execute(&mut *tx)
        .await?;
    // Nothing may reach a guardian twice, so nothing is sent by itself.
    wa_settings::set_manual_in(&mut tx).await?;
    outbox::fail_waiting_in(&mut tx, outbox::FROM_BACKUP).await?;
    // They are about backups made elsewhere or long ago.
    for key in [
        LAST_ERROR_KEY,
        SECOND_ERROR_KEY,
        PHOTO_ERROR_KEY,
        REPLACED_KEY,
    ] {
        crate::backup::delete(&mut tx, key).await?;
    }
    settings::set_in(&mut tx, RESTORED_AT_KEY, &now).await?;
    settings::set_in(&mut tx, RESTORED_FROM_KEY, &staged.created).await?;
    tx.commit().await?;

    staged.zone = settings::zone_in(conn).await?.as_str().to_owned();
    (
        staged.pondok,
        staged.santri,
        staged.payments,
        staged.setoran,
        staged.logo,
    ) = sqlx::query_as(
        "SELECT name, (SELECT COUNT(*) FROM santri), \
         (SELECT COUNT(*) FROM payments WHERE status = 'sah'), \
         (SELECT COUNT(*) FROM setoran WHERE status = 'sah'), \
         COALESCE(logo_path, '') FROM pondok_profile WHERE id = 1",
    )
    .fetch_one(conn)
    .await?;
    staged.logo = logo(&staged.logo).unwrap_or_default().to_owned();
    Ok(())
}

/// Closes a staged database so that all of it is in its one file, also if it
/// came with a write-ahead log turned on.
pub(super) async fn close_staged(mut conn: SqliteConnection) -> Result<(), sqlx::Error> {
    let changed = sqlx::query("PRAGMA journal_mode = DELETE")
        .execute(&mut conn)
        .await;
    conn.close().await?;
    changed.map(|_| ())
}

/// Makes sure that the closed database is complete by itself and on the disk.
pub(super) fn seal(database: &Path) -> anyhow::Result<()> {
    for side in SIDES {
        anyhow::ensure!(
            !beside(database, side).try_exists()?,
            "database yang disiapkan belum tertutup"
        );
    }
    // Opened for writing, as Windows syncs no other file.
    File::options().write(true).open(database)?.sync_all()?;
    Ok(())
}

fn unreadable(error: sqlx::Error) -> RestoreError {
    if code(&error).is_some_and(|code| code & 0xff == FULL) {
        return RestoreError::DiskFull;
    }
    eprintln!("failed to read the database of the backup: {error}");
    RestoreError::DamagedDatabase
}

async fn check(conn: &mut SqliteConnection) -> Result<(), RestoreError> {
    let foreign: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type IN ('trigger', 'view') \
         OR sql LIKE 'CREATE VIRTUAL%')",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(unreadable)?;
    if foreign {
        return Err(RestoreError::ForeignSchema);
    }
    let problems: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut *conn)
        .await
        .map_err(unreadable)?;
    if problems != ["ok"] {
        eprintln!("the database of the backup is damaged: {problems:?}");
        return Err(RestoreError::DamagedDatabase);
    }
    let orphan = sqlx::query("PRAGMA foreign_key_check")
        .fetch_optional(&mut *conn)
        .await
        .map_err(unreadable)?;
    if orphan.is_some() {
        return Err(RestoreError::DamagedDatabase);
    }

    let applied: Vec<(i64, Vec<u8>, bool)> =
        sqlx::query_as("SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *conn)
            .await
            .map_err(|_| RestoreError::NotOurs)?;
    let ours: Vec<(i64, &[u8])> = db::migrations().collect();
    let latest = ours.iter().map(|(version, _)| *version).max();
    if applied.is_empty() {
        return Err(RestoreError::NotOurs);
    }
    if applied.iter().map(|(version, ..)| *version).max() > latest {
        return Err(RestoreError::Newer);
    }
    // Our migrations from the first one on, without a gap.
    let same = applied
        .iter()
        .zip(&ours)
        .all(|(theirs, ours)| theirs.0 == ours.0 && theirs.1 == ours.1 && theirs.2);
    if applied.len() > ours.len() || !same {
        return Err(RestoreError::OtherMigrations);
    }
    match setup::is_done(&mut *conn).await {
        Ok(true) => Ok(()),
        _ => Err(RestoreError::NotOurs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    #[test]
    fn only_names_that_a_backup_has_are_accepted() {
        for name in ["uploads/logo.png", "uploads/bukti/a b.jpg", "uploads/é.jpg"] {
            assert!(matches!(target(name), Some(Target::Photo(_))), "{name}");
        }
        for name in ["uploads/", "uploads/bukti/"] {
            assert!(matches!(target(name), Some(Target::Folder)), "{name}");
        }
        for name in [
            "../x",
            "/etc/passwd",
            "x",
            "data.db/",
            "data.db-wal",
            "siap",
            "uploads",
            "uploads/../data.db",
            "uploads/a/../../x",
            "uploads/./a",
            "uploads//a",
            "uploads//",
            "uploads/..",
            "uploads/../",
            r"uploads/..\x",
            r"uploads\x",
            "uploads/C:x",
            "uploads/a\0b",
        ] {
            assert!(target(name).is_none(), "{name:?}");
        }
    }

    /// Windows cannot remove a file that is open.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_refused_database_is_closed() {
        let is_open = |database: &Path| {
            fs::read_dir("/proc/self/fd")
                .unwrap()
                .flatten()
                .any(|fd| fs::read_link(fd.path()).is_ok_and(|file| file.starts_with(database)))
        };
        let tmp = tempfile::tempdir().unwrap();
        for (round, sql) in [
            "CREATE TABLE lain(x)",
            "UPDATE app_settings SET value = value",
        ]
        .into_iter()
        .cycle()
        .take(20)
        .enumerate()
        {
            let database = tmp.path().join(format!("{round}.db"));
            let options = SqliteConnectOptions::new()
                .filename(&database)
                .create_if_missing(true);
            db::migrate_alone(options.clone()).await.unwrap();
            let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
            sqlx::raw_sql(
                "INSERT INTO pondok_profile(id, name, created_at) \
                 VALUES (1, 'Uji', '2026-01-01T00:00:00Z')",
            )
            .execute(&mut conn)
            .await
            .unwrap();
            sqlx::raw_sql(sql).execute(&mut conn).await.unwrap();
            conn.close().await.unwrap();
            let refused = prepare(&database, false, &mut Staged::default())
                .await
                .is_err();
            assert_eq!(refused, sql.starts_with("CREATE"), "{sql}");
            assert!(!is_open(&database), "{sql}, round {round}");
        }
    }

    fn zip_with(path: &Path, database: &[u8]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        let options = SimpleFileOptions::default();
        zip.start_file("data.db", options).unwrap();
        zip.write_all(database).unwrap();
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(br#"{"app":"openrustsimponpes","app_version":"1","created_at":"x"}"#)
            .unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn what_is_unpacked_is_counted() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("a.zip");
        zip_with(&zip, &[0; 100_000]);
        assert!(fs::metadata(&zip).unwrap().len() < 10_000, "packed well");
        let go = CancellationToken::new();

        let limit = |bytes| Limit { bytes, each: 0 };
        let result = unpack(&zip, &tmp.path().join("a"), &limit(99_999), &go);
        assert!(matches!(result, Err(RestoreError::TooLarge)));
        assert!(unpack(&zip, &tmp.path().join("b"), &limit(100_000), &go).is_ok());

        go.cancel();
        let result = unpack(&zip, &tmp.path().join("c"), &limit(100_000), &go);
        assert!(matches!(result, Err(RestoreError::Stopping)));
    }

    /// Many empty files deep in folders are no way around the limit of the demo.
    #[test]
    fn small_files_and_their_folders_count_in_the_demo() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.zip");
        let mut zip = ZipWriter::new(File::create(&path).unwrap());
        let options = SimpleFileOptions::default();
        for name in ["data.db", "uploads/a/b/c.jpg", "uploads/d.jpg"] {
            zip.start_file(name, options).unwrap();
        }
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(br#"{"app":"openrustsimponpes","app_version":"1","created_at":"x"}"#)
            .unwrap();
        zip.finish().unwrap();
        let go = CancellationToken::new();
        let limit = |bytes| Limit { bytes, each: 10 };
        let result = unpack(&path, &tmp.path().join("a"), &limit(39), &go);
        assert!(matches!(result, Err(RestoreError::TooLarge)));
        assert!(unpack(&path, &tmp.path().join("b"), &limit(40), &go).is_ok());
    }

    #[test]
    fn the_real_program_keeps_its_limit() {
        assert_eq!((LIMIT.bytes, LIMIT.each), (40 << 30, 0));
        let message = RestoreError::TooLarge.to_string();
        assert!(message.contains("lebih dari 40 GB"), "{message}");
    }
}
