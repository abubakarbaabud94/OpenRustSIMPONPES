mod common;

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::TestApp;
use hmac::{Hmac, KeyInit, Mac};
use openrustsimponpes::app::build_router;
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
    port: u16,
    stop: CancellationToken,
    cycles: mpsc::UnboundedReceiver<Lifecycle>,
    task: JoinHandle<anyhow::Result<()>>,
}

async fn start(data_dir: PathBuf) -> Server {
    let port = free_port();
    let stop = CancellationToken::new();
    let (report, cycles) = mpsc::unbounded_channel();
    let task = tokio::spawn(server::run_observed(
        options(data_dir, port),
        stop.clone(),
        move |lifecycle| {
            let _ = report.send(lifecycle.clone());
        },
    ));
    Server {
        port,
        stop,
        cycles,
        task,
    }
}

impl Server {
    async fn next_cycle(&mut self) -> Lifecycle {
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
    let run = server::run(
        options(data_dir.root.clone(), free_port()),
        CancellationToken::new(),
    );
    let error = timeout(LIMIT, run).await.unwrap().unwrap_err();
    assert_eq!(
        error.to_string(),
        "Folder data sedang dipakai program lain."
    );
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
