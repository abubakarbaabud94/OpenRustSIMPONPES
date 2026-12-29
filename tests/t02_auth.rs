mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::auth::{self, CurrentUser, Role, password, session};
use openrustsimponpes::error::AppError;

const PASSWORD: &str = "rahasia123";
const WRONG_CREDENTIALS: &str = "Username atau password salah";

async fn logged_in(roles: &[&str]) -> TestApp {
    let app = TestApp::new().await;
    app.create_user("budi", PASSWORD, roles).await;
    let res = app.login("budi", PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    app
}

fn assert_redirects_to_login(res: &TestResponse) {
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.headers[header::LOCATION], "/login");
}

/// Moves a session timestamp into the past, e.g. `-8 days`.
async fn age_session(app: &TestApp, column: &'static str, modifier: &str) {
    let sql = match column {
        "created_at" => "UPDATE sessions SET created_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?)",
        "last_seen_at" => {
            "UPDATE sessions SET last_seen_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?)"
        }
        other => panic!("unknown column {other}"),
    };
    let done = sqlx::query(sql)
        .bind(modifier)
        .execute(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(done.rows_affected(), 1);
}

async fn last_seen(app: &TestApp) -> String {
    sqlx::query_scalar("SELECT last_seen_at FROM sessions")
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

#[test]
fn password_roundtrip() {
    let hash = password::hash(PASSWORD).unwrap();
    assert!(hash.starts_with("$argon2"));
    assert!(password::verify(PASSWORD, &hash));
    assert!(!password::verify("salah", &hash));
    assert!(!password::verify(PASSWORD, "bukan hash"));
}

#[test]
fn require_checks_roles() {
    let user = CurrentUser {
        attendance: Vec::new(),
        id: 1,
        username: "budi".into(),
        full_name: "Budi".into(),
        roles: vec![Role::Ustadz],
    };
    assert!(user.has(Role::Ustadz));
    assert!(!user.has(Role::Admin));
    assert!(auth::require(&user, &[Role::Admin, Role::Ustadz]).is_ok());
    assert!(matches!(
        auth::require(&user, &[Role::Admin, Role::Bendahara]),
        Err(AppError::Forbidden)
    ));
    for role in [Role::Admin, Role::Bendahara, Role::Ustadz] {
        assert_eq!(role.as_str().parse::<Role>().unwrap(), role);
    }
    assert!("santri".parse::<Role>().is_err());
}

#[tokio::test]
async fn login_page_has_form() {
    let app = TestApp::new().await;
    let res = app.get("/login").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(r#"name="username""#));
    assert!(res.body.contains(r#"name="password""#));
}

#[tokio::test]
async fn login_success_sets_cookie() {
    let app = TestApp::new().await;
    app.create_user("budi", PASSWORD, &["admin"]).await;
    let res = app.login("budi", PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(res.headers[header::LOCATION], "/");
    let cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with("sid="));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Lax"));
    assert!(cookie.contains("Path=/"));
    assert!(cookie.contains("Max-Age=2592000"));
    assert!(!cookie.contains("Secure"));
    assert_eq!(app.get("/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn session_token_stored_only_as_hash() {
    let app = TestApp::new().await;
    let id = app.create_user("budi", PASSWORD, &["admin"]).await;
    let token = app.session_for(id).await;
    // 32 bytes in unpadded base64url.
    assert_eq!(token.len(), 43);
    let stored: String = sqlx::query_scalar("SELECT token_hash FROM sessions")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_ne!(stored, token);
    let user = session::lookup(&app.state.pool, &token)
        .await
        .unwrap()
        .expect("valid session");
    assert_eq!(user.id, id);
    assert_eq!(user.roles, [Role::Admin]);
    session::destroy(&app.state.pool, &token).await.unwrap();
    let gone = session::lookup(&app.state.pool, &token).await.unwrap();
    assert!(gone.is_none());
}

#[tokio::test]
async fn login_wrong_password_shows_message() {
    let app = TestApp::new().await;
    app.create_user("budi", PASSWORD, &["admin"]).await;
    for (username, password) in [("budi", "salahsalah"), ("siapa", PASSWORD)] {
        let res = app.login(username, password).await;
        assert_eq!(res.status, StatusCode::OK);
        assert!(res.body.contains(WRONG_CREDENTIALS));
        assert!(!res.headers.contains_key(header::SET_COOKIE));
    }
}

#[tokio::test]
async fn inactive_user_cannot_login() {
    let app = TestApp::new().await;
    app.create_user("budi", PASSWORD, &["admin"]).await;
    sqlx::query("UPDATE users SET active = 0")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let res = app.login("budi", PASSWORD).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(WRONG_CREDENTIALS));
    assert!(!res.headers.contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn deactivated_user_loses_session() {
    let app = logged_in(&["admin"]).await;
    sqlx::query("UPDATE users SET active = 0")
        .execute(&app.state.pool)
        .await
        .unwrap();
    assert_redirects_to_login(&app.get("/").await);
}

#[tokio::test]
async fn protected_page_redirects_to_login() {
    let app = TestApp::new().await;
    assert_redirects_to_login(&app.get("/").await);
}

#[tokio::test]
async fn htmx_request_without_session_gets_401() {
    let app = TestApp::new().await;
    let req = Request::get("/")
        .header("HX-Request", "true")
        .header(header::COOKIE, "sid=palsu")
        .body(Body::empty())
        .unwrap();
    let res = app.send(req).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.headers["HX-Redirect"], "/login");
}

#[tokio::test]
async fn session_expires_after_7_days_idle() {
    let app = logged_in(&["admin"]).await;
    age_session(&app, "last_seen_at", "-6 days").await;
    assert_eq!(app.get("/").await.status, StatusCode::OK);
    age_session(&app, "last_seen_at", "-8 days").await;
    assert_redirects_to_login(&app.get("/").await);
}

#[tokio::test]
async fn session_expires_after_30_days_absolute() {
    let app = logged_in(&["admin"]).await;
    age_session(&app, "created_at", "-29 days").await;
    assert_eq!(app.get("/").await.status, StatusCode::OK);
    age_session(&app, "created_at", "-31 days").await;
    age_session(&app, "last_seen_at", "+0 seconds").await;
    assert_redirects_to_login(&app.get("/").await);
}

#[tokio::test]
async fn login_purges_expired_sessions_of_all_users() {
    let app = TestApp::new().await;
    let other = app.create_user("siti", PASSWORD, &["ustadz"]).await;
    app.create_user("budi", PASSWORD, &["admin"]).await;
    for column in ["last_seen_at", "created_at"] {
        app.session_for(other).await;
        let age = if column == "created_at" {
            "-31 days"
        } else {
            "-8 days"
        };
        age_session(&app, column, age).await;
        app.login("budi", PASSWORD).await;
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE user_id = ?")
            .bind(other)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(left, 0, "expired by {column}");
        sqlx::query("DELETE FROM sessions")
            .execute(&app.state.pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn last_seen_updated_at_most_once_a_minute() {
    let app = logged_in(&["admin"]).await;
    age_session(&app, "last_seen_at", "-30 seconds").await;
    let recent = last_seen(&app).await;
    app.get("/").await;
    assert_eq!(last_seen(&app).await, recent);

    age_session(&app, "last_seen_at", "-2 minutes").await;
    let old = last_seen(&app).await;
    app.get("/").await;
    assert!(last_seen(&app).await > old);
}

#[tokio::test]
async fn logout_destroys_session() {
    let app = TestApp::new().await;
    app.create_user("budi", PASSWORD, &["admin"]).await;
    let res = app.login("budi", PASSWORD).await;
    let set_cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
    let old_cookie = set_cookie.split(';').next().unwrap().to_owned();

    let res = app.post_form("/logout", &[]).await;
    assert_redirects_to_login(&res);
    let cleared = res.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cleared.contains("Max-Age=0"));

    let req = Request::get("/")
        .header(header::COOKIE, old_cookie)
        .body(Body::empty())
        .unwrap();
    assert_redirects_to_login(&app.send(req).await);
}

#[tokio::test]
async fn home_shows_menu_by_role() {
    let ustadz = logged_in(&["ustadz"]).await;
    let res = ustadz.get("/").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("Nama budi"));
    assert!(!res.body.contains("Pengaturan"));

    let admin = logged_in(&["admin"]).await;
    assert!(admin.get("/").await.body.contains("Pengaturan"));
}

/// A long write, such as a large import, must not turn page views into errors.
#[tokio::test]
async fn busy_database_does_not_break_page_views() {
    let app = TestApp::new().await;
    app.create_user("budi", PASSWORD, &["admin"]).await;
    app.login("budi", PASSWORD).await;
    sqlx::query(
        "UPDATE sessions SET last_seen_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 hour')",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    let before = last_seen(&app).await;

    // Held for longer than the busy timeout of the other connections.
    let writer = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let res = app.get("/").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    writer.rollback().await.unwrap();
    assert_eq!(last_seen(&app).await, before);
}
