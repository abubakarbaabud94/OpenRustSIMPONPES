//! State-changing requests that come from another site are refused.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use common::{TestApp, TestResponse};

const PASSWORD: &str = "rahasia123";
const REFUSED: &str = "Permintaan ditolak karena berasal dari situs lain. \
                       Muat ulang halaman lalu coba lagi.";
const HOST: &str = "192.168.1.10:8080";

/// A urlencoded POST with `Host` set and the given headers on top.
async fn post(app: &TestApp, path: &str, body: &str, headers: &[(&str, &str)]) -> TestResponse {
    let mut request = Request::post(path)
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    for &(name, value) in headers {
        request = request.header(name, value);
    }
    app.send(request.body(Body::from(body.to_owned())).unwrap())
        .await
}

async fn login_with(app: &TestApp, headers: &[(&str, &str)]) -> TestResponse {
    post(app, "/login", "username=admin&password=rahasia123", headers).await
}

async fn app_with_admin() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    app
}

async fn count(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

fn assert_refused(res: &TestResponse) {
    assert_eq!(res.status, StatusCode::FORBIDDEN, "body: {}", res.body);
    assert!(res.body.contains(REFUSED), "{}", res.body);
    assert!(!res.headers.contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn cross_origin_setup_creates_no_user() {
    let mut app = TestApp::new_fresh().await;
    app.ip = "127.0.0.1".parse().unwrap();
    let mut body = String::new();
    for (name, value) in [
        ("pondok_name", "Pondok Jahat"),
        ("username", "penyusup"),
        ("full_name", "Penyusup"),
        ("password", PASSWORD),
        ("password_confirm", PASSWORD),
    ] {
        body.push_str(&format!(
            "--b\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    body.push_str("--b--\r\n");
    let request = |origin: &str| {
        Request::post("/setup")
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
            .body(Body::from(body.clone()))
            .unwrap()
    };

    let res = app.send(request("http://jahat.example")).await;
    assert_refused(&res);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM pondok_profile").await, 0);

    // The same form from the server's own page works.
    let res = app.send(request("http://127.0.0.1:8080")).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);
}

#[tokio::test]
async fn requests_from_another_site_are_refused() {
    let app = app_with_admin().await;
    let cases: [&[(&str, &str)]; 11] = [
        &[("Origin", "http://jahat.example")],
        // Same host, another port.
        &[("Origin", "http://192.168.1.10:9999")],
        &[("Origin", "http://192.168.1.10")],
        &[("Origin", "null")],
        &[("Origin", "192.168.1.10:8080")],
        // A matching Referer does not make up for a wrong Origin.
        &[
            ("Origin", "http://jahat.example"),
            ("Referer", "http://192.168.1.10:8080/login"),
        ],
        &[("Referer", "http://jahat.example/192.168.1.10:8080")],
        &[("Referer", "http://jahat.example?//192.168.1.10:8080")],
        &[("Referer", "http://192.168.1.10:8080@jahat.example/")],
        &[("Sec-Fetch-Site", "cross-site")],
        &[
            ("Sec-Fetch-Site", "cross-site"),
            ("Origin", "http://192.168.1.10:8080"),
        ],
    ];
    for headers in cases {
        let res = login_with(&app, headers).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{headers:?}");
        assert_refused(&res);
    }
    // Refused before the login was looked at.
    assert_eq!(count(&app, "SELECT COUNT(*) FROM login_attempts").await, 0);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM sessions").await, 0);
}

#[tokio::test]
async fn own_pages_and_non_browser_clients_are_allowed() {
    let app = app_with_admin().await;
    let cases: [&[(&str, &str)]; 5] = [
        &[],
        &[("Origin", "http://192.168.1.10:8080")],
        // Behind a tunnel the page is served over HTTPS.
        &[
            ("Origin", "https://192.168.1.10:8080"),
            ("Sec-Fetch-Site", "same-origin"),
        ],
        &[("Referer", "http://192.168.1.10:8080/login?x=1")],
        &[("Sec-Fetch-Site", "none")],
    ];
    for headers in cases {
        let res = login_with(&app, headers).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{headers:?}");
    }
}

#[tokio::test]
async fn every_changing_method_is_checked_but_reading_is_not() {
    let app = app_with_admin().await;
    app.login("admin", PASSWORD).await;
    let origin = [("Origin", "http://jahat.example")];
    for path in ["/pengguna/baru", "/logout", "/tidak-ada"] {
        assert_refused(&post(&app, path, "", &origin).await);
    }
    for method in [Method::PUT, Method::PATCH, Method::DELETE] {
        let request = Request::builder()
            .method(method)
            .uri("/kelas")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, "http://jahat.example")
            .body(Body::empty())
            .unwrap();
        assert_refused(&app.send(request).await);
    }
    for method in [Method::GET, Method::HEAD] {
        let request = Request::builder()
            .method(method)
            .uri("/")
            .header(header::HOST, HOST)
            .header(header::ORIGIN, "http://jahat.example")
            .header("Sec-Fetch-Site", "cross-site")
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.send(request).await.status, StatusCode::OK);
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM sessions").await, 1);
}
