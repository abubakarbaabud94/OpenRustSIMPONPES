mod common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};

const PASSWORD: &str = "rahasia123";
const LOCKED: &str = "Terlalu banyak percobaan. Coba lagi dalam 15 menit.";

async fn app_with_admin() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    app
}

async fn fail(app: &TestApp, username: &str, times: usize) {
    for _ in 0..times {
        let res = app.login(username, "salahsalah").await;
        assert!(res.body.contains("Username atau password salah"));
    }
}

fn assert_locked(res: &TestResponse) {
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(LOCKED), "expected a locked login page");
    assert!(!res.headers.contains_key(header::SET_COOKIE));
}

fn assert_logged_in(res: &TestResponse) {
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert!(res.headers.contains_key(header::SET_COOKIE));
}

/// Moves every recorded attempt into the past, e.g. `-16 minutes`.
async fn age_attempts(app: &TestApp, modifier: &str) {
    sqlx::query(
        "UPDATE login_attempts SET attempted_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?)",
    )
    .bind(modifier)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

/// Posts a wrong password with a `CF-Connecting-IP` header and returns the
/// address the attempt was counted against.
async fn counted_ip(peer: IpAddr, forwarded: &str) -> String {
    let mut app = app_with_admin().await;
    app.ip = peer;
    let req = Request::post("/login")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header("CF-Connecting-IP", forwarded)
        .body(Body::from("username=admin&password=salahsalah"))
        .unwrap();
    app.send(req).await;
    sqlx::query_scalar("SELECT ip FROM login_attempts")
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn five_failures_lock_username() {
    let mut app = app_with_admin().await;
    fail(&app, "admin", 5).await;
    assert_locked(&app.login("admin", PASSWORD).await);
    // The username is locked whatever the address or letter case.
    app.ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
    assert_locked(&app.login("ADMIN", PASSWORD).await);
}

#[tokio::test]
async fn lock_expires_after_15_minutes() {
    let app = app_with_admin().await;
    fail(&app, "admin", 5).await;
    age_attempts(&app, "-16 minutes").await;
    assert_logged_in(&app.login("admin", PASSWORD).await);
}

#[tokio::test]
async fn lock_lasts_15_minutes_from_the_last_failure() {
    let app = app_with_admin().await;
    fail(&app, "admin", 5).await;
    age_attempts(&app, "-10 minutes").await;
    // The first failure is now older than 15 minutes, the other four are not.
    sqlx::query(
        "UPDATE login_attempts SET attempted_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-20 minutes') \
         WHERE id = (SELECT MIN(id) FROM login_attempts)",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    assert_locked(&app.login("admin", PASSWORD).await);
}

#[tokio::test]
async fn twenty_failures_lock_ip() {
    let mut app = app_with_admin().await;
    for n in 0..20 {
        fail(&app, &format!("orang{n}"), 1).await;
    }
    assert_locked(&app.login("admin", PASSWORD).await);
    app.ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
    assert_logged_in(&app.login("admin", PASSWORD).await);
}

#[tokio::test]
async fn success_does_not_count() {
    let app = app_with_admin().await;
    fail(&app, "admin", 4).await;
    assert_logged_in(&app.login("admin", PASSWORD).await);
    fail(&app, "admin", 1).await;
    assert_logged_in(&app.login("admin", PASSWORD).await);
}

#[tokio::test]
async fn success_does_not_reset_the_ip_count() {
    let app = app_with_admin().await;
    for n in 0..19 {
        fail(&app, &format!("orang{n}"), 1).await;
    }
    assert_logged_in(&app.login("admin", PASSWORD).await);
    fail(&app, "orang19", 1).await;
    assert_locked(&app.login("admin", PASSWORD).await);
}

#[tokio::test]
async fn parallel_guesses_cannot_exceed_the_limit() {
    let app = app_with_admin().await;
    let guess = || app.login("admin", "salahsalah");
    let results = tokio::join!(
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
        guess(),
    );
    let results = [
        results.0, results.1, results.2, results.3, results.4, results.5, results.6, results.7,
    ];
    let locked = results.iter().filter(|r| r.body.contains(LOCKED)).count();
    assert_eq!(locked, 3);
}

#[tokio::test]
async fn spoofed_header_from_lan_peer_is_ignored() {
    let peer = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
    assert_eq!(counted_ip(peer, "203.0.113.9").await, "192.168.1.50");
}

#[tokio::test]
async fn header_from_loopback_peer_is_trusted() {
    for peer in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    ] {
        assert_eq!(counted_ip(peer, "203.0.113.9").await, "203.0.113.9");
    }
    let peer = IpAddr::V4(Ipv4Addr::LOCALHOST);
    assert_eq!(counted_ip(peer, "bukan alamat").await, "127.0.0.1");
}

#[tokio::test]
async fn successful_login_purges_old_attempts() {
    let app = app_with_admin().await;
    fail(&app, "orang", 2).await;
    age_attempts(&app, "-2 days").await;
    assert_logged_in(&app.login("admin", PASSWORD).await);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login_attempts")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(left, 1);
}

async fn attempts(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM login_attempts")
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn oversized_input_is_a_wrong_login_and_is_not_stored() {
    let app = app_with_admin().await;
    let long_name = "a".repeat(65);
    let long_password = "p".repeat(1025);
    for (username, password) in [
        (long_name.as_str(), PASSWORD),
        ("admin", long_password.as_str()),
    ] {
        let res = app.login(username, password).await;
        assert_eq!(res.status, StatusCode::OK);
        assert!(res.body.contains("Username atau password salah"));
        assert!(!res.headers.contains_key(header::SET_COOKIE));
    }
    assert_eq!(attempts(&app).await, 0);

    // The limits themselves are still tried.
    fail(&app, &"a".repeat(64), 1).await;
    let res = app.login("admin", &"p".repeat(1024)).await;
    assert!(res.body.contains("Username atau password salah"));
    assert_eq!(attempts(&app).await, 2);
}

#[tokio::test]
async fn every_attempt_purges_old_attempts() {
    let app = app_with_admin().await;
    fail(&app, "orang", 3).await;
    age_attempts(&app, "-25 hours").await;
    fail(&app, "admin", 1).await;
    assert_eq!(attempts(&app).await, 1);

    // Refused attempts too.
    fail(&app, "admin", 4).await;
    sqlx::query(
        "INSERT INTO login_attempts(username, ip, success, attempted_at) \
         VALUES ('orang', '192.0.2.9', 0, strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-25 hours'))",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    assert_locked(&app.login("admin", PASSWORD).await);
    assert_eq!(attempts(&app).await, 5);
}
