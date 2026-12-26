mod common;

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use common::TestApp;
use openrustsimponpes::backup::{self, Kind};
use openrustsimponpes::config::DataDir;
use openrustsimponpes::db;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

/// 10:00 in WIB.
const MORNING: OffsetDateTime = datetime!(2026-03-01 03:00 UTC);

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn zips(folder: &Path) -> Vec<String> {
    names(folder)
        .into_iter()
        .filter(|name| name.ends_with(".zip"))
        .collect()
}

fn entries(zip: &Path) -> Vec<String> {
    let mut archive = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    let mut names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned())
        .collect();
    names.sort();
    names
}

fn entry(zip: &Path, name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    let mut bytes = Vec::new();
    archive
        .by_name(name)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

fn manifest(zip: &Path) -> serde_json::Value {
    serde_json::from_slice(&entry(zip, "manifest.json")).unwrap()
}

/// Opens the `data.db` of a backup, as it is.
async fn database_in(zip: &Path, folder: &Path) -> SqlitePool {
    let path = folder.join("hasil.db");
    fs::write(&path, entry(zip, "data.db")).unwrap();
    SqlitePoolOptions::new()
        .connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

async fn count(pool: &SqlitePool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

fn photo(data_dir: &DataDir, name: &str, content: &[u8]) -> PathBuf {
    let path = data_dir.uploads.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    path
}

#[tokio::test]
async fn daily_backup_opens_and_has_the_data() {
    let app = TestApp::new().await;
    app.create_santri("001", "Ahmad", "L", Some("1A")).await;
    app.create_santri("002", "Aisyah", "P", None).await;
    let data_dir = &app.state.data_dir;

    backup::run_daily(&app.state.pool, data_dir, MORNING)
        .await
        .unwrap();

    assert_eq!(
        zips(&data_dir.backups),
        ["openrustsimponpes-20260301-100000-harian.zip"]
    );
    let zip = data_dir
        .backups
        .join("openrustsimponpes-20260301-100000-harian.zip");
    assert_eq!(entries(&zip), ["data.db", "manifest.json"]);
    assert_eq!(
        manifest(&zip),
        serde_json::json!({
            "app": "openrustsimponpes",
            "app_version": env!("CARGO_PKG_VERSION"),
            "created_at": "2026-03-01T03:00:00Z",
            "migration": 5,
            "kind": "harian",
        })
    );
    let tmp = tempfile::tempdir().unwrap();
    let copy = database_in(&zip, tmp.path()).await;
    assert_eq!(count(&copy, "SELECT COUNT(*) FROM santri").await, 2);

    let list = backup::list(data_dir).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].kind, Kind::Harian);
    assert_eq!(list[0].created, datetime!(2026-03-01 10:00));
    assert_eq!(list[0].bytes, fs::metadata(&zip).unwrap().len());
    // Nothing is left behind.
    assert!(names(&data_dir.tmp).is_empty());
    assert_eq!(names(&data_dir.backups).len(), 2, "the zip and uploads/");
}

#[tokio::test]
async fn no_daily_backup_before_the_wizard_is_done() {
    let app = TestApp::new_fresh().await;
    backup::run_daily(&app.state.pool, &app.state.data_dir, MORNING)
        .await
        .unwrap();
    assert!(backup::list(&app.state.data_dir).unwrap().is_empty());
}

#[tokio::test]
async fn once_per_local_day() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    for now in [MORNING, MORNING + Duration::hours(1)] {
        backup::run_daily(&app.state.pool, data_dir, now)
            .await
            .unwrap();
    }
    assert_eq!(backup::list(data_dir).unwrap().len(), 1);

    // 23:30 and 00:30 WIB are two days, though one day in UTC.
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    for now in [
        datetime!(2026-03-01 16:30 UTC),
        datetime!(2026-03-01 17:30 UTC),
    ] {
        backup::run_daily(&app.state.pool, data_dir, now)
            .await
            .unwrap();
    }
    assert_eq!(
        zips(&data_dir.backups),
        [
            "openrustsimponpes-20260301-233000-harian.zip",
            "openrustsimponpes-20260302-003000-harian.zip",
        ]
    );
}

#[tokio::test]
async fn keeps_the_last_30() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    backup::create(&app.state.pool, data_dir, Kind::Migrasi, MORNING)
        .await
        .unwrap();
    // Files the program did not name itself are not its to delete.
    let foreign = [
        "catatan.txt",
        "openrustsimponpes-20200101-000000-harian.zip.bak",
        "openrustsimponpes-20201301-000000-harian.zip",
    ];
    for name in foreign {
        fs::write(data_dir.backups.join(name), "x").unwrap();
    }
    for day in 0..31 {
        backup::run_daily(&app.state.pool, data_dir, MORNING + Duration::days(day))
            .await
            .unwrap();
    }
    let list = backup::list(data_dir).unwrap();
    let daily: Vec<_> = list.iter().filter(|e| e.kind == Kind::Harian).collect();
    assert_eq!(daily.len(), 30);
    assert_eq!(
        daily[0].created,
        datetime!(2026-03-31 10:00),
        "newest first"
    );
    assert_eq!(daily[29].created, datetime!(2026-03-02 10:00));
    assert_eq!(list.iter().filter(|e| e.kind == Kind::Migrasi).count(), 1);
    for name in foreign {
        assert!(data_dir.backups.join(name).exists(), "{name}");
    }
}

#[tokio::test]
async fn keeps_days_and_not_files() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let create = |now| backup::create(&app.state.pool, data_dir, Kind::Harian, now);
    // Two backups on each of two days, long apart: days without one do not count.
    for day in [0, 100] {
        for hour in [0, 1] {
            create(MORNING + Duration::days(day) + Duration::hours(hour))
                .await
                .unwrap();
        }
    }
    let created: Vec<_> = backup::list(data_dir)
        .unwrap()
        .iter()
        .map(|e| e.created)
        .collect();
    assert_eq!(
        created,
        [
            datetime!(2026-06-09 11:00),
            datetime!(2026-06-09 10:00),
            datetime!(2026-03-01 11:00),
        ]
    );
    // Today's files all stay, however many.
    for hour in 2..40 {
        create(MORNING + Duration::days(100) + Duration::minutes(hour))
            .await
            .unwrap();
    }
    assert_eq!(backup::list(data_dir).unwrap().len(), 38 + 2 + 1);
}

#[tokio::test]
async fn keeps_5_of_the_other_kinds() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    for kind in [Kind::Migrasi, Kind::Pemulihan] {
        for hour in 0..7 {
            let now = MORNING + Duration::hours(hour);
            backup::create(&app.state.pool, data_dir, kind, now)
                .await
                .unwrap();
        }
    }
    let list = backup::list(data_dir).unwrap();
    for kind in [Kind::Migrasi, Kind::Pemulihan] {
        let of_kind: Vec<_> = list.iter().filter(|e| e.kind == kind).collect();
        assert_eq!(of_kind.len(), 5);
        assert_eq!(of_kind[4].created, datetime!(2026-03-01 12:00));
    }
    // A clock that went back does not make a new backup delete itself.
    let made = backup::create(
        &app.state.pool,
        data_dir,
        Kind::Migrasi,
        MORNING - Duration::days(9),
    )
    .await
    .unwrap();
    assert!(made.exists());
}

#[tokio::test]
async fn photos_are_mirrored_once_and_never_removed() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let original = photo(data_dir, "bukti/a.jpg", b"foto pertama");
    photo(data_dir, "bukti/c.jpg", b"foto c");
    let logo = photo(data_dir, "logo.png", b"logo");
    photo(data_dir, "import-abc", b"impor");
    photo(data_dir, "bukti/b.tmp", b"belum selesai");
    let run = |day| backup::run_daily(&app.state.pool, data_dir, MORNING + Duration::days(day));

    run(0).await.unwrap();
    let mirror = data_dir.backups.join("uploads");
    assert_eq!(names(&mirror), ["bukti", "logo.png"]);
    assert_eq!(names(&mirror.join("bukti")), ["a.jpg", "c.jpg"]);
    assert_eq!(
        fs::read(mirror.join("bukti/a.jpg")).unwrap(),
        b"foto pertama"
    );

    // Not copied again.
    fs::write(mirror.join("bukti/c.jpg"), b"FOTO C").unwrap();
    // A copy cut short is made again.
    fs::write(mirror.join("bukti/a.jpg"), b"foto").unwrap();
    // The logo has a fixed name, so another one takes its place, also a smaller.
    fs::write(&logo, b"kop").unwrap();
    run(1).await.unwrap();
    assert_eq!(fs::read(mirror.join("bukti/c.jpg")).unwrap(), b"FOTO C");
    assert_eq!(fs::read(mirror.join("logo.png")).unwrap(), b"kop");
    assert_eq!(
        fs::read(mirror.join("bukti/a.jpg")).unwrap(),
        b"foto pertama"
    );

    fs::remove_file(original).unwrap();
    run(2).await.unwrap();
    assert_eq!(
        fs::read(mirror.join("bukti/a.jpg")).unwrap(),
        b"foto pertama"
    );
}

#[tokio::test]
async fn full_backup_has_photos_but_no_import_files() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    photo(data_dir, "logo.png", b"logo");
    photo(data_dir, "import-abc", b"impor");
    photo(data_dir, "import-abc.json", b"{}");

    let zip = backup::create(&app.state.pool, data_dir, Kind::Lengkap, MORNING)
        .await
        .unwrap();

    // A download, not a stored backup.
    assert_eq!(zip.parent().unwrap(), data_dir.tmp);
    assert_eq!(
        zip.file_name().unwrap(),
        "openrustsimponpes-20260301-100000-lengkap.zip"
    );
    assert_eq!(
        entries(&zip),
        [
            "data.db",
            "manifest.json",
            "uploads/bukti/a.jpg",
            "uploads/logo.png"
        ]
    );
    assert_eq!(entry(&zip, "uploads/bukti/a.jpg"), b"foto");
    assert_eq!(manifest(&zip)["kind"], "lengkap");
    assert!(backup::list(data_dir).unwrap().is_empty());
    assert!(!data_dir.backups.join("uploads").exists());
    assert_eq!(names(&data_dir.tmp).len(), 1);
}

#[tokio::test]
async fn second_folder_gets_the_same_files() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let second = tempfile::tempdir().unwrap();
    let folder = second.path().to_str().unwrap();
    backup::set_second_folder(&app.state.pool, admin, folder)
        .await
        .unwrap();

    let made = backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();

    let copy = second.path().join(made.file_name().unwrap());
    assert_eq!(fs::read(copy).unwrap(), fs::read(made).unwrap());
    assert_eq!(
        fs::read(second.path().join("uploads/bukti/a.jpg")).unwrap(),
        b"foto"
    );
    assert_eq!(
        names(second.path()).len(),
        3,
        "the zip, uploads/ and the marker"
    );
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.second_folder.as_deref(), Some(folder));
    assert_eq!(status.second_error, None);
    assert_eq!(status.last_ok, Some(datetime!(2026-03-01 10:00)));
    assert_eq!(
        count(
            &app.state.pool,
            "SELECT COUNT(*) FROM audit_log WHERE entity = 'backup' AND action = 'update'"
        )
        .await,
        1
    );
}

/// It is made before the program starts: a drive that hangs must not keep it
/// from starting.
#[tokio::test]
async fn the_backup_before_a_restore_stays_here() {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let (pool, data_dir) = (&app.state.pool, &app.state.data_dir);
    let second = tempfile::tempdir().unwrap();
    let folder = second.path().to_str().unwrap();
    backup::set_second_folder(pool, admin, folder)
        .await
        .unwrap();
    // What is known of the folder stays known.
    sqlx::query("INSERT INTO app_settings(key, value) VALUES ('backup_second_error', 'penuh')")
        .execute(pool)
        .await
        .unwrap();
    let files = || std::fs::read_dir(second.path()).unwrap().count();
    let before = files();
    let made = backup::create(pool, data_dir, Kind::Pemulihan, MORNING)
        .await
        .unwrap();
    assert!(made.exists());
    assert_eq!(files(), before);
    let status = backup::status(pool).await.unwrap();
    assert_eq!(status.second_error.as_deref(), Some("penuh"));
}

#[tokio::test]
async fn missing_second_folder_does_not_stop_the_main_backup() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let stick = tempfile::tempdir().unwrap();
    let folder = stick.path().join("usb/backup");
    fs::create_dir_all(&folder).unwrap();
    backup::set_second_folder(&app.state.pool, admin, folder.to_str().unwrap())
        .await
        .unwrap();
    // The stick is pulled out.
    fs::rename(stick.path().join("usb"), stick.path().join("pulled")).unwrap();

    let made = backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();

    assert!(made.exists());
    assert!(!stick.path().join("usb").exists());
    let status = backup::status(&app.state.pool).await.unwrap();
    assert!(status.second_error.is_some());
    assert_eq!(status.last_error, None);

    // Not even the last folder of the path is made again.
    fs::create_dir(stick.path().join("usb")).unwrap();
    backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    assert!(!folder.exists());

    // Plugged in again.
    fs::remove_dir(stick.path().join("usb")).unwrap();
    fs::rename(stick.path().join("pulled"), stick.path().join("usb")).unwrap();
    backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.second_error, None);
    assert_eq!(zips(&folder).len(), 1);
}

#[tokio::test]
async fn second_folder_is_checked_when_saved() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let other = tempfile::tempdir().unwrap();
    let file = other.path().join("berkas");
    fs::write(&file, "x").unwrap();
    let set = |folder: String| {
        let pool = app.state.pool.clone();
        async move { backup::set_second_folder(&pool, admin, &folder).await }
    };
    for folder in [
        "backup".to_owned(),
        data_dir.root.to_str().unwrap().to_owned(),
        data_dir.backups.to_str().unwrap().to_owned(),
        other.path().join("tidak/ada").to_str().unwrap().to_owned(),
        file.to_str().unwrap().to_owned(),
    ] {
        assert!(set(folder.clone()).await.is_err(), "{folder}");
    }
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.second_folder, None);

    set(format!("  {}  ", other.path().display()))
        .await
        .unwrap();
    assert_eq!(
        names(other.path()),
        [".openrustsimponpes-backup", "berkas"],
        "the write test is removed"
    );
    set(String::new()).await.unwrap();
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.second_folder, None);
}

#[tokio::test]
async fn failed_backup_removes_nothing_and_leaves_no_tmp() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let old = backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    // The snapshot cannot be made.
    fs::remove_dir_all(&data_dir.tmp).unwrap();
    fs::write(&data_dir.tmp, "x").unwrap();
    let next = MORNING + Duration::days(1);
    backup::run_daily(&app.state.pool, data_dir, next)
        .await
        .unwrap_err();
    assert!(old.exists());
    assert_eq!(names(&data_dir.backups).len(), 2, "the zip and uploads/");
    let status = backup::status(&app.state.pool).await.unwrap();
    assert!(status.last_error.is_some());

    // A success clears the error.
    fs::remove_file(&data_dir.tmp).unwrap();
    backup::run_daily(&app.state.pool, data_dir, next)
        .await
        .unwrap();
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.last_error, None);

    // The backup folder itself cannot be written.
    fs::remove_dir_all(&data_dir.backups).unwrap();
    fs::write(&data_dir.backups, "x").unwrap();
    backup::run_daily(&app.state.pool, data_dir, next + Duration::days(1))
        .await
        .unwrap_err();
    let status = backup::status(&app.state.pool).await.unwrap();
    assert!(status.last_error.is_some());
    assert_eq!(status.last_ok, None);
    assert!(names(&data_dir.tmp).is_empty());
}

#[tokio::test]
async fn two_backups_at_once_do_not_clash() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let create = || backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING);
    let (first, second, third) = tokio::join!(create(), create(), create());
    let made = [first.unwrap(), second.unwrap(), third.unwrap()];
    assert_eq!(zips(&data_dir.backups).len(), 3);
    for zip in made {
        assert_eq!(entries(&zip), ["data.db", "manifest.json"]);
    }
}

#[tokio::test]
async fn backup_while_writing() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let pool = &app.state.pool;
    let writes = async {
        let tasks: Vec<_> = (0..200)
            .map(|i| {
                let pool = pool.clone();
                tokio::spawn(async move {
                    sqlx::query("INSERT INTO classes(name) VALUES (?)")
                        .bind(format!("kelas {i}"))
                        .execute(&pool)
                        .await
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap().expect("no SQLITE_BUSY");
        }
    };
    let (made, ()) = tokio::join!(
        backup::create(pool, data_dir, Kind::Harian, MORNING),
        writes
    );
    let tmp = tempfile::tempdir().unwrap();
    let copy = database_in(&made.unwrap(), tmp.path()).await;
    let check: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&copy)
        .await
        .unwrap();
    assert_eq!(check, "ok");
    assert_eq!(count(pool, "SELECT COUNT(*) FROM classes").await, 200);
}

/// A data folder whose database is at an old version, as an older program left it.
async fn old_database(version: i64) -> (tempfile::TempDir, DataDir) {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data"));
    data_dir.ensure().unwrap();
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&data_dir.db_path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal),
        )
        .await
        .unwrap();
    sqlx::migrate!().run_to(version, &pool).await.unwrap();
    pool.close().await;
    (tmp, data_dir)
}

const VERSION: &str = "SELECT MAX(version) FROM _sqlx_migrations";

#[tokio::test]
async fn backup_before_migration() {
    for old in [4, 3, 1] {
        let (tmp, data_dir) = old_database(old).await;
        let pool = db::connect(&data_dir).await.unwrap();
        assert_eq!(count(&pool, VERSION).await, 5);
        let list = backup::list(&data_dir).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].kind, Kind::Migrasi);
        let zip = data_dir.backups.join(&list[0].name);
        assert_eq!(manifest(&zip)["migration"], old);
        let copy = database_in(&zip, tmp.path()).await;
        assert_eq!(count(&copy, VERSION).await, old);
        pool.close().await;

        // Up to date: nothing more to save.
        db::connect(&data_dir).await.unwrap().close().await;
        assert_eq!(backup::list(&data_dir).unwrap().len(), 1);
    }

    // A new database has nothing to save.
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data"));
    data_dir.ensure().unwrap();
    db::connect(&data_dir).await.unwrap().close().await;
    assert!(backup::list(&data_dir).unwrap().is_empty());
}

#[tokio::test]
async fn no_migration_without_its_backup() {
    let (_tmp, data_dir) = old_database(3).await;
    fs::remove_dir_all(&data_dir.backups).unwrap();
    fs::write(&data_dir.backups, "x").unwrap();
    let error = db::connect(&data_dir).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Backup sebelum migrasi gagal, jadi database tidak diubah."
    );
    let pool = SqlitePoolOptions::new()
        .connect_with(SqliteConnectOptions::new().filename(&data_dir.db_path))
        .await
        .unwrap();
    assert_eq!(count(&pool, VERSION).await, 3);
}

#[tokio::test]
async fn newer_database_is_refused_with_a_clear_message() {
    let (_tmp, data_dir) = old_database(3).await;
    let pool = SqlitePoolOptions::new()
        .connect_with(SqliteConnectOptions::new().filename(&data_dir.db_path))
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO _sqlx_migrations(version, description, success, checksum, execution_time) \
         VALUES (99, 'nanti', 1, x'00', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let before = fs::read(&data_dir.db_path).unwrap();

    let error = db::connect(&data_dir).await.unwrap_err();

    assert_eq!(
        error.to_string(),
        "Database ini dibuat oleh versi program yang lebih baru. Pakai program versi terbaru."
    );
    assert_eq!(fs::read(&data_dir.db_path).unwrap(), before);
    assert!(backup::list(&data_dir).unwrap().is_empty());
}

const NOT_FOUND: &str =
    "Folder backup kedua tidak ditemukan. Pasang flashdisk-nya, atau simpan ulang foldernya.";
const MARKER: &str = ".openrustsimponpes-backup";

async fn stored(pool: &SqlitePool, key: &str) -> Option<String> {
    sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await
        .unwrap()
}

/// An app whose second folder is `<tempdir>/usb`.
async fn with_second_folder() -> (TestApp, tempfile::TempDir, PathBuf, i64) {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let stick = tempfile::tempdir().unwrap();
    let folder = stick.path().join("usb");
    fs::create_dir(&folder).unwrap();
    backup::set_second_folder(&app.state.pool, admin, folder.to_str().unwrap())
        .await
        .unwrap();
    (app, stick, folder, admin)
}

#[tokio::test]
async fn a_missed_copy_is_made_later_the_same_day() {
    let (app, stick, folder, _) = with_second_folder().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    let pulled = stick.path().join("pulled");
    fs::rename(&folder, &pulled).unwrap();
    let run = |hour| backup::run_daily(&app.state.pool, data_dir, MORNING + Duration::hours(hour));

    run(0).await.unwrap();
    run(1).await.unwrap();
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.second_error.as_deref(), Some(NOT_FOUND));
    assert!(!folder.exists());

    fs::rename(&pulled, &folder).unwrap();
    run(2).await.unwrap();

    let name = "openrustsimponpes-20260301-100000-harian.zip";
    assert_eq!(zips(&data_dir.backups), [name]);
    assert_eq!(zips(&folder), [name]);
    assert!(folder.join("uploads/bukti/a.jpg").exists());
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.second_error, None);

    // Also when the copy disappeared without an error being known.
    fs::remove_file(folder.join(name)).unwrap();
    run(3).await.unwrap();
    assert_eq!(zips(&folder), [name]);
    assert_eq!(zips(&data_dir.backups), [name]);
}

#[tokio::test]
async fn nothing_is_written_without_the_right_marker() {
    let (app, _stick, folder, _) = with_second_folder().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    let id = stored(&app.state.pool, "backup_second_id").await.unwrap();
    assert_eq!(fs::read_to_string(folder.join(MARKER)).unwrap(), id);

    // The empty folder a drive leaves where it was mounted, and another drive.
    for held in [None, Some("orang lain")] {
        fs::remove_file(folder.join(MARKER)).ok();
        if let Some(held) = held {
            fs::write(folder.join(MARKER), held).unwrap();
        }
        let before = names(&folder);
        backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
            .await
            .unwrap();
        assert_eq!(names(&folder), before);
        let status = backup::status(&app.state.pool).await.unwrap();
        assert_eq!(status.second_error.as_deref(), Some(NOT_FOUND));
    }
}

#[tokio::test]
async fn a_folder_of_another_installation_is_refused() {
    let (first, _stick, folder, _) = with_second_folder().await;
    let id = stored(&first.state.pool, "backup_second_id").await.unwrap();
    let other = TestApp::new().await;
    let admin = other.create_user("admin", "rahasia123", &["admin"]).await;
    let path = folder.to_str().unwrap();

    // Without backups in it, the folder may change hands.
    backup::set_second_folder(&other.state.pool, admin, path)
        .await
        .unwrap();
    let other_id = stored(&other.state.pool, "backup_second_id").await.unwrap();
    assert_ne!(other_id, id);
    assert_eq!(fs::read_to_string(folder.join(MARKER)).unwrap(), other_id);

    backup::create(
        &other.state.pool,
        &other.state.data_dir,
        Kind::Harian,
        MORNING,
    )
    .await
    .unwrap();
    let admin: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = 'admin'")
        .fetch_one(&first.state.pool)
        .await
        .unwrap();
    let error = backup::set_second_folder(&first.state.pool, admin, path)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Folder ini sudah dipakai pemasangan lain. Pilih folder lain."
    );
    assert_eq!(fs::read_to_string(folder.join(MARKER)).unwrap(), other_id);
    // Its own folder, as saved again or after a restore on a new PC, is fine.
    let admin: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = 'admin'")
        .fetch_one(&other.state.pool)
        .await
        .unwrap();
    backup::set_second_folder(&other.state.pool, admin, path)
        .await
        .unwrap();
    assert_eq!(
        stored(&other.state.pool, "backup_second_id").await.unwrap(),
        other_id
    );
}

#[tokio::test]
async fn an_unreadable_second_folder_setting_is_an_error() {
    let (app, _stick, folder, _) = with_second_folder().await;
    sqlx::query("UPDATE app_settings SET value = x'ff' WHERE key = 'backup_second_folder'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let made = backup::create(&app.state.pool, &app.state.data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    assert!(made.exists());
    assert!(zips(&folder).is_empty());
    assert!(
        stored(&app.state.pool, "backup_second_error")
            .await
            .is_some()
    );
}

/// Photos that cannot be backed up: a link to itself fails when looked at, the
/// memory of the process when read, and a link to a drive that is gone leads
/// nowhere.
#[cfg(target_os = "linux")]
fn broken_photos(data_dir: &DataDir) -> [PathBuf; 3] {
    use std::os::unix::fs::symlink;
    let folder = data_dir.uploads.join("bukti");
    fs::create_dir_all(&folder).unwrap();
    let links = ["lingkar.jpg", "memori.jpg", "putus.jpg"].map(|name| folder.join(name));
    symlink("lingkar.jpg", &links[0]).unwrap();
    symlink("/proc/self/mem", &links[1]).unwrap();
    symlink("/tidak/ada", &links[2]).unwrap();
    links
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unreadable_photo_does_not_stop_the_backup() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    photo(data_dir, "bukti/z.jpg", b"foto terakhir");
    let links = broken_photos(data_dir);

    let made = backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();

    assert!(made.exists());
    let mirror = data_dir.backups.join("uploads/bukti");
    assert_eq!(names(&mirror), ["a.jpg", "z.jpg"]);
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.last_error, None);
    let problem = status.photo_error.unwrap();
    assert!(
        problem.starts_with("3 foto tidak bisa dibackup"),
        "{problem}"
    );

    for link in links {
        fs::remove_file(link).unwrap();
    }
    backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.photo_error, None);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_full_backup_says_which_photos_it_lacks() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    photo(data_dir, "bukti/z.jpg", b"foto terakhir");
    broken_photos(data_dir);

    let zip = backup::create(&app.state.pool, data_dir, Kind::Lengkap, MORNING)
        .await
        .unwrap();

    assert_eq!(
        entries(&zip),
        [
            "data.db",
            "manifest.json",
            "uploads/bukti/a.jpg",
            "uploads/bukti/z.jpg"
        ]
    );
    assert_eq!(entry(&zip, "uploads/bukti/z.jpg"), b"foto terakhir");
    let status = backup::status(&app.state.pool).await.unwrap();
    assert!(status.photo_error.is_some());
}

#[tokio::test]
async fn photos_that_cannot_reach_the_second_folder_do_not_stop_the_copy() {
    let (app, _stick, folder, _) = with_second_folder().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    fs::write(folder.join("uploads"), "x").unwrap();

    backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();

    assert_eq!(zips(&folder).len(), 1);
    let status = backup::status(&app.state.pool).await.unwrap();
    assert!(status.second_error.unwrap().contains("foto"));
    assert_eq!(status.photo_error, None);
}

#[tokio::test]
async fn a_photo_problem_does_not_stop_a_migration() {
    let (_tmp, data_dir) = old_database(3).await;
    fs::write(data_dir.backups.join("uploads"), "x").unwrap();
    photo(&data_dir, "bukti/a.jpg", b"foto");
    let pool = db::connect(&data_dir).await.unwrap();
    assert_eq!(count(&pool, VERSION).await, 5);
    assert!(stored(&pool, "backup_photo_error").await.is_some());
}

/// Makes a file look as if it was last written `hours` ago.
fn aged(path: &Path, hours: u64) {
    fs::write(path, "sisa").unwrap();
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(then)
        .unwrap();
}

#[tokio::test]
async fn only_old_leftovers_are_removed() {
    let (app, _stick, folder, _) = with_second_folder().await;
    let data_dir = &app.state.data_dir;
    photo(data_dir, "bukti/a.jpg", b"foto");
    let hex = "0123456789abcdef0123456789abcdef";
    let mirrors = [
        data_dir.backups.join("uploads/bukti"),
        folder.join("uploads/bukti"),
    ];
    let mut old = Vec::new();
    let mut stay = Vec::new();
    for place in [&data_dir.backups, &folder] {
        old.push(place.join(format!("openrustsimponpes-harian-{hex}.tmp")));
        // A process that is still ending may be writing this one.
        stay.push((
            place.join(format!("openrustsimponpes-migrasi-{hex}.tmp")),
            23,
        ));
        // Not names the program gives.
        for name in [
            "openrustsimponpes-harian.tmp",
            "openrustsimponpes-catatan-0123456789abcdef0123456789abcdef.tmp",
            "openrustsimponpes-harian-0123.tmp",
            "catatan.tmp",
        ] {
            stay.push((place.join(name), 48));
        }
    }
    for mirror in &mirrors {
        fs::create_dir_all(mirror).unwrap();
        old.push(mirror.join(format!("openrustsimponpes-foto-{hex}.tmp")));
    }
    for path in &old {
        aged(path, 25);
    }
    for (path, hours) in &stay {
        aged(path, *hours);
    }

    backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();

    for path in old {
        assert!(!path.exists(), "{}", path.display());
    }
    for (path, _) in stay {
        assert!(path.exists(), "{}", path.display());
    }
}

#[tokio::test]
async fn a_folder_that_cannot_be_listed_is_reported_and_not_backed_up_to() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    fs::remove_dir_all(&data_dir.backups).unwrap();
    fs::write(&data_dir.backups, "x").unwrap();

    let status = backup::status(&app.state.pool).await.unwrap();
    assert!(status.last_error.unwrap().contains("gagal membaca"));

    // No backup is even begun: that would fail on the temporary folder first.
    fs::remove_dir_all(&data_dir.tmp).unwrap();
    fs::write(&data_dir.tmp, "x").unwrap();
    let error = backup::run_daily(&app.state.pool, data_dir, MORNING)
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("gagal membaca"), "{error:#}");
}

#[tokio::test]
async fn a_backup_from_the_future_does_not_count() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    // The clock was wrong, once by hours and once by decades.
    for ahead in [Duration::hours(3), Duration::days(365 * 70)] {
        backup::create(&app.state.pool, data_dir, Kind::Harian, MORNING + ahead)
            .await
            .unwrap();
    }
    backup::run_daily(&app.state.pool, data_dir, MORNING)
        .await
        .unwrap();
    assert_eq!(backup::list(data_dir).unwrap().len(), 3);
    let status = backup::status(&app.state.pool).await.unwrap();
    assert_eq!(status.last_ok, Some(datetime!(2026-03-01 13:00)));
}
