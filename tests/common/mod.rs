//! Shared test harness: a real router on top of a fresh, temporary data folder.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::response::Response;
use openrustsimponpes::app::{AppState, build_router};
use openrustsimponpes::auth::{password, session};
use openrustsimponpes::backup::restore::{self, Applied};
use openrustsimponpes::config::{self, DataDir};
use openrustsimponpes::db;
use openrustsimponpes::demo::{self, Demo, seed};
use openrustsimponpes::finance::clock;
use openrustsimponpes::server::Lifecycle;
use openrustsimponpes::setup::code::SetupCode;
use openrustsimponpes::wa::transport::{FakeTransport, Transport};
use tempfile::TempDir;
use time::{Date, OffsetDateTime};
use tokio::sync::OnceCell;
use tower::ServiceExt;

static SAMPLE: OnceCell<Sample> = OnceCell::const_new();

/// A folder as [`seed::build`] makes it, not to be changed.
pub struct Sample {
    pub root: PathBuf,
    /// The day it was made for.
    pub today: Date,
}

/// The example data of today, built once for all tests of a program. It stays
/// in the build folder, where the next run replaces it.
pub async fn sample() -> &'static Sample {
    SAMPLE
        .get_or_init(|| async {
            let program = std::env::current_exe().expect("own path");
            let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("contoh")
                .join(program.file_stem().expect("own name"));
            if root.exists() {
                std::fs::remove_dir_all(&root).expect("old sample");
            }
            let today = clock::local_today(clock::Zone::Wib);
            let target = DataDir::new(root.clone());
            seed::build(&target, today).await.expect("example data");
            Sample { root, today }
        })
        .await
}

pub fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("folder to copy") {
        let entry = entry.expect("entry");
        let (path, target) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy_folder(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("copy");
        }
    }
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

pub struct TestApp {
    pub state: AppState,
    /// The transport of `state.wa`: records what would have been sent.
    pub wa: Arc<FakeTransport>,
    /// Client address reported to the app; change it to simulate another device.
    pub ip: IpAddr,
    router: Router,
    cookies: Mutex<BTreeMap<String, String>>,
    // Held so the folder is removed only when the app is dropped.
    _tmp: TempDir,
}

impl TestApp {
    /// An installation on which the setup wizard has been completed.
    pub async fn new() -> Self {
        let app = Self::build(SetupCode::none(), false).await;
        sqlx::query(
            "INSERT INTO pondok_profile(id, name, created_at) \
             VALUES (1, 'Pondok Uji', strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
        )
        .execute(&app.state.pool)
        .await
        .expect("insert pondok profile");
        app
    }

    /// An installation that has not been set up yet.
    pub async fn new_fresh() -> Self {
        Self::build(SetupCode::generate(), false).await
    }

    /// The demo with its example data. Its messages go to the simulator, not to
    /// [`TestApp::wa`].
    pub async fn new_demo() -> Self {
        Self::build(SetupCode::none(), true).await
    }

    async fn build(setup_code: SetupCode, demo: bool) -> Self {
        let tmp = tempfile::tempdir().expect("temp dir");
        let data_dir = DataDir::new(tmp.path().join("data"));
        if demo {
            demo::mark_folder(&data_dir).expect("marker");
        }
        data_dir.ensure().expect("data dir");
        config::load_or_create(&data_dir).expect("config");
        if demo {
            copy_folder(&sample().await.root, &data_dir.root);
        }
        let pool = db::connect(&data_dir).await.expect("database");
        let demo = demo.then(|| Arc::new(Demo::default()));
        let wa = Arc::new(FakeTransport::default());
        let state = AppState {
            pool,
            data_dir: Arc::new(data_dir),
            port: config::DEFAULT_PORT,
            setup_code: Arc::new(setup_code),
            wa: match &demo {
                Some(demo) => demo.sim.clone(),
                None => wa.clone(),
            },
            lifecycle: Lifecycle::default(),
            full_backup: Arc::default(),
            tunnel: Arc::default(),
            meta_clicks: Arc::default(),
            demo,
        };
        Self {
            router: build_router(state.clone()),
            state,
            wa,
            ip: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
            cookies: Mutex::new(BTreeMap::new()),
            _tmp: tmp,
        }
    }

    /// What the server does between two cycles: closes the database, puts a
    /// confirmed restore in place and opens the database again. The cookies
    /// stay, as in a browser.
    pub async fn restart(&mut self) -> Option<Applied> {
        self.state.pool.close().await;
        let applied = restore::apply_pending(&self.state.data_dir, OffsetDateTime::now_utc())
            .await
            .expect("apply");
        self.state.pool = db::connect(&self.state.data_dir).await.expect("database");
        self.state.lifecycle = Lifecycle::default();
        self.router = build_router(self.state.clone());
        applied
    }

    /// Puts another transport in the place of the fake one.
    pub fn use_transport(&mut self, wa: Arc<dyn Transport>) {
        self.state.wa = wa;
        self.router = build_router(self.state.clone());
    }

    pub async fn get(&self, path: &str) -> TestResponse {
        let req = Request::get(path).body(Body::empty()).expect("request");
        self.send(req).await
    }

    pub async fn post_form(&self, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        let req = Request::post(path)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                serde_urlencoded::to_string(fields).expect("form"),
            ))
            .expect("request");
        self.send(req).await
    }

    /// Posts `multipart/form-data`. `file` is (field, filename, content).
    pub async fn post_multipart(
        &self,
        path: &str,
        fields: &[(&str, &str)],
        file: Option<(&str, &str, &[u8])>,
    ) -> TestResponse {
        const BOUNDARY: &str = "test-boundary-7d1f";
        let mut body = Vec::new();
        for (name, value) in fields {
            body.extend_from_slice(
                format!(
                    "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        }
        if let Some((name, filename, content)) = file {
            body.extend_from_slice(
                format!(
                    "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"; \
                     filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(content);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        let req = Request::post(path)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .body(Body::from(body))
            .expect("request");
        self.send(req).await
    }

    /// Inserts an active user directly into the database and returns its id.
    pub async fn create_user(&self, username: &str, password: &str, roles: &[&str]) -> i64 {
        let hash = password::hash(password).expect("password hash");
        let id = sqlx::query(
            "INSERT INTO users(username, full_name, password_hash, created_at) \
             VALUES (?, ?, ?, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
        )
        .bind(username)
        .bind(format!("Nama {username}"))
        .bind(hash)
        .execute(&self.state.pool)
        .await
        .expect("insert user")
        .last_insert_rowid();
        for role in roles {
            sqlx::query("INSERT INTO user_roles(user_id, role) VALUES (?, ?)")
                .bind(id)
                .bind(role)
                .execute(&self.state.pool)
                .await
                .expect("insert role");
        }
        id
    }

    /// Inserts an active santri, creating the class by name if needed.
    pub async fn create_santri(
        &self,
        nis: &str,
        name: &str,
        gender: &str,
        class: Option<&str>,
    ) -> i64 {
        let class_id: Option<i64> = match class {
            Some(class) => {
                sqlx::query("INSERT OR IGNORE INTO classes(name) VALUES (?)")
                    .bind(class)
                    .execute(&self.state.pool)
                    .await
                    .expect("insert class");
                let id = sqlx::query_scalar("SELECT id FROM classes WHERE name = ?")
                    .bind(class)
                    .fetch_one(&self.state.pool)
                    .await
                    .expect("class id");
                Some(id)
            }
            None => None,
        };
        sqlx::query(
            "INSERT INTO santri(nis, full_name, gender, class_id, created_at, updated_at) \
             VALUES (?, ?, ?, ?, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), \
             strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
        )
        .bind(nis)
        .bind(name)
        .bind(gender)
        .bind(class_id)
        .execute(&self.state.pool)
        .await
        .expect("insert santri")
        .last_insert_rowid()
    }

    /// Creates the user "bendahara" and logs in as it; returns the user id.
    pub async fn login_as_bendahara(&self) -> i64 {
        let id = self
            .create_user("bendahara", "rahasia123", &["bendahara"])
            .await;
        let res = self.login("bendahara", "rahasia123").await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "login bendahara");
        id
    }

    /// Replaces the cookie jar and returns the old one, to act as several users.
    pub fn swap_cookies(&self, jar: BTreeMap<String, String>) -> BTreeMap<String, String> {
        std::mem::replace(&mut self.cookies.lock().unwrap(), jar)
    }

    /// Starts a session without going through `/login`; returns its token.
    pub async fn session_for(&self, user_id: i64) -> String {
        let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_one(&self.state.pool)
            .await
            .expect("password hash");
        session::create(&self.state.pool, user_id, &hash)
            .await
            .expect("session")
            .expect("active user")
    }

    /// Logs in through `/login`; the session cookie stays in the jar.
    pub async fn login(&self, username: &str, password: &str) -> TestResponse {
        self.post_form("/login", &[("username", username), ("password", password)])
            .await
    }

    /// Sends any request, adding the client address and the stored cookies.
    pub async fn send(&self, req: Request<Body>) -> TestResponse {
        let res = self.respond(req).await;
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = to_bytes(res.into_body(), usize::MAX).await.expect("body");
        TestResponse {
            status,
            headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    }

    /// Like [`TestApp::send`], with the body still to be read, for downloads.
    pub async fn respond(&self, mut req: Request<Body>) -> Response {
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(self.ip, 50000)));
        let cookie = self
            .cookies
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if !cookie.is_empty() {
            req.headers_mut()
                .insert(header::COOKIE, cookie.parse().expect("cookie header"));
        }

        let res = self.router.clone().oneshot(req).await.expect("response");
        self.store_cookies(res.headers());
        res
    }

    fn store_cookies(&self, headers: &HeaderMap) {
        let mut jar = self.cookies.lock().unwrap();
        for value in headers.get_all(header::SET_COOKIE) {
            let value = value.to_str().expect("set-cookie");
            let mut parts = value.split(';').map(str::trim);
            let Some((name, val)) = parts.next().and_then(|p| p.split_once('=')) else {
                continue;
            };
            if val.is_empty() || parts.any(|p| p.eq_ignore_ascii_case("max-age=0")) {
                jar.remove(name);
            } else {
                jar.insert(name.to_owned(), val.to_owned());
            }
        }
    }
}
