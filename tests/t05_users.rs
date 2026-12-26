mod common;

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::auth::password;
use openrustsimponpes::users;

const PASSWORD: &str = "rahasia123";
const USERNAME_TAKEN: &str = "Username sudah dipakai";
const BAD_USERNAME: &str = "Username hanya boleh huruf kecil, angka, titik, garis bawah, \
                            atau tanda hubung (3–32 karakter)";
const SHORT_PASSWORD: &str = "Password minimal 8 karakter";
const LAST_ADMIN: &str = "Minimal harus ada satu admin aktif";
const NO_ROLE: &str = "Pilih minimal satu peran";
const WRONG_CREDENTIALS: &str = "Username atau password salah";

async fn app_with_admin() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.create_user("admin", PASSWORD, &["admin"]).await;
    app.login("admin", PASSWORD).await;
    (app, id)
}

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

async fn count(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn roles(app: &TestApp, id: i64) -> Vec<String> {
    sqlx::query_scalar("SELECT role FROM user_roles WHERE user_id = ? ORDER BY role")
        .bind(id)
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

async fn active(app: &TestApp, id: i64) -> bool {
    sqlx::query_scalar("SELECT active FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn sessions_of(app: &TestApp, id: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE user_id = ?")
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

/// (user_id, action, entity, entity_id, detail) of every audit row.
async fn audit(app: &TestApp) -> Vec<(Option<i64>, String, String, Option<i64>, String)> {
    sqlx::query_as(
        "SELECT user_id, action, entity, entity_id, COALESCE(detail, '') \
         FROM audit_log ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

/// A second browser logged in as `username`; returns its cookie jar.
async fn other_browser(app: &TestApp, username: &str) -> BTreeMap<String, String> {
    let mine = app.swap_cookies(BTreeMap::new());
    assert_redirects(&app.login(username, PASSWORD).await, "/");
    app.swap_cookies(mine)
}

async fn get_as(app: &TestApp, jar: &BTreeMap<String, String>, path: &str) -> TestResponse {
    let mine = app.swap_cookies(jar.clone());
    let res = app.get(path).await;
    app.swap_cookies(mine);
    res
}

fn new_user<'a>(username: &'a str, password: &'a str) -> [(&'a str, &'a str); 4] {
    [
        ("username", username),
        ("full_name", "Budi Santoso"),
        ("password", password),
        ("role_ustadz", "on"),
    ]
}

#[tokio::test]
async fn non_admin_forbidden() {
    let app = TestApp::new().await;
    let id = app.create_user("bendahara", PASSWORD, &["bendahara"]).await;
    app.login("bendahara", PASSWORD).await;

    for path in ["/pengguna", "/pengguna/baru", &format!("/pengguna/{id}")] {
        assert_eq!(app.get(path).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let posts = [
        (
            "/pengguna/baru".to_owned(),
            new_user("baru", PASSWORD).to_vec(),
        ),
        (
            format!("/pengguna/{id}"),
            vec![("full_name", "X"), ("role_admin", "on")],
        ),
        (
            format!("/pengguna/{id}/reset-password"),
            vec![("password", "password-baru")],
        ),
        (format!("/pengguna/{id}/nonaktifkan"), vec![]),
        (format!("/pengguna/{id}/aktifkan"), vec![]),
    ];
    for (path, fields) in posts {
        let res = app.post_form(&path, &fields).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);
    assert_eq!(roles(&app, id).await, ["bendahara"]);
    assert!(active(&app, id).await);
}

#[tokio::test]
async fn anonymous_is_sent_to_login() {
    let app = TestApp::new().await;
    assert_redirects(&app.get("/pengguna").await, "/login?tujuan=%2Fpengguna");
}

#[tokio::test]
async fn create_user_with_multiple_roles() {
    let (app, admin) = app_with_admin().await;
    assert_eq!(app.get("/pengguna/baru").await.status, StatusCode::OK);

    let mut fields = new_user("ust_budi", PASSWORD).to_vec();
    fields.push(("role_bendahara", "on"));
    assert_redirects(&app.post_form("/pengguna/baru", &fields).await, "/pengguna");

    let (id, hash): (i64, String) =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE username = 'ust_budi'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(roles(&app, id).await, ["bendahara", "ustadz"]);
    assert!(password::verify(PASSWORD, &hash));

    let rows = audit(&app).await;
    assert_eq!(rows.len(), 1);
    let (actor, action, entity, entity_id, detail) = &rows[0];
    assert_eq!(*actor, Some(admin));
    assert_eq!((action.as_str(), entity.as_str()), ("create", "user"));
    assert_eq!(*entity_id, Some(id));
    assert!(detail.contains("ust_budi"));
    assert!(!detail.contains(PASSWORD) && !detail.contains("argon2"));

    let list = app.get("/pengguna").await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body.contains("ust_budi") && list.body.contains("Budi Santoso"));
}

#[tokio::test]
async fn duplicate_username_rejected() {
    let (app, _) = app_with_admin().await;
    app.create_user("ust_budi", PASSWORD, &["ustadz"]).await;

    let res = app
        .post_form("/pengguna/baru", &new_user("Ust_Budi", PASSWORD))
        .await;

    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains(USERNAME_TAKEN));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 2);
    assert!(audit(&app).await.is_empty());
}

#[tokio::test]
async fn username_is_checked_and_stored_lowercase() {
    let (app, _) = app_with_admin().await;
    let too_long = "a".repeat(33);
    for bad in ["ab", "budi santoso", "budi@pondok", "budí", "", &too_long] {
        let res = app
            .post_form("/pengguna/baru", &new_user(bad, PASSWORD))
            .await;
        assert!(res.body.contains(BAD_USERNAME), "{bad:?}: {}", res.body);
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);

    let longest = "a".repeat(32);
    for good in ["abc", "U.Ali_2-x", &longest] {
        let res = app
            .post_form("/pengguna/baru", &new_user(good, PASSWORD))
            .await;
        assert_redirects(&res, "/pengguna");
    }
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM users WHERE username = 'u.ali_2-x' COLLATE BINARY"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn short_password_and_missing_name_rejected() {
    let (app, _) = app_with_admin().await;
    let res = app
        .post_form("/pengguna/baru", &new_user("budi", "1234567"))
        .await;
    assert!(res.body.contains(SHORT_PASSWORD));
    assert!(!res.body.contains("1234567"), "password must not be echoed");

    let res = app
        .post_form(
            "/pengguna/baru",
            &[
                ("username", "budi"),
                ("full_name", "  "),
                ("password", PASSWORD),
            ],
        )
        .await;
    assert!(res.body.contains("Nama lengkap wajib diisi"));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);
}

#[tokio::test]
async fn edit_changes_name_and_roles() {
    let (app, admin) = app_with_admin().await;
    let id = app.create_user("budi", PASSWORD, &["ustadz"]).await;
    let page = app.get(&format!("/pengguna/{id}")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Nama budi"));

    let res = app
        .post_form(
            &format!("/pengguna/{id}"),
            &[("full_name", "Budi Baru"), ("role_bendahara", "on")],
        )
        .await;

    assert_redirects(&res, "/pengguna");
    assert_eq!(roles(&app, id).await, ["bendahara"]);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM users WHERE full_name = 'Budi Baru'"
        )
        .await,
        1
    );
    let rows = audit(&app).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].0, rows[0].1.as_str(), rows[0].3),
        (Some(admin), "update", Some(id))
    );
}

#[tokio::test]
async fn unknown_user_is_not_found() {
    let (app, _) = app_with_admin().await;
    assert_eq!(app.get("/pengguna/999").await.status, StatusCode::NOT_FOUND);
    for (path, fields) in [
        (
            "/pengguna/999",
            vec![("full_name", "X"), ("role_admin", "on")],
        ),
        ("/pengguna/999/reset-password", vec![("password", PASSWORD)]),
        ("/pengguna/999/nonaktifkan", vec![]),
        ("/pengguna/999/aktifkan", vec![]),
    ] {
        let res = app.post_form(path, &fields).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert!(audit(&app).await.is_empty());
}

#[tokio::test]
async fn reset_password_invalidates_sessions() {
    let (app, admin) = app_with_admin().await;
    let id = app.create_user("budi", PASSWORD, &["ustadz"]).await;
    let first = other_browser(&app, "budi").await;
    other_browser(&app, "budi").await;
    assert_eq!(sessions_of(&app, id).await, 2);
    let path = format!("/pengguna/{id}/reset-password");

    let res = app.post_form(&path, &[("password", "pendek")]).await;
    assert!(res.body.contains(SHORT_PASSWORD));
    assert_eq!(sessions_of(&app, id).await, 2);

    let res = app.post_form(&path, &[("password", "password-baru")]).await;
    assert_redirects(&res, "/pengguna");

    assert_eq!(sessions_of(&app, id).await, 0);
    assert_eq!(sessions_of(&app, admin).await, 1);
    assert_redirects(&get_as(&app, &first, "/").await, "/login");
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert!(password::verify("password-baru", &hash));
    let rows = audit(&app).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].1.as_str(), rows[0].3),
        ("reset_password", Some(id))
    );
    assert!(!rows[0].4.contains("password-baru") && !rows[0].4.contains("argon2"));
}

#[tokio::test]
async fn deactivate_logs_out_user() {
    let (app, _) = app_with_admin().await;
    let id = app.create_user("budi", PASSWORD, &["ustadz"]).await;
    let old = other_browser(&app, "budi").await;
    assert_eq!(get_as(&app, &old, "/").await.status, StatusCode::OK);

    let res = app
        .post_form(&format!("/pengguna/{id}/nonaktifkan"), &[])
        .await;

    assert_redirects(&res, "/pengguna");
    assert!(!active(&app, id).await);
    assert_eq!(sessions_of(&app, id).await, 0);
    assert_redirects(&get_as(&app, &old, "/").await, "/login");
    let rows = audit(&app).await;
    assert_eq!((rows[0].1.as_str(), rows[0].3), ("deactivate", Some(id)));

    // Reactivating must not revive the old cookie.
    sqlx::query("UPDATE users SET active = 1 WHERE id = ?")
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
    assert_redirects(&get_as(&app, &old, "/").await, "/login");
}

#[tokio::test]
async fn cannot_remove_last_admin() {
    let (app, admin) = app_with_admin().await;
    // Neither an inactive admin nor a non-admin counts.
    let gone = app.create_user("lama", PASSWORD, &["admin"]).await;
    sqlx::query("UPDATE users SET active = 0 WHERE id = ?")
        .bind(gone)
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.create_user("budi", PASSWORD, &["ustadz"]).await;

    let res = app
        .post_form(&format!("/pengguna/{admin}/nonaktifkan"), &[])
        .await;
    assert!(res.body.contains(LAST_ADMIN), "{}", res.body);

    let res = app
        .post_form(
            &format!("/pengguna/{admin}"),
            &[("full_name", "Ganti"), ("role_ustadz", "on")],
        )
        .await;
    assert!(res.body.contains(LAST_ADMIN), "{}", res.body);

    assert!(active(&app, admin).await);
    assert_eq!(roles(&app, admin).await, ["admin"]);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM users WHERE full_name = 'Ganti'").await,
        0
    );
    assert_eq!(sessions_of(&app, admin).await, 1);
    assert!(audit(&app).await.is_empty());

    // The last admin may still be edited while keeping the role.
    let res = app
        .post_form(
            &format!("/pengguna/{admin}"),
            &[("full_name", "Ganti"), ("role_admin", "on")],
        )
        .await;
    assert_redirects(&res, "/pengguna");
}

#[tokio::test]
async fn admin_may_deactivate_themselves_if_another_admin_exists() {
    let (app, admin) = app_with_admin().await;
    app.create_user("kedua", PASSWORD, &["admin"]).await;

    let res = app
        .post_form(&format!("/pengguna/{admin}/nonaktifkan"), &[])
        .await;

    assert_redirects(&res, "/pengguna");
    assert!(!active(&app, admin).await);
    assert_redirects(&app.get("/pengguna").await, "/login?tujuan=%2Fpengguna");
}

/// Two admins removing each other at the same moment: only one may succeed.
#[tokio::test]
async fn concurrent_removal_keeps_one_admin() {
    for round in 0..10 {
        let app = TestApp::new().await;
        let a = app.create_user("satu", PASSWORD, &["admin"]).await;
        let b = app.create_user("dua", PASSWORD, &["admin"]).await;
        let token_a = app.session_for(a).await;
        let token_b = app.session_for(b).await;
        // The jar is empty, so these headers are sent as they are.
        let post = |token: &str, path: String, body: &'static str| {
            let req = Request::post(path)
                .header(header::COOKIE, format!("sid={token}"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap();
            app.send(req)
        };
        let (path_a, path_b, body) = if round % 2 == 0 {
            (
                format!("/pengguna/{a}/nonaktifkan"),
                format!("/pengguna/{b}/nonaktifkan"),
                "",
            )
        } else {
            (
                format!("/pengguna/{a}"),
                format!("/pengguna/{b}"),
                "full_name=X&role_ustadz=on",
            )
        };

        let (first, second) =
            tokio::join!(post(&token_a, path_b, body), post(&token_b, path_a, body));

        for res in [&first, &second] {
            assert!(!res.status.is_server_error(), "{}", res.body);
        }
        assert_eq!(
            count(
                &app,
                "SELECT COUNT(*) FROM users u JOIN user_roles r ON r.user_id = u.id \
                 WHERE r.role = 'admin' AND u.active = 1"
            )
            .await,
            1,
            "round {round}"
        );
    }
}

#[tokio::test]
async fn list_ustadz_returns_active_ustadz_by_name() {
    let app = TestApp::new().await;
    let b = app
        .create_user("budi", PASSWORD, &["ustadz", "admin"])
        .await;
    let a = app.create_user("ali", PASSWORD, &["ustadz"]).await;
    app.create_user("caca", PASSWORD, &["bendahara"]).await;
    let gone = app.create_user("dodi", PASSWORD, &["ustadz"]).await;
    sqlx::query("UPDATE users SET active = 0 WHERE id = ?")
        .bind(gone)
        .execute(&app.state.pool)
        .await
        .unwrap();

    let list = users::list_ustadz(&app.state.pool).await.unwrap();

    assert_eq!(
        list,
        [(a, "Nama ali".to_owned()), (b, "Nama budi".to_owned())]
    );
}

#[tokio::test]
async fn a_role_is_required() {
    let (app, _) = app_with_admin().await;
    let res = app
        .post_form(
            "/pengguna/baru",
            &[
                ("username", "budi"),
                ("full_name", "Budi"),
                ("password", PASSWORD),
            ],
        )
        .await;
    assert!(res.body.contains(NO_ROLE), "{}", res.body);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);

    let id = app.create_user("budi", PASSWORD, &["ustadz"]).await;
    let res = app
        .post_form(&format!("/pengguna/{id}"), &[("full_name", "Ganti")])
        .await;
    assert!(res.body.contains(NO_ROLE), "{}", res.body);
    assert_eq!(roles(&app, id).await, ["ustadz"]);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM users WHERE full_name = 'Ganti'").await,
        0
    );
    assert!(audit(&app).await.is_empty());
}

#[tokio::test]
async fn reactivated_user_logs_in_again() {
    let (app, admin) = app_with_admin().await;
    let id = app.create_user("budi", PASSWORD, &["ustadz"]).await;
    let old = other_browser(&app, "budi").await;
    let page = format!("/pengguna/{id}");
    let activate = format!("/pengguna/{id}/aktifkan");
    assert!(!app.get(&page).await.body.contains(&activate));

    app.post_form(&format!("/pengguna/{id}/nonaktifkan"), &[])
        .await;
    assert!(app.get(&page).await.body.contains(&activate));

    assert_redirects(&app.post_form(&activate, &[]).await, "/pengguna");

    assert!(active(&app, id).await);
    assert_redirects(&get_as(&app, &old, "/").await, "/login");
    let new = other_browser(&app, "budi").await;
    assert_eq!(get_as(&app, &new, "/").await.status, StatusCode::OK);

    let rows = audit(&app).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[1].0, rows[1].1.as_str(), rows[1].3),
        (Some(admin), "update", Some(id))
    );
    assert!(rows[1].4.contains(r#""active":true"#));

    // Sent twice: nothing changes and the new session stays.
    assert_redirects(&app.post_form(&activate, &[]).await, "/pengguna");
    assert_eq!(audit(&app).await.len(), 2);
    assert_eq!(sessions_of(&app, id).await, 1);
}

/// A reset or a deactivation that lands while the password is being checked.
/// The login purges expired sessions between the check and the new session, so
/// a trigger on that delete makes the change at exactly that moment.
#[tokio::test]
async fn login_in_flight_does_not_survive_a_change() {
    for change in [
        "UPDATE users SET password_hash = 'changed' WHERE username = 'budi'",
        "UPDATE users SET active = 0 WHERE username = 'budi'",
    ] {
        let app = TestApp::new().await;
        let id = app.create_user("budi", PASSWORD, &["ustadz"]).await;
        sqlx::query(
            "INSERT INTO sessions(token_hash, user_id, created_at, last_seen_at) \
             VALUES ('expired', ?, '2000-01-01T00:00:00Z', '2000-01-01T00:00:00Z')",
        )
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
        let trigger = format!(
            "CREATE TRIGGER in_flight AFTER DELETE ON sessions \
             WHEN old.token_hash = 'expired' BEGIN {change}; END"
        );
        sqlx::query(sqlx::AssertSqlSafe(trigger))
            .execute(&app.state.pool)
            .await
            .unwrap();

        let res = app.login("budi", PASSWORD).await;

        assert_eq!(res.status, StatusCode::OK, "{change}");
        assert!(res.body.contains(WRONG_CREDENTIALS), "{change}");
        assert!(!res.headers.contains_key(header::SET_COOKIE), "{change}");
        assert_eq!(sessions_of(&app, id).await, 0, "{change}");
        assert_eq!(
            count(
                &app,
                "SELECT COUNT(*) FROM login_attempts WHERE success = 1"
            )
            .await,
            0,
            "{change}"
        );
    }
}

#[tokio::test]
async fn password_length_is_capped_on_create_and_reset() {
    const TOO_LONG: &str = "Password terlalu panjang (maksimal 1024 karakter).";
    let (app, admin) = app_with_admin().await;
    let long = "p".repeat(1025);
    let fields = [
        ("username", "budi"),
        ("full_name", "Budi"),
        ("password", long.as_str()),
        ("role_ustadz", "on"),
    ];
    let res = app.post_form("/pengguna/baru", &fields).await;
    assert!(res.body.contains(TOO_LONG), "{}", res.body);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM users").await, 1);

    let res = app
        .post_form(
            &format!("/pengguna/{admin}/reset-password"),
            &[("password", &long)],
        )
        .await;
    assert!(res.body.contains(TOO_LONG), "{}", res.body);
    // Nothing changed: the session and the old password still work.
    assert_eq!(sessions_of(&app, admin).await, 1);
    assert_redirects(&app.login("admin", PASSWORD).await, "/");
}
