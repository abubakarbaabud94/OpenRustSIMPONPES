//! The demo mode: its own data folder, port and cookie, a banner on every page,
//! and nothing that leaves the program.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::backup::{self, FolderError, Kind};
use openrustsimponpes::config::{self, DataDir};
use openrustsimponpes::demo::sim::SimTransport;
use openrustsimponpes::demo::{self, ACCOUNTS, PASSWORD};
use openrustsimponpes::finance::settings as app_settings;
use openrustsimponpes::server::{self, Lifecycle, ServeOptions};
use openrustsimponpes::wa::transport::{Content, GRAPH_URL_VAR, Outgoing, SendError, Transport};
use openrustsimponpes::{db, setup};
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(60);
const NOT_DEMO: &str = "Folder ini bukan folder demo. Mode demo tidak menyentuh data asli.";
const IS_DEMO: &str =
    "Folder ini berisi data demo. Jalankan dengan --demo, atau pilih folder lain.";
const BANNER: &str = "MODE DEMO: data contoh, tidak ada pesan yang benar-benar dikirim.";
const UNAVAILABLE: &str = "Tidak tersedia di mode demo.";

fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn options(data_dir: &Path, port: u16, demo: bool) -> ServeOptions {
    ServeOptions {
        data_dir: data_dir.to_path_buf(),
        port: Some(port),
        open_browser: false,
        as_service: false,
        demo,
    }
}

/// Why a start on this folder is refused.
async fn refusal(data_dir: &Path, demo: bool) -> String {
    let run = server::run(options(data_dir, 0, demo), CancellationToken::new());
    let ended = timeout(LIMIT, run).await.expect("it stops by itself");
    ended.unwrap_err().to_string()
}

struct Server {
    port: u16,
    stop: CancellationToken,
    task: JoinHandle<anyhow::Result<()>>,
}

async fn start(data_dir: &Path, demo: bool) -> Server {
    for port in std::iter::repeat_with(free_port).take(10) {
        let stop = CancellationToken::new();
        let (report, mut cycles) = mpsc::unbounded_channel::<Lifecycle>();
        let run = server::run_observed(options(data_dir, port, demo), stop.clone(), move |cycle| {
            let _ = report.send(cycle.clone());
        });
        let task = tokio::spawn(run);
        if timeout(LIMIT, cycles.recv()).await.unwrap().is_some() {
            return Server { port, stop, task };
        }
        // Another test may have taken the port.
        let error = task.await.unwrap().unwrap_err().to_string();
        assert!(error.contains("tidak bisa dipakai"), "{error}");
    }
    panic!("no port could be taken");
}

impl Server {
    async fn stop(self) {
        self.stop.cancel();
        timeout(LIMIT, self.task).await.unwrap().unwrap().unwrap();
    }
}

/// Sends a request over the network and returns the whole answer.
async fn ask(port: u16, request: String) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
        stream.set_read_timeout(Some(LIMIT)).ok()?;
        stream.write_all(request.as_bytes()).ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        Some(answer)
    })
    .await
    .unwrap()
}

async fn get(port: u16, path: &str, cookie: &str) -> String {
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n");
    ask(port, request).await.unwrap_or_default()
}

async fn post(port: u16, path: &str, cookie: &str, body: &str) -> String {
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\nConnection: close\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    ask(port, request).await.unwrap_or_default()
}

/// Everything in a folder: content and time of change.
fn snapshot(folder: &Path) -> BTreeMap<PathBuf, (Option<Vec<u8>>, SystemTime)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let changed = fs::metadata(&folder).unwrap().modified().unwrap();
        found.insert(folder.clone(), (None, changed));
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let changed = fs::metadata(&path).unwrap().modified().unwrap();
                found.insert(path.clone(), (Some(fs::read(&path).unwrap()), changed));
            }
        }
    }
    found
}

async fn set(pool: &SqlitePool, key: &str, value: &str) {
    let mut conn = pool.acquire().await.unwrap();
    app_settings::set_in(&mut conn, key, value).await.unwrap();
}

/// The data folder of a pondok that has been in use.
async fn real_folder(root: &Path) -> DataDir {
    let data_dir = DataDir::new(root.to_path_buf());
    start(root, false).await.stop().await;
    let pool = db::connect(&data_dir).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO pondok_profile(id, name, created_at) \
         VALUES (1, 'Pondok Asli', '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    fs::write(data_dir.uploads.join("logo.png"), "logo").unwrap();
    data_dir
}

async fn login_demo(app: &TestApp, username: &str) {
    let res = app.login(username, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
}

#[track_caller]
fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains(text), "missing {text:?} in {}", res.body);
}

// --- The folder --------------------------------------------------------------

#[tokio::test]
async fn demo_refuses_a_real_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = real_folder(&tmp.path().join("data")).await;
    let before = snapshot(&data_dir.root);
    assert_eq!(refusal(&data_dir.root, true).await, NOT_DEMO);
    let around = data_dir.root.join("../data/.");
    assert_eq!(refusal(&around, true).await, NOT_DEMO);
    assert_eq!(snapshot(&data_dir.root), before);
}

/// An installation that was only begun, or whose settings were put there first,
/// is a real one too.
#[tokio::test]
async fn demo_refuses_whatever_is_not_marked() {
    for name in ["kunci", "config.toml", "data.db", "catatan.txt"] {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(name), "").unwrap();
        let before = snapshot(tmp.path());
        assert_eq!(refusal(tmp.path(), true).await, NOT_DEMO, "{name}");
        assert_eq!(snapshot(tmp.path()), before);
    }
    // A folder of that name is no marker.
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("demo")).unwrap();
    assert_eq!(refusal(tmp.path(), true).await, NOT_DEMO);
    demo::check_folder(tmp.path(), false).unwrap();
}

#[tokio::test]
async fn a_real_start_refuses_a_demo_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("data-demo");
    start(&root, true).await.stop().await;
    let before = snapshot(&root);
    assert_eq!(refusal(&root, false).await, IS_DEMO);
    assert_eq!(snapshot(&root), before);
    // It still is a demo.
    start(&root, true).await.stop().await;
}

/// The power may fail right after the marker was written.
#[tokio::test]
async fn a_marker_alone_is_a_demo_folder() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("demo"), "").unwrap();
    assert_eq!(refusal(tmp.path(), false).await, IS_DEMO);
    start(tmp.path(), true).await.stop().await;
}

/// ... or before the example data was in the database.
#[tokio::test]
async fn an_unfinished_demo_is_finished() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("demo"), "").unwrap();
    let data_dir = DataDir::new(tmp.path().to_path_buf());
    data_dir.ensure().unwrap();
    // Created, but nothing is in it yet.
    fs::write(&data_dir.db_path, "").unwrap();
    start(tmp.path(), true).await.stop().await;
    fs::remove_file(&data_dir.db_path).unwrap();
    // Migrated, but without the example data.
    db::connect(&data_dir).await.unwrap().close().await;
    start(tmp.path(), true).await.stop().await;
    let pool = db::connect(&data_dir).await.unwrap();
    assert!(setup::is_done(&pool).await.unwrap());
    pool.close().await;
}

/// The uploads of a new installation are empty, but not free to take; and a
/// reset of the demo would take a real installation inside it along.
#[tokio::test]
async fn neither_kind_goes_inside_the_other() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("data");
    start(&real, false).await.stop().await;
    let before = snapshot(&real);
    for inside in ["uploads", "tmp/baru", "data-demo"] {
        assert_eq!(refusal(&real.join(inside), true).await, NOT_DEMO);
    }
    assert_eq!(snapshot(&real), before);

    let root = tmp.path().join("data-demo");
    start(&root, true).await.stop().await;
    let before = snapshot(&root);
    for inside in ["uploads", "asli"] {
        let error = refusal(&root.join(inside), false).await;
        assert_eq!(
            error,
            "Folder ini berada di dalam folder demo. Pilih folder lain."
        );
    }
    assert_eq!(snapshot(&root), before);
}

/// The marker is only a file: the database says what it is as well.
#[tokio::test]
async fn the_database_must_be_of_the_same_kind() {
    let tmp = tempfile::tempdir().unwrap();
    let real = real_folder(&tmp.path().join("data")).await;
    fs::write(real.root.join("demo"), "").unwrap();
    let before = fs::read(&real.db_path).unwrap();
    assert_eq!(refusal(&real.root, true).await, NOT_DEMO);
    assert_eq!(fs::read(&real.db_path).unwrap(), before);
    assert!(backup::list(&real).unwrap().is_empty());

    let root = tmp.path().join("data-demo");
    start(&root, true).await.stop().await;
    fs::remove_file(root.join("demo")).unwrap();
    let error = refusal(&root, false).await;
    assert!(error.contains("berasal dari mode demo"), "{error}");
}

/// What cannot be looked at may be real, as while another program holds it: that
/// may let go right after the check.
#[tokio::test]
async fn demo_refuses_a_database_that_it_cannot_check() {
    let tmp = tempfile::tempdir().unwrap();
    let real = real_folder(&tmp.path().join("data")).await;
    fs::write(real.root.join("demo"), "").unwrap();
    let before = fs::read(&real.db_path).unwrap();

    let pool = db::open_unmigrated(&real).await.unwrap();
    let mut holder = pool.acquire().await.unwrap();
    // Also leaves a log, without which nothing waits for a lock.
    sqlx::raw_sql(
        "PRAGMA locking_mode = EXCLUSIVE; \
         INSERT INTO app_settings(key, value) VALUES ('uji', '1'); BEGIN EXCLUSIVE",
    )
    .execute(&mut *holder)
    .await
    .unwrap();
    let error = refusal(&real.root, true).await;
    sqlx::raw_sql("ROLLBACK")
        .execute(&mut *holder)
        .await
        .unwrap();
    let marked = app_settings::get_in(&mut holder, "demo").await;
    assert_eq!(marked.unwrap(), None);
    drop(holder);
    pool.close().await;
    assert!(error.contains("tidak bisa diperiksa"), "{error}");
    assert!(backup::list(&real).unwrap().is_empty());

    // One that nobody can read stays as it is.
    for content in [b"bukan database, tetapi mungkin pernah".to_vec(), {
        let mut damaged = before.clone();
        damaged[100..4096].fill(0xff);
        damaged
    }] {
        fs::write(&real.db_path, &content).unwrap();
        let error = refusal(&real.root, true).await;
        assert!(error.contains("tidak bisa diperiksa"), "{error}");
        assert_eq!(fs::read(&real.db_path).unwrap(), content);
    }
}

/// A real database that turns up after the check, as by a restore.
#[tokio::test]
async fn a_real_database_is_never_filled() {
    let app = TestApp::new().await;
    set(&app.state.pool, "backup_second_folder", "/media/usb").await;
    let error = demo::check_open(&app.state.pool).await.unwrap_err();
    assert_eq!(error.to_string(), NOT_DEMO);
    let folder = app_settings::get(&app.state.pool, "backup_second_folder").await;
    assert_eq!(folder.unwrap().as_deref(), Some("/media/usb"));
}

/// The check for a demo must not stand in the way of the real program: what is
/// wrong with its database is told as before.
#[tokio::test]
async fn a_damaged_real_database_is_told_as_before() {
    let tmp = tempfile::tempdir().unwrap();
    let real = real_folder(&tmp.path().join("data")).await;
    fs::write(&real.db_path, "bukan database").unwrap();
    let expected = db::connect(&real).await.unwrap_err().to_string();
    assert_eq!(refusal(&real.root, false).await, expected);
    assert!(!expected.contains("demo"), "{expected}");
}

#[cfg(unix)]
#[tokio::test]
async fn links_lead_nowhere() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let real = real_folder(&tmp.path().join("data")).await;
    let before = snapshot(&real.root);
    // The folder itself, an empty folder in the real one, and what is in a demo.
    symlink(&real.root, tmp.path().join("a")).unwrap();
    symlink(&real.tmp, tmp.path().join("b")).unwrap();
    let c = tmp.path().join("c");
    fs::create_dir(&c).unwrap();
    fs::write(c.join("demo"), "").unwrap();
    symlink(&real.uploads, c.join("uploads")).unwrap();
    for folder in ["a", "b", "c"] {
        let error = refusal(&tmp.path().join(folder), true).await;
        assert_eq!(error, NOT_DEMO, "{folder}");
    }
    assert_eq!(snapshot(&real.root), before);
}

/// The demo removes old backups by their name, also those of others.
#[tokio::test]
async fn real_backups_do_not_go_into_a_demo_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("data-demo");
    start(&root, true).await.stop().await;
    let app = TestApp::new().await;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    for folder in [root.clone(), root.join("backups")] {
        let folder = folder.to_str().unwrap();
        let refused = backup::set_second_folder(&app.state.pool, admin, folder).await;
        assert!(matches!(refused, Err(FolderError::InsideDemo)));
    }
}

// --- The program -------------------------------------------------------------

/// Runs the program as an ordinary user, so that it can never install.
#[cfg(unix)]
fn as_ordinary_user(data_dir: &Path, arguments: &[&str]) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    const NOBODY: u32 = 65534;

    let mut command = Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"));
    command.current_dir("/").env("PATH", "/usr/bin:/bin");
    command.arg("--data-dir").arg(data_dir).args(arguments);
    if fs::metadata(data_dir).unwrap().uid() == 0 {
        command.uid(NOBODY).gid(NOBODY);
    }
    match command.output() {
        Ok(output) => {
            assert_eq!(output.status.code(), Some(1));
            Some(String::from_utf8(output.stderr).unwrap())
        }
        Err(error) => {
            eprintln!("skipped, the program cannot run as another user: {error}");
            None
        }
    }
}

#[cfg(unix)]
#[test]
fn a_demo_is_never_a_service() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(tmp.path().join("demo"), "").unwrap();
    let refused = "Mode demo tidak bisa dipasang sebagai layanan.";
    for (arguments, expected) in [
        (&["install-service"][..], IS_DEMO),
        (&["install-service", "--demo"], refused),
        (&["--demo", "install-service"], refused),
        (&["uninstall-service", "--demo"], "tanpa --demo"),
        (&["serve", "--demo", "--as-service"], refused),
    ] {
        let Some(error) = as_ordinary_user(tmp.path(), arguments) else {
            return;
        };
        assert!(error.contains(expected), "{arguments:?}: {error}");
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn demo_starts_beside_the_real_program() {
    let tmp = tempfile::tempdir().unwrap();
    let real = start(&tmp.path().join("data"), false).await;
    let root = tmp.path().join("data-demo");
    let demo = start(&root, true).await;
    for port in [real.port, demo.port] {
        let answer = get(port, "/health", "").await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("\r\n\r\nok"), "{answer}");
    }
    assert!(get(real.port, "/login", "").await.contains("/setup"));
    assert!(get(real.port, "/demo", "").await.contains("/setup"));
    assert!(get(demo.port, "/login", "").await.contains(BANNER));
    // The port that is used without --port.
    let demo_config = config::load(&DataDir::new(root)).unwrap();
    assert_eq!(demo_config.port, demo::DEFAULT_PORT);
    let real_config = config::load(&DataDir::new(tmp.path().join("data"))).unwrap();
    assert_eq!(real_config.port, config::DEFAULT_PORT);
    real.stop().await;
    demo.stop().await;
}

/// A second start shows the program that has the folder, never the other kind,
/// which may be on the port that is looked at.
#[tokio::test]
async fn a_second_start_does_not_show_the_other_kind() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, root) = (tmp.path().join("data"), tmp.path().join("data-demo"));
    let real = start(&data, false).await;
    let demo = start(&root, true).await;
    let run = |folder: &Path, port, demo| {
        let options = options(folder, port, demo);
        timeout(LIMIT, server::run(options, CancellationToken::new()))
    };
    let (own, own_demo, crossed, crossed_demo) = tokio::join!(
        run(&data, real.port, false),
        run(&root, demo.port, true),
        run(&data, demo.port, false),
        run(&root, real.port, true),
    );
    own.unwrap().unwrap();
    own_demo.unwrap().unwrap();
    for crossed in [crossed, crossed_demo] {
        let error = crossed.unwrap().unwrap_err().to_string();
        assert!(error.contains("sedang dipakai"), "{error}");
    }
    real.stop().await;
    demo.stop().await;
}

// --- Logging in --------------------------------------------------------------

#[tokio::test]
async fn the_login_cookies_differ() {
    let app = TestApp::new_demo().await;
    let res = app.login("admin", PASSWORD).await;
    let cookie = res.headers[header::SET_COOKIE].to_str().unwrap().to_owned();
    assert!(cookie.starts_with("sid_demo="), "{cookie}");
    assert_eq!(app.get("/").await.status, StatusCode::OK);

    // The same token under the name of the real program.
    let token = cookie["sid_demo=".len()..].split(';').next().unwrap();
    let jar = BTreeMap::from([("sid".to_owned(), token.to_owned())]);
    let own = app.swap_cookies(jar);
    let res = app.get("/").await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.headers[header::LOCATION], "/login");

    // Logging out of the demo leaves the other cookie alone.
    app.swap_cookies(own);
    let res = app.post_form("/logout", &[]).await;
    let cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with("sid_demo=;"), "{cookie}");
    assert_eq!(app.get("/").await.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn every_account_is_told_and_works() {
    let app = TestApp::new_demo().await;
    for page in ["/demo", "/login"] {
        let res = app.get(page).await;
        assert_shows(&res, PASSWORD);
        for account in &ACCOUNTS {
            assert_shows(&res, &format!("<strong>{}</strong>", account.username));
        }
    }
    let about = app.get("/demo").await;
    assert_shows(&about, "Jangan isi data santri asli di mode demo.");
    for account in &ACCOUNTS {
        login_demo(&app, account.username).await;
        let role: String = sqlx::query_scalar(
            "SELECT group_concat(role) FROM user_roles r JOIN users u ON u.id = r.user_id \
             WHERE username = ?",
        )
        .bind(account.username)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
        assert_eq!(role, account.role);
    }

    let app = TestApp::new().await;
    assert_eq!(app.get("/demo").await.status, StatusCode::NOT_FOUND);
    assert!(!app.get("/login").await.body.contains(PASSWORD));
}

// --- The banner --------------------------------------------------------------

/// A payment, for its receipt.
async fn payment(app: &TestApp) {
    let santri = app.create_santri("001", "Ahmad", "L", None).await;
    let now = "'2026-01-05T00:00:00Z'";
    let sql = format!(
        "INSERT INTO fee_types(id, name, default_amount, recurrence, created_at) \
         VALUES (1, 'SPP', 1000, 'bulanan', {now}); \
         INSERT INTO bills(id, santri_id, fee_type_id, period, title, gross_amount, amount, \
         paid_amount, status, unique_code, source, created_at) VALUES (1, {santri}, 1, \
         '2026-01', 'SPP Januari', 1000, 1000, 1000, 'lunas', 1, 'manual', {now}); \
         INSERT INTO payments(id, receipt_no, bill_id, amount, method, paid_on, received_by, \
         created_at) VALUES (1, 'KW-1', 1, 1000, 'tunai', '2026-01-05', 1, {now});"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&app.state.pool)
        .await
        .unwrap();
}

fn banners(res: &TestResponse) -> usize {
    res.body.matches("MODE DEMO").count()
}

#[tokio::test]
async fn every_page_has_the_banner() {
    let demo = TestApp::new_demo().await;
    let real = TestApp::new().await;
    real.create_user("admin", PASSWORD, &["admin"]).await;
    for (app, expected) in [(&demo, 1), (&real, 0)] {
        assert_eq!(banners(&app.get("/login").await), expected);
        if expected == 0 {
            // As the demo has.
            payment(app).await;
        }
        login_demo(app, "admin").await;
        for (path, status) in [
            ("/", StatusCode::OK),
            ("/santri", StatusCode::OK),
            ("/pembayaran/1/kuitansi", StatusCode::OK),
            ("/tidak-ada", StatusCode::NOT_FOUND),
        ] {
            let res = app.get(path).await;
            assert_eq!(res.status, status, "{path}");
            assert_eq!(banners(&res), expected, "{path}");
            assert_eq!(res.body.contains(BANNER), expected == 1, "{path}");
            // Whole, also as the browser counts it, and the same for HEAD.
            let length = res.body.len().to_string();
            assert_eq!(res.headers[header::CONTENT_LENGTH], length, "{path}");
            let head = Request::head(path).body(Body::empty()).unwrap();
            let head = app.send(head).await;
            assert_eq!(head.headers[header::CONTENT_LENGTH], length, "{path}");
        }
        // Refused before it reaches any page.
        let elsewhere = Request::post("/login")
            .header("Sec-Fetch-Site", "cross-site")
            .body(Body::empty())
            .unwrap();
        let res = app.send(elsewhere).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert_eq!(banners(&res), expected);

        let part = Request::get("/santri")
            .header("HX-Request", "true")
            .body(Body::empty())
            .unwrap();
        let part = app.send(part).await;
        assert!(part.body.contains("Ahmad"), "{}", part.body);
        assert_eq!(banners(&part), 0);
        for path in ["/santri/1/keuangan.csv", "/static/app.css"] {
            let res = app.get(path).await;
            assert_eq!(res.status, StatusCode::OK, "{path}");
            assert_eq!(banners(&res), 0, "{path}");
        }
    }
}

#[tokio::test]
async fn a_download_still_arrives_whole() {
    let app = TestApp::new_demo().await;
    login_demo(&app, "admin").await;
    let request = Request::get("/backup/lengkap").body(Body::empty()).unwrap();
    let res = app.respond(request).await;
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/zip");
    let length: usize = res.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body = axum::body::to_bytes(res.into_body(), usize::MAX).await;
    assert_eq!(body.unwrap().len(), length);
}

// --- Nothing leaves ----------------------------------------------------------

async fn queue(pool: &SqlitePool, status: &str) {
    sqlx::query(
        "INSERT INTO wa_outbox(kind, priority, to_number, body, status, next_attempt_at, \
         queued_at, created_at) VALUES ('balasan', 1, '6280012345', 'Halo', ?2, ?1, ?1, ?1)",
    )
    .bind(db::timestamp(OffsetDateTime::now_utc()).unwrap())
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
}

/// How often something was asked of Meta or set, as the activity log tells.
async fn noted(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE entity IN ('wa_meta','setting','backup')",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Ends the program with the test, however that ends.
struct Program(std::process::Child);

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The program itself, with Meta and every proxy at one address that must not
/// be asked for anything.
#[tokio::test]
async fn nothing_leaves_the_demo() {
    let stub = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    stub.set_nonblocking(true).unwrap();
    let elsewhere = format!("http://{}", stub.local_addr().unwrap());

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data-demo"));
    let port = free_port();
    let mut command = Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"));
    command.arg("--data-dir").arg(&data_dir.root);
    command.args(["--demo", "--no-browser", "--port", &port.to_string()]);
    for name in [GRAPH_URL_VAR, "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        command.env(name, &elsewhere);
        if name != GRAPH_URL_VAR {
            command.env(name.to_lowercase(), &elsewhere);
        }
    }
    command.env_remove("NO_PROXY").env_remove("no_proxy");
    let program = Program(command.spawn().unwrap());
    timeout(LIMIT, async {
        while ask(port, "GET /health HTTP/1.0\r\n\r\n".to_owned())
            .await
            .is_none()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("it starts");

    let pool = db::open_unmigrated(&data_dir).await.unwrap();
    for (key, value) in [
        ("wa_token", "EAAGtokencontoh1234"),
        ("wa_app_secret", "rahasiaaplikasi"),
        ("wa_verify_token", "cek"),
        ("wa_phone_number_id", "555"),
        ("wa_waba_id", "999"),
        ("public_url", "https://sim.contoh.invalid"),
        ("wa_mode", "api"),
    ] {
        set(&pool, key, value).await;
    }
    let now = db::timestamp(OffsetDateTime::now_utc()).unwrap();
    // An answer may only be sent soon after a message.
    sqlx::query(
        "INSERT INTO wa_inbox(wa_message_id, from_number, kind, body, received_at) \
         VALUES ('m1', '6280012345', 'teks', 'Halo', ?)",
    )
    .bind(&now)
    .execute(&pool)
    .await
    .unwrap();
    queue(&pool, "menunggu").await;

    // The worker of the demo looks every 2 seconds.
    let sent = timeout(Duration::from_secs(10), async {
        loop {
            let sent: Option<String> = sqlx::query_scalar(
                "SELECT wa_message_id FROM wa_outbox \
                 WHERE status = 'terkirim' AND to_number = '6280012345'",
            )
            .fetch_optional(&pool)
            .await
            .unwrap();
            if let Some(id) = sent {
                break id;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("sent within seconds");
    assert!(sent.starts_with("wamid.demo-"), "{sent}");

    let login = format!("username=admin&password={PASSWORD}");
    let answer = post(port, "/login", "", &login).await;
    let (_, cookie) = answer.split_once("set-cookie: ").expect("logged in");
    let cookie = cookie.split(';').next().unwrap();
    let before = noted(&pool).await;
    for (path, body) in [
        ("/wa/pengaturan/daftarkan-nomor", "tiket=x&pin=123456"),
        ("/wa/pengaturan/sambungkan-webhook", "tiket=x"),
        ("/akses-luar", "address=https%3A%2F%2Fsim.contoh.invalid"),
        ("/akses-luar/periksa", ""),
        ("/backup/folder", "folder=%2Ftmp"),
    ] {
        let answer = post(port, path, cookie, body).await;
        assert!(answer.starts_with("HTTP/1.1 200"), "{path}: {answer}");
        assert!(answer.contains(UNAVAILABLE), "{path}: {answer}");
    }
    assert_eq!(noted(&pool).await, before, "nothing was done");

    queue(&pool, "gagal").await;
    for page in ["/wa/kirim", "/wa/antrean"] {
        let page = get(port, page, cookie).await;
        assert!(!page.contains("wa.me"), "{page}");
    }
    let page = get(port, "/wa/kirim", cookie).await;
    assert!(page.contains("\"/simulator?nomor=6280012345\""), "{page}");
    pool.close().await;
    drop(program);
    let asked = stub.accept().map(|(_, from)| from);
    assert!(asked.is_err(), "asked by {asked:?}");
}

#[tokio::test]
async fn the_real_program_still_links_to_whatsapp() {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    login_demo(&app, "admin").await;
    queue(&app.state.pool, "menunggu").await;
    let page = app.get("/wa/kirim").await;
    assert_shows(&page, "https://wa.me/6280012345?text=Halo");
}

#[tokio::test]
async fn photos_are_given_once_and_capped() {
    let sim = SimTransport::default();
    let id = sim.put_photo(b"foto".to_vec());
    assert_eq!(sim.download_media(&id).await.unwrap(), b"foto");
    assert!(matches!(
        sim.download_media(&id).await,
        Err(SendError::Fatal(_))
    ));

    let ids: Vec<String> = (0..21).map(|n| sim.put_photo(vec![n])).collect();
    assert!(sim.download_media(&ids[0]).await.is_err(), "the oldest");
    for (n, id) in ids.iter().enumerate().skip(1) {
        assert_eq!(sim.download_media(id).await.unwrap(), [n as u8]);
    }
}

#[tokio::test]
async fn the_simulator_sends_and_registers_nothing() {
    let sim = SimTransport::default();
    let message = Outgoing {
        to: "6280012345".into(),
        content: Content::Text("Halo".into()),
    };
    let (a, b) = (sim.send(&message).await, sim.send(&message).await);
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(a.starts_with("wamid.demo-") && a != b, "{a} {b}");
    let refused = Err(SendError::Fatal("Tidak tersedia di mode demo".into()));
    assert_eq!(sim.register("123456").await, refused);
    assert_eq!(sim.subscribe().await, refused);
}

// --- Backups -----------------------------------------------------------------

async fn full_backup(app: &TestApp) -> Vec<u8> {
    let now = OffsetDateTime::now_utc();
    let made = backup::create(&app.state.pool, &app.state.data_dir, Kind::Lengkap, now).await;
    fs::read(made.unwrap()).unwrap()
}

async fn restore(app: &TestApp, zip: &[u8]) -> TestResponse {
    let file = Some(("file", "openrustsimponpes.zip", zip));
    app.post_multipart("/backup/pulihkan", &[], file).await
}

#[tokio::test]
async fn backups_do_not_cross() {
    let mut demo = TestApp::new_demo().await;
    login_demo(&demo, "admin").await;
    let real = TestApp::new().await;
    real.create_user("admin", PASSWORD, &["admin"]).await;
    login_demo(&real, "admin").await;
    let (from_demo, from_real) = (full_backup(&demo).await, full_backup(&real).await);

    for (app, zip, message, name) in [
        (
            &real,
            &from_demo,
            "Backup ini berasal dari mode demo.",
            "Pondok Uji",
        ),
        (
            &demo,
            &from_real,
            "Ini backup data asli. Mode demo hanya menerima backup demo.",
            "Pondok Contoh Al-Hidayah",
        ),
    ] {
        assert_shows(&restore(app, zip).await, message);
        // Also one that lies among the backups of the program.
        let file = "openrustsimponpes-20260301-100000-harian.zip";
        fs::write(app.state.data_dir.backups.join(file), zip).unwrap();
        let path = format!("/backup/pulihkan/{file}");
        assert_shows(&app.post_form(&path, &[]).await, message);

        assert!(!app.state.data_dir.restore.exists());
        let pondok: String = sqlx::query_scalar("SELECT name FROM pondok_profile")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(pondok, name);
    }

    // Its own is taken, and what comes back is a demo still.
    let res = restore(&demo, &from_demo).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let page = demo.get("/backup/pulihkan").await;
    let (_, id) = page.body.split_once(r#"name="id" value=""#).unwrap();
    let id = id.split('"').next().unwrap();
    let fields = [("id", id), ("kata", "PULIHKAN")];
    let wait = demo.post_form("/backup/pulihkan/konfirmasi", &fields).await;
    assert_shows(&wait, "Data sedang dipulihkan");
    assert_eq!(banners(&wait), 1);
    demo.restart().await.expect("restored");
    let mark = app_settings::get(&demo.state.pool, "demo").await.unwrap();
    assert_eq!(mark.as_deref(), Some("1"));
    login_demo(&demo, "admin").await;
}

/// A backup may name a second folder, which the demo must not write to.
#[tokio::test]
async fn a_demo_has_no_second_folder() {
    let app = TestApp::new_demo().await;
    set(&app.state.pool, "backup_second_folder", "/media/usb").await;
    demo::check_open(&app.state.pool).await.unwrap();
    let folder = app_settings::get(&app.state.pool, "backup_second_folder").await;
    assert_eq!(folder.unwrap(), None);
}
