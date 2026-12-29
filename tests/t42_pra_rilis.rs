//! What was put right before the first release: the page "Data pondok" with the
//! logo, the built-in texts of either mode, the first automatic bills, and moving
//! a class of more than one page.

mod common;

use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::app::build_router;
use openrustsimponpes::finance::{billing, clock, settings};
use openrustsimponpes::mulai;
use openrustsimponpes::wa::registration::{self, ApproveChoice};
use openrustsimponpes::wa::template::{self, Kind};
use sqlx::SqlitePool;
use time::{Date, Duration};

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
        app.get("/pengaturan")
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
    assert_redirects(
        &app.get(PONDOK).await,
        "/login?tujuan=%2Fpengaturan%2Fpondok",
    );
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
        assert!(res.body.contains(r#"value="Pondok Lain""#), "{}", res.body);
    }
    assert_eq!(uploads(&app), ["logo.png"]);
    let logo = fs::read(app.state.data_dir.uploads.join("logo.png")).unwrap();
    assert_eq!(logo, PNG);
    let name = "SELECT name FROM pondok_profile";
    assert_eq!(text(&app, name).await.as_deref(), Some("Pondok Uji"));
}

/// The whole answer to a form with a logo of `size` bytes, or why there is none.
/// Over a connection, as a browser sends it: all of it, and only then it reads.
fn send_large_logo(
    address: SocketAddr,
    path: &str,
    cookie: &str,
    size: usize,
) -> io::Result<String> {
    let mut form = String::new();
    for (name, value) in [
        ("pondok_name", "Pondok Lain"),
        ("address", "Jl. Mawar 1"),
        // Only the wizard asks for these.
        ("full_name", "Budi"),
        ("username", "budi"),
        ("password", PASSWORD),
        ("password_confirm", PASSWORD),
    ] {
        form += &format!(
            "--batas\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    form +=
        "--batas\r\nContent-Disposition: form-data; name=\"logo\"; filename=\"foto.png\"\r\n\r\n";
    let mut form = form.into_bytes();
    form.extend(PNG);
    form.resize(form.len() + size, 0);
    form.extend(b"\r\n--batas--\r\n");
    let mut stream = TcpStream::connect(address)?;
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nCookie: {cookie}\r\nConnection: close\r\n\
         Content-Type: multipart/form-data; boundary=batas\r\nContent-Length: {}\r\n\r\n",
        form.len()
    )?;
    stream.write_all(&form)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    Ok(answer)
}

/// A photo of the logo from a phone: the message must arrive, not a broken
/// connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_very_large_logo_gets_its_message() {
    let app = as_admin().await;
    let jar = app.swap_cookies(Default::default());
    let cookie: Vec<_> = jar.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let cookie = cookie.join("; ");
    let fresh = TestApp::new_fresh().await;
    for (app, path) in [(&app, PONDOK), (&fresh, "/setup")] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = build_router(app.state.clone());
        // The wizard asks nobody on this machine for a code.
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        for try_again in 0..3 {
            let cookie = cookie.clone();
            let sent = tokio::task::spawn_blocking(move || {
                send_large_logo(address, path, &cookie, 24 * 1024 * 1024)
            });
            let answer = sent.await.unwrap();
            let answer = answer.unwrap_or_else(|error| panic!("{path} {try_again}: {error}"));
            assert!(answer.contains("Ukuran logo maksimal 1 MB"), "{answer}");
            assert!(answer.contains(r#"value="Pondok Lain""#), "{answer}");
        }
    }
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

// --- The first automatic bills -----------------------------------------------

const FEES: &str = "/keuangan/jenis";
const NEW_FEE: &str = "/keuangan/jenis/baru";
const QUESTION: &str = "Mulai menagih";
const CHOOSE: &str = "Pilih mulai menagih: bulan ini atau bulan depan";
const FOLLOWS: &str = "Mulai menagih sudah dipilih; jenis ini ikut jadwal yang sama.";
const LAST_PERIOD: &str = "SELECT value FROM app_settings WHERE key = 'last_generated_period'";

async fn save_fee(app: &TestApp, path: &str, more: &[(&str, &str)]) -> TestResponse {
    let mut fields = vec![("name", "SPP"), ("default_amount", "300000")];
    fields.extend(more);
    app.post_form(path, &fields).await
}

async fn number(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

/// Today in the zone of the pondok, this month and the next one.
async fn months(app: &TestApp) -> (Date, String, String) {
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap());
    let period = clock::period_of(today);
    let next = clock::next_period(&period);
    (today, period, next)
}

/// How many bills the automatic run makes.
async fn bill_on(app: &TestApp, day: Date) -> u64 {
    let made = billing::generate_due(&app.state.pool, day).await.unwrap();
    made.iter().map(|(_, report)| report.created).sum()
}

#[tokio::test]
async fn the_first_monthly_fee_asks_when_to_begin() {
    let app = as_admin().await;
    // Not where the server is, but where the pondok is.
    run(&app, "INSERT INTO app_settings VALUES ('zone', 'WIT')").await;
    let (_, period, next) = months(&app).await;
    let page = app.get(NEW_FEE).await.body;
    let (this_month, next_month) = (clock::period_label(&period), clock::period_label(&next));
    for shown in [
        QUESTION,
        &format!("Bulan ini ({this_month})"),
        &format!("Bulan depan ({next_month})"),
    ] {
        assert!(page.contains(shown), "{shown}: {page}");
    }
    assert!(!page.contains("checked"), "nothing is preselected: {page}");
    assert!(!page.contains("belum punya wali"), "{page}");

    // Answers of a form that was open for more than a month, and nonsense.
    for start in [None, Some(""), Some("2020-01"), Some("ya")] {
        let answer = start.map(|start| ("start", start));
        let mut fields = vec![("recurrence", "bulanan")];
        fields.extend(answer);
        let res = save_fee(&app, NEW_FEE, &fields).await;
        assert_refused(&res, CHOOSE);
        assert!(res.body.contains(QUESTION) && res.body.contains(r#"value="SPP""#));
    }
    assert_eq!(number(&app, "SELECT COUNT(*) FROM fee_types").await, 0);

    // The answer stays when something else is wrong.
    let fields = [("recurrence", "bulanan"), ("start", &next), ("name", " ")];
    let res = save_fee(&app, NEW_FEE, &fields).await;
    assert_refused(&res, "Nama jenis tagihan wajib diisi");
    let chosen = format!(r#"value="{next}" checked"#);
    assert!(res.body.contains(&chosen), "{}", res.body);
    assert_eq!(text(&app, LAST_PERIOD).await, None);
}

#[tokio::test]
async fn next_month_leaves_this_month_to_the_button() {
    let app = as_admin().await;
    app.create_santri("1", "Ahmad", "L", None).await;
    let (today, period, next) = months(&app).await;
    let late = today.replace_day(28).unwrap();
    let fields = [("recurrence", "bulanan"), ("start", next.as_str())];
    assert_redirects(&save_fee(&app, NEW_FEE, &fields).await, FEES);
    assert_eq!(text(&app, LAST_PERIOD).await, Some(period.clone()));
    let logged = "SELECT detail FROM audit_log WHERE entity = 'fee_type'";
    let logged = text(&app, logged).await.unwrap();
    assert!(logged.contains(&format!(r#""start":"{next}""#)), "{logged}");
    assert_eq!(bill_on(&app, late).await, 0);

    // The button makes them all the same, and next month comes by itself.
    app.post_form("/keuangan/tagihan/buat-bulan-ini", &[]).await;
    let bills = "SELECT COUNT(*) FROM bills";
    assert_eq!(number(&app, bills).await, 1);
    let next_month = late + Duration::days(7);
    assert_eq!(bill_on(&app, next_month).await, 1);
    assert_eq!(text(&app, LAST_PERIOD).await, Some(next));

    // Billing has begun, so nothing asks any more, not even the first again.
    assert!(!app.get(NEW_FEE).await.body.contains(QUESTION));
    run(&app, "UPDATE fee_types SET active = 0").await;
    assert!(!app.get(NEW_FEE).await.body.contains(QUESTION));
    let path = "/keuangan/jenis/1";
    assert!(!app.get(path).await.body.contains(QUESTION));
    let fields = [("recurrence", "bulanan"), ("active", "on")];
    assert_redirects(&save_fee(&app, path, &fields).await, FEES);
}

#[tokio::test]
async fn this_month_is_billed_as_ever() {
    let app = as_admin().await;
    app.create_santri("1", "Ahmad", "L", None).await;
    let (today, period, next) = months(&app).await;
    let fields = [("recurrence", "bulanan"), ("start", period.as_str())];
    assert_redirects(&save_fee(&app, NEW_FEE, &fields).await, FEES);
    assert_eq!(text(&app, LAST_PERIOD).await, None);

    // There is one now, so neither another nor a later edit asks.
    for path in [NEW_FEE, "/keuangan/jenis/1"] {
        assert!(!app.get(path).await.body.contains(QUESTION), "{path}");
    }
    let fields = [
        ("name", "Makan"),
        ("recurrence", "bulanan"),
        ("start", next.as_str()),
    ];
    // An answer from a form that was still open cannot be kept, and that is said.
    let res = save_fee(&app, NEW_FEE, &fields).await;
    assert_refused(&res, FOLLOWS);
    assert!(res.body.contains(r#"value="Makan""#) && !res.body.contains(r#"name="start""#));
    assert_redirects(&save_fee(&app, NEW_FEE, &fields[..2]).await, FEES);
    let fields = [("recurrence", "bulanan"), ("active", "on")];
    assert_redirects(&save_fee(&app, "/keuangan/jenis/1", &fields).await, FEES);
    assert_eq!(text(&app, LAST_PERIOD).await, None);

    assert_eq!(bill_on(&app, today.replace_day(28).unwrap()).await, 2);
    assert_eq!(text(&app, LAST_PERIOD).await, Some(period));
}

const STARTS: &str = "SELECT value FROM app_settings WHERE key = 'billing_starts'";
const PER_MONTH: &str = "SELECT GROUP_CONCAT(period || ' ' || n, ', ') FROM \
     (SELECT period, COUNT(*) AS n FROM bills GROUP BY period ORDER BY period)";

async fn set(pool: &SqlitePool, key: &str, value: &str) {
    sqlx::query("INSERT INTO app_settings(key, value) VALUES (?, ?)")
        .bind(key)
        .bind(value)
        .execute(pool)
        .await
        .unwrap();
}

/// Billing day `day`, a santri and SPP, which was to begin in `starts`; `None` as
/// it was before that was asked.
async fn waiting_for(starts: Option<&str>, day: &str) -> TestApp {
    let app = TestApp::new().await;
    run(
        &app,
        "INSERT INTO users(username, full_name, password_hash, created_at) \
         VALUES ('a', 'A', '', '2026-01-01T00:00:00Z')",
    )
    .await;
    app.create_santri("1", "Ahmad", "L", None).await;
    run(
        &app,
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES ('SPP', 300000, 'bulanan', '2026-01-01T00:00:00Z')",
    )
    .await;
    let pool = &app.state.pool;
    set(pool, "billing_day", day).await;
    if let Some(starts) = starts {
        set(pool, "billing_starts", starts).await;
    }
    app
}

fn day(year: i32, month: u8, day: u8) -> Date {
    Date::from_calendar_date(year, month.try_into().unwrap(), day).unwrap()
}

/// The PC was off on the billing day, or from the hour the fee was saved.
#[tokio::test]
async fn this_month_is_billed_also_after_it_is_over() {
    let app = as_admin().await;
    app.create_santri("1", "Ahmad", "L", None).await;
    let (today, period, next) = months(&app).await;
    let fields = [("recurrence", "bulanan"), ("start", period.as_str())];
    assert_redirects(&save_fee(&app, NEW_FEE, &fields).await, FEES);
    assert_eq!(text(&app, STARTS).await, Some(period.clone()));
    let pool = &app.state.pool;
    set(pool, "billing_day", "28").await;
    let next_month = today.replace_day(28).unwrap() + Duration::days(6);
    // Before the billing day of the next month, and on it.
    assert_eq!(bill_on(&app, next_month).await, 1);
    let made = text(&app, PER_MONTH).await.unwrap();
    assert_eq!(made, format!("{period} 1"));
    assert_eq!(bill_on(&app, next_month.replace_day(28).unwrap()).await, 1);
    let made = text(&app, PER_MONTH).await.unwrap();
    assert_eq!(made, format!("{period} 1, {next} 1"));

    // The program was off over the billing day of the next month too.
    let app = waiting_for(Some("2026-12"), "10").await;
    assert_eq!(bill_on(&app, day(2027, 1, 10)).await, 2);
    let made = text(&app, PER_MONTH).await.unwrap();
    assert_eq!(made, "2026-12 1, 2027-01 1");
}

#[tokio::test]
async fn no_month_is_billed_twice_in_any_order() {
    #[derive(Clone, Copy, Debug)]
    enum Step {
        Hourly,
        Button,
        Restart,
    }
    use Step::{Button, Hourly, Restart};
    let orders = [
        [Hourly, Button, Restart],
        [Hourly, Restart, Button],
        [Button, Hourly, Restart],
        [Button, Restart, Hourly],
        [Restart, Hourly, Button],
        [Restart, Button, Hourly],
    ];
    // The billing day of December is over, and that of January is not.
    for (days, expected) in [
        ([day(2026, 12, 27), day(2027, 1, 2)], "2026-12 1, 2027-01 1"),
        ([day(2027, 1, 2), day(2027, 1, 28)], "2026-12 1, 2027-01 1"),
        (
            [day(2027, 1, 27), day(2027, 2, 1)],
            "2026-12 1, 2027-01 1, 2027-02 1",
        ),
    ] {
        for order in orders {
            let mut app = waiting_for(Some("2026-12"), "28").await;
            for today in days {
                for step in order {
                    match step {
                        Hourly => drop(bill_on(&app, today).await),
                        Button => {
                            let pool = &app.state.pool;
                            billing::generate_current(pool, 1, today).await.unwrap();
                        }
                        Restart => drop(app.restart().await),
                    }
                }
            }
            let made = text(&app, PER_MONTH).await.unwrap();
            assert_eq!(made, expected, "{days:?} {order:?}");
        }
    }
}

/// Without the answer everything is as before it was asked.
#[tokio::test]
async fn an_old_installation_begins_with_the_month_it_is() {
    let app = waiting_for(None, "10").await;
    assert_eq!(bill_on(&app, day(2026, 12, 9)).await, 0);
    assert_eq!(bill_on(&app, day(2027, 1, 9)).await, 0);
    assert_eq!(bill_on(&app, day(2027, 2, 10)).await, 1);
    assert_eq!(bill_on(&app, day(2027, 4, 10)).await, 2);
    let made = text(&app, PER_MONTH).await.unwrap();
    assert_eq!(made, "2027-02 1, 2027-03 1, 2027-04 1");

    // One that has billed before does not look at the answer.
    let app = waiting_for(Some("2026-10"), "10").await;
    let pool = &app.state.pool;
    set(pool, "last_generated_period", "2027-01").await;
    assert_eq!(bill_on(&app, day(2027, 2, 10)).await, 1);
    assert_eq!(text(&app, PER_MONTH).await.unwrap(), "2027-02 1");
}

#[tokio::test]
async fn an_answer_that_no_longer_fits_does_not_stop_or_flood_billing() {
    // Given while the clock was ahead, and nonsense: as without an answer.
    for starts in ["2099-01", "kemarin", ""] {
        let app = waiting_for(Some(starts), "10").await;
        assert_eq!(bill_on(&app, day(2027, 1, 10)).await, 1, "{starts:?}");
    }
    // Very old: no more than after any long pause.
    let app = waiting_for(Some("2020-01"), "10").await;
    assert_eq!(bill_on(&app, day(2027, 4, 10)).await, 12);
    // Nothing is billed while no fee is active, and nothing begins by that.
    let app = waiting_for(Some("2026-12"), "10").await;
    run(&app, "UPDATE fee_types SET active = 0").await;
    assert_eq!(bill_on(&app, day(2027, 1, 10)).await, 0);
    assert_eq!(text(&app, LAST_PERIOD).await, None);
}

#[tokio::test]
async fn a_new_answer_replaces_the_one_before() {
    for next_month in [false, true] {
        let app = waiting_for(Some("2020-01"), "1").await;
        app.create_user("admin", PASSWORD, &["admin"]).await;
        app.login("admin", PASSWORD).await;
        run(&app, "UPDATE fee_types SET active = 0").await;
        let (today, period, next) = months(&app).await;
        let start = if next_month { &next } else { &period };
        let path = "/keuangan/jenis/1";
        assert!(app.get(path).await.body.contains(QUESTION));
        let fields = [
            ("recurrence", "bulanan"),
            ("active", "on"),
            ("start", start),
        ];
        assert_redirects(&save_fee(&app, path, &fields).await, FEES);
        let made = bill_on(&app, today).await;
        assert_eq!(made, u64::from(!next_month));
        let later = today.replace_day(28).unwrap() + Duration::days(6);
        assert_eq!(bill_on(&app, later).await, 1);
    }
}

/// Two forms were open, each with the question.
#[tokio::test]
async fn an_answer_against_the_schedule_is_not_ignored() {
    for next_first in [false, true] {
        let app = as_admin().await;
        let (_, period, next) = months(&app).await;
        let (first, second) = match next_first {
            true => (&next, &period),
            false => (&period, &next),
        };
        let fields = [("recurrence", "bulanan"), ("start", first)];
        assert_redirects(&save_fee(&app, NEW_FEE, &fields).await, FEES);
        let fees = "SELECT COUNT(*) FROM fee_types";

        let fields = [
            ("name", "Makan"),
            ("recurrence", "bulanan"),
            ("start", second),
        ];
        let res = save_fee(&app, NEW_FEE, &fields).await;
        assert_refused(&res, FOLLOWS);
        assert!(!res.body.contains(r#"name="start""#), "{}", res.body);
        assert_eq!(number(&app, fees).await, 1);
        // Saving it again, as the page now sends it.
        assert_redirects(&save_fee(&app, NEW_FEE, &fields[..2]).await, FEES);

        // The same answer, and one that is not about a monthly fee, are no news.
        let same = [("name", "Listrik"), fields[1], ("start", first)];
        assert_redirects(&save_fee(&app, NEW_FEE, &same).await, FEES);
        let once = [
            ("name", "Seragam"),
            ("recurrence", "sekali"),
            ("start", second),
        ];
        assert_redirects(&save_fee(&app, NEW_FEE, &once).await, FEES);
        assert_eq!(number(&app, fees).await, 4);
    }
}

#[tokio::test]
async fn a_fee_billed_once_asks_nothing_and_a_reactivated_one_does() {
    let app = as_admin().await;
    let (_, period, next) = months(&app).await;
    let once = [("name", "Seragam"), ("recurrence", "sekali")];
    assert_redirects(&save_fee(&app, NEW_FEE, &once).await, FEES);
    let seragam = "/keuangan/jenis/1";
    assert!(!app.get(seragam).await.body.contains(QUESTION));
    let once = [once[0], once[1], ("active", "on"), ("start", &next)];
    assert_redirects(&save_fee(&app, seragam, &once).await, FEES);
    assert_eq!(text(&app, LAST_PERIOD).await, None);

    // One that becomes monthly is the first one too.
    let monthly = [
        ("name", "Seragam"),
        ("recurrence", "bulanan"),
        ("active", "on"),
    ];
    let res = save_fee(&app, seragam, &monthly).await;
    assert_refused(&res, CHOOSE);
    assert!(res.body.contains(QUESTION), "{}", res.body);

    run(
        &app,
        "INSERT INTO fee_types(name, default_amount, recurrence, active, created_at) \
         VALUES ('SPP', 300000, 'bulanan', 0, '2026-01-01T00:00:00Z')",
    )
    .await;
    let spp = "/keuangan/jenis/2";
    assert!(app.get(spp).await.body.contains(QUESTION));
    // Nothing begins while it stays inactive.
    let fields = [("recurrence", "bulanan")];
    assert_redirects(&save_fee(&app, spp, &fields).await, FEES);
    let fields = [("recurrence", "bulanan"), ("active", "on")];
    assert_refused(&save_fee(&app, spp, &fields).await, CHOOSE);
    let active = "SELECT COUNT(*) FROM fee_types WHERE active = 1 AND recurrence = 'bulanan'";
    assert_eq!(number(&app, active).await, 0);
    let fields = [fields[0], fields[1], ("start", &next)];
    assert_redirects(&save_fee(&app, spp, &fields).await, FEES);
    assert_eq!(number(&app, active).await, 1);
    assert_eq!(text(&app, LAST_PERIOD).await, Some(period));
}

/// The same santri as get no message: those without a registered main contact.
#[tokio::test]
async fn the_question_tells_how_many_would_get_no_message() {
    let app = as_admin().await;
    for nis in ["1", "2", "3", "4"] {
        app.create_santri(nis, nis, "L", None).await;
    }
    run(&app, "UPDATE santri SET status = 'keluar' WHERE nis = '4'").await;
    run(
        &app,
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) VALUES \
         ('Ani', '6280011112222', 'terdaftar', '2026-01-01T00:00:00Z'), \
         ('Budi', '6280011113333', 'belum', '2026-01-01T00:00:00Z')",
    )
    .await;
    run(
        &app,
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (1, 1, 'Ibu', 1), (2, 2, 'Ayah', 1)",
    )
    .await;
    let page = app.get(NEW_FEE).await.body;
    let line = "2 santri aktif belum punya wali yang terdaftar di WhatsApp. \
                Tagihan yang dibuat sebelum wali terdaftar tidak dikirimi pesan.";
    assert!(page.contains(line), "{page}");
    run(&app, "UPDATE santri SET status = 'keluar' WHERE id > 1").await;
    let page = app.get(NEW_FEE).await.body;
    assert!(page.contains(QUESTION) && !page.contains("belum punya wali"));
}

#[tokio::test]
async fn whatsapp_comes_before_the_fee_on_mulai() {
    let app = as_admin().await;
    let steps = mulai::steps(&app.state.pool).await.unwrap();
    let place = |title| steps.iter().position(|step| step.title == title).unwrap();
    let whatsapp = place("Pilih cara kirim WhatsApp");
    assert_eq!(whatsapp + 1, place("Buat jenis tagihan"));
    assert!(steps[whatsapp].optional && !steps[whatsapp + 1].optional);
}

// --- Moving a class ----------------------------------------------------------

const MOVE: &str = "/santri/pindah-kelas";
const IN_NEW: &str = "SELECT COUNT(*) FROM santri WHERE class_id = 2";

/// Classes 1A (id 1), 2A (id 2) and 3A (id 3), and `count` santri in 1A.
async fn a_class_of(count: usize) -> TestApp {
    let app = as_admin().await;
    run(
        &app,
        "INSERT INTO classes(name) VALUES ('1A'), ('2A'), ('3A')",
    )
    .await;
    for nis in 1..=count {
        let name = format!("Santri {nis:03}");
        app.create_santri(&nis.to_string(), &name, "L", None).await;
    }
    run(&app, "UPDATE santri SET class_id = 1").await;
    app
}

/// The values of the fields called `name` on a page.
fn values<'a>(page: &'a str, name: &str) -> Vec<&'a str> {
    let start = format!(r#"name="{name}" value=""#);
    page.split(&start)
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect()
}

/// Sends the bulk form of `page` with everyone on it ticked, as a browser does.
async fn move_all(app: &TestApp, page: &str, class: &str) -> TestResponse {
    let action = page.split(r#"action="/santri/pindah-kelas?"#).nth(1);
    let action = action.unwrap().split('"').next().unwrap();
    let action = action.replace("&#38;", "&");
    let mut form = vec![("class_id", class)];
    form.extend(values(page, "ids[]").into_iter().map(|id| ("ids[]", id)));
    form.extend(values(page, "dari[]").into_iter().map(|id| ("dari[]", id)));
    app.post_form(&format!("{MOVE}?{action}"), &form).await
}

/// The page that a move leads to.
async fn after(app: &TestApp, res: &TestResponse) -> String {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let to = res.headers[header::LOCATION].to_str().unwrap().to_owned();
    app.get(to.strip_suffix("#results").unwrap()).await.body
}

#[tokio::test]
async fn a_class_of_more_than_one_page_is_moved_page_by_page() {
    let app = a_class_of(52).await;
    let first = app.get("/santri?class_id=1&status=aktif").await.body;
    assert_eq!(values(&first, "ids[]").len(), 50);
    let page = after(&app, &move_all(&app, &first, "2").await).await;
    assert!(page.contains("50 santri dipindah ke 2A."), "{page}");
    assert!(
        page.contains("Masih ada 2 santri di pencarian ini."),
        "{page}"
    );
    // The same search, from its first page, with those that are left.
    assert!(page.contains(r#"<option value="1" selected>1A"#), "{page}");
    assert!(page.contains(r#"<option value="aktif" selected>"#));
    assert!(page.contains("2 santri, halaman 1 dari 1"), "{page}");
    assert_eq!(values(&page, "ids[]").len(), 2);

    // Nobody is left: the class where they are now.
    let page = after(&app, &move_all(&app, &page, "2").await).await;
    assert!(page.contains("2 santri dipindah ke 2A."), "{page}");
    assert!(!page.contains("Masih ada"), "{page}");
    assert!(page.contains(r#"<option value="2" selected>2A"#), "{page}");
    assert!(page.contains("52 santri, halaman 1 dari 2"), "{page}");
    assert_eq!(number(&app, IN_NEW).await, 52);

    // The message is not carried along to another page or by another move.
    let links: Vec<_> = page.split("href=\"/santri?").skip(1).collect();
    assert!(!links.is_empty());
    for link in links {
        assert!(!link.split('"').next().unwrap().contains("dipindah"));
    }
    let action = page.split("pindah-kelas?").nth(1).unwrap();
    assert!(!action.split('"').next().unwrap().contains("dipindah"));
}

#[tokio::test]
async fn a_move_from_the_second_page_goes_back_to_the_first() {
    let app = a_class_of(52).await;
    let second = app.get("/santri?class_id=1&page=2").await.body;
    let page = after(&app, &move_all(&app, &second, "2").await).await;
    assert!(page.contains("2 santri dipindah ke 2A."), "{page}");
    assert!(page.contains("50 santri, halaman 1 dari 1"), "{page}");
}

#[tokio::test]
async fn a_search_without_a_class_is_shown_again() {
    let app = a_class_of(3).await;
    let found = app.get("/santri?q=Santri+00").await.body;
    let page = after(&app, &move_all(&app, &found, "2").await).await;
    assert!(page.contains("3 santri dipindah ke 2A."), "{page}");
    assert!(page.contains(r#"name="q" value="Santri 00""#), "{page}");
    let all = "Pencarian ini berisi 3 santri, termasuk yang sudah dipindah.";
    assert!(page.contains(all) && !page.contains("Masih ada"), "{page}");
}

#[tokio::test]
async fn an_old_page_moves_nobody_twice() {
    let app = a_class_of(3).await;
    let shown = app.get("/santri?class_id=1").await.body;
    after(&app, &move_all(&app, &shown, "2").await).await;
    let logged = "SELECT COUNT(*) FROM audit_log WHERE entity = 'santri'";
    assert_eq!(number(&app, logged).await, 3);

    // A double click.
    let page = after(&app, &move_all(&app, &shown, "2").await).await;
    let there = "Santri yang dicentang sudah ada di 2A.";
    assert!(page.contains(there), "{page}");
    // The back button, and then another class.
    let page = after(&app, &move_all(&app, &shown, "3").await).await;
    let changed = "3 santri tidak dipindah, karena kelasnya sudah berubah \
                   sejak daftar itu ditampilkan.";
    assert!(page.contains(changed) && !page.contains("dipindah ke"));
    assert_eq!(number(&app, IN_NEW).await, 3);
    assert_eq!(number(&app, logged).await, 3);

    // One was moved elsewhere meanwhile, one has lost its class.
    let shown = app.get("/santri?class_id=2").await.body;
    run(&app, "UPDATE santri SET class_id = 3 WHERE id = 1").await;
    run(&app, "UPDATE santri SET class_id = NULL WHERE id = 2").await;
    let page = after(&app, &move_all(&app, &shown, "1").await).await;
    assert!(page.contains("1 santri dipindah ke 1A."), "{page}");
    assert!(page.contains("2 santri tidak dipindah"), "{page}");

    // From a fresh page they can be moved.
    let shown = app.get("/santri").await.body;
    let page = after(&app, &move_all(&app, &shown, "2").await).await;
    assert!(page.contains("3 santri dipindah ke 2A."), "{page}");
    // The browser must not put the ticks of the old list on the new one.
    let form = page.split("<form method=\"post\" action=\"/santri/pindah-kelas");
    let form = form.last().unwrap().split('>').next().unwrap();
    assert!(form.contains(r#"autocomplete="off""#), "{form}");
}

#[tokio::test]
async fn a_message_about_a_move_needs_a_class() {
    let app = a_class_of(1).await;
    for query in ["dipindah=5&ke=99", "dipindah=5", "dipindah=x&ke=2", "ke=2"] {
        let page = app.get(&format!("/santri?{query}")).await.body;
        assert!(!page.contains(r#"role="status""#), "{query}: {page}");
    }
}
