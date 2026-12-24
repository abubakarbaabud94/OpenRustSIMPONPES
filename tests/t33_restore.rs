mod common;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use futures_util::StreamExt;
use openrustsimponpes::backup::restore::{self, Applied, Moment, RestoreError};
use openrustsimponpes::backup::{self, Kind};
use openrustsimponpes::config::DataDir;
use openrustsimponpes::finance::{billing, settings as app_settings};
use openrustsimponpes::server::{self, Lifecycle, ServeOptions};
use openrustsimponpes::wa::{settings, worker};
use openrustsimponpes::{db, lock};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const PASSWORD: &str = "rahasia123";
/// 10:00 in WIB.
const MORNING: OffsetDateTime = datetime!(2026-03-01 03:00 UTC);
const MAYBE_SENT: &str = "Dari backup yang dipulihkan. Mungkin sudah pernah terkirim.";
const RESTORED: &str = "WhatsApp dipindah ke mode Manual supaya pesan lama tidak terkirim ulang.";
const CANCELLED: &str = "Pemulihan dibatalkan. Data lama tetap dipakai. Sebabnya:";
/// For tests in which the old database never becomes free.
const SHORT: Duration = Duration::from_millis(400);

/// An installation with an admin who is logged in, a santri and a photo.
async fn pondok() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    let res = app.login("admin", PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "login");
    app.create_santri("001", "Ahmad", "L", Some("1A")).await;
    put_photo(&app.state.data_dir, "bukti/a.jpg", b"foto a");
    app
}

fn put_photo(data_dir: &DataDir, name: &str, content: &[u8]) {
    let path = data_dir.uploads.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

async fn full_backup(app: &TestApp) -> PathBuf {
    let made = backup::create(&app.state.pool, &app.state.data_dir, Kind::Lengkap, MORNING)
        .await
        .unwrap();
    // The server empties data/tmp, where it is made.
    let kept = app.state.data_dir.root.join(made.file_name().unwrap());
    fs::rename(made, &kept).unwrap();
    kept
}

async fn one<T>(pool: &SqlitePool, sql: &'static str) -> T
where
    T: Send + Unpin + for<'r> sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn run(pool: &SqlitePool, sql: &'static str) {
    sqlx::raw_sql(sql).execute(pool).await.unwrap();
}

async fn set(pool: &SqlitePool, key: &str, value: &str) {
    let mut conn = pool.acquire().await.unwrap();
    app_settings::set_in(&mut conn, key, value).await.unwrap();
}

const NIS: &str = "SELECT group_concat(nis) FROM (SELECT nis FROM santri ORDER BY nis)";
const WAITING: &str = "SELECT COUNT(*) FROM wa_outbox WHERE status = 'menunggu'";

async fn queue(pool: &SqlitePool, number: &str) {
    sqlx::query(
        "INSERT INTO wa_outbox(kind, priority, to_number, body, params, next_attempt_at, \
         queued_at, created_at) VALUES ('konfirmasi', 2, ?1, 'Terima kasih', '[]', ?2, ?2, ?2)",
    )
    .bind(number)
    .bind(db::timestamp(OffsetDateTime::now_utc()).unwrap())
    .execute(pool)
    .await
    .unwrap();
}

fn kinds(data_dir: &DataDir) -> Vec<Kind> {
    let list = backup::list(data_dir).unwrap();
    list.into_iter().map(|entry| entry.kind).collect()
}

fn entry(zip: &Path, name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    let mut bytes = Vec::new();
    let mut entry = archive.by_name(name).unwrap();
    entry.read_to_end(&mut bytes).unwrap();
    bytes
}

fn write_zip(path: &Path, parts: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

/// Opens a database file on its own.
async fn open(path: &Path) -> SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(false);
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap()
}

/// The database with something done to it.
async fn changed(database: &[u8], sql: &'static str) -> Vec<u8> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("ubah.db");
    fs::write(&path, database).unwrap();
    let pool = open(&path).await;
    run(&pool, sql).await;
    pool.close().await;
    fs::read(path).unwrap()
}

async fn assert_whole(pool: &SqlitePool) {
    assert_eq!(one::<String>(pool, "PRAGMA integrity_check").await, "ok");
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for item in fs::read_dir(from).unwrap() {
        let item = item.unwrap();
        let target = to.join(item.file_name());
        if item.file_type().unwrap().is_dir() {
            copy_tree(&item.path(), &target);
        } else {
            fs::copy(item.path(), target).unwrap();
        }
    }
}

fn raw_copies(data_dir: &DataDir) -> Vec<PathBuf> {
    let folders = fs::read_dir(&data_dir.backups).unwrap();
    let paths = folders.map(|item| item.unwrap().path());
    paths
        .filter(|path| {
            let name = path.file_name().unwrap().to_str().unwrap();
            name.starts_with("rusak-")
        })
        .collect()
}

fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(text), "{text}: {}", res.body);
}

fn assert_goes_to(res: &TestResponse, path: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], path);
}

/// The id in the form that confirms.
fn staging_id(page: &str) -> String {
    let (_, rest) = page.split_once(r#"name="id" value=""#).expect("an id");
    rest.split('"').next().unwrap().to_owned()
}

/// Through the pages, up to the restart.
async fn confirm_on_page(app: &TestApp) -> TestResponse {
    let page = app.get("/backup/pulihkan").await;
    let id = staging_id(&page.body);
    let fields = [("id", id.as_str()), ("kata", "PULIHKAN")];
    app.post_form("/backup/pulihkan/konfirmasi", &fields).await
}

#[tokio::test]
async fn round_trip() {
    let mut app = pondok().await;
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    run(&app.state.pool, "UPDATE users SET password_hash = 'x'").await;
    app.create_santri("002", "Baru", "P", None).await;
    fs::remove_file(data_dir.uploads.join("bukti/a.jpg")).unwrap();
    put_photo(&data_dir, "bukti/b.jpg", b"foto b");

    let summary = restore::stage(&data_dir, &zip).await.unwrap();
    assert_eq!(summary.created, MORNING);
    assert_eq!(summary.app_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(summary.pondok, "Pondok Uji");
    assert_eq!((summary.santri, summary.photos), (1, 1));
    assert_eq!((summary.payments, summary.setoran), (0, 0));
    assert_eq!(one::<String>(&app.state.pool, NIS).await, "001,002");
    restore::confirm(&data_dir).unwrap();
    let applied = app.restart().await.expect("restored");

    assert_eq!(one::<String>(&app.state.pool, NIS).await, "001");
    assert_whole(&app.state.pool).await;
    let photo = |name: &str| fs::read(data_dir.uploads.join(name)).unwrap();
    assert_eq!(photo("bukti/a.jpg"), b"foto a");
    assert_eq!(photo("bukti/b.jpg"), b"foto b", "no photo is removed");
    assert!(!data_dir.restore.exists());
    // The data of before is in the backup made on the way.
    assert_eq!(kinds(&data_dir), [Kind::Pemulihan]);
    let kept = data_dir.backups.join(&applied.kept);
    let copy = data_dir.tmp.join("lama.db");
    fs::write(&copy, entry(&kept, "data.db")).unwrap();
    let copy = open(&copy).await;
    assert_eq!(one::<String>(&copy, NIS).await, "001,002");

    // The session of before is in the backup too, but no longer counts.
    assert_goes_to(&app.get("/").await, "/login");
    assert_goes_to(&app.login("admin", PASSWORD).await, "/");
    assert_shows(&app.get("/").await, RESTORED);
}

#[tokio::test]
async fn no_photo_is_replaced() {
    let mut app = pondok().await;
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    put_photo(&data_dir, "bukti/a.jpg", b"lain");
    // Known only to the mirror.
    fs::create_dir_all(data_dir.backups.join("uploads/bukti")).unwrap();
    fs::write(data_dir.backups.join("uploads/bukti/c.jpg"), b"foto c").unwrap();
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();
    app.restart().await.expect("restored");
    let photo = |name: &str| fs::read(data_dir.uploads.join(name)).unwrap();
    assert_eq!(photo("bukti/a.jpg"), b"lain");
    assert_eq!(photo("bukti/c.jpg"), b"foto c");
}

/// Credentials that would work, so that only the mode keeps anything back.
async fn api_mode(pool: &SqlitePool) {
    for (key, value) in [
        ("wa_mode", "api"),
        ("wa_token", "EAAGm0PX4ZCpsBAKZC9"),
        ("wa_phone_number_id", "1234567890"),
        ("wa_app_secret", "rahasiaaplikasi"),
        ("wa_verify_token", "verifikasi"),
    ] {
        set(pool, key, value).await;
    }
}

#[tokio::test]
async fn nothing_is_sent_after_restore() {
    let mut app = pondok().await;
    api_mode(&app.state.pool).await;
    for number in ["6281200000001", "6281200000002", "6281200000003"] {
        queue(&app.state.pool, number).await;
    }
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();
    // The live database is left alone until then.
    assert_eq!(one::<i64>(&app.state.pool, WAITING).await, 3);
    let mode = settings::mode(&app.state.pool).await.unwrap();
    assert_eq!(mode, settings::Mode::Api);
    app.restart().await.expect("restored");

    let pool = &app.state.pool;
    let mode = settings::mode(pool).await.unwrap();
    assert_eq!(mode, settings::Mode::Manual);
    assert_eq!(one::<i64>(pool, WAITING).await, 0);
    let failed: Vec<(String, String)> = sqlx::query_as("SELECT status, last_error FROM wa_outbox")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(failed, vec![("gagal".into(), MAYBE_SENT.into()); 3]);
    let now = OffsetDateTime::now_utc();
    billing::generate_due(pool, now.date()).await.unwrap();
    worker::tick(pool, app.wa.as_ref(), now).await.unwrap();
    // Not even if somebody turns the API on again.
    set(pool, "wa_mode", "api").await;
    worker::tick(pool, app.wa.as_ref(), now).await.unwrap();
    assert!(app.wa.sent().is_empty());
}

#[tokio::test]
async fn bad_files_are_refused() {
    let app = pondok().await;
    let good = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    let database = entry(&good, "data.db");
    let manifest = entry(&good, "manifest.json");
    let truncated = &database[..database.len() / 2];
    let newer = changed(
        &database,
        "INSERT INTO _sqlx_migrations(version, description, success, checksum, execution_time) \
         VALUES (99, 'nanti', 1, x'00', 0)",
    )
    .await;
    let other = changed(
        &database,
        "UPDATE _sqlx_migrations SET checksum = x'00' WHERE version = 2",
    )
    .await;
    let gap = changed(&database, "DELETE FROM _sqlx_migrations WHERE version = 2").await;
    let trigger = changed(
        &database,
        "CREATE TRIGGER t AFTER INSERT ON users BEGIN DELETE FROM users; END",
    )
    .await;
    let view = changed(&database, "CREATE VIEW v AS SELECT * FROM users").await;
    let orphan = changed(&database, "UPDATE santri SET class_id = 999").await;
    let not_set_up = changed(&database, "DELETE FROM pondok_profile").await;
    let foreign = changed(&database, "DROP TABLE _sqlx_migrations").await;

    let work = tempfile::tempdir().unwrap();
    let file = work.path().join("unggahan.zip");
    let database_path = data_dir.db_path.clone();
    let live = || {
        let read = |side: &str| fs::read(format!("{}{side}", database_path.display())).unwrap();
        (read(""), read("-wal"))
    };
    let before = live();
    let check = async |what: &str, expected: &str| {
        let error = restore::stage(&data_dir, &file).await.expect_err(what);
        assert!(!matches!(error, RestoreError::Internal(_)), "{what}");
        assert!(error.to_string().contains(expected), "{what}: {error}");
        assert!(live() == before, "{what}: the current data changed");
        assert!(!data_dir.restore.exists(), "{what}: something is left");
        assert!(restore::confirm(&data_dir).is_err(), "{what}");
    };

    for text in ["", "P", "ini bukan zip"] {
        fs::write(&file, text).unwrap();
        check("text", "Ini bukan file backup").await;
    }
    let whole = fs::read(&good).unwrap();
    fs::write(&file, &whole[..whole.len() / 2]).unwrap();
    check("half a zip", "rusak atau tidak lengkap").await;
    // Flipped inside the packed photo, which is stored as it is.
    let mut flipped = whole.clone();
    let at = flipped.windows(6).position(|part| part == b"foto a");
    flipped[at.unwrap()] ^= 1;
    fs::write(&file, &flipped).unwrap();
    check("a changed byte", "rusak atau tidak lengkap").await;

    let manifest_of = |app: &str| {
        format!(r#"{{"app":"{app}","app_version":"1","created_at":"2026-03-01T03:00:00Z"}}"#)
    };
    let other_app = manifest_of("lain");
    type Case<'a> = (&'a str, &'a [(&'a str, &'a [u8])], &'a str);
    let cases: [Case; 17] = [
        ("empty", &[], "Tidak ada data.db"),
        (
            "no database",
            &[("manifest.json", &manifest)],
            "Tidak ada data.db",
        ),
        (
            "no manifest",
            &[("data.db", &database)],
            "Tidak ada manifest.json",
        ),
        (
            "other app",
            &[
                ("data.db", &database),
                ("manifest.json", other_app.as_bytes()),
            ],
            "bukan data pondok",
        ),
        (
            "truncated",
            &[("data.db", truncated), ("manifest.json", &manifest)],
            "Database di dalam backup ini rusak",
        ),
        (
            "text as database",
            &[("data.db", b"halo"), ("manifest.json", &manifest)],
            "Database di dalam backup ini rusak",
        ),
        (
            "newer",
            &[("data.db", &newer), ("manifest.json", &manifest)],
            "versi program yang lebih baru",
        ),
        (
            "other checksum",
            &[("data.db", &other), ("manifest.json", &manifest)],
            "Susunan database",
        ),
        (
            "a migration left out",
            &[("data.db", &gap), ("manifest.json", &manifest)],
            "Susunan database",
        ),
        (
            "trigger",
            &[("data.db", &trigger), ("manifest.json", &manifest)],
            "trigger atau view",
        ),
        (
            "view",
            &[("data.db", &view), ("manifest.json", &manifest)],
            "trigger atau view",
        ),
        (
            "orphan",
            &[("data.db", &orphan), ("manifest.json", &manifest)],
            "Database di dalam backup ini rusak",
        ),
        (
            "not set up",
            &[("data.db", &not_set_up), ("manifest.json", &manifest)],
            "bukan data pondok",
        ),
        (
            "foreign database",
            &[("data.db", &foreign), ("manifest.json", &manifest)],
            "bukan data pondok",
        ),
        (
            "leads out",
            &[
                ("data.db", &database),
                ("manifest.json", &manifest),
                ("../x", b"x"),
            ],
            "tidak dikenal: ../x",
        ),
        (
            "leads out below uploads",
            &[
                ("data.db", &database),
                ("manifest.json", &manifest),
                ("uploads/../../x", b"x"),
            ],
            "tidak dikenal",
        ),
        (
            "a marker of its own",
            &[
                ("data.db", &database),
                ("manifest.json", &manifest),
                ("siap", b""),
            ],
            "tidak dikenal: siap",
        ),
    ];
    for (what, parts, expected) in cases {
        write_zip(&file, parts);
        check(what, expected).await;
    }

    let mut zip = ZipWriter::new(File::create(&file).unwrap());
    let options = SimpleFileOptions::default();
    for (name, content) in [("data.db", &database), ("manifest.json", &manifest)] {
        zip.start_file(name, options).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.add_symlink("uploads/a.jpg", "/etc/passwd", options)
        .unwrap();
    zip.finish().unwrap();
    check("symlink", "tidak dikenal: uploads/a.jpg").await;

    // And the good one still works.
    fs::copy(&good, &file).unwrap();
    restore::stage(&data_dir, &file).await.unwrap();
    assert!(live() == before);
}

#[tokio::test]
async fn older_backup_is_migrated() {
    for version in [3, 1] {
        let mut app = pondok().await;
        let data_dir = app.state.data_dir.clone();
        let old = data_dir.tmp.join("lama.db");
        let options = SqliteConnectOptions::new()
            .filename(&old)
            .create_if_missing(true)
            // Also one that was zipped by hand.
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePool::connect_with(options).await.unwrap();
        sqlx::migrate!().run_to(version, &pool).await.unwrap();
        run(
            &pool,
            "INSERT INTO pondok_profile(id, name, created_at) \
             VALUES (1, 'Pondok Lama', '2026-01-01T00:00:00Z'); \
             INSERT INTO santri(nis, full_name, gender, created_at, updated_at) \
             VALUES ('900', 'Lama', 'L', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        )
        .await;
        pool.close().await;
        let manifest = br#"{"app":"openrustsimponpes","app_version":"0.0.1","created_at":"2026-01-02T00:00:00Z"}"#;
        let zip = data_dir.root.join("lama.zip");
        let parts: [(&str, &[u8]); 2] = [
            ("data.db", &fs::read(&old).unwrap()),
            ("manifest.json", manifest),
        ];
        write_zip(&zip, &parts);

        let summary = restore::stage(&data_dir, &zip).await.unwrap();
        assert_eq!(summary.pondok, "Pondok Lama");
        restore::confirm(&data_dir).unwrap();
        app.restart().await.expect("restored");
        let pool = &app.state.pool;
        assert_eq!(
            one::<i64>(pool, "SELECT MAX(version) FROM _sqlx_migrations").await,
            4
        );
        assert_eq!(one::<String>(pool, NIS).await, "900");
        assert_whole(pool).await;
    }
}

/// A data folder as a power cut left it while the program ran, with changes
/// that are only in the write-ahead log, and with a confirmed restore.
async fn confirmed(root: &Path) -> DataDir {
    let app = pondok().await;
    put_photo(&app.state.data_dir, "bukti/a2.jpg", b"foto a2");
    let zip = full_backup(&app).await;
    let live = &app.state.data_dir;
    fs::remove_dir_all(live.uploads.join("bukti")).unwrap();
    app.create_santri("002", "Baru", "P", None).await;
    restore::stage(live, &zip).await.unwrap();
    restore::confirm(live).unwrap();
    // While the pool is open, so that the log is not emptied.
    copy_tree(&live.root, root);
    let data_dir = DataDir::new(root.to_path_buf());
    let log = fs::metadata(root.join("data.db-wal")).unwrap().len();
    assert!(log > 0, "the log has something");
    data_dir
}

#[tokio::test]
async fn crash_at_every_step() {
    let tmp = tempfile::tempdir().unwrap();
    let start = tmp.path().join("awal");
    confirmed(&start).await;
    for moment in Moment::ALL {
        let root = tmp.path().join(format!("{moment:?}"));
        copy_tree(&start, &root);
        let data_dir = DataDir::new(root);
        let wait = Duration::from_secs(5);
        let stopped = restore::apply_with(&data_dir, MORNING, wait, None, Some(moment))
            .await
            .unwrap();
        assert_eq!(stopped, None, "{moment:?}");
        assert!(data_dir.restore.exists(), "{moment:?}");
        // Twice, as the power may fail again. If the database was replaced, this
        // one already gets to the end.
        let second = restore::apply_with(&data_dir, MORNING, wait, None, Some(moment))
            .await
            .unwrap();
        assert_eq!(second.is_some(), moment == Moment::DatabaseReplaced);

        let third = restore::apply_pending(&data_dir, MORNING).await.unwrap();
        // The marker is gone last: then all was done, and only cleaning is left.
        assert_eq!(
            second.or(third).is_some(),
            moment != Moment::MarkerRemoved,
            "{moment:?}"
        );
        assert!(!data_dir.restore.exists(), "{moment:?}");
        for side in ["data.db-wal", "data.db-shm", "data.db-journal"] {
            assert!(!data_dir.root.join(side).exists(), "{moment:?} {side}");
        }
        assert!(!data_dir.root.join("pemulihan.txt").exists(), "{moment:?}");
        let pool = db::connect(&data_dir).await.unwrap();
        assert_whole(&pool).await;
        assert_eq!(one::<String>(&pool, NIS).await, "001", "{moment:?}");
        for (name, content) in [("a.jpg", "foto a"), ("a2.jpg", "foto a2")] {
            let photo = fs::read_to_string(data_dir.uploads.join("bukti").join(name));
            assert_eq!(photo.unwrap(), content, "{moment:?}");
        }
        pool.close().await;
        // One backup, except when each run failed before it was written down.
        let backups = backup::list(&data_dir).unwrap();
        let expected = if moment == Moment::BackupMade { 3 } else { 1 };
        assert_eq!(backups.len(), expected, "{moment:?}");
        for backup in backups {
            assert_eq!(backup.kind, Kind::Pemulihan);
            let copy = data_dir.root.join("salinan.db");
            fs::write(&copy, entry(&data_dir.backups.join(backup.name), "data.db")).unwrap();
            let copy = open(&copy).await;
            assert_eq!(one::<String>(&copy, NIS).await, "001,002", "{moment:?}");
            copy.close().await;
        }
    }
}

#[tokio::test]
async fn unconfirmed_restore_is_forgotten_at_start() {
    let mut app = pondok().await;
    let zip = full_backup(&app).await;
    app.create_santri("002", "Baru", "P", None).await;
    let data_dir = app.state.data_dir.clone();
    restore::stage(&data_dir, &zip).await.unwrap();
    assert_eq!(app.restart().await, None);
    assert_eq!(one::<String>(&app.state.pool, NIS).await, "001,002");
    assert!(!data_dir.restore.exists());
    assert!(backup::list(&data_dir).unwrap().is_empty());
    assert!(restore::confirm(&data_dir).is_err());
    assert!(!app.get("/").await.body.contains(CANCELLED));
}

#[tokio::test]
async fn a_confirmed_restore_is_not_replaced() {
    let app = pondok().await;
    let data_dir = app.state.data_dir.clone();
    let first = data_dir.root.join("pertama.zip");
    fs::rename(full_backup(&app).await, &first).unwrap();
    app.create_santri("002", "Baru", "P", None).await;
    let second = full_backup(&app).await;

    // An unconfirmed one is.
    restore::stage(&data_dir, &second).await.unwrap();
    let summary = restore::stage(&data_dir, &first).await.unwrap();
    assert_eq!(summary.santri, 1);
    restore::confirm(&data_dir).unwrap();

    let error = restore::stage(&data_dir, &second).await.unwrap_err();
    assert!(matches!(error, RestoreError::Confirmed), "{error:?}");
    let res = app.post_form("/backup/pulihkan/batal", &[]).await;
    assert_shows(&res, "sudah dikonfirmasi");
    let staged = open(&data_dir.restore.join("data.db")).await;
    assert_eq!(one::<String>(&staged, NIS).await, "001");
}

/// A request or a task of before the restart that still has the database open.
#[tokio::test]
async fn a_late_connection_cancels_the_restore() {
    let mut app = pondok().await;
    let zip = full_backup(&app).await;
    app.create_santri("002", "Baru", "P", None).await;
    let data_dir = app.state.data_dir.clone();
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();

    let applied = restore::apply_with(&data_dir, MORNING, SHORT, None, None).await;
    assert_eq!(applied.unwrap(), None);
    assert!(!data_dir.restore.exists(), "the marker is gone");
    // The late one can go on, in the database that is still there.
    app.create_santri("003", "Terlambat", "L", None).await;
    assert_eq!(app.restart().await, None, "not tried again");
    assert_eq!(one::<String>(&app.state.pool, NIS).await, "001,002,003");
    assert_whole(&app.state.pool).await;

    for page in ["/", "/backup"] {
        let res = app.get(page).await;
        assert_shows(&res, CANCELLED);
        assert_shows(&res, "masih dipakai pekerjaan lain");
    }
    let res = app.post_form("/backup/pulihkan/tutup", &[]).await;
    assert_goes_to(&res, "/");
    assert!(!app.get("/").await.body.contains(CANCELLED));
}

#[tokio::test]
async fn a_late_connection_is_waited_for() {
    let app = pondok().await;
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();
    let pool = app.state.pool.clone();
    let late = tokio::spawn(async move {
        let held = pool.acquire().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        sqlx::query("INSERT INTO classes(name) VALUES ('Terlambat')")
            .execute(&pool)
            .await
            .unwrap();
        drop(held);
        pool.close().await;
        Instant::now()
    });
    let applied = restore::apply_pending(&data_dir, MORNING).await.unwrap();
    assert!(applied.is_some());
    assert!(
        late.await.unwrap() <= Instant::now(),
        "only after it closed"
    );
    let pool = db::connect(&data_dir).await.unwrap();
    assert_whole(&pool).await;
    let late = "SELECT COUNT(*) FROM classes WHERE name = 'Terlambat'";
    assert_eq!(one::<i64>(&pool, late).await, 0);
}

/// Work of the server cycle before this one may still write. That belongs to
/// the old data, so it must be in the backup that is made of it.
#[tokio::test]
async fn what_late_work_wrote_is_in_the_backup_of_the_old_data() {
    let app = pondok().await;
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();
    let mut held = app.state.pool.acquire().await.unwrap();
    let late = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        sqlx::query("INSERT INTO classes(name) VALUES ('Terlambat')")
            .execute(&mut *held)
            .await
            .unwrap();
    });
    let old = Some(&app.state.pool);
    let wait = Duration::from_secs(30);
    let applied = restore::apply_with(&data_dir, MORNING, wait, old, None)
        .await
        .unwrap()
        .expect("restored");
    late.await.unwrap();

    let late = "SELECT COUNT(*) FROM classes WHERE name = 'Terlambat'";
    let pool = db::connect(&data_dir).await.unwrap();
    assert_whole(&pool).await;
    assert_eq!(one::<i64>(&pool, late).await, 0);
    let copy = data_dir.tmp.join("lama.db");
    let kept = data_dir.backups.join(applied.kept);
    fs::write(&copy, entry(&kept, "data.db")).unwrap();
    assert_eq!(one::<i64>(&open(&copy).await, late).await, 1);
}

/// The ways in which the current database may be damaged.
fn damage(data_dir: &DataDir, how: &str) {
    let mut content = fs::read(&data_dir.db_path).unwrap();
    match how {
        "header" => content[..100].fill(7),
        "pages" => content[4096..].fill(7),
        "short" => content.truncate(5000),
        "empty" => content.clear(),
        _ => unreachable!(),
    }
    fs::write(&data_dir.db_path, content).unwrap();
    // The real log would repair what is damaged here.
    fs::write(data_dir.root.join("data.db-wal"), BAD_LOG).unwrap();
}

const BAD_LOG: &[u8] = b"bukan log";

#[tokio::test]
async fn a_damaged_database_is_kept_as_it_is_and_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let start = tmp.path().join("awal");
    confirmed(&start).await;
    for how in ["header", "pages", "short", "empty"] {
        let root = tmp.path().join(how);
        copy_tree(&start, &root);
        let data_dir = DataDir::new(root);
        damage(&data_dir, how);
        let damaged = fs::read(&data_dir.db_path).unwrap();

        // Also if the power fails on the way.
        for moment in [Moment::BackupRemembered, Moment::OldFilesAside] {
            restore::apply_with(&data_dir, MORNING, SHORT, None, Some(moment))
                .await
                .unwrap();
        }
        let applied = restore::apply_with(&data_dir, MORNING, SHORT, None, None)
            .await
            .unwrap()
            .expect(how);

        assert_eq!(applied.kept, "rusak-20260301-100000", "{how}");
        // SQLite would write the old log into the restored database.
        assert!(!data_dir.root.join("data.db-wal").exists(), "{how}");
        let raw = data_dir.backups.join(&applied.kept);
        assert_eq!(raw_copies(&data_dir), std::slice::from_ref(&raw), "{how}");
        assert_eq!(fs::read(raw.join("data.db")).unwrap(), damaged, "{how}");
        assert_eq!(fs::read(raw.join("data.db-wal")).unwrap(), BAD_LOG, "{how}");
        assert!(backup::list(&data_dir).unwrap().is_empty(), "{how}");
        let pool = db::connect(&data_dir).await.unwrap();
        assert_whole(&pool).await;
        assert_eq!(one::<String>(&pool, NIS).await, "001", "{how}");
        pool.close().await;
        let told = fs::read_to_string(data_dir.root.join("pemulihan.txt")).unwrap();
        assert!(told.contains("backups/rusak-20260301-100000"), "{told}");
    }
}

#[tokio::test]
async fn a_restore_without_any_copy_of_the_old_data_is_cancelled() {
    let tmp = tempfile::tempdir().unwrap();
    let start = tmp.path().join("awal");
    confirmed(&start).await;
    for how in [None, Some("header")] {
        let root = tmp.path().join(format!("{how:?}"));
        copy_tree(&start, &root);
        let data_dir = DataDir::new(root);
        if let Some(how) = how {
            damage(&data_dir, how);
        }
        let read = |name: &str| fs::read(data_dir.root.join(name)).unwrap();
        let before = (read("data.db"), read("data.db-wal"));
        // Nothing can be written there.
        fs::remove_dir_all(&data_dir.backups).unwrap();
        fs::write(&data_dir.backups, "x").unwrap();

        let applied = restore::apply_with(&data_dir, MORNING, SHORT, None, None).await;
        assert_eq!(applied.unwrap(), None, "{how:?}");
        assert!(!data_dir.restore.exists(), "{how:?}");
        let told = fs::read_to_string(data_dir.root.join("pemulihan.txt")).unwrap();
        assert!(told.starts_with(CANCELLED), "{told}");
        if how.is_some() {
            assert!((read("data.db"), read("data.db-wal")) == before);
        } else {
            let pool = db::connect(&data_dir).await.unwrap();
            assert_eq!(one::<String>(&pool, NIS).await, "001,002");
        }
    }
}

/// A damaged file is no reason to swap it under somebody who has it open.
#[tokio::test]
async fn a_late_connection_to_a_damaged_database_cancels_too() {
    let app = pondok().await;
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    app.create_santri("002", "Baru", "P", None).await;
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();
    run(&app.state.pool, "PRAGMA wal_checkpoint(TRUNCATE)").await;
    // Only this: the log is in use.
    let mut damaged = fs::read(&data_dir.db_path).unwrap();
    damaged[..100].fill(7);
    fs::write(&data_dir.db_path, damaged).unwrap();
    let damaged = fs::read(&data_dir.db_path).unwrap();
    let held = app.state.pool.acquire().await.unwrap();
    let applied = restore::apply_with(&data_dir, MORNING, SHORT, Some(&app.state.pool), None).await;
    assert_eq!(applied.unwrap(), None);
    assert_eq!(fs::read(&data_dir.db_path).unwrap(), damaged);
    assert!(data_dir.root.join("data.db-wal").exists());
    // Cancelled before anything was done.
    assert!(raw_copies(&data_dir).is_empty());
    drop(held);
}

#[tokio::test]
async fn a_missing_database_is_no_obstacle() {
    let tmp = tempfile::tempdir().unwrap();
    let start = tmp.path().join("awal");
    confirmed(&start).await;
    // The log that is left alone is a good one. SQLite must not write it into
    // the restored database.
    for (how, missing) in [
        ("all", &["data.db", "data.db-wal", "data.db-shm"][..]),
        ("not the log", &["data.db"]),
    ] {
        let root = tmp.path().join(how);
        copy_tree(&start, &root);
        let data_dir = DataDir::new(root);
        for name in missing {
            fs::remove_file(data_dir.root.join(name)).unwrap();
        }
        let applied = restore::apply_pending(&data_dir, MORNING).await.unwrap();
        let copies = raw_copies(&data_dir);
        if how == "all" {
            assert_eq!(applied, Some(Applied { kept: "".into() }));
            assert!(copies.is_empty());
        } else {
            assert!(applied.is_some());
            assert_eq!(copies.len(), 1);
            assert!(copies[0].join("data.db-wal").exists());
        }
        let pool = db::connect(&data_dir).await.unwrap();
        assert_whole(&pool).await;
        assert_eq!(one::<String>(&pool, NIS).await, "001", "{how}");
    }
}

#[tokio::test]
async fn photos_that_cannot_come_back_are_told() {
    let mut app = pondok().await;
    let zip = full_backup(&app).await;
    let data_dir = app.state.data_dir.clone();
    fs::remove_dir_all(data_dir.uploads.join("bukti")).unwrap();
    // A file where the folder must go.
    fs::write(data_dir.uploads.join("bukti"), "x").unwrap();
    restore::stage(&data_dir, &zip).await.unwrap();
    restore::confirm(&data_dir).unwrap();
    assert!(app.restart().await.is_some(), "the data is restored anyway");
    app.login("admin", PASSWORD).await;
    let home = app.get("/").await;
    assert_shows(&home, "1 foto tidak bisa dikembalikan");
    assert_shows(&home, RESTORED);
}

#[tokio::test]
async fn the_pages_lead_through_it() {
    let mut app = pondok().await;
    let data_dir = app.state.data_dir.clone();
    let made = backup::create(&app.state.pool, &data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    let name = made.file_name().unwrap().to_str().unwrap().to_owned();
    app.create_santri("002", "Baru", "P", None).await;
    let path = format!("/backup/pulihkan/{name}");
    assert_shows(&app.get("/backup").await, &format!(r#"action="{path}""#));
    assert_goes_to(&app.get("/backup/pulihkan").await, "/backup");

    assert_goes_to(&app.post_form(&path, &[]).await, "/backup/pulihkan");
    let page = app.get("/backup/pulihkan").await;
    assert_shows(
        &page,
        "Semua data setelah 1 Maret 2026 10.00 akan hilang dari program.",
    );
    assert_shows(&page, &name);
    assert_shows(&page, "Pondok Uji");
    assert_shows(&app.get("/backup").await, "Lanjutkan pemulihan");

    // The word is asked for, and the staging that the page showed.
    let id = staging_id(&page.body);
    for word in ["", "pulihkan", "YA"] {
        let fields = [("id", id.as_str()), ("kata", word)];
        let res = app.post_form("/backup/pulihkan/konfirmasi", &fields).await;
        assert_shows(&res, "Belum dipulihkan. Ketik PULIHKAN");
    }
    let fields = [("id", "lain"), ("kata", "PULIHKAN")];
    let res = app.post_form("/backup/pulihkan/konfirmasi", &fields).await;
    assert_shows(&res, "sudah tidak ada atau sudah diganti");
    assert!(!app.state.lifecycle.stopping().is_cancelled());

    // Given up, and done again.
    assert_goes_to(
        &app.post_form("/backup/pulihkan/batal", &[]).await,
        "/backup",
    );
    assert!(!data_dir.restore.exists());
    let res = app.post_form("/backup/pulihkan/konfirmasi", &fields).await;
    assert_shows(&res, "sudah tidak ada");
    assert_goes_to(&app.post_form(&path, &[]).await, "/backup/pulihkan");

    let wait = confirm_on_page(&app).await;
    assert_shows(&wait, "Data sedang dipulihkan");
    assert_shows(&wait, "lebih dari 2 menit");
    assert!(app.state.lifecycle.stopping().is_cancelled(), "restarts");
    for part in ["fetch('/health'", "'/login'", "2000"] {
        assert_shows(&wait, part);
    }
    // While the server is away nothing more can be loaded.
    for part in ["/static/", "src=", "stylesheet"] {
        assert!(!wait.body.contains(part), "{part}: {}", wait.body);
    }
    // Looking again changes nothing, and neither does confirming again.
    assert_shows(&app.get("/backup/pulihkan").await, "Data sedang dipulihkan");

    app.restart().await.expect("restored");
    let pool = &app.state.pool;
    let logged: Vec<(Option<i64>, String)> =
        sqlx::query_as("SELECT user_id, detail FROM audit_log WHERE action = 'restore'")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].0, Some(1));
    assert!(logged[0].1.contains(&name), "{}", logged[0].1);
    assert!(logged[0].1.contains("admin"), "{}", logged[0].1);

    app.login("admin", PASSWORD).await;
    let home = app.get("/").await;
    assert_shows(&home, "Data dipulihkan dari backup 1 Maret 2026");
    assert_shows(&home, RESTORED);
    app.post_form("/backup/pulihkan/tutup", &[]).await;
    assert!(!app.get("/").await.body.contains(RESTORED));
}

#[tokio::test]
async fn a_new_pc_takes_over_a_backup_that_is_uploaded() {
    let old = pondok().await;
    old.create_user("kepala", "sandi-lama-1", &["admin"]).await;
    let zip = fs::read(full_backup(&old).await).unwrap();

    let mut new = TestApp::new().await;
    new.create_user("baru", PASSWORD, &["admin"]).await;
    new.login("baru", PASSWORD).await;
    let file = Some(("file", "dari flashdisk.zip", zip.as_slice()));
    let res = new.post_multipart("/backup/pulihkan", &[], file).await;
    assert_goes_to(&res, "/backup/pulihkan");
    let data_dir = new.state.data_dir.clone();
    assert_eq!(fs::read_dir(&data_dir.tmp).unwrap().count(), 0);
    assert_shows(&new.get("/backup/pulihkan").await, "dari flashdisk.zip");
    confirm_on_page(&new).await;
    new.restart().await.expect("restored");

    new.swap_cookies(BTreeMap::new());
    assert_goes_to(&new.get("/setup").await, "/");
    assert_eq!(new.login("baru", PASSWORD).await.status, StatusCode::OK);
    assert_goes_to(&new.login("kepala", "sandi-lama-1").await, "/");
    assert_eq!(
        fs::read(data_dir.uploads.join("bukti/a.jpg")).unwrap(),
        b"foto a"
    );
    // Whoever did it is not a user there.
    let actor: Option<i64> = one(
        &new.state.pool,
        "SELECT user_id FROM audit_log WHERE action = 'restore'",
    )
    .await;
    assert_eq!(actor, None);
}

#[tokio::test]
async fn bad_uploads_are_told_and_removed() {
    let app = pondok().await;
    let data_dir = app.state.data_dir.clone();
    type Case<'a> = (Option<(&'a str, &'a str, &'a [u8])>, &'a str);
    let cases: [Case; 3] = [
        (
            Some(("file", "surat.pdf", b"isi surat")),
            "Ini bukan file backup",
        ),
        (Some(("file", "", b"")), "Pilih file backup dulu."),
        (None, "Pilih file backup dulu."),
    ];
    for (file, message) in cases {
        let res = app.post_multipart("/backup/pulihkan", &[], file).await;
        assert_shows(&res, message);
        assert_eq!(fs::read_dir(&data_dir.tmp).unwrap().count(), 0);
        assert!(!data_dir.restore.exists());
    }
}

fn upload_head() -> Bytes {
    Bytes::from_static(
        b"--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.zip\"\r\n\r\nPK",
    )
}

fn upload_request(body: Body) -> Request<Body> {
    Request::post("/backup/pulihkan")
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
        .body(body)
        .unwrap()
}

#[tokio::test]
async fn an_upload_that_is_cut_off_leaves_nothing() {
    let app = pondok().await;
    let tmp = app.state.data_dir.tmp.clone();
    let files = || fs::read_dir(&tmp).unwrap().count();
    let first = || futures_util::stream::iter([Ok::<_, std::io::Error>(upload_head())]);

    // The connection breaks.
    let broken = first().chain(futures_util::stream::iter([Err(std::io::Error::other(
        "putus",
    ))]));
    let res = app.send(upload_request(Body::from_stream(broken))).await;
    assert_shows(&res, "Unggahan terputus");
    assert_eq!(files(), 0);

    // The browser goes away: the request is dropped halfway.
    let endless = first().chain(futures_util::stream::pending());
    let request = app.send(upload_request(Body::from_stream(endless)));
    let started = async {
        while files() == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::select! {
        () = started => {}
        _ = request => panic!("answered without the rest"),
    }
    for _ in 0..1000 {
        if files() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the upload is still there");
}

#[tokio::test]
async fn only_admin_and_only_from_here() {
    let admin = pondok().await;
    let made = backup::create(
        &admin.state.pool,
        &admin.state.data_dir,
        Kind::Harian,
        MORNING,
    )
    .await
    .unwrap();
    let listed = format!(
        "/backup/pulihkan/{}",
        made.file_name().unwrap().to_str().unwrap()
    );
    let posts = [
        listed.as_str(),
        "/backup/pulihkan/konfirmasi",
        "/backup/pulihkan/batal",
        "/backup/pulihkan/tutup",
        "/backup/pulihkan",
    ];
    for path in posts {
        let request = Request::post(path)
            .header("Sec-Fetch-Site", "cross-site")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
            .body(Body::empty())
            .unwrap();
        let res = admin.send(request).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    for path in [
        "/backup/pulihkan/lain.zip",
        "/backup/pulihkan/..%2F..%2Fdata.db",
    ] {
        let res = admin.post_form(path, &[]).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{path}");
    }
    for role in ["bendahara", "ustadz"] {
        admin.create_user(role, PASSWORD, &[role]).await;
        admin.swap_cookies(BTreeMap::new());
        admin.login(role, PASSWORD).await;
        for path in posts {
            let res = if path == "/backup/pulihkan" {
                let file = Some(("file", "a.zip", b"PK".as_slice()));
                admin.post_multipart(path, &[], file).await
            } else {
                admin.post_form(path, &[]).await
            };
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{role} {path}");
        }
        let page = admin.get("/backup/pulihkan").await;
        assert_eq!(page.status, StatusCode::FORBIDDEN, "{role}");
    }
    assert!(!admin.state.data_dir.restore.exists());
}

// --- The real server ---------------------------------------------------------

/// Sends a request over the network and returns the whole answer.
async fn ask(port: u16, request: String) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .ok()?;
        stream.write_all(request.as_bytes()).ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        Some(answer)
    })
    .await
    .unwrap()
}

fn get(path: &str, session: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: x\r\nCookie: sid={session}\r\nConnection: close\r\n\r\n")
}

fn post(path: &str, session: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: x\r\nCookie: sid={session}\r\nConnection: close\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn restart_after_confirm() {
    let limit = Duration::from_secs(30);
    let app = pondok().await;
    let data_dir = app.state.data_dir.clone();
    let made = backup::create(&app.state.pool, &data_dir, Kind::Harian, MORNING)
        .await
        .unwrap();
    let name = made.file_name().unwrap().to_str().unwrap().to_owned();
    // Today has its backup, so that the server makes none by itself.
    let now = OffsetDateTime::now_utc();
    app.create_santri("002", "Baru", "P", None).await;
    backup::create(&app.state.pool, &data_dir, Kind::Harian, now)
        .await
        .unwrap();
    let session = app.session_for(1).await;
    app.state.pool.close().await;

    let stop = CancellationToken::new();
    let (mut port, mut cycles, mut task);
    loop {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        port = listener.local_addr().unwrap().port();
        drop(listener);
        let (report, seen) = mpsc::unbounded_channel::<Lifecycle>();
        cycles = seen;
        let options = ServeOptions {
            data_dir: data_dir.root.clone(),
            port: Some(port),
            open_browser: false,
        };
        task = tokio::spawn(server::run_observed(options, stop.clone(), move |cycle| {
            let _ = report.send(cycle.clone());
        }));
        // Another test may have taken the port.
        if timeout(limit, cycles.recv()).await.unwrap().is_some() {
            break;
        }
    }
    assert!(lock::acquire(&data_dir).is_err(), "it runs");

    let path = format!("/backup/pulihkan/{name}");
    let answer = ask(port, post(&path, &session, "")).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 303"), "{answer}");
    let page = ask(port, get("/backup/pulihkan", &session)).await.unwrap();
    let body = format!("id={}&kata=PULIHKAN", staging_id(&page));
    let answer = ask(port, post("/backup/pulihkan/konfirmasi", &session, &body))
        .await
        .unwrap();
    assert!(answer.contains("Data sedang dipulihkan"), "{answer}");

    timeout(limit, cycles.recv())
        .await
        .expect("a second cycle in time")
        .expect("it still runs");
    let health = ask(port, get("/health", "")).await.unwrap();
    assert!(health.ends_with("\r\n\r\nok"), "{health}");
    // The old session is gone; the account of the backup works.
    let home = ask(port, get("/", &session)).await.unwrap();
    assert!(home.contains("location: /login"), "{home}");
    let login = format!("username=admin&password={PASSWORD}");
    let answer = ask(port, post("/login", "", &login)).await.unwrap();
    assert!(answer.contains("location: /\r\n"), "{answer}");
    // Nothing of what is staged or kept can be fetched.
    let answer = ask(port, get("/restore/data.db", "")).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 404"), "{answer}");

    stop.cancel();
    timeout(limit, task).await.unwrap().unwrap().unwrap();
    let pool = db::connect(&data_dir).await.unwrap();
    assert_eq!(one::<String>(&pool, NIS).await, "001");
    assert!(kinds(&data_dir).contains(&Kind::Pemulihan));
}

// --- Turning the API on ------------------------------------------------------

#[tokio::test]
async fn switching_to_api_with_waiting_messages_needs_the_tick() {
    const PATH: &str = "/wa/pengaturan";
    const REFUSED: &str = "Belum disimpan: ada pesan yang menunggu";
    let app = pondok().await;
    let pool = &app.state.pool;
    assert!(!app.get(PATH).await.body.contains("send_waiting"));
    queue(pool, "6281200000001").await;
    queue(pool, "6281200000002").await;
    let page = app.get(PATH).await;
    assert_shows(&page, "Kirim 2 pesan yang menunggu");
    assert_shows(&page, r#"href="/wa/antrean?status=menunggu""#);

    let save = async |mode: &str, tick: Option<&str>| {
        let mut fields = vec![
            ("mode", mode),
            ("token", "EAAGm0PX4ZCpsBAKZC9"),
            ("phone_number_id", "12345"),
            ("app_secret", "rahasia"),
            ("daily_limit", "250"),
            ("rekap", "mati"),
        ];
        fields.extend(tick.map(|count| ("send_waiting", count)));
        app.post_form(PATH, &fields).await
    };
    // Staying in manual mode needs nothing.
    assert_goes_to(&save("manual", None).await, PATH);
    let res = save("api", None).await;
    assert_shows(&res, REFUSED);
    assert_shows(&res, "Kirim 2 pesan yang menunggu");
    let mode = settings::mode(pool).await.unwrap();
    assert_eq!(mode, settings::Mode::Manual);

    // One more came since the page was opened: that was not agreed to.
    queue(pool, "6281200000003").await;
    assert_shows(&save("api", Some("2")).await, REFUSED);
    assert_goes_to(&save("api", Some("3")).await, PATH);
    assert_eq!(settings::mode(pool).await.unwrap(), settings::Mode::Api);
    // Already in API mode they are being sent anyway.
    assert_goes_to(&save("api", None).await, PATH);
    assert!(!app.get(PATH).await.body.contains("send_waiting"));
}
