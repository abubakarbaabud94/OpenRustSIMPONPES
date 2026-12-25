//! What was put right before the first release: the page "Data pondok" with the
//! logo, the built-in texts of either mode, the first automatic bills, and moving
//! a class of more than one page.

mod common;

use std::fs;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::wa::registration::{self, ApproveChoice};
use openrustsimponpes::wa::template::{self, Kind};

const PASSWORD: &str = "rahasia123";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nisi gambar";
const JPG: &[u8] = b"\xFF\xD8\xFF\xE0isi gambar";

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

async fn as_admin() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    assert_redirects(&app.login("admin", PASSWORD).await, "/");
    app
}

async fn run(app: &TestApp, sql: &'static str) {
    sqlx::query(sql)
        .execute(&app.state.pool)
        .await
        .unwrap_or_else(|error| panic!("{sql}: {error}"));
}

async fn text(app: &TestApp, sql: &'static str) -> Option<String> {
    sqlx::query_scalar(sql)
        .fetch_optional(&app.state.pool)
        .await
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
        .flatten()
}

// --- Data pondok -------------------------------------------------------------

const PONDOK: &str = "/pengaturan/pondok";
const SAVED: &str = "/pengaturan/pondok?hasil=tersimpan";
const LOGO: &str = "/logo";
const LOGO_IMAGE: &str = r#"src="/logo""#;
const LOGO_PATH: &str = "SELECT logo_path FROM pondok_profile";

/// The files in `uploads`, by name.
fn uploads(app: &TestApp) -> Vec<String> {
    let entries = fs::read_dir(&app.state.data_dir.uploads).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

async fn save_pondok(
    app: &TestApp,
    fields: &[(&str, &str)],
    logo: Option<(&str, &[u8])>,
) -> TestResponse {
    let file = logo.map(|(name, content)| ("logo", name, content));
    app.post_multipart(PONDOK, fields, file).await
}

/// As the wizard of an earlier version stored it.
async fn old_logo(app: &TestApp) {
    run(
        app,
        "UPDATE pondok_profile SET logo_path = 'uploads/logo.png'",
    )
    .await;
    fs::write(app.state.data_dir.uploads.join("logo.png"), PNG).unwrap();
}

/// The page of a receipt.
async fn receipt(app: &TestApp) -> String {
    if text(app, "SELECT receipt_no FROM payments").await.is_none() {
        app.create_santri("1", "Aisyah", "P", None).await;
        run(
            app,
            "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
             VALUES ('Seragam', 300000, 'sekali', '2026-01-01T00:00:00Z')",
        )
        .await;
        let bill = [
            ("fee_type_id", "1"),
            ("target", "semua"),
            ("period", "2026-01"),
        ];
        let res = app.post_form("/keuangan/tagihan/baru", &bill).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
        let payment = [
            ("amount", "300000"),
            ("method", "tunai"),
            ("paid_on", "2026-01-05"),
        ];
        let res = app.post_form("/bayar/tagihan/1", &payment).await;
        assert_redirects(&res, "/pembayaran/1");
    }
    let page = app.get("/pembayaran/1/kuitansi").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    page.body
}

#[tokio::test]
async fn the_name_and_address_of_the_pondok_can_be_changed() {
    let app = as_admin().await;
    assert!(
        app.get("/")
            .await
            .body
            .contains(r#"<a href="/pengaturan/pondok">Data pondok</a>"#)
    );
    let page = app.get(PONDOK).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains(r#"value="Pondok Uji""#), "{}", page.body);
    // There is nothing to remove yet.
    assert!(!page.body.contains("Hapus logo") && !page.body.contains(LOGO_IMAGE));

    let fields = [
        ("pondok_name", " Pondok <Baru> "),
        ("address", "Jl. Mawar 1"),
    ];
    assert_redirects(&save_pondok(&app, &fields, None).await, SAVED);
    let page = app.get(SAVED).await.body;
    assert!(page.contains("Data pondok disimpan."), "{page}");
    assert!(page.contains("Jl. Mawar 1"), "{page}");
    // Also on receipts of before.
    let receipt = receipt(&app).await;
    assert!(receipt.contains("Pondok &#60;Baru&#62;") && receipt.contains("Jl. Mawar 1"));
    let login = app.get("/login").await.body;
    assert!(login.contains("Pondok &#60;Baru&#62;"), "{login}");
    let logged = "SELECT detail FROM audit_log WHERE entity = 'pondok_profile'";
    assert_eq!(
        text(&app, logged).await.unwrap(),
        r#"{"address":"Jl. Mawar 1","name":"Pondok <Baru>"}"#
    );

    // The name is required; what was typed stays in the form.
    let fields = [("pondok_name", "  "), ("address", "Jl. Melati 2")];
    let res = save_pondok(&app, &fields, None).await;
    assert_refused(&res, "Nama pondok wajib diisi");
    assert!(res.body.contains("Jl. Melati 2"), "{}", res.body);
    let address = "SELECT address FROM pondok_profile";
    assert_eq!(text(&app, address).await.as_deref(), Some("Jl. Mawar 1"));

    // An address may go; saving without a change logs nothing.
    let fields = [("pondok_name", "Pondok Uji"), ("address", "")];
    for _ in 0..2 {
        assert_redirects(&save_pondok(&app, &fields, None).await, SAVED);
    }
    assert_eq!(text(&app, address).await, None);
    let entries = "SELECT CAST(COUNT(*) AS TEXT) FROM audit_log WHERE entity = 'pondok_profile'";
    assert_eq!(text(&app, entries).await.as_deref(), Some("2"));
}

#[tokio::test]
async fn only_an_admin_changes_the_data_of_the_pondok() {
    let app = TestApp::new().await;
    let name = [("pondok_name", "X")];
    assert_redirects(&app.get(PONDOK).await, "/login");
    assert_redirects(&save_pondok(&app, &name, None).await, "/login");
    for role in ["bendahara", "ustadz"] {
        app.create_user(role, PASSWORD, &[role]).await;
        app.login(role, PASSWORD).await;
        assert!(!app.get("/").await.body.contains(PONDOK));
        assert_eq!(app.get(PONDOK).await.status, StatusCode::FORBIDDEN);
        let res = save_pondok(&app, &name, None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
    let name = "SELECT name FROM pondok_profile";
    assert_eq!(text(&app, name).await.as_deref(), Some("Pondok Uji"));
}

#[tokio::test]
async fn the_logo_is_shown_replaced_and_removed() {
    let app = as_admin().await;
    // Without one the pages do without.
    assert!(!app.get("/login").await.body.contains(LOGO_IMAGE));
    assert!(!receipt(&app).await.contains(LOGO_IMAGE));
    assert_eq!(app.get(LOGO).await.status, StatusCode::NOT_FOUND);

    let name = [("pondok_name", "Pondok Uji"), ("address", "")];
    for (file, content, kind, stored) in [
        ("Lambang.PNG", PNG, "image/png", "logo.png"),
        ("foto.jpeg", JPG, "image/jpeg", "logo.jpg"),
        ("lain.png", PNG, "image/png", "logo.png"),
    ] {
        // As a crash halfway may leave it.
        fs::write(app.state.data_dir.uploads.join("logo.tmp"), "setengah").unwrap();
        let res = save_pondok(&app, &name, Some((file, content))).await;
        assert_redirects(&res, SAVED);
        assert_eq!(uploads(&app), [stored]);
        let path = text(&app, LOGO_PATH).await.unwrap();
        assert_eq!(path, format!("uploads/{stored}"));

        // For everybody, as the login page shows it.
        let own = app.swap_cookies(Default::default());
        let res = app.get(LOGO).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.headers[header::CONTENT_TYPE], kind);
        assert_eq!(res.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        // Another one has the same address, and must show at once.
        assert_eq!(res.headers[header::CACHE_CONTROL], "no-cache");
        assert_eq!(res.body, String::from_utf8_lossy(content));
        assert!(app.get("/login").await.body.contains(LOGO_IMAGE));
        app.swap_cookies(own);
        assert!(receipt(&app).await.contains(LOGO_IMAGE));
    }
    let logged = "SELECT detail FROM audit_log WHERE entity = 'pondok_profile' ORDER BY id DESC";
    let logged = text(&app, logged).await.unwrap();
    assert_eq!(logged, r#"{"logo":"diganti"}"#);

    // An empty file field and no tick keep it.
    assert_redirects(&save_pondok(&app, &name, Some(("", b""))).await, SAVED);
    assert_eq!(uploads(&app), ["logo.png"]);

    let page = app.get(PONDOK).await.body;
    assert!(
        page.contains("Hapus logo") && page.contains(LOGO_IMAGE),
        "{page}"
    );
    let remove = [name[0], name[1], ("remove_logo", "on")];
    assert_redirects(&save_pondok(&app, &remove, None).await, SAVED);
    assert_eq!(uploads(&app), [""; 0]);
    assert_eq!(text(&app, LOGO_PATH).await, None);
    assert_eq!(app.get(LOGO).await.status, StatusCode::NOT_FOUND);
    assert!(!app.get("/login").await.body.contains(LOGO_IMAGE));
    let logged = "SELECT detail FROM audit_log WHERE entity = 'pondok_profile' ORDER BY id DESC";
    let logged = text(&app, logged).await.unwrap();
    assert_eq!(logged, r#"{"logo":"dihapus"}"#);
}

/// The same rules and messages as in the wizard.
#[tokio::test]
async fn a_bad_logo_is_refused_and_the_old_one_stays() {
    let app = as_admin().await;
    old_logo(&app).await;
    let mut too_big = PNG.to_vec();
    too_big.resize(1024 * 1024 + 1, 0);
    let mut enormous = PNG.to_vec();
    enormous.resize(11 * 1024 * 1024, 0);
    const TYPE: &str = "Logo harus berupa gambar PNG atau JPG";
    const SIZE: &str = "Ukuran logo maksimal 1 MB";
    let fields = [("pondok_name", "Pondok Lain"), ("address", "Jl. Mawar 1")];
    for (name, content, message) in [
        ("logo.gif", &b"GIF89a...."[..], TYPE),
        ("logo.png", b"<html>bukan gambar</html>", TYPE),
        ("logo.exe", PNG, TYPE),
        ("logo.png", &too_big, SIZE),
        ("logo.png", &enormous, SIZE),
    ] {
        let res = save_pondok(&app, &fields, Some((name, content))).await;
        assert_refused(&res, message);
        // A browser sends the largest in pieces, the text first; here it is one.
        let typed = res.body.contains(r#"value="Pondok Lain""#);
        assert!(typed || content.len() == enormous.len(), "{}", res.body);
    }
    assert_eq!(uploads(&app), ["logo.png"]);
    let logo = fs::read(app.state.data_dir.uploads.join("logo.png")).unwrap();
    assert_eq!(logo, PNG);
    let name = "SELECT name FROM pondok_profile";
    assert_eq!(text(&app, name).await.as_deref(), Some("Pondok Uji"));
}

#[tokio::test]
async fn the_logo_of_an_old_installation_appears_and_a_missing_one_breaks_nothing() {
    let app = as_admin().await;
    old_logo(&app).await;
    assert_eq!(app.get(LOGO).await.status, StatusCode::OK);
    assert!(app.get("/login").await.body.contains(LOGO_IMAGE));
    assert!(receipt(&app).await.contains(LOGO_IMAGE));

    fs::remove_file(app.state.data_dir.uploads.join("logo.png")).unwrap();
    assert_eq!(app.get(LOGO).await.status, StatusCode::NOT_FOUND);
    for page in [
        app.get("/login").await.body,
        receipt(&app).await,
        app.get(PONDOK).await.body,
    ] {
        assert!(
            page.contains("Pondok Uji") && !page.contains(LOGO_IMAGE),
            "{page}"
        );
    }

    // Nothing but the logo is given away, whatever a restored profile names.
    let uploads = &app.state.data_dir.uploads;
    fs::create_dir(uploads.join("bukti")).unwrap();
    fs::write(uploads.join("bukti/a.png"), PNG).unwrap();
    fs::write(uploads.join("foto.png"), PNG).unwrap();
    fs::write(uploads.join("logo.html"), "<script></script>").unwrap();
    for path in [
        "uploads/bukti/a.png",
        "uploads/foto.png",
        "uploads/../data.db",
        "uploads/logo.html",
    ] {
        sqlx::query("UPDATE pondok_profile SET logo_path = ?")
            .bind(path)
            .execute(&app.state.pool)
            .await
            .unwrap();
        assert_eq!(app.get(LOGO).await.status, StatusCode::NOT_FOUND, "{path}");
        assert!(!app.get("/login").await.body.contains(LOGO_IMAGE), "{path}");
    }
}

/// The new file is there before the profile names it, and the old one goes last.
#[tokio::test]
async fn a_logo_that_cannot_be_stored_leaves_the_old_one() {
    let app = as_admin().await;
    old_logo(&app).await;
    // A folder with something in it cannot be replaced by a file.
    let uploads = &app.state.data_dir.uploads;
    fs::create_dir(uploads.join("logo.jpg")).unwrap();
    fs::write(uploads.join("logo.jpg/isi"), "x").unwrap();
    let fields = [("pondok_name", "Pondok Lain")];
    let res = save_pondok(&app, &fields, Some(("foto.jpg", JPG))).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    let path = text(&app, LOGO_PATH).await;
    assert_eq!(path.as_deref(), Some("uploads/logo.png"));
    let name = "SELECT name FROM pondok_profile";
    assert_eq!(text(&app, name).await.as_deref(), Some("Pondok Uji"));
    assert_eq!(app.get(LOGO).await.body, String::from_utf8_lossy(PNG));
}

#[tokio::test]
async fn logos_sent_at_the_same_time_leave_the_one_that_is_named() {
    let app = as_admin().await;
    let fields = [("pondok_name", "Pondok Uji")];
    for _ in 0..10 {
        let (png, jpg, png_again) = tokio::join!(
            save_pondok(&app, &fields, Some(("a.png", PNG))),
            save_pondok(&app, &fields, Some(("b.jpg", JPG))),
            save_pondok(&app, &fields, Some(("c.png", PNG))),
        );
        for res in [png, jpg, png_again] {
            assert_redirects(&res, SAVED);
        }
        let path = text(&app, LOGO_PATH).await.unwrap();
        assert_eq!([path], [format!("uploads/{}", uploads(&app).join(","))]);
    }
}

// --- The built-in texts ------------------------------------------------------

const WA: &str = "/wa/pengaturan";
const ANSWERS: &str = "Balas SPP untuk melihat tagihan kapan saja.";
const API_TEXT: &str = "Assalamu'alaikum {wali}. Tagihan pondok untuk {santri}: {daftar}. \
     Transfer ke {rekening} dengan nominal persis (termasuk kode unik). \
     Balas SPP untuk melihat tagihan kapan saja.";
const MANUAL_TEXT: &str = "Assalamu'alaikum {wali}. Tagihan pondok untuk {santri}: {daftar}. \
     Transfer ke {rekening} dengan nominal persis (termasuk kode unik).";
const OWN_TEXT: &str = "SELECT value FROM app_settings WHERE key = 'wa_text_tagihan'";

/// What the settings page sends in `mode` with this text about bills.
async fn save_wa(app: &TestApp, mode: &str, bills: &str) -> TestResponse {
    let fields = [
        ("mode", mode),
        ("token", "EAAB0123456789wxyz"),
        ("phone_number_id", "12345"),
        ("app_secret", "s3cr3tabcd"),
        ("daily_limit", "250"),
        ("rekap", "mati"),
        ("text_tagihan", bills),
        ("waiting", "kirim"),
        ("waiting_count", "100"),
    ];
    app.post_form(WA, &fields).await
}

async fn bill_text(app: &TestApp) -> String {
    template::text(&app.state.pool, Kind::Tagihan)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_built_in_bill_text_follows_the_mode() {
    let app = as_admin().await;
    assert_eq!(bill_text(&app).await, MANUAL_TEXT);
    assert!(!app.get(WA).await.body.contains(ANSWERS));

    // The page sends along the text that it showed, that of the mode before.
    for (mode, sent, now) in [
        ("api", MANUAL_TEXT, API_TEXT),
        ("api", API_TEXT, API_TEXT),
        ("manual", API_TEXT, MANUAL_TEXT),
        ("manual", MANUAL_TEXT, MANUAL_TEXT),
        ("manual", "", MANUAL_TEXT),
        ("api", "", API_TEXT),
        // Copied by hand from the text of the other mode.
        ("api", MANUAL_TEXT, API_TEXT),
    ] {
        assert_redirects(&save_wa(&app, mode, sent).await, WA);
        let own = text(&app, OWN_TEXT).await;
        assert!(own.unwrap_or_default().is_empty(), "{mode}: {sent}");
        assert_eq!(bill_text(&app).await, now, "{mode}: {sent}");
        let page = app.get(WA).await.body;
        assert_eq!(page.contains(ANSWERS), mode == "api", "{mode}: {sent}");
    }
}

#[tokio::test]
async fn an_own_bill_text_is_never_changed() {
    let app = as_admin().await;
    let own = format!("Halo {{wali}}, {{daftar}}. {ANSWERS}");
    for mode in ["manual", "api", "manual"] {
        assert_redirects(&save_wa(&app, mode, &own).await, WA);
        assert_eq!(bill_text(&app).await, own, "{mode}");
        assert!(app.get(WA).await.body.contains(ANSWERS), "{mode}");
    }
}

/// A refused form shows the built-in text of the mode chosen in it.
#[tokio::test]
async fn a_refused_change_of_mode_shows_the_text_of_that_mode() {
    let app = as_admin().await;
    let fields = [
        ("mode", "api"),
        ("daily_limit", "250"),
        ("rekap", "mati"),
        ("text_tagihan", MANUAL_TEXT),
        ("text_ditolak", "Teks sendiri"),
    ];
    let res = app.post_form(WA, &fields).await;
    assert_refused(&res, "Isi token, Phone Number ID, dan App Secret");
    assert!(res.body.contains(ANSWERS) && res.body.contains("Teks sendiri"));
    assert_eq!(bill_text(&app).await, MANUAL_TEXT);
}

/// Nothing answers in manual mode, so no message may offer that.
#[tokio::test]
async fn messages_of_manual_mode_do_not_offer_an_answer() {
    let app = as_admin().await;
    app.create_santri("1", "Ahmad", "L", None).await;
    run(
        &app,
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
         VALUES ('Ani', '6280011112222', 'terdaftar', '2026-01-01T00:00:00Z')",
    )
    .await;
    run(
        &app,
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (1, 1, 'Ibu', 1)",
    )
    .await;
    run(
        &app,
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES ('SPP', 300000, 'bulanan', '2026-01-01T00:00:00Z')",
    )
    .await;
    // Requests from the time of the API mode can still be waiting.
    for number in ["6280011113333", "6280011114444"] {
        sqlx::query(
            "INSERT INTO wa_registrations(from_number, nis, santri_id, created_at) \
             VALUES (?, '1', 1, '2026-01-01T00:00:00Z')",
        )
        .bind(number)
        .execute(&app.state.pool)
        .await
        .unwrap();
    }
    let approve = async |id, number| {
        let new = ApproveChoice::New {
            full_name: "Budi".to_owned(),
            relation: "Ayah".to_owned(),
            primary: false,
        };
        registration::approve(&app.state.pool, 1, id, new)
            .await
            .unwrap();
        let sql = "SELECT body FROM wa_outbox WHERE to_number = ?";
        let body = sqlx::query_scalar::<_, String>(sql).bind(number);
        body.fetch_one(&app.state.pool).await.unwrap()
    };

    let res = app.post_form("/keuangan/tagihan/buat-bulan-ini", &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let bill = "SELECT body FROM wa_outbox WHERE kind = 'tagihan'";
    let bill = text(&app, bill).await.unwrap();
    assert!(bill.ends_with("(termasuk kode unik)."), "{bill}");
    let welcome = approve(1, "6280011113333").await;
    assert_eq!(
        welcome,
        "Pendaftaran disetujui. Pesan dari pondok akan dikirim ke nomor ini."
    );

    // In API mode the commands work.
    assert_redirects(&save_wa(&app, "api", "").await, WA);
    let welcome = approve(2, "6280011114444").await;
    assert!(welcome.contains("Perintah yang bisa dipakai:"), "{welcome}");
}
