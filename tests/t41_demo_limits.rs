//! What anybody on the Wi-Fi can do to the PC through the demo has bounds, which
//! a reset takes back; the real program has none of them.

mod common;

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use futures_util::future::join_all;
use futures_util::{StreamExt, stream};
use openrustsimponpes::backup::{self, Kind};
use openrustsimponpes::demo::PASSWORD;
use openrustsimponpes::finance::scheduler;
use openrustsimponpes::wa::transport::{Outgoing, SendError, Transport, TransportFuture};
use openrustsimponpes::wa::worker;
use time::OffsetDateTime;
use tokio::sync::Mutex;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const MB: u64 = 1024 * 1024;
/// What the folder of the demo may hold.
const LIMIT: u64 = 300 * MB;
const FULL: &str = "Demo sudah penuh";
const BUSY: &str = "Demo sedang sibuk dengan file lain.";
const PHOTO: &[u8] = include_bytes!("fixtures/bukti.jpg");
/// One of the example guardians.
const FROM: &str = "6280031358025";

/// Held by the tests that make large backups or reset: a reset waits only briefly
/// for a backup, and those of one program take turns.
static BACKUPS: Mutex<()> = Mutex::const_new(());

async fn demo() -> TestApp {
    let app = TestApp::new_demo().await;
    login(&app).await;
    app
}

async fn real() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    login(&app).await;
    app
}

async fn login(app: &TestApp) {
    let res = app.login("admin", PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
}

/// A large file that takes no room on most disks.
fn put_file(folder: &Path, bytes: u64) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let path = folder.join("besar.jpg");
    File::create(&path).unwrap().set_len(bytes).unwrap();
    path
}

fn size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap());
    entries
        .map(|entry| match entry.file_type().unwrap().is_dir() {
            true => size(&entry.path()),
            false => entry.metadata().unwrap().len(),
        })
        .sum()
}

async fn count(app: &TestApp, from: &str) -> i64 {
    let sql = format!("SELECT COUNT(*) FROM {from}");
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn send_photo(app: &TestApp) -> TestResponse {
    let file = Some(("foto", "a.jpg", PHOTO));
    app.post_multipart("/simulator/foto", &[("nomor", FROM)], file)
        .await
}

async fn send_text(app: &TestApp) -> TestResponse {
    let fields = [("nomor", FROM), ("teks", "Halo")];
    app.post_form("/simulator/teks", &fields).await
}

#[track_caller]
fn assert_says(res: &TestResponse, text: &str) {
    assert!(res.body.contains(text), "{} {}", res.status, res.body);
}

/// An upload that stops halfway and stays open.
fn unfinished(path: &str) -> Request<Body> {
    let start = "--b\r\nContent-Disposition: form-data; name=\"foto\"; filename=\"a.jpg\"\r\n\r\nx";
    let start = stream::iter([Ok::<_, std::io::Error>(start)]);
    Request::post(path)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
        .body(Body::from_stream(start.chain(stream::pending())))
        .unwrap()
}

// --- The size ----------------------------------------------------------------

#[tokio::test]
async fn a_full_demo_takes_nothing_more_until_a_reset() {
    let _one = BACKUPS.lock().await;
    let app = demo().await;
    let data_dir = app.state.data_dir.clone();
    // Up to there everything works.
    let large = put_file(&data_dir.uploads, LIMIT - 40 * MB);
    assert_eq!(send_photo(&app).await.status, StatusCode::SEE_OTHER);
    assert_eq!(send_text(&app).await.status, StatusCode::SEE_OTHER);

    put_file(&data_dir.uploads, LIMIT);
    let rows = "(SELECT id FROM wa_inbox UNION ALL SELECT id FROM audit_log \
                UNION ALL SELECT id FROM transfer_proofs UNION ALL SELECT id FROM classes)";
    let (before, bytes) = (count(&app, rows).await, size(&data_dir.root));
    let zip = Some(("file", "a.zip", &b"PK"[..]));
    let csv = Some(("file", "a.csv", &b"nama,nis\nA,1\n"[..]));
    for res in [
        send_photo(&app).await,
        send_text(&app).await,
        app.post_multipart(
            "/keuangan/transfer/unggah",
            &[],
            Some(("foto", "a.jpg", PHOTO)),
        )
        .await,
        app.post_multipart("/impor", &[], csv).await,
        app.post_multipart("/backup/pulihkan", &[], zip).await,
        app.post_form("/backup/sekarang", &[]).await,
        app.get("/backup/lengkap").await,
        app.post_form("/data-pokok/kelas", &[("name", "Baru")])
            .await,
    ] {
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.body);
        assert_says(&res, FULL);
        assert_says(&res, "Kembalikan data contoh");
    }
    assert_eq!(count(&app, rows).await, before);
    assert_eq!(size(&data_dir.root), bytes);
    // It can still be looked at.
    for path in ["/", "/simulator", "/backup", "/demo", "/santri"] {
        assert_eq!(app.get(path).await.status, StatusCode::OK, "{path}");
    }

    // Whoever is to reset it may have to log in first.
    let res = app.post_form("/logout", &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    login(&app).await;
    let res = app.post_form("/demo/reset", &[]).await;
    assert_eq!(res.headers[header::LOCATION], "/login", "{}", res.body);
    assert!(!large.exists());
    assert_eq!(send_photo(&app).await.status, StatusCode::SEE_OTHER);
    assert_eq!(send_text(&app).await.status, StatusCode::SEE_OTHER);
}

/// Logging in must stay possible, but adds rows as well.
#[tokio::test]
async fn logins_do_not_fill_a_full_demo() {
    let app = demo().await;
    sqlx::raw_sql(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) \
         INSERT INTO sessions(token_hash, user_id, created_at, last_seen_at) \
         SELECT 'x' || i, 1, '2099-01-01T00:00:00Z', '2099-01-01T00:00:00Z' FROM n; \
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) \
         INSERT INTO login_attempts(username, ip, success, attempted_at) \
         SELECT 'admin', '192.0.2.1', 1, '2099-01-01T00:00:00Z' FROM n",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    login(&app).await;
    assert!(count(&app, "sessions").await > 500, "it is not full yet");
    put_file(&app.state.data_dir.uploads, LIMIT);
    login(&app).await;
    assert!(count(&app, "sessions").await <= 100);
    assert!(count(&app, "login_attempts").await <= 100);
    assert_eq!(app.get("/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_reset_brings_the_size_down() {
    let _one = BACKUPS.lock().await;
    let app = demo().await;
    let data_dir = app.state.data_dir.clone();
    let fresh = size(&data_dir.root);

    let now = OffsetDateTime::now_utc();
    let full = backup::create(&app.state.pool, &data_dir, Kind::Lengkap, now).await;
    let full = full.unwrap();
    let zip = fs::read(&full).unwrap();
    let file = Some(("file", "a.zip", &zip[..]));
    let res = app.post_multipart("/backup/pulihkan", &[], file).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert!(data_dir.restore.join("data.db").exists());
    let csv = Some(("file", "a.csv", &b"nama,nis\nA,1\n"[..]));
    let res = app.post_multipart("/impor", &[], csv).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    // What nobody can pack.
    sqlx::raw_sql(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4000) \
         INSERT INTO wa_inbox(wa_message_id, from_number, kind, body, received_at) \
         SELECT 'uji' || i, '6280012345678', 'teks', hex(randomblob(5000)), \
         '2026-01-01T00:00:00Z' FROM n",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    put_file(&data_dir.uploads.join("bukti/dalam/lagi"), 30 * MB);
    for _ in 0..2 {
        let res = app.post_form("/backup/sekarang", &[]).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    }
    assert!(size(&data_dir.root) > fresh + 140 * MB);

    let res = app.post_form("/demo/reset", &[]).await;
    assert_eq!(res.headers[header::LOCATION], "/login", "{}", res.body);
    // With a new backup, without which the admin would be warned.
    let after = size(&data_dir.root);
    assert!(after < fresh + 3 * MB, "{after} after {fresh}");
    assert!(fs::metadata(&data_dir.db_path).unwrap().len() < 4 * MB);
    assert_eq!(backup::list(&data_dir).unwrap().len(), 1);
    assert!(!data_dir.restore.exists());
    assert!(!full.exists());
    assert!(!data_dir.uploads.join("bukti/dalam").exists());
}

/// Clicked again and again, backups neither pile up nor keep a reset away.
#[tokio::test]
async fn backups_by_hand_are_made_one_at_a_time() {
    let _one = BACKUPS.lock().await;
    let app = demo().await;
    let clicks = join_all((0..20).map(|_| app.post_form("/backup/sekarang", &[])));
    let given_up = tokio::time::timeout(Duration::from_millis(50), clicks).await;
    assert!(given_up.is_err());
    app.state.lifecycle.finish_tasks().await;
    let made = backup::list(&app.state.data_dir).unwrap().len();
    assert!(made <= 2, "{made}");
}

/// Nor does the backup that is made every day.
#[tokio::test]
async fn a_full_demo_makes_no_daily_backup() {
    let _one = BACKUPS.lock().await;
    for (app, made) in [(demo().await, 0), (real().await, 1)] {
        let data_dir = &app.state.data_dir;
        let large = put_file(&data_dir.tmp, LIMIT);
        let demo = app.state.demo.is_some();
        scheduler::back_up(&app.state.pool, data_dir, demo).await;
        assert_eq!(backup::list(data_dir).unwrap().len(), made);
        fs::remove_file(large).unwrap();
        scheduler::back_up(&app.state.pool, data_dir, demo).await;
        assert_eq!(backup::list(data_dir).unwrap().len(), 1);
    }
}

/// A backup that unpacks to `bytes` of nothing.
fn hollow_backup(folder: &Path, bytes: u64) -> Vec<u8> {
    let path = folder.join("a.zip");
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    let options = SimpleFileOptions::default();
    zip.start_file("data.db", options).unwrap();
    for _ in 0..bytes / MB {
        zip.write_all(&vec![0; MB as usize]).unwrap();
    }
    zip.start_file("manifest.json", options).unwrap();
    zip.write_all(
        br#"{"app":"openrustsimponpes","app_version":"1","created_at":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    zip.finish().unwrap();
    fs::read(path).unwrap()
}

#[tokio::test]
async fn uploaded_backups_are_small_in_the_demo_only() {
    let tmp = tempfile::tempdir().unwrap();
    let hollow = hollow_backup(tmp.path(), 101 * MB);
    let large = vec![b'x'; 26 * MB as usize];
    for (app, too_large, too_much) in [
        (
            demo().await,
            "Di mode demo, file yang dikirim paling besar 25 MB.",
            "Isi backup ini terlalu besar untuk mode demo (lebih dari 100 MB).",
        ),
        (
            real().await,
            "Ini bukan file backup.",
            "Database di dalam backup ini rusak.",
        ),
    ] {
        for (zip, expected) in [(&large, too_large), (&hollow, too_much)] {
            let file = Some(("file", "a.zip", &zip[..]));
            let res = app.post_multipart("/backup/pulihkan", &[], file).await;
            assert_says(&res, expected);
        }
        assert!(!app.state.data_dir.restore.exists());
        assert_eq!(size(&app.state.data_dir.tmp), 0);
    }
}

/// What the demo refuses stays possible in the real program.
#[tokio::test]
async fn the_real_program_is_never_full() {
    let _one = BACKUPS.lock().await;
    let app = real().await;
    let data_dir = &app.state.data_dir;
    put_file(&data_dir.backups, LIMIT);
    let file = Some(("foto", "a.jpg", PHOTO));
    let res = app
        .post_multipart("/keuangan/transfer/unggah", &[], file)
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let res = app.post_form("/backup/sekarang", &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let res = app.get("/backup/lengkap").await;
    assert_eq!(res.status, StatusCode::OK);
}

// --- Requests that hang ------------------------------------------------------

#[tokio::test]
async fn an_unfinished_upload_does_not_block_the_reset() {
    let _one = BACKUPS.lock().await;
    let app = demo().await;
    let form = Request::post("/simulator/teks")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from_stream(stream::pending::<
            Result<&str, std::io::Error>,
        >()))
        .unwrap();
    let hanging = join_all([
        app.send(unfinished("/simulator/foto")),
        app.send(unfinished("/backup/pulihkan")),
        app.send(form),
    ]);
    tokio::select! {
        _ = hanging => panic!("they have not ended"),
        res = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            app.post_form("/demo/reset", &[]).await
        } => assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body),
    }
}

/// Takes a while for each message, as when there are very many.
struct Slow;

impl Transport for Slow {
    fn send<'a>(&'a self, _: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            Ok("x".to_owned())
        })
    }

    fn download_media<'a>(&'a self, _: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async { Err(SendError::Fatal("x".into())) })
    }

    fn register<'a>(&'a self, _: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Anybody can ask for many answers without login.
#[tokio::test]
async fn a_long_queue_does_not_block_the_reset() {
    let _one = BACKUPS.lock().await;
    let mut app = demo().await;
    app.use_transport(Arc::new(Slow));
    sqlx::raw_sql(
        "INSERT INTO wa_inbox(wa_message_id, from_number, kind, body, received_at) \
         VALUES ('uji', '6280012345678', 'teks', 'x', strftime('%Y-%m-%dT%H:%M:%SZ', 'now')); \
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60) \
         INSERT INTO wa_outbox(kind, priority, to_number, body, status, next_attempt_at, \
         queued_at, created_at) SELECT 'balasan', 1, '6280012345678', 'x', 'menunggu', at, at, \
         at FROM n, (SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now') AS at)",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    let worker = worker::spawn(app.state.clone());
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(count(&app, "wa_outbox WHERE wa_message_id = 'x'").await > 0);
    let res = app.post_form("/demo/reset", &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert_eq!(count(&app, "wa_outbox WHERE wa_message_id = 'x'").await, 0);
    app.state.lifecycle.stopping().cancel();
    worker.await.unwrap();
}

#[tokio::test]
async fn only_a_few_uploads_at_once_in_the_demo() {
    let app = demo().await;
    let hanging = join_all((0..4).map(|_| app.send(unfinished("/simulator/foto"))));
    tokio::select! {
        _ = hanging => panic!("they have not ended"),
        () = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let res = send_photo(&app).await;
            assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.body);
            assert_says(&res, BUSY);
            // Everything else goes on.
            let begun = Instant::now();
            assert_eq!(send_text(&app).await.status, StatusCode::SEE_OTHER);
            assert_eq!(app.get("/simulator").await.status, StatusCode::OK);
            assert!(begun.elapsed() < Duration::from_secs(4));
        } => {}
    }
    // Their places are free again.
    assert_eq!(send_photo(&app).await.status, StatusCode::SEE_OTHER);

    // A class that sends its photos at the same moment only waits a little.
    let sent = join_all((0..30).map(|_| send_photo(&app))).await;
    for res in sent {
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    }

    let app = real().await;
    let hanging = join_all((0..8).map(|_| app.send(unfinished("/keuangan/transfer/unggah"))));
    let file = Some(("foto", "a.jpg", PHOTO));
    tokio::select! {
        _ = hanging => panic!("they have not ended"),
        res = app.post_multipart("/keuangan/transfer/unggah", &[], file) => {
            assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
        }
    }
}
