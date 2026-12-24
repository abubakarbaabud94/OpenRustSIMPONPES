//! Registering the number and subscribing the webhook with Meta from the
//! settings page. Meta is a local server here.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::IntoResponse;
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::settings as app_settings;
use openrustsimponpes::wa::transport::{Content, GraphTransport, Outgoing, SendError, Transport};
use serde_json::{Value, json};

const PASSWORD: &str = "rahasia123";
const PAGE: &str = "/wa/pengaturan";
const REGISTER: &str = "/wa/pengaturan/daftarkan-nomor";
const SUBSCRIBE: &str = "/wa/pengaturan/sambungkan-webhook";
const TOKEN: &str = "EAAGtokenrahasia1234";
const PIN: &str = "482913";
const SUCCESS: &str = r#"{"success":true}"#;
const UNKNOWN: &str = "Hasil tidak diketahui";

struct Seen {
    method: Method,
    path: String,
    query: Option<String>,
    token: String,
    body: String,
}

/// What the stand-in for Meta does.
#[derive(Clone)]
struct Meta {
    seen: Arc<Mutex<Vec<Seen>>>,
    /// The status, body and delay of the next answers.
    answer: Arc<Mutex<(u16, String, Duration)>>,
    base: String,
}

impl Meta {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let meta = Meta {
            seen: Arc::default(),
            answer: Arc::new(Mutex::new((200, SUCCESS.to_owned(), Duration::ZERO))),
            base: format!("http://{}", listener.local_addr().unwrap()),
        };
        let shared = meta.clone();
        let router = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: String| {
                let token = headers
                    .get(header::AUTHORIZATION)
                    .map(|value| value.to_str().unwrap().to_owned());
                shared.seen.lock().unwrap().push(Seen {
                    method,
                    path: uri.path().to_owned(),
                    query: uri.query().map(str::to_owned),
                    token: token.unwrap_or_default(),
                    body,
                });
                let (status, body, delay) = shared.answer.lock().unwrap().clone();
                async move {
                    tokio::time::sleep(delay).await;
                    (StatusCode::from_u16(status).unwrap(), body).into_response()
                }
            },
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        meta
    }

    fn answers(&self, status: u16, body: &str) {
        *self.answer.lock().unwrap() = (status, body.to_owned(), Duration::ZERO);
    }

    fn fails(&self, status: u16, code: i64, message: &str) {
        let body = json!({ "error": { "code": code, "message": message } });
        self.answers(status, &body.to_string());
    }

    fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

async fn set(app: &TestApp, key: &str, value: &str) {
    let mut conn = app.state.pool.acquire().await.unwrap();
    app_settings::set_in(&mut conn, key, value).await.unwrap();
}

/// An admin, API mode with every credential, and Meta on a local server.
async fn setup() -> (TestApp, Meta) {
    let meta = Meta::start().await;
    let mut app = TestApp::new().await;
    for (key, value) in [
        ("wa_mode", "api"),
        ("wa_token", TOKEN),
        ("wa_app_secret", "rahasiaaplikasi"),
        ("wa_verify_token", "cek"),
        ("wa_phone_number_id", "555"),
        ("wa_waba_id", "999"),
    ] {
        set(&app, key, value).await;
    }
    let graph = GraphTransport::with_base_url(app.state.pool.clone(), &meta.base);
    app.use_transport(Arc::new(graph));
    app.create_user("admin", PASSWORD, &["admin"]).await;
    app.login("admin", PASSWORD).await;
    (app, meta)
}

/// The ticket of the form that posts to `action`, on the page shown now.
async fn ticket(app: &TestApp, action: &str) -> String {
    let page = app.get(PAGE).await;
    let (_, form) = page
        .body
        .split_once(&format!(r#"action="{action}""#))
        .unwrap_or_else(|| panic!("no form for {action} in {}", page.body));
    let (_, value) = form.split_once(r#"name="tiket" value=""#).unwrap();
    value.split('"').next().unwrap().to_owned()
}

async fn register(app: &TestApp, pin: &str) -> TestResponse {
    let ticket = ticket(app, REGISTER).await;
    app.post_form(REGISTER, &[("tiket", &ticket), ("pin", pin)])
        .await
}

async fn subscribe(app: &TestApp) -> TestResponse {
    let ticket = ticket(app, SUBSCRIBE).await;
    app.post_form(SUBSCRIBE, &[("tiket", &ticket)]).await
}

#[track_caller]
fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

#[track_caller]
fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains(text), "missing {text:?} in {}", res.body);
}

async fn audited(app: &TestApp) -> Vec<(String, String)> {
    sqlx::query_as("SELECT action, detail FROM audit_log WHERE entity = 'wa_meta' ORDER BY id")
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

async fn all_settings(app: &TestApp) -> Vec<(String, String)> {
    sqlx::query_as("SELECT key, value FROM app_settings ORDER BY key")
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn register_sends_the_documented_request() {
    let (app, meta) = setup().await;
    let res = register(&app, PIN).await;
    assert_redirects(&res, "/wa/pengaturan?hasil=nomor");
    {
        let seen = meta.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, Method::POST);
        assert_eq!(seen[0].path, "/v26.0/555/register");
        assert_eq!(seen[0].query, None);
        assert_eq!(seen[0].token, format!("Bearer {TOKEN}"));
        assert_eq!(
            serde_json::from_str::<Value>(&seen[0].body).unwrap(),
            json!({ "messaging_product": "whatsapp", "pin": PIN })
        );
    }
    let page = app.get("/wa/pengaturan?hasil=nomor").await;
    assert_shows(
        &page,
        "Saat tombol Daftarkan nomor ditekan, Meta menyatakan pendaftaran nomor berhasil.",
    );
    assert_eq!(
        audited(&app).await,
        [("register".to_owned(), r#"{"hasil":"berhasil"}"#.to_owned())]
    );
}

#[tokio::test]
async fn subscribe_uses_the_waba_id() {
    let (app, meta) = setup().await;
    let res = subscribe(&app).await;
    assert_redirects(&res, "/wa/pengaturan?hasil=webhook");
    {
        let seen = meta.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, Method::POST);
        assert_eq!(seen[0].path, "/v26.0/999/subscribed_apps");
        assert_eq!(seen[0].query, None);
        assert_eq!(seen[0].token, format!("Bearer {TOKEN}"));
        assert_eq!(seen[0].body, "");
    }
    let page = app.get("/wa/pengaturan?hasil=webhook").await;
    assert_shows(
        &page,
        "Saat tombol Sambungkan webhook ditekan, Meta menyatakan aplikasi tersambung",
    );
    assert_eq!(
        audited(&app).await,
        [("subscribe".to_owned(), r#"{"hasil":"berhasil"}"#.to_owned())]
    );
}

#[tokio::test]
async fn pin_must_be_six_digits() {
    let (app, meta) = setup().await;
    for pin in ["", "12345", "1234567", "12345a", "12 456", "١٢٣٤٥٦"] {
        let res = register(&app, pin).await;
        assert_shows(&res, "PIN harus tepat 6 angka");
        assert!(
            pin.is_empty() || !res.body.contains(pin),
            "{pin:?} is shown again"
        );
    }
    assert_eq!(meta.requests(), 0);
    assert!(audited(&app).await.is_empty());
}

#[tokio::test]
async fn pin_is_never_stored_or_logged() {
    let (app, meta) = setup().await;
    let mut pages = Vec::new();
    pages.push(register(&app, PIN).await.body);
    // Meta repeats what it was given.
    let echo = format!("PIN {PIN} and token {TOKEN} are wrong");
    meta.fails(400, 133005, &echo);
    let res = register(&app, PIN).await;
    assert_shows(&res, "PIN salah");
    pages.push(res.body);
    meta.fails(500, 1, &echo);
    pages.push(register(&app, PIN).await.body);
    meta.fails(400, 999999, &echo);
    pages.push(register(&app, PIN).await.body);
    let body = json!({ "error": {
        "code": 133008,
        "message": "Too many guesses",
        "error_data": { "details": echo },
    }});
    meta.answers(400, &body.to_string());
    let res = register(&app, PIN).await;
    assert_shows(&res, "Keterangan: PIN •••• and token •••• are wrong");
    pages.push(res.body);
    pages.push(app.get(PAGE).await.body);
    for page in &pages {
        assert!(!page.contains(PIN), "{page}");
        assert!(!page.contains(TOKEN), "{page}");
    }
    let mut stored: Vec<String> = sqlx::query_scalar(
        "SELECT key || value FROM app_settings \
         UNION ALL SELECT action || entity || detail FROM audit_log",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(audited(&app).await.len(), 5);
    stored.retain(|text| !text.starts_with("wa_token"));
    for text in &stored {
        assert!(!text.contains(PIN) && !text.contains(TOKEN), "{text}");
    }
    let empty = r#"name="pin" inputmode="numeric" autocomplete="off""#;
    assert!(pages[1].contains(empty), "{}", pages[1]);
}

#[tokio::test]
async fn errors_are_explained() {
    let (app, meta) = setup().await;
    for (status, code, said) in [
        (400, 133005, "PIN salah"),
        (400, 133016, "10 percobaan dalam 72 jam sudah habis"),
        (400, 133008, "Terlalu banyak PIN salah"),
        (400, 133009, "PIN dicoba terlalu cepat"),
        (400, 133006, "Nomor belum diverifikasi"),
        (400, 133015, "Tunggu 5 menit"),
        (401, 190, "Token akses sudah kedaluwarsa atau tidak sah"),
        (403, 10, "Token tidak punya izin"),
        (403, 200, "Token tidak punya izin"),
        (400, 100, "Periksa Phone Number ID"),
        (429, 80007, "Meta sedang membatasi permintaan"),
        (400, 131000, "Meta menolak permintaan"),
    ] {
        meta.fails(status, code, "Judul galat dari Meta");
        let res = register(&app, PIN).await;
        assert_shows(&res, said);
        assert_shows(&res, "Judul galat dari Meta");
        assert!(!res.body.contains(UNKNOWN), "{code}");
        let (action, detail) = audited(&app).await.pop().unwrap();
        assert_eq!(action, "register");
        assert_eq!(
            serde_json::from_str::<Value>(&detail).unwrap(),
            json!({ "hasil": "ditolak", "kode": code })
        );
    }

    // A PIN that looks like a code does not hide the code.
    meta.fails(400, 133005, "(#133005) PIN Mismatch");
    assert_shows(&register(&app, "133005").await, "PIN salah");

    // How long to wait is in the details.
    let body = json!({ "error": {
        "code": 133008,
        "message": "Too many guesses",
        "error_data": { "details": "Try again in 2 hours" },
    }});
    meta.answers(400, &body.to_string());
    assert_shows(&register(&app, PIN).await, "Try again in 2 hours");

    // The title is escaped and cut.
    meta.fails(400, 131000, &format!("<b>{}ekor", "x".repeat(250)));
    let res = register(&app, PIN).await;
    assert_shows(&res, "&#60;b&#62;xxx");
    assert!(!res.body.contains("<b>") && !res.body.contains("ekor"));

    meta.fails(400, 100, "Unsupported post request");
    let res = subscribe(&app).await;
    assert_shows(&res, "Salah satu kemungkinan: WABA ID keliru");

    // No source names a permission for the subscription.
    meta.fails(403, 200, "Permissions error");
    let res = subscribe(&app).await;
    assert_shows(&res, "Token tidak punya izin");
    assert!(!res.body.contains("whatsapp_business_m"), "{}", res.body);

    // A code without any words is still a code.
    meta.answers(400, r#"{"error":{"code":133005}}"#);
    assert_shows(&register(&app, PIN).await, "PIN salah");

    // A long message does not push out how long to wait.
    for code in [133008, 133009] {
        let body = json!({ "error": {
            "code": code,
            "message": "panjang ".repeat(60),
            "error_data": { "details": "Try again in 7 hours" },
        }});
        meta.answers(400, &body.to_string());
        assert_shows(&register(&app, PIN).await, "Try again in 7 hours");
    }
}

#[tokio::test]
async fn an_unknown_result_is_said_to_be_unknown() {
    let (mut app, meta) = setup().await;
    for (status, body) in [
        (500, ""),
        (503, r#"{"error":{"code":1,"message":"An unknown error"}}"#),
        (200, "bukan json"),
        (200, r#"{"success":false}"#),
    ] {
        meta.answers(status, body);
        let res = register(&app, PIN).await;
        assert_shows(&res, UNKNOWN);
        assert_shows(&res, "WhatsApp Manager");
        let (_, detail) = audited(&app).await.pop().unwrap();
        assert_eq!(detail, r#"{"hasil":"tidak_diketahui"}"#, "{body}");
    }
    assert_eq!(meta.requests(), 4, "nothing is tried again by itself");

    // No answer at all.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nowhere = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let graph = GraphTransport::with_base_url(app.state.pool.clone(), &nowhere);
    app.use_transport(Arc::new(graph));
    assert_shows(&register(&app, PIN).await, UNKNOWN);
    assert_shows(&subscribe(&app).await, "Kotak masuk");
}

#[tokio::test]
async fn a_click_sends_once() {
    let (app, meta) = setup().await;
    meta.answer.lock().unwrap().2 = Duration::from_millis(300);
    let first = ticket(&app, REGISTER).await;
    let form = [("tiket", first.as_str()), ("pin", PIN)];
    // A double click: the browser gives up the first request.
    let gave_up =
        tokio::time::timeout(Duration::from_millis(100), app.post_form(REGISTER, &form)).await;
    assert!(gave_up.is_err());
    let second = app.post_form(REGISTER, &form).await;
    assert_redirects(&second, "/wa/pengaturan?hasil=nomor");
    // And a reload.
    let third = app.post_form(REGISTER, &form).await;
    assert_redirects(&third, "/wa/pengaturan?hasil=nomor");
    assert_eq!(meta.requests(), 1);
    assert_eq!(audited(&app).await.len(), 1);

    // A reload of a failure shows it again without asking Meta.
    meta.fails(400, 133005, "PIN Mismatch");
    let next = ticket(&app, REGISTER).await;
    let form = [("tiket", next.as_str()), ("pin", PIN)];
    assert_shows(&app.post_form(REGISTER, &form).await, "PIN salah");
    assert_shows(&app.post_form(REGISTER, &form).await, "PIN salah");
    assert_eq!(meta.requests(), 2);

    // Subscribing: the same.
    meta.answers(200, SUCCESS);
    let third = ticket(&app, SUBSCRIBE).await;
    let form = [("tiket", third.as_str())];
    for _ in 0..2 {
        let res = app.post_form(SUBSCRIBE, &form).await;
        assert_redirects(&res, "/wa/pengaturan?hasil=webhook");
    }
    assert_eq!(meta.requests(), 3);
}

/// Meta counts the attempt, so its outcome must be recorded.
#[tokio::test]
async fn a_stop_waits_for_a_click() {
    let (app, meta) = setup().await;
    meta.answer.lock().unwrap().2 = Duration::from_millis(500);
    let ticket = ticket(&app, REGISTER).await;
    let form = [("tiket", ticket.as_str()), ("pin", PIN)];
    let gave_up =
        tokio::time::timeout(Duration::from_millis(100), app.post_form(REGISTER, &form)).await;
    assert!(gave_up.is_err());
    app.state.lifecycle.finish_tasks().await;
    assert_eq!(meta.requests(), 1);
    assert_eq!(audited(&app).await.len(), 1);
}

const OTHER_PIN: &str = "Formulir ini sudah dipakai untuk PIN lain. Isi PIN di bawah, lalu tekan \
                         tombolnya lagi.";
const STALE: &str = "Halaman ini sudah lama. Belum dikirim ke Meta. Ulangi dari formulir di bawah.";

#[tokio::test]
async fn another_pin_does_not_get_the_old_outcome() {
    let (app, meta) = setup().await;
    // After a failure.
    meta.fails(400, 133005, "PIN Mismatch");
    let used = ticket(&app, REGISTER).await;
    app.post_form(REGISTER, &[("tiket", &used), ("pin", PIN)])
        .await;
    meta.answers(200, SUCCESS);
    let res = app
        .post_form(REGISTER, &[("tiket", &used), ("pin", "111111")])
        .await;
    assert_shows(&res, "Belum dikirim ke Meta.");
    assert_shows(&res, OTHER_PIN);
    assert!(!res.body.contains("PIN salah") && !res.body.contains("111111"));
    assert!(!res.body.contains(&used), "the page needs a fresh ticket");
    assert_eq!(meta.requests(), 1);

    // After a success.
    let used = ticket(&app, REGISTER).await;
    app.post_form(REGISTER, &[("tiket", &used), ("pin", PIN)])
        .await;
    let res = app
        .post_form(REGISTER, &[("tiket", &used), ("pin", "111111")])
        .await;
    assert_shows(&res, OTHER_PIN);
    assert_eq!(meta.requests(), 2);
    assert_eq!(audited(&app).await.len(), 2);
}

#[tokio::test]
async fn an_old_page_sends_nothing() {
    let (mut app, meta) = setup().await;
    let madeup = "0123456789abcdef0123456789abcdef";
    for tiket in ["", "x", madeup] {
        let res = app
            .post_form(REGISTER, &[("tiket", tiket), ("pin", PIN)])
            .await;
        assert_shows(&res, STALE);
    }
    assert_eq!(meta.requests(), 0);

    // Newer clicks push an old one out.
    let first = ticket(&app, REGISTER).await;
    let unused = ticket(&app, REGISTER).await;
    let form = [("tiket", first.as_str()), ("pin", PIN)];
    app.post_form(REGISTER, &form).await;
    for _ in 0..64 {
        subscribe(&app).await;
    }
    assert_shows(&app.post_form(REGISTER, &form).await, STALE);
    assert_eq!(meta.requests(), 65);
    // One that was never used, but is newer than the one dropped, still works.
    let res = app
        .post_form(REGISTER, &[("tiket", &unused), ("pin", PIN)])
        .await;
    assert_redirects(&res, "/wa/pengaturan?hasil=nomor");

    // After a restart.
    let before = ticket(&app, REGISTER).await;
    app.state.meta_clicks = Arc::default();
    app.restart().await;
    let graph = GraphTransport::with_base_url(app.state.pool.clone(), &meta.base);
    app.use_transport(Arc::new(graph));
    let res = app
        .post_form(REGISTER, &[("tiket", &before), ("pin", PIN)])
        .await;
    assert_shows(&res, STALE);
    assert_eq!(meta.requests(), 66);
}

#[tokio::test]
async fn no_answer_in_time_is_unknown() {
    let (mut app, meta) = setup().await;
    meta.answer.lock().unwrap().2 = Duration::from_secs(30);
    let graph = GraphTransport::with_timeout(
        app.state.pool.clone(),
        &meta.base,
        Duration::from_millis(200),
    );
    app.use_transport(Arc::new(graph));
    let res = register(&app, PIN).await;
    assert_shows(
        &res,
        "Hasil tidak diketahui: Meta tidak menjawab (waktu habis)",
    );
    assert_eq!(meta.requests(), 1);
}

#[tokio::test]
async fn the_answers_are_not_kept_by_the_browser() {
    let (app, _meta) = setup().await;
    let mut answers = vec![app.get(PAGE).await];
    answers.push(register(&app, "1").await);
    answers.push(register(&app, PIN).await);
    answers.push(subscribe(&app).await);
    for res in answers {
        assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    }
}

/// Sending reads the code from Meta's answer, not from the text.
#[tokio::test]
async fn a_code_without_words_changes_only_the_text() {
    let (app, meta) = setup().await;
    let graph = GraphTransport::with_base_url(app.state.pool.clone(), &meta.base);
    let message = Outgoing {
        to: "6281234567890".to_owned(),
        content: Content::Text("Halo".to_owned()),
    };
    for (status, code, expected) in [
        (401, 190, SendError::Account as fn(String) -> SendError),
        (400, 130429, SendError::Retry),
        (400, 132001, SendError::Fatal),
    ] {
        meta.answers(status, &json!({ "error": { "code": code } }).to_string());
        assert_eq!(
            graph.send(&message).await,
            Err(expected(format!("(#{code}) HTTP {status} dari Meta")))
        );
    }
}

#[tokio::test]
async fn nothing_else_changes() {
    let (app, meta) = setup().await;
    set(&app, "wa_account_error", "(#133010) not registered").await;
    set(&app, "wa_paused_until", "2099-01-01T00:00:00Z").await;
    let before = all_settings(&app).await;
    register(&app, PIN).await;
    subscribe(&app).await;
    meta.fails(401, 190, "Invalid token");
    register(&app, PIN).await;
    subscribe(&app).await;
    assert_eq!(all_settings(&app).await, before);
    assert!(app.wa.sent().is_empty());
}

#[tokio::test]
async fn only_admin_and_api_mode() {
    let (app, meta) = setup().await;
    let note = "memakai pengaturan yang sudah disimpan";
    let page = app.get(PAGE).await;
    assert_shows(&page, "Daftarkan nomor");
    assert_shows(&page, "Sambungkan webhook");
    assert_shows(&page, note);
    assert_shows(&page, "Meta membatasi 10 percobaan dalam 72 jam.");
    assert_shows(
        &page,
        "Kalau nomor ini pernah memakai verifikasi dua langkah, isi PIN lama. \
         Kalau belum, buat PIN baru dan catat.",
    );

    let form = [("tiket", "0123456789abcdef0123456789abcdef"), ("pin", PIN)];
    set(&app, "wa_waba_id", "").await;
    let page = app.get(PAGE).await;
    assert_shows(&page, "Daftarkan nomor");
    assert!(!page.body.contains(SUBSCRIBE));
    assert_shows(
        &app.post_form(SUBSCRIBE, &form).await,
        "Belum dikirim ke Meta",
    );

    for (key, value) in [
        ("wa_mode", "manual"),
        ("wa_token", ""),
        ("wa_phone_number_id", ""),
    ] {
        let old = app_settings::get(&app.state.pool, key)
            .await
            .unwrap()
            .unwrap();
        set(&app, key, value).await;
        let page = app.get(PAGE).await;
        assert!(!page.body.contains(REGISTER), "{key}");
        assert!(!page.body.contains(SUBSCRIBE), "{key}");
        for path in [REGISTER, SUBSCRIBE] {
            assert_shows(&app.post_form(path, &form).await, "Belum dikirim ke Meta");
        }
        set(&app, key, &old).await;
    }

    app.create_user("bendahara", PASSWORD, &["bendahara"]).await;
    app.login("bendahara", PASSWORD).await;
    for path in [REGISTER, SUBSCRIBE] {
        let res = app.post_form(path, &form).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(meta.requests(), 0);
    assert!(audited(&app).await.is_empty());
}
