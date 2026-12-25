mod common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::setup;

const WRONG_CODE: &str = "Kode pengaturan awal salah";
const LOCKED: &str = "Terlalu banyak kode salah. Kode baru ditampilkan di PC server, \
                      coba lagi dalam 1 menit.";
const CODE_FIELD: &str = r#"name="setup_code""#;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nisi gambar";
const JPG: &[u8] = b"\xFF\xD8\xFF\xE0isi gambar";

const FIELDS: [(&str, &str); 6] = [
    ("pondok_name", "Pondok Al-Hikmah"),
    ("address", "Jl. Kyai Haji No. 1"),
    ("username", "admin"),
    ("full_name", "Ustadz Ahmad"),
    ("password", "rahasia123"),
    ("password_confirm", "rahasia123"),
];

/// The valid form with some fields replaced.
fn fields_with<'a>(changes: &[(&str, &'a str)]) -> Vec<(&'static str, &'a str)> {
    FIELDS
        .iter()
        .map(|&(name, value)| {
            let changed = changes.iter().find(|(field, _)| *field == name);
            (name, changed.map_or(value, |&(_, new)| new))
        })
        .collect()
}

/// A fresh install opened in the browser of the server PC, which needs no code.
async fn fresh_on_server_pc() -> TestApp {
    let mut app = TestApp::new_fresh().await;
    app.ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    app
}

fn current_code(app: &TestApp) -> String {
    app.state
        .setup_code
        .current()
        .expect("code on a fresh install")
}

/// The valid form plus the setup code field.
async fn submit_with_code(app: &TestApp, code: &str) -> TestResponse {
    let mut fields = FIELDS.to_vec();
    fields.push(("setup_code", code));
    app.post_multipart("/setup", &fields, None).await
}

async fn submit(app: &TestApp) -> TestResponse {
    app.post_multipart("/setup", &FIELDS, None).await
}

async fn count(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn assert_nothing_created(app: &TestApp) {
    assert_eq!(count(app, "SELECT COUNT(*) FROM pondok_profile").await, 0);
    assert_eq!(count(app, "SELECT COUNT(*) FROM users").await, 0);
}

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.headers[header::LOCATION], to);
}

#[tokio::test]
async fn fresh_install_redirects_everything_to_setup() {
    let app = TestApp::new_fresh().await;
    for path in ["/", "/login", "/tidak-ada"] {
        assert_redirects(&app.get(path).await, "/setup");
    }
    assert_redirects(&app.login("admin", "rahasia123").await, "/setup");
    assert_eq!(app.get("/health").await.status, StatusCode::OK);
    assert_eq!(app.get("/static/app.css").await.status, StatusCode::OK);

    let res = app.get("/setup").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(r#"enctype="multipart/form-data""#));
    for name in FIELDS.iter().map(|(name, _)| *name).chain(["logo"]) {
        assert!(
            res.body.contains(&format!(r#"name="{name}""#)),
            "missing {name}"
        );
    }
}

#[tokio::test]
async fn setup_creates_profile_and_admin_and_logs_in() {
    let app = fresh_on_server_pc().await;
    let res = submit(&app).await;
    assert_redirects(&res, "/mulai");
    let cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with("sid="));
    for attribute in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=2592000"] {
        assert!(cookie.contains(attribute), "missing {attribute}");
    }

    let profile: (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT name, address, logo_path FROM pondok_profile WHERE id = 1")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(profile.0, "Pondok Al-Hikmah");
    assert_eq!(profile.1.as_deref(), Some("Jl. Kyai Haji No. 1"));
    assert_eq!(profile.2, None);
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT r.role FROM users u JOIN user_roles r ON r.user_id = u.id \
         WHERE u.username = 'admin' AND u.full_name = 'Ustadz Ahmad' AND u.active = 1",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(roles, ["admin"]);

    let home = app.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("Ustadz Ahmad"));
    // The stored hash works with a normal login.
    assert_redirects(&app.login("admin", "rahasia123").await, "/");
}

#[tokio::test]
async fn setup_validates() {
    let app = fresh_on_server_pc().await;
    type Case = (&'static [(&'static str, &'static str)], &'static str);
    let cases: [Case; 6] = [
        (
            &[("password", "1234567"), ("password_confirm", "1234567")],
            "Password minimal 8 karakter",
        ),
        // Eight bytes, four characters.
        (
            &[("password", "éééé"), ("password_confirm", "éééé")],
            "Password minimal 8 karakter",
        ),
        (
            &[("password_confirm", "rahasia124")],
            "Konfirmasi password tidak sama",
        ),
        (&[("pondok_name", "   ")], "Nama pondok wajib diisi"),
        (&[("username", " ")], "Username wajib diisi"),
        (&[("full_name", "")], "Nama lengkap wajib diisi"),
    ];
    for (changes, message) in cases {
        let res = app
            .post_multipart("/setup", &fields_with(changes), None)
            .await;
        assert_eq!(res.status, StatusCode::OK, "{message}");
        assert!(res.body.contains(message), "missing {message:?}");
        assert!(!res.headers.contains_key(header::SET_COOKIE));
        // Typed values are kept, passwords are not.
        assert!(res.body.contains("Jl. Kyai Haji No. 1"));
        assert!(!res.body.contains("rahasia12"));
    }
    assert_nothing_created(&app).await;
}

#[tokio::test]
async fn setup_applies_the_username_rule() {
    const BAD_USERNAME: &str = "Username hanya boleh huruf kecil, angka, titik, garis bawah, \
                                atau tanda hubung (3–32 karakter)";
    let app = fresh_on_server_pc().await;
    let too_long = "a".repeat(33);
    for bad in ["ab", "admin pondok", "admin@pondok", "admín", &too_long] {
        let fields = fields_with(&[("username", bad)]);
        let res = app.post_multipart("/setup", &fields, None).await;
        assert!(res.body.contains(BAD_USERNAME), "{bad:?}: {}", res.body);
    }
    assert_nothing_created(&app).await;

    let fields = fields_with(&[("username", " Admin.Pondok ")]);
    assert_redirects(&app.post_multipart("/setup", &fields, None).await, "/mulai");
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM users WHERE username = 'admin.pondok' COLLATE BINARY"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn setup_saves_logo() {
    let cases = [
        ("Lambang.PNG", PNG, "logo.png"),
        ("foto.jpg", JPG, "logo.jpg"),
        ("foto.jpeg", JPG, "logo.jpg"),
    ];
    for (filename, content, saved) in cases {
        let app = fresh_on_server_pc().await;
        let res = app
            .post_multipart("/setup", &FIELDS, Some(("logo", filename, content)))
            .await;
        assert_redirects(&res, "/mulai");
        let file = app.state.data_dir.uploads.join(saved);
        assert_eq!(std::fs::read(file).unwrap(), content);
        let path: String = sqlx::query_scalar("SELECT logo_path FROM pondok_profile")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(path, format!("uploads/{saved}"));
    }
}

#[tokio::test]
async fn empty_logo_field_is_ignored() {
    // What browsers send when no file is chosen.
    let app = fresh_on_server_pc().await;
    let res = app
        .post_multipart("/setup", &FIELDS, Some(("logo", "", b"")))
        .await;
    assert_redirects(&res, "/mulai");
    assert_eq!(
        std::fs::read_dir(&app.state.data_dir.uploads)
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn setup_rejects_bad_logo() {
    let mut max = PNG.to_vec();
    max.resize(1024 * 1024, 0);
    let mut too_big = max.clone();
    too_big.push(0);
    // Larger than axum's default body limit, and than our own.
    let mut huge = max.clone();
    huge.resize(3 * 1024 * 1024, 0);
    let mut enormous = max.clone();
    enormous.resize(11 * 1024 * 1024, 0);

    const TYPE: &str = "Logo harus berupa gambar PNG atau JPG";
    const SIZE: &str = "Ukuran logo maksimal 1 MB";
    let cases: [(&str, &[u8], &str); 6] = [
        ("logo.gif", b"GIF89a....", TYPE),
        ("logo.png", b"<html>bukan gambar</html>", TYPE),
        ("logo.exe", PNG, TYPE),
        ("logo.png", &too_big, SIZE),
        ("logo.png", &huge, SIZE),
        ("logo.png", &enormous, SIZE),
    ];
    let app = fresh_on_server_pc().await;
    for (filename, content, message) in cases {
        let res = app
            .post_multipart("/setup", &FIELDS, Some(("logo", filename, content)))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{filename} {}", content.len());
        assert!(res.body.contains(message), "missing {message:?}");
    }
    assert_nothing_created(&app).await;
    assert_eq!(
        std::fs::read_dir(&app.state.data_dir.uploads)
            .unwrap()
            .count(),
        0
    );

    let res = app
        .post_multipart("/setup", &FIELDS, Some(("logo", "logo.png", &max)))
        .await;
    assert_redirects(&res, "/mulai");
}

#[tokio::test]
async fn is_done_follows_the_profile_row() {
    let app = fresh_on_server_pc().await;
    assert!(!setup::is_done(&app.state.pool).await.unwrap());
    submit(&app).await;
    assert!(setup::is_done(&app.state.pool).await.unwrap());
}

#[tokio::test]
async fn setup_closed_after_done() {
    let app = fresh_on_server_pc().await;
    assert_redirects(&submit(&app).await, "/mulai");
    assert_redirects(&app.get("/setup").await, "/");
    let res = app
        .post_multipart("/setup", &fields_with(&[("username", "penyusup")]), None)
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert!(!res.headers.contains_key(header::SET_COOKIE));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);
}

#[tokio::test]
async fn simultaneous_setups_create_one_admin() {
    let app = fresh_on_server_pc().await;
    let other = fields_with(&[("username", "admin2")]);
    let (a, b) = tokio::join!(submit(&app), app.post_multipart("/setup", &other, None));
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::SEE_OTHER, StatusCode::FORBIDDEN]);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM user_roles").await, 1);
}

#[tokio::test]
async fn home_shows_lan_address_and_qr() {
    let app = TestApp::new().await;
    app.create_user("budi", "rahasia123", &["ustadz"]).await;
    app.login("budi", "rahasia123").await;
    let res = app.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("http://"));
    assert!(res.body.contains(":8080"));
    assert!(res.body.contains("<svg"));
    assert!(!res.body.contains("<?xml"));
}

#[tokio::test]
async fn setup_from_lan_requires_code() {
    let app = TestApp::new_fresh().await;
    let code = current_code(&app);
    assert_eq!(code.len(), 6);
    assert!(code.bytes().all(|b| b.is_ascii_digit()));

    let page = app.get("/setup").await;
    assert!(page.body.contains(CODE_FIELD));
    assert!(page.body.contains("Lihat di layar/konsol PC server"));
    assert!(!page.body.contains(&code));

    // Differs from the real code in the last digit only.
    let last = if code.ends_with('0') { "1" } else { "0" };
    let near = format!("{}{last}", &code[..5]);
    let long = format!("{code}0");
    for wrong in [near.as_str(), &code[..5], long.as_str()] {
        let res = submit_with_code(&app, wrong).await;
        assert_eq!(res.status, StatusCode::OK, "{wrong:?}");
        assert!(res.body.contains(WRONG_CODE), "{wrong:?}");
        assert!(!res.headers.contains_key(header::SET_COOKIE));
    }
    // No code field at all.
    assert!(submit(&app).await.body.contains(WRONG_CODE));
    assert_nothing_created(&app).await;

    // Pasted with spaces around it.
    assert_redirects(
        &submit_with_code(&app, &format!(" {code} ")).await,
        "/mulai",
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM pondok_profile").await, 1);
}

#[tokio::test]
async fn setup_from_loopback_needs_no_code() {
    let peers = [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(127, 1, 2, 3)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()),
    ];
    for peer in peers {
        let mut app = TestApp::new_fresh().await;
        app.ip = peer;
        let page = app.get("/setup").await;
        assert!(!page.body.contains(CODE_FIELD), "{peer}");
        assert!(!page.body.contains("Kode pengaturan awal"), "{peer}");
        assert_redirects(&submit(&app).await, "/mulai");
    }
}

#[tokio::test]
async fn forwarded_header_does_not_waive_the_code() {
    let app = TestApp::new_fresh().await;
    let get = Request::get("/setup")
        .header("CF-Connecting-IP", "127.0.0.1")
        .body(Body::empty())
        .unwrap();
    assert!(app.send(get).await.body.contains(CODE_FIELD));
    let post = Request::post("/setup")
        .header("CF-Connecting-IP", "127.0.0.1")
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=x")
        .body(Body::from("--x--\r\n"))
        .unwrap();
    assert!(app.send(post).await.body.contains(WRONG_CODE));
}

#[tokio::test]
async fn tunnel_request_requires_code() {
    // cloudflared connects from this machine and names the visitor in a header.
    let app = fresh_on_server_pc().await;
    let get = Request::get("/setup")
        .header("CF-Connecting-IP", "203.0.113.9")
        .body(Body::empty())
        .unwrap();
    assert!(app.send(get).await.body.contains(CODE_FIELD));

    let post = |code: &str| {
        let mut body = String::new();
        for (name, value) in FIELDS.iter().copied().chain([("setup_code", code)]) {
            body.push_str(&format!(
                "--x\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            ));
        }
        body.push_str("--x--\r\n");
        Request::post("/setup")
            .header("CF-Connecting-IP", "203.0.113.9")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=x")
            .body(Body::from(body))
            .unwrap()
    };
    let res = app.send(post("")).await;
    assert!(res.body.contains(WRONG_CODE));
    assert_nothing_created(&app).await;
    assert_redirects(&app.send(post(&current_code(&app))).await, "/mulai");
}

#[tokio::test]
async fn five_wrong_codes_rotate_code() {
    let mut app = TestApp::new_fresh().await;
    let old = current_code(&app);
    let wrong = if old == "000000" { "111111" } else { "000000" };
    for _ in 0..4 {
        let res = submit_with_code(&app, wrong).await;
        assert!(res.body.contains(WRONG_CODE));
    }
    assert_eq!(current_code(&app), old);

    // The fifth, from another address: the count is for all sources together.
    app.ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
    let res = submit_with_code(&app, wrong).await;
    assert!(res.body.contains(LOCKED), "fifth wrong code");
    let new = current_code(&app);
    assert_ne!(new, old);

    // Nothing is accepted during the lock, not even the new code.
    let res = submit_with_code(&app, &new).await;
    assert!(res.body.contains(LOCKED));
    assert_nothing_created(&app).await;

    app.state.setup_code.end_lock();
    let res = submit_with_code(&app, &old).await;
    assert!(res.body.contains(WRONG_CODE), "old code after rotation");
    assert_nothing_created(&app).await;
    assert_redirects(&submit_with_code(&app, &new).await, "/mulai");
}

#[tokio::test]
async fn server_pc_is_not_affected_by_the_lock() {
    let mut app = TestApp::new_fresh().await;
    for _ in 0..5 {
        submit_with_code(&app, "salah").await;
    }
    app.ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    assert_redirects(&submit(&app).await, "/mulai");
}

#[tokio::test]
async fn setup_caps_the_password_length() {
    let app = fresh_on_server_pc().await;
    let long = "p".repeat(1025);
    let fields = fields_with(&[("password", &long), ("password_confirm", &long)]);
    let res = app.post_multipart("/setup", &fields, None).await;
    assert!(
        res.body
            .contains("Password terlalu panjang (maksimal 1024 karakter)."),
        "{}",
        res.body
    );
    assert_nothing_created(&app).await;

    let max = "p".repeat(1024);
    let fields = fields_with(&[("password", &max), ("password_confirm", &max)]);
    assert_redirects(&app.post_multipart("/setup", &fields, None).await, "/mulai");
}
