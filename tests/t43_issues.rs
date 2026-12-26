//! Small faults reported as issues: the page after a login, and a half-typed
//! message in the simulator.

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::demo::seed::GUARDIANS;

const PASSWORD: &str = "rahasia123";

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

async fn with_admin() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    app
}

async fn log_in_for(app: &TestApp, target: &str, password: &str) -> TestResponse {
    let fields = [
        ("username", "admin"),
        ("password", password),
        ("tujuan", target),
    ];
    app.post_form("/login", &fields).await
}

#[tokio::test]
async fn a_login_goes_to_the_page_that_was_asked_for() {
    let app = with_admin().await;
    let to_login = "/login?tujuan=%2Fsantri%3Fq%3Dahmad%26class_id%3D1";
    assert_redirects(&app.get("/santri?q=ahmad&class_id=1").await, to_login);
    let field = r#"name="tujuan" value="/santri?q=ahmad&#38;class_id=1""#;
    let page = app.get(to_login).await;
    assert!(page.body.contains(field), "{}", page.body);

    // Still known after a wrong password.
    let target = "/santri?q=ahmad&class_id=1";
    let page = log_in_for(&app, target, "salah12345").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(field), "{}", page.body);
    assert_redirects(&log_in_for(&app, target, PASSWORD).await, target);
}

#[tokio::test]
async fn only_a_page_is_remembered() {
    let app = with_admin().await;
    // The home page is where a login goes anyway.
    assert_redirects(&app.get("/").await, "/login");
    // Sent forms and downloads are no pages to go back to.
    assert_redirects(&app.post_form("/mulai/selesai", &[]).await, "/login");
    for download in [
        "/santri/1/keuangan.csv",
        "/keuangan/laporan/tunggakan?format=csv",
        "/backup/lengkap",
        "/backup/file/a.zip",
    ] {
        assert_redirects(&app.get(download).await, "/login");
    }
    let part = Request::get("/santri")
        .header("HX-Request", "true")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.send(part).await.headers["HX-Redirect"], "/login");
    assert!(!app.get("/login").await.body.contains("tujuan"));
}

#[tokio::test]
async fn a_login_never_leads_to_another_site() {
    let app = with_admin().await;
    let long = format!("/{}", "a".repeat(5000));
    for target in [
        "",
        "santri",
        "https://jahat.example/",
        "//jahat.example/",
        "/\\jahat.example/",
        "/santri\\..",
        "/\t/jahat.example/",
        "/\n/jahat.example/",
        "\\\\jahat.example",
        "javascript:alert(1)",
        "/santri\r\nSet-Cookie: sid=x",
        "/sántri",
        "/login",
        "/login?tujuan=%2Flogin",
        &long,
    ] {
        assert_redirects(&log_in_for(&app, target, PASSWORD).await, "/");
        let query = serde_urlencoded::to_string([("tujuan", target)]).unwrap();
        // Without the session of the login above.
        app.swap_cookies(Default::default());
        let page = app.get(&format!("/login?{query}")).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(!page.body.contains("tujuan"), "{target:?}: {}", page.body);
    }
}

#[tokio::test]
async fn a_quick_message_keeps_what_was_being_typed() {
    let app = TestApp::new_demo().await;
    let from = GUARDIANS[0].wa_number;
    let draft = "Assalamu'alaikum <pak> & bu,\nmau tanya";
    let fields = [("nomor", from), ("teks", draft), ("cepat", "SPP")];
    let res = app.post_form("/simulator/teks", &fields).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let to = res.headers[header::LOCATION].to_str().unwrap().to_owned();
    assert!(to.ends_with("#hp"), "{to}");

    let page = app.get(to.trim_end_matches("#hp")).await.body;
    let kept = "Assalamu&#39;alaikum &#60;pak&#62; &#38; bu,\nmau tanya</textarea>";
    assert!(page.contains(kept), "{page}");
    // SPP was sent, and the draft was not.
    let chat = page.split("class=\"compose\"").next().unwrap();
    assert!(!chat.contains("mau tanya"));
    let sent: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM wa_inbox WHERE from_number = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(from)
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(sent, ["SPP"]);

    // Nothing typed, and a message that was sent itself: an empty box.
    for fields in [
        &[("nomor", from), ("teks", " "), ("cepat", "SPP")][..],
        &[("nomor", from), ("teks", "Halo")],
    ] {
        let plain = format!("/simulator?nomor={from}#hp");
        assert_redirects(&app.post_form("/simulator/teks", fields).await, &plain);
    }
}
