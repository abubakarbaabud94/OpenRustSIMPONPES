mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::setup;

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
    let app = TestApp::new_fresh().await;
    let res = submit(&app).await;
    assert_redirects(&res, "/");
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
    let app = TestApp::new_fresh().await;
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
async fn setup_saves_logo() {
    let cases = [
        ("Lambang.PNG", PNG, "logo.png"),
        ("foto.jpg", JPG, "logo.jpg"),
        ("foto.jpeg", JPG, "logo.jpg"),
    ];
    for (filename, content, saved) in cases {
        let app = TestApp::new_fresh().await;
        let res = app
            .post_multipart("/setup", &FIELDS, Some(("logo", filename, content)))
            .await;
        assert_redirects(&res, "/");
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
    let app = TestApp::new_fresh().await;
    let res = app
        .post_multipart("/setup", &FIELDS, Some(("logo", "", b"")))
        .await;
    assert_redirects(&res, "/");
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
    let app = TestApp::new_fresh().await;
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
    assert_redirects(&res, "/");
}

#[tokio::test]
async fn is_done_follows_the_profile_row() {
    let app = TestApp::new_fresh().await;
    assert!(!setup::is_done(&app.state.pool).await.unwrap());
    submit(&app).await;
    assert!(setup::is_done(&app.state.pool).await.unwrap());
}

#[tokio::test]
async fn setup_closed_after_done() {
    let app = TestApp::new_fresh().await;
    assert_redirects(&submit(&app).await, "/");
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
    let app = TestApp::new_fresh().await;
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
