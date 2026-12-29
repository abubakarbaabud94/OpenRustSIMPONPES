//! The home page, the settings page and the folded filters.

mod common;

use axum::http::{StatusCode, header};
use common::TestApp;

const PASSWORD: &str = "rahasia123";

async fn logged_in(role: &str) -> TestApp {
    let app = TestApp::new().await;
    app.create_user(role, PASSWORD, &[role]).await;
    app.login(role, PASSWORD).await;
    app
}

#[tokio::test]
async fn each_role_sees_its_own_tiles() {
    let all = [
        "/bayar",
        "/santri",
        "/hafalan",
        "/absensi",
        "/wa/kirim",
        "/keuangan",
        "/pengaturan",
    ];
    for (role, shown) in [
        ("admin", &all[..]),
        (
            "bendahara",
            &["/bayar", "/santri", "/wa/kirim", "/keuangan"],
        ),
        ("ustadz", &["/santri", "/hafalan"]),
    ] {
        let app = logged_in(role).await;
        let home = app.get("/").await.body;
        for path in all {
            let tile = home.contains(&format!("<a href=\"{path}\"><svg"));
            assert_eq!(tile, shown.contains(&path), "{role} {path}");
            if tile {
                assert_eq!(app.get(path).await.status, StatusCode::OK, "{role} {path}");
            }
        }
        assert!(home.contains("action=\"/logout\""), "{role}");
    }
}

#[tokio::test]
async fn settings_lead_everywhere_and_are_for_admins() {
    for role in ["bendahara", "ustadz"] {
        let app = logged_in(role).await;
        let status = app.get("/pengaturan").await.status;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
    }
    let app = logged_in("admin").await;
    let menu = app.get("/pengaturan").await.body;
    for path in [
        "/pengaturan/pondok",
        "/pengguna",
        "/wa/pengaturan",
        "/mulai",
        "/tahun-ajaran",
        "/kelas",
        "/kamar",
        "/halaqah",
        "/impor",
        "/backup",
        "/akses-luar",
    ] {
        assert!(menu.contains(&format!("<a href=\"{path}\">")), "{path}");
        let page = app.get(path).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let back = "class=\"back\" href=\"/pengaturan\"";
        assert!(page.body.contains(back), "{path}");
        assert!(page.body.contains("class=\"home\" href=\"/\""), "{path}");
    }
}

#[tokio::test]
async fn waiting_transfers_show_to_the_treasurer_only() {
    let app = logged_in("bendahara").await;
    let line = "bukti transfer menunggu diperiksa";
    assert!(!app.get("/").await.body.contains(line));
    for (file, status) in [("a", "menunggu"), ("b", "menunggu"), ("c", "ditolak")] {
        sqlx::query(
            "INSERT INTO transfer_proofs(file_name, source, status, created_at) \
             VALUES (? || '.jpg', 'manual', ?, '2026-01-01T00:00:00Z')",
        )
        .bind(file)
        .bind(status)
        .execute(&app.state.pool)
        .await
        .unwrap();
    }
    let home = app.get("/").await.body;
    assert!(home.contains(&format!("2 {line}")), "{home}");

    app.create_user("ustadz", PASSWORD, &["ustadz"]).await;
    app.swap_cookies(Default::default());
    app.login("ustadz", PASSWORD).await;
    assert!(!app.get("/").await.body.contains(line));
}

#[tokio::test]
async fn filters_are_folded_until_one_is_used() {
    let app = logged_in("admin").await;
    let open = "<details class=\"filters\" open>";
    for (path, filter) in [
        ("/santri", "status=aktif"),
        ("/keuangan/tagihan", "period=2026-01"),
        ("/keuangan/laporan/tunggakan", "class_id=1"),
    ] {
        // What a browser sends when only a name is searched.
        for query in ["", "?q=ahmad&class_id=&status="] {
            let page = app.get(&format!("{path}{query}")).await.body;
            assert!(
                page.contains("<details class=\"filters\">"),
                "{path}{query}"
            );
        }
        let page = app.get(&format!("{path}?{filter}")).await.body;
        assert!(page.contains(open), "{path}?{filter}");
    }
}

#[tokio::test]
async fn icons_are_served_as_pictures() {
    let app = TestApp::new().await;
    let res = app.get("/static/ikon.svg").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], "image/svg+xml");
}
