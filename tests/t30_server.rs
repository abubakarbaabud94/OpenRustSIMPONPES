mod common;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::TestApp;
use hmac::{Hmac, KeyInit, Mac};
use openrustsimponpes::app::build_router;
use openrustsimponpes::backup;
use openrustsimponpes::config::DataDir;
use openrustsimponpes::db;
use openrustsimponpes::lock::{self, LockError};
use openrustsimponpes::server::{self, Lifecycle, ServeOptions};
use openrustsimponpes::wa::settings;
use openrustsimponpes::wa::transport::{Outgoing, Transport, TransportFuture};
use openrustsimponpes::wa::worker;
use sha2::Sha256;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(5);

fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn options(data_dir: PathBuf, port: u16) -> ServeOptions {
    ServeOptions {
        data_dir,
        port: Some(port),
        open_browser: false,
        as_service: false,
        demo: false,
    }
}

/// The body of `GET /health`, or nothing if nobody answers within a second.
async fn health(port: u16) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        answer
            .split_once("\r\n\r\n")
            .map(|(_, body)| body.to_owned())
    })
    .await
    .unwrap()
}

/// A server running in this process, and the lifecycle of each of its cycles.
struct Server {
    /// The cycle that [`start`] already waited for.
    first: Option<Lifecycle>,
    port: u16,
    stop: CancellationToken,
    cycles: mpsc::UnboundedReceiver<Lifecycle>,
    task: JoinHandle<anyhow::Result<()>>,
}

async fn start(data_dir: PathBuf) -> Server {
    start_on(data_dir, std::iter::repeat_with(free_port).take(10)).await
}

/// Starts on the first of `ports` that the server can take. A port found free
/// may be taken by another test before the server gets it.
async fn start_on(data_dir: PathBuf, ports: impl IntoIterator<Item = u16>) -> Server {
    for port in ports {
        let stop = CancellationToken::new();
        let (report, mut cycles) = mpsc::unbounded_channel();
        let task = tokio::spawn(server::run_observed(
            options(data_dir.clone(), port),
            stop.clone(),
            move |lifecycle| {
                let _ = report.send(lifecycle.clone());
            },
        ));
        match timeout(LIMIT, cycles.recv()).await.expect("starts in time") {
            Some(first) => {
                return Server {
                    first: Some(first),
                    port,
                    stop,
                    cycles,
                    task,
                };
            }
            // It ended without ever serving.
            None => {
                let error = task.await.unwrap().unwrap_err().to_string();
                assert!(error.contains("tidak bisa dipakai"), "{error}");
            }
        }
    }
    panic!("no port could be taken");
}

impl Server {
    async fn next_cycle(&mut self) -> Lifecycle {
        if let Some(first) = self.first.take() {
            return first;
        }
        timeout(LIMIT, self.cycles.recv())
            .await
            .expect("a cycle in time")
            .expect("the server is running")
    }

    async fn stop(self) {
        self.stop.cancel();
        timeout(LIMIT, self.task)
            .await
            .expect("stops in time")
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn stop_ends_the_server_and_releases_the_port() {
    let tmp = tempfile::tempdir().unwrap();
    let mut server = start(tmp.path().join("data")).await;
    server.next_cycle().await;
    let port = server.port;
    assert_eq!(health(port).await.as_deref(), Some("ok"));
    server.stop().await;
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).expect("the port is free again");
    lock::acquire(&DataDir::new(tmp.path().join("data"))).expect("the folder is free again");
}

#[tokio::test]
async fn restart_serves_again_on_the_same_port() {
    let tmp = tempfile::tempdir().unwrap();
    let mut server = start(tmp.path().join("data")).await;
    let first = server.next_cycle().await;
    assert_eq!(health(server.port).await.as_deref(), Some("ok"));

    first.request_restart();
    let second = server.next_cycle().await;
    assert!(!second.stopping().is_cancelled());
    assert_eq!(health(server.port).await.as_deref(), Some("ok"));
    assert!(!server.task.is_finished());
    server.stop().await;
}

#[tokio::test]
async fn second_instance_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data"));
    data_dir.ensure().unwrap();
    let held = lock::acquire(&data_dir).unwrap();
    assert!(matches!(lock::acquire(&data_dir), Err(LockError::Held)));
    drop(held);
    lock::acquire(&data_dir).expect("free again");
}

#[tokio::test]
async fn a_second_run_leaves_the_running_one_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let mut server = start(data.clone()).await;
    server.next_cycle().await;
    let second = server::run(options(data, server.port), CancellationToken::new());
    timeout(LIMIT, second)
        .await
        .expect("returns at once")
        .expect("is not an error");
    assert_eq!(health(server.port).await.as_deref(), Some("ok"));
    server.stop().await;
}

#[tokio::test]
async fn a_folder_in_use_without_a_server_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data"));
    data_dir.ensure().unwrap();
    let _held = lock::acquire(&data_dir).unwrap();
    // Held and never answering, so that no other test's server can be there.
    let silent = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = silent.local_addr().unwrap().port();
    let started = std::time::Instant::now();
    let run = server::run(
        options(data_dir.root.clone(), port),
        CancellationToken::new(),
    );
    let error = timeout(3 * LIMIT, run).await.unwrap().unwrap_err();
    assert_eq!(
        error.to_string(),
        "Folder data sedang dipakai program lain."
    );
    // The other program had time to finish starting.
    assert!(started.elapsed() >= Duration::from_secs(10));
}

#[tokio::test]
async fn a_second_run_waits_for_the_first_to_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data"));
    data_dir.ensure().unwrap();
    // The first copy: it holds the folder but does not serve yet.
    let _held = lock::acquire(&data_dir).unwrap();
    // Its port is taken all along, so that no other test can get it.
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let ready = Arc::new(AtomicBool::new(false));
    let serving = ready.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 1024]);
            let status = if serving.load(Ordering::SeqCst) {
                "200 OK"
            } else {
                "503 Service Unavailable"
            };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n\r\nok");
        }
    });
    let run = tokio::spawn(server::run(
        options(data_dir.root.clone(), port),
        CancellationToken::new(),
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!run.is_finished(), "gave up at once");
    ready.store(true, Ordering::SeqCst);
    timeout(LIMIT, run)
        .await
        .expect("finds it")
        .unwrap()
        .expect("is not an error");
}

/// A service manager starts a service again only after a failure, so a folder
/// that is held must be one, however well its holder answers.
#[tokio::test]
async fn a_service_fails_while_another_copy_holds_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let mut server = start(data.clone()).await;
    server.next_cycle().await;
    assert_eq!(health(server.port).await.as_deref(), Some("ok"));

    let as_service = ServeOptions {
        as_service: true,
        ..options(data.clone(), server.port)
    };
    let error = timeout(LIMIT, server::run(as_service, CancellationToken::new()))
        .await
        .expect("at once")
        .unwrap_err();
    assert!(matches!(error.downcast_ref(), Some(LockError::Held)));

    // As the unit starts it: the program itself ends with a failure.
    let port = server.port.to_string();
    let run = async |arguments: &'static [&'static str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"));
        command.arg("--data-dir").arg(&data);
        command.args(["--port", &port, "--no-browser"]);
        command.args(arguments);
        let status = tokio::task::spawn_blocking(move || command.status());
        timeout(LIMIT, status).await.unwrap().unwrap().unwrap()
    };
    assert_eq!(run(&["--as-service", "serve"]).await.code(), Some(1));
    assert!(run(&["serve"]).await.success());
    server.stop().await;
}

/// `openrustsimponpes | tee log` loses its `tee` at Ctrl+C, before the program
/// says that it stops.
#[cfg(unix)]
#[tokio::test]
async fn a_closed_output_keeps_nothing_from_working() {
    use std::process::{Command, Stdio};

    let tmp = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut program = Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"))
        .arg("--data-dir")
        .arg(tmp.path().join("data"))
        .args(["--no-browser", "--port", &port.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Nobody reads what it writes from now on.
    drop((program.stdout.take(), program.stderr.take()));
    let served = timeout(LIMIT, async {
        while health(port).await.is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let pid = program.id().to_string();
    let _ = Command::new("kill").args(["-TERM", &pid]).status();
    let ended = timeout(LIMIT, async {
        loop {
            if let Some(status) = program.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let _ = program.kill();
    let _ = program.wait();
    served.expect("it serves");
    assert!(ended.expect("it stops").success());
}

/// Some browser launchers block until the browser is closed, so the message
/// must be there before.
#[cfg(unix)]
#[tokio::test]
async fn a_second_start_speaks_before_it_opens_the_browser() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let mut server = start(data.clone()).await;
    server.next_cycle().await;
    // A launcher that takes a while. The `webbrowser` crate waits for a text
    // browser, which it knows by name.
    let browser = tmp.path().join("lynx");
    std::fs::write(&browser, "#!/bin/sh\nsleep 8\n").unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut second = Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"))
        .arg("--data-dir")
        .arg(&data)
        .args(["--port", &server.port.to_string()])
        .env("BROWSER", &browser)
        .env("DISPLAY", ":99")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = second.stdout.take().unwrap();
    let line = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    let line = timeout(LIMIT, line).await;
    let _ = second.kill();
    let _ = second.wait();
    server.stop().await;
    assert_eq!(line.expect("in time").unwrap(), "Program sudah berjalan.\n");
}

#[tokio::test]
async fn a_port_taken_in_between_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let taken = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let others = std::iter::repeat_with(free_port).take(10);
    let ports = std::iter::once(taken_port).chain(others);
    let mut server = start_on(tmp.path().join("data"), ports).await;
    server.next_cycle().await;
    assert_ne!(server.port, taken_port);
    server.stop().await;
}

#[tokio::test]
async fn start_empties_the_temporary_folder_but_a_second_start_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let data_dir = DataDir::new(data.clone());
    data_dir.ensure().unwrap();
    std::fs::write(data_dir.tmp.join("sisa"), "x").unwrap();
    let mut server = start(data.clone()).await;
    server.next_cycle().await;
    assert!(!data_dir.tmp.join("sisa").exists());

    std::fs::write(data_dir.tmp.join("dipakai"), "x").unwrap();
    server::run(options(data, server.port), CancellationToken::new())
        .await
        .unwrap();
    assert!(data_dir.tmp.join("dipakai").exists());
    server.stop().await;
}

#[tokio::test]
async fn a_started_server_makes_the_daily_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data"));
    data_dir.ensure().unwrap();
    let pool = db::connect(&data_dir).await.unwrap();
    sqlx::query(
        "INSERT INTO pondok_profile(id, name, created_at) \
         VALUES (1, 'Pondok Uji', '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let mut server = start(data_dir.root.clone()).await;
    server.next_cycle().await;
    timeout(LIMIT, async {
        while backup::list(&data_dir).unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a backup in time");
    server.stop().await;
}

/// A copy to a drive that does not answer never ends.
#[test]
fn file_work_that_hangs_does_not_hold_up_the_end() {
    let started = std::time::Instant::now();
    let answer = server::block_on(async {
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(20)));
        7
    });
    assert_eq!(answer.unwrap(), 7);
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// While the first one is still being followed.
#[cfg(unix)]
#[tokio::test]
async fn a_second_signal_ends_the_program_at_once() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let app = TestApp::new().await;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let second = tempfile::tempdir().unwrap();
    backup::set_second_folder(&app.state.pool, admin, second.path().to_str().unwrap())
        .await
        .unwrap();
    app.state.pool.close().await;
    // Reading it waits for a writer that never comes, like a drive that hangs.
    let marker = second.path().join(".openrustsimponpes-backup");
    std::fs::remove_file(&marker).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&marker)
            .status()
            .unwrap()
            .success()
    );

    let data_dir = app.state.data_dir.clone();
    let port = free_port().to_string();
    let mut program = Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"))
        .arg("--data-dir")
        .arg(&data_dir.root)
        .args(["--port", &port, "--no-browser"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let id = program.id().to_string();
    let interrupt = move || {
        let sent = Command::new("kill").args(["-INT", &id]).status();
        assert!(sent.unwrap().success());
    };
    let mut lines = BufReader::new(program.stdout.take().unwrap()).lines();
    let ended = tokio::task::spawn_blocking(move || {
        let deadline = std::time::Instant::now() + 2 * LIMIT;
        while backup::list(&data_dir).unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "no backup in time");
            std::thread::sleep(Duration::from_millis(20));
        }
        interrupt();
        let told = lines.any(|line| line.unwrap().starts_with("Menghentikan program."));
        assert!(told);
        std::thread::sleep(Duration::from_millis(500));
        assert!(program.try_wait().unwrap().is_none(), "the backup runs");
        interrupt();
        let deadline = std::time::Instant::now() + LIMIT;
        loop {
            if let Some(status) = program.try_wait().unwrap() {
                break Some(status);
            }
            if std::time::Instant::now() > deadline {
                program.kill().unwrap();
                program.wait().unwrap();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let status = ended.await.unwrap().expect("ends at once");
    assert_eq!(status.code(), Some(1));
}

/// Takes half a second for everything, and says when a send has started.
#[derive(Default)]
struct SlowTransport {
    started: Notify,
}

impl Transport for SlowTransport {
    fn send<'a>(&'a self, _message: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async {
            self.started.notify_one();
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok("wamid.slow".to_owned())
        })
    }

    fn download_media<'a>(&'a self, _media_id: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok(include_bytes!("fixtures/bukti.jpg").to_vec())
        })
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }
}

async fn api_mode(app: &TestApp) {
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let mut form = settings::current(&app.state.pool).await.unwrap();
    form.mode = "api".to_owned();
    form.token = "EAAGtokenrahasia1234".to_owned();
    form.app_secret = "rahasiaaplikasi".to_owned();
    form.verify_token = "tokenverifikasi".to_owned();
    form.phone_number_id = "1234567890".to_owned();
    settings::save(&app.state.pool, admin, form).await.unwrap();
}

#[tokio::test]
async fn a_message_being_sent_is_finished_before_stopping() {
    let app = TestApp::new().await;
    api_mode(&app).await;
    let number = "6281234567890";
    let now = db::timestamp(time::OffsetDateTime::now_utc()).unwrap();
    // Opens the window in which a reply goes out as text.
    sqlx::query(
        "INSERT INTO wa_inbox(wa_message_id, from_number, kind, body, received_at) \
         VALUES ('wamid.in', ?, 'teks', 'halo', ?)",
    )
    .bind(number)
    .bind(&now)
    .execute(&app.state.pool)
    .await
    .unwrap();
    for body in ["satu", "dua"] {
        sqlx::query(
            "INSERT INTO wa_outbox(kind, priority, to_number, body, next_attempt_at, queued_at, \
             created_at) VALUES ('balasan', 1, ?, ?, ?, ?, ?)",
        )
        .bind(number)
        .bind(body)
        .bind(&now)
        .bind(&now)
        .bind(&now)
        .execute(&app.state.pool)
        .await
        .unwrap();
    }
    let transport = Arc::new(SlowTransport::default());
    let mut state = app.state.clone();
    state.wa = transport.clone();
    let lifecycle = state.lifecycle.clone();

    let task = worker::spawn(state);
    timeout(LIMIT, transport.started.notified()).await.unwrap();
    lifecycle.stopping().cancel();
    timeout(LIMIT, task).await.expect("stops in time").unwrap();

    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT status, attempts FROM wa_outbox ORDER BY id")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [("terkirim".to_owned(), 1), ("menunggu".to_owned(), 0)]
    );
}

#[tokio::test]
async fn a_photo_being_downloaded_is_waited_for() {
    let app = TestApp::new().await;
    api_mode(&app).await;
    sqlx::query(
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
         VALUES ('Ani', '6281234567890', 'terdaftar', '2026-01-01T00:00:00Z')",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    let mut state = app.state.clone();
    state.wa = Arc::new(SlowTransport::default());
    let lifecycle = state.lifecycle.clone();

    let body = serde_json::json!({
        "object": "whatsapp_business_account",
        "entry": [{ "id": "1", "changes": [{ "field": "messages", "value": {
            "messaging_product": "whatsapp",
            "metadata": { "phone_number_id": "1234567890" },
            "messages": [{
                "from": "6281234567890", "id": "wamid.foto", "type": "image",
                "image": { "id": "media-1" }
            }]
        } }] }]
    })
    .to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(b"rahasiaaplikasi").unwrap();
    mac.update(body.as_bytes());
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let request = Request::post("/wa/webhook")
        .header("X-Hub-Signature-256", format!("sha256={hex}"))
        .body(Body::from(body))
        .unwrap();
    let response = tower::ServiceExt::oneshot(build_router(state), request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    timeout(LIMIT, lifecycle.finish_tasks()).await.unwrap();
    let stored: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM wa_inbox WHERE proof_id IS NOT NULL")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(stored, 1);
}
