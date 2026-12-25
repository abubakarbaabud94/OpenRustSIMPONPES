mod common;

use std::net::{IpAddr, Ipv4Addr};

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::clock::Zone;
use openrustsimponpes::finance::settings::{self, BankAccount};

const PASSWORD: &str = "rahasia123";
const BAD_DAY: &str = "Tanggal pembuatan tagihan harus 1 sampai 28";
const BAD_NUMBER: &str = "Nomor rekening hanya boleh berisi angka";
const BANK_REQUIRED: &str = "Nama bank wajib diisi";
const HOLDER_REQUIRED: &str = "Atas nama wajib diisi";
const INCOMPLETE: &str =
    "Lengkapi nama bank, nomor rekening, dan atas nama, atau kosongkan ketiganya";
const NO_ACCOUNT: &str = "Rekening tujuan belum diisi";
const NAV_LINK: &str = r#"<a href="/keuangan">Keuangan</a>"#;

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{}", res.body);
}

async fn logged_in(role: &str) -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.create_user(role, PASSWORD, &[role]).await;
    assert_redirects(&app.login(role, PASSWORD).await, "/");
    (app, id)
}

fn account<'a>(bank: &'a str, number: &'a str, holder: &'a str) -> [(&'a str, &'a str); 3] {
    [
        ("bank_name", bank),
        ("account_number", number),
        ("account_holder", holder),
    ]
}

async fn accounts(app: &TestApp, only_active: bool) -> Vec<BankAccount> {
    settings::list_accounts(&app.state.pool, only_active)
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

#[tokio::test]
async fn finance_menu_for_bendahara_and_admin() {
    for role in ["bendahara", "admin"] {
        let (app, _) = logged_in(role).await;
        assert!(app.get("/").await.body.contains(NAV_LINK), "{role}");
        let menu = app.get("/keuangan").await;
        assert_eq!(menu.status, StatusCode::OK, "{role}");
        assert!(menu.body.contains(r#"href="/keuangan/pengaturan""#));
    }

    let (app, _) = logged_in("ustadz").await;
    assert!(!app.get("/").await.body.contains("/keuangan"));
    for path in [
        "/keuangan",
        "/keuangan/pengaturan",
        "/keuangan/rekening/baru",
        "/keuangan/rekening/1",
    ] {
        assert_eq!(app.get(path).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let fields = account("BSI", "7123456789", "Yayasan");
    for path in [
        "/keuangan/pengaturan",
        "/keuangan/rekening/baru",
        "/keuangan/rekening/1",
        "/keuangan/rekening/1/nonaktifkan",
        "/keuangan/rekening/1/aktifkan",
    ] {
        let res = app.post_form(path, &fields).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert!(accounts(&app, false).await.is_empty());
    assert!(audit(&app).await.is_empty());
}

#[tokio::test]
async fn save_general_settings() {
    let (app, _) = logged_in("bendahara").await;
    let page = app.get("/keuangan/pengaturan").await;
    for label in ["WIB (UTC+7)", "WITA (UTC+8)", "WIT (UTC+9)"] {
        assert!(page.body.contains(label), "{label}");
    }

    let res = app
        .post_form(
            "/keuangan/pengaturan",
            &[("billing_day", "5"), ("zone", "WITA")],
        )
        .await;
    assert_redirects(&res, "/keuangan/pengaturan");
    let pool = &app.state.pool;
    assert_eq!(settings::billing_day(pool).await.unwrap(), 5);
    assert_eq!(settings::zone(pool).await.unwrap(), Zone::Wita);
    let page = app.get("/keuangan/pengaturan").await;
    assert!(page.body.contains(r#"value="5""#));
    assert!(page.body.contains(r#"<option value="WITA" selected>"#));

    for day in ["29", "0", "", "lima", "-1", "300"] {
        let res = app
            .post_form(
                "/keuangan/pengaturan",
                &[("billing_day", day), ("zone", "WIT")],
            )
            .await;
        assert_refused(&res, BAD_DAY);
    }
    let res = app
        .post_form(
            "/keuangan/pengaturan",
            &[("billing_day", "3"), ("zone", "GMT")],
        )
        .await;
    assert_refused(&res, "Pilih zona waktu dari daftar");
    assert_eq!(settings::billing_day(pool).await.unwrap(), 5);
    assert_eq!(settings::zone(pool).await.unwrap(), Zone::Wita);
}

#[tokio::test]
async fn bank_account_crud() {
    let (app, _) = logged_in("bendahara").await;
    assert_eq!(
        app.get("/keuangan/rekening/baru").await.status,
        StatusCode::OK
    );

    let res = app
        .post_form(
            "/keuangan/rekening/baru",
            &account(
                " Bank Syariah Indonesia ",
                "712-345 6789",
                " Yayasan Pondok ",
            ),
        )
        .await;
    assert_redirects(&res, "/keuangan/pengaturan");
    let saved = accounts(&app, true).await.remove(0);
    assert_eq!(saved.bank_name, "Bank Syariah Indonesia");
    assert_eq!(saved.account_number, "7123456789");
    assert_eq!(saved.account_holder, "Yayasan Pondok");
    let page = app.get("/keuangan/pengaturan").await;
    for text in ["Bank Syariah Indonesia", "7123456789", "Yayasan Pondok"] {
        assert!(page.body.contains(text), "{text}");
    }

    let path = format!("/keuangan/rekening/{}", saved.id);
    let edit = app.get(&path).await;
    assert!(edit.body.contains(r#"value="7123456789""#));
    let res = app
        .post_form(&path, &account("Bank Muamalat", "55555", "Pondok"))
        .await;
    assert_redirects(&res, "/keuangan/pengaturan");
    let changed = accounts(&app, true).await.remove(0);
    assert_eq!(changed.id, saved.id);
    assert_eq!(changed.bank_name, "Bank Muamalat");
    assert_eq!(changed.account_number, "55555");

    let res = app.post_form(&format!("{path}/nonaktifkan"), &[]).await;
    assert_redirects(&res, "/keuangan/pengaturan");
    assert!(accounts(&app, true).await.is_empty());
    let all = accounts(&app, false).await;
    assert_eq!(all.len(), 1);
    assert!(!all[0].active);

    let res = app.post_form(&format!("{path}/aktifkan"), &[]).await;
    assert_redirects(&res, "/keuangan/pengaturan");
    assert_eq!(accounts(&app, true).await.len(), 1);

    for missing in [
        "/keuangan/rekening/999",
        "/keuangan/rekening/999/nonaktifkan",
        "/keuangan/rekening/999/aktifkan",
    ] {
        let res = app.post_form(missing, &account("BSI", "12345", "A")).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{missing}");
    }
    let res = app.get("/keuangan/rekening/999").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bank_account_validated() {
    let (app, _) = logged_in("admin").await;
    let long = "a".repeat(101);
    let cases = [
        ("BSI", "1234", "A", BAD_NUMBER),
        ("BSI", "123456789012345678901", "A", BAD_NUMBER),
        ("BSI", "12345a", "A", BAD_NUMBER),
        ("BSI", "12.345", "A", BAD_NUMBER),
        ("BSI", "", "A", BAD_NUMBER),
        ("  ", "12345", "A", BANK_REQUIRED),
        ("BSI", "12345", "  ", HOLDER_REQUIRED),
        (
            long.as_str(),
            "12345",
            "A",
            "Nama bank maksimal 100 karakter",
        ),
        (
            "BSI",
            "12345",
            long.as_str(),
            "Atas nama maksimal 100 karakter",
        ),
    ];
    for (bank, number, holder, message) in cases {
        let res = app
            .post_form("/keuangan/rekening/baru", &account(bank, number, holder))
            .await;
        assert_refused(&res, message);
    }
    assert!(accounts(&app, false).await.is_empty());

    // Both ends of the accepted length.
    for number in ["12345", "12345678901234567890"] {
        let res = app
            .post_form("/keuangan/rekening/baru", &account("BSI", number, "A"))
            .await;
        assert_redirects(&res, "/keuangan/pengaturan");
    }
}

const SETUP_FIELDS: [(&str, &str); 6] = [
    ("pondok_name", "Pondok Al-Hikmah"),
    ("address", ""),
    ("username", "admin"),
    ("full_name", "Ustadz Ahmad"),
    ("password", PASSWORD),
    ("password_confirm", PASSWORD),
];

/// Submits the wizard from the server PC with the bank fields added.
async fn run_setup(bank: &[(&str, &str)]) -> (TestApp, TestResponse) {
    let mut app = TestApp::new_fresh().await;
    app.ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut fields = SETUP_FIELDS.to_vec();
    fields.extend_from_slice(bank);
    let res = app.post_multipart("/setup", &fields, None).await;
    (app, res)
}

#[tokio::test]
async fn setup_wizard_bank_optional() {
    let fresh = TestApp::new_fresh().await;
    let page = fresh.get("/setup").await;
    for (name, _) in account("", "", "") {
        assert!(page.body.contains(&format!(r#"name="{name}""#)), "{name}");
    }

    for bank in [&[][..], &account("", " ", "")[..]] {
        let (app, res) = run_setup(bank).await;
        assert_redirects(&res, "/mulai");
        assert!(accounts(&app, false).await.is_empty());
    }

    let (app, res) = run_setup(&account("BSI", "712 345-6789", "Yayasan")).await;
    assert_redirects(&res, "/mulai");
    let saved = accounts(&app, true).await;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].bank_name, "BSI");
    assert_eq!(saved[0].account_number, "7123456789");
    assert_eq!(saved[0].account_holder, "Yayasan");
    let rows = audit(&app).await;
    let row = rows.iter().find(|row| row.2 == "bank_account").unwrap();
    assert_eq!(row.1, "create");
    assert!(row.0.is_some());
    assert_eq!(row.3, Some(saved[0].id));

    let cases = [
        (account("BSI", "", ""), INCOMPLETE),
        (account("", "12345", ""), INCOMPLETE),
        (account("", "", "Yayasan"), INCOMPLETE),
        (account("BSI", "12345", ""), INCOMPLETE),
        (account("BSI", "abc", "Yayasan"), BAD_NUMBER),
    ];
    for (bank, message) in cases {
        let (app, res) = run_setup(&bank).await;
        assert_refused(&res, message);
        let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(users, 0, "{bank:?}");
        assert!(accounts(&app, false).await.is_empty());
    }
}

#[tokio::test]
async fn home_warns_missing_account() {
    for role in ["bendahara", "admin"] {
        let (app, _) = logged_in(role).await;
        let home = app.get("/").await;
        assert!(home.body.contains(NO_ACCOUNT), "{role}");
        assert!(home.body.contains(r#"href="/keuangan/pengaturan""#));

        let res = app
            .post_form("/keuangan/rekening/baru", &account("BSI", "12345", "A"))
            .await;
        assert_redirects(&res, "/keuangan/pengaturan");
        assert!(!app.get("/").await.body.contains(NO_ACCOUNT));

        let id = accounts(&app, true).await[0].id;
        app.post_form(&format!("/keuangan/rekening/{id}/nonaktifkan"), &[])
            .await;
        assert!(app.get("/").await.body.contains(NO_ACCOUNT));
    }

    let (app, _) = logged_in("ustadz").await;
    assert!(!app.get("/").await.body.contains(NO_ACCOUNT));
}

#[tokio::test]
async fn settings_audited() {
    let (app, user) = logged_in("bendahara").await;
    app.post_form(
        "/keuangan/pengaturan",
        &[("billing_day", "10"), ("zone", "WIT")],
    )
    .await;
    app.post_form("/keuangan/rekening/baru", &account("BSI", "12345", "A"))
        .await;
    let id = accounts(&app, true).await[0].id;
    let path = format!("/keuangan/rekening/{id}");
    app.post_form(&path, &account("BSI", "54321", "B")).await;
    app.post_form(&format!("{path}/nonaktifkan"), &[]).await;
    app.post_form(&format!("{path}/aktifkan"), &[]).await;

    let rows = audit(&app).await;
    let summary: Vec<_> = rows
        .iter()
        .map(|row| (row.0, row.1.as_str(), row.2.as_str(), row.3))
        .collect();
    let by = Some(user);
    assert_eq!(
        summary,
        [
            (by, "update", "finance_settings", None),
            (by, "create", "bank_account", Some(id)),
            (by, "update", "bank_account", Some(id)),
            (by, "deactivate", "bank_account", Some(id)),
            (by, "activate", "bank_account", Some(id)),
        ]
    );
    assert!(rows[0].4.contains("WIT") && rows[0].4.contains("10"));
    assert!(rows[2].4.contains("54321"));
}
