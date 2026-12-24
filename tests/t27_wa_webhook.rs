mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use hmac::{Hmac, KeyInit, Mac};
use openrustsimponpes::db;
use openrustsimponpes::finance::settings::AccountInput;
use openrustsimponpes::finance::{clock, settings as app_settings};
use openrustsimponpes::hafalan::settings::{self as hafalan_settings, Preset};
use openrustsimponpes::wa::notify;
use openrustsimponpes::wa::outbox::{self, MsgKind, NewMessage};
use openrustsimponpes::wa::settings::{self, SettingsForm};
use openrustsimponpes::wa::webhook;
use openrustsimponpes::wa::worker;
use serde_json::{Value, json};
use sha2::Sha256;
use time::{Duration, OffsetDateTime};

const PHOTO: &[u8] = include_bytes!("fixtures/bukti.jpg");
const SECRET: &str = "rahasiaaplikasi";
const VERIFY: &str = "tokenverifikasi";
const ANI: &str = "6281234567890";
const CICI: &str = "6281234567892";
const STRANGER: &str = "6281111111111";

const UNREGISTERED: &str = "Nomor ini belum terdaftar. Kirim DAFTAR <NIS> (contoh: DAFTAR 12345) \
     untuk mendaftar sebagai wali santri.";
const COMMANDS: &str = "SPP atau TAGIHAN - tagihan yang belum lunas\n\
     HAFALAN - rekap hafalan 4 minggu terakhir\n\
     Kirim foto bukti transfer - untuk diperiksa bendahara\n\
     BERHENTI - berhenti menerima pesan dari pondok";
const STOPPED: &str = "Anda tidak akan lagi menerima pesan dari pondok. \
     Kirim DAFTAR <NIS> untuk mendaftar lagi.";
const PHOTO_OK: &str = "Bukti diterima, menunggu verifikasi bendahara.";
const PHOTO_BAD: &str = "Foto belum bisa kami terima. Coba kirim ulang.";
const NO_ACTIVE_CHILD: &str = "Tidak ada santri aktif yang terhubung ke nomor ini.";
const FOREIGN: &str = "Nomor luar negeri belum didukung. Silakan hubungi admin pondok.";

/// API mode. Ahmad (001) and Fatimah (002) are Ani's; Citra (003) is Cici's
/// only child.
struct Fixture {
    app: TestApp,
    admin: i64,
    ahmad: i64,
    fatimah: i64,
    citra: i64,
    ani: i64,
    cici: i64,
}

async fn guardian(app: &TestApp, name: &str, number: &str) -> i64 {
    sqlx::query(
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
         VALUES (?, ?, 'terdaftar', '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(number)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn link(app: &TestApp, santri: i64, guardian: i64) {
    sqlx::query(
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (?, ?, 'ibu', 1)",
    )
    .bind(santri)
    .bind(guardian)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

async fn fixture() -> Fixture {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    let mut form: SettingsForm = settings::current(&app.state.pool).await.unwrap();
    form.mode = "api".to_owned();
    form.token = "EAAGtokenrahasia1234".to_owned();
    form.app_secret = SECRET.to_owned();
    form.verify_token = VERIFY.to_owned();
    form.phone_number_id = "1234567890".to_owned();
    settings::save(&app.state.pool, admin, form).await.unwrap();
    let ahmad = app.create_santri("001", "Ahmad", "L", None).await;
    let fatimah = app.create_santri("002", "Fatimah", "P", None).await;
    let citra = app.create_santri("003", "Citra", "P", None).await;
    let ani = guardian(&app, "Ani", ANI).await;
    let cici = guardian(&app, "Cici", CICI).await;
    link(&app, ahmad, ani).await;
    link(&app, fatimah, ani).await;
    link(&app, citra, cici).await;
    Fixture {
        app,
        admin,
        ahmad,
        fatimah,
        citra,
        ani,
        cici,
    }
}

fn wrap(value: Value) -> Value {
    json!({
        "object": "whatsapp_business_account",
        "entry": [{ "id": "1", "changes": [{ "field": "messages", "value": value }] }]
    })
}

fn text(id: &str, from: &str, body: &str) -> Value {
    json!({ "from": from, "id": id, "type": "text", "text": { "body": body } })
}

fn image(id: &str, from: &str) -> Value {
    json!({ "from": from, "id": id, "type": "image", "image": { "id": "media-1" } })
}

fn messages(list: Vec<Value>) -> Value {
    wrap(json!({ "messaging_product": "whatsapp", "messages": list }))
}

async fn handle_at(app: &TestApp, payload: &Value, at: OffsetDateTime) {
    webhook::handle_payload(&app.state, payload, at)
        .await
        .unwrap();
}

/// One text message, handled now.
async fn say(app: &TestApp, id: &str, from: &str, body: &str) {
    let payload = messages(vec![text(id, from, body)]);
    handle_at(app, &payload, OffsetDateTime::now_utc()).await;
}

async fn replies(app: &TestApp, to: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT body FROM wa_outbox WHERE to_number = ? AND kind = 'balasan' ORDER BY id",
    )
    .bind(to)
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

async fn last_reply(app: &TestApp, to: &str) -> String {
    replies(app, to).await.pop().expect("a reply")
}

async fn number(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn string(app: &TestApp, sql: &'static str) -> String {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

fn signature(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256={hex}")
}

async fn post_raw(app: &TestApp, body: Vec<u8>, signed: Option<String>) -> TestResponse {
    let mut request = Request::post("/wa/webhook").header(header::CONTENT_TYPE, "application/json");
    if let Some(signed) = signed {
        request = request.header("X-Hub-Signature-256", signed);
    }
    app.send(request.body(Body::from(body)).unwrap()).await
}

async fn post_signed(app: &TestApp, payload: &Value) -> TestResponse {
    let body = serde_json::to_vec(payload).unwrap();
    let signed = signature(SECRET, &body);
    post_raw(app, body, Some(signed)).await
}

async fn manual_mode(f: &Fixture) {
    let mut form = settings::current(&f.app.state.pool).await.unwrap();
    form.mode = "manual".to_owned();
    settings::save(&f.app.state.pool, f.admin, form)
        .await
        .unwrap();
}

async fn login_admin(app: &TestApp) {
    let res = app.login("admin", "rahasia123").await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
}

fn handshake(token: &str) -> String {
    format!("/wa/webhook?hub.mode=subscribe&hub.verify_token={token}&hub.challenge=12345")
}

#[tokio::test]
async fn verify_handshake() {
    let f = fixture().await;
    let res = f.app.get(&handshake(VERIFY)).await;
    assert_eq!((res.status, res.body.as_str()), (StatusCode::OK, "12345"));
    let res = f.app.get(&handshake("salah")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = f.app.get("/wa/webhook").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    manual_mode(&f).await;
    let res = f.app.get(&handshake(VERIFY)).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = post_signed(&f.app, &messages(vec![text("w1", ANI, "SPP")])).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_empty_verify_token_matches_nothing() {
    let f = fixture().await;
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    app_settings::set_in(&mut conn, "wa_verify_token", "")
        .await
        .unwrap();
    drop(conn);
    let res = f.app.get(&handshake("")).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn signature_required() {
    let f = fixture().await;
    let payload = messages(vec![text("w1", ANI, "SPP")]);
    let body = serde_json::to_vec(&payload).unwrap();
    for signed in [
        None,
        Some(signature("rahasialain", &body)),
        Some("sha256=".to_owned()),
        Some("sha256=zz".to_owned()),
        Some(signature(SECRET, &body).replace("sha256=", "sha1=")),
        Some(signature(SECRET, b"{}")),
    ] {
        let res = post_raw(&f.app, body.clone(), signed.clone()).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{signed:?}");
    }
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 0);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_outbox").await, 0);
    let res = post_signed(&f.app, &payload).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 1);
}

#[tokio::test]
async fn a_body_over_one_megabyte_is_refused() {
    let f = fixture().await;
    let body = vec![b' '; 1024 * 1024 + 1];
    let signed = signature(SECRET, &body);
    let res = post_raw(&f.app, body, Some(signed)).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn signed_nonsense_is_ignored() {
    let f = fixture().await;
    for body in [
        b"\xff\xfe\x00".to_vec(),
        b"{not json".to_vec(),
        b"[]".to_vec(),
        b"{\"entry\":5}".to_vec(),
        b"{\"entry\":[{\"changes\":[{\"value\":{\"messages\":[7,{}]}}]}]}".to_vec(),
    ] {
        let signed = signature(SECRET, &body);
        let res = post_raw(&f.app, body, Some(signed)).await;
        assert_eq!(res.status, StatusCode::OK);
    }
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 0);
}

#[tokio::test]
async fn a_database_error_asks_meta_to_send_again() {
    let f = fixture().await;
    sqlx::query(
        "CREATE TRIGGER broken BEFORE INSERT ON wa_inbox WHEN NEW.wa_message_id = 'w1' \
         BEGIN SELECT RAISE(ABORT, 'disk'); END",
    )
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    let payload = messages(vec![text("w1", ANI, "SPP"), text("w2", ANI, "SPP")]);
    let res = post_signed(&f.app, &payload).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    // The other message was not held back by the failing one.
    assert_eq!(
        string(&f.app, "SELECT wa_message_id FROM wa_inbox").await,
        "w2"
    );
    assert_eq!(replies(&f.app, ANI).await.len(), 1);
}

#[tokio::test]
async fn one_bad_message_does_not_stop_the_others() {
    let f = fixture().await;
    let payload = messages(vec![
        json!({ "type": "text" }),
        text("w1", "62-812", "SPP"),
        text("w2", "1234567", "SPP"),
        text("w3", "1234567890123456", "SPP"),
        json!({ "from": ANI, "id": "", "type": "text" }),
        text("w4", ANI, "SPP"),
    ]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 1);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_outbox").await, 1);
}

#[tokio::test]
async fn idempotent() {
    let f = fixture().await;
    let payload = messages(vec![text("w1", ANI, "SPP")]);
    for _ in 0..2 {
        let res = post_signed(&f.app, &payload).await;
        assert_eq!(res.status, StatusCode::OK);
    }
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 1);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_outbox").await, 1);
}

#[tokio::test]
async fn daftar_flow() {
    let f = fixture().await;
    say(&f.app, "w1", STRANGER, "DAFTAR 001").await;
    let received = "Permintaan pendaftaran untuk NIS 001 sudah kami terima. \
                    Admin pondok akan memeriksanya.";
    assert_eq!(last_reply(&f.app, STRANGER).await, received);
    say(&f.app, "w2", STRANGER, "  daftar   001 ").await;
    assert_eq!(last_reply(&f.app, STRANGER).await, received);
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_registrations WHERE status = 'menunggu' \
             AND from_number = '6281111111111' AND nis = '001' AND santri_id IS NOT NULL",
        )
        .await,
        1
    );
    say(&f.app, "w3", STRANGER, "daftar 999").await;
    assert_eq!(
        last_reply(&f.app, STRANGER).await,
        "NIS 999 tidak ditemukan. Periksa lagi NIS santri."
    );
    say(&f.app, "w4", STRANGER, "Daftar").await;
    assert_eq!(
        last_reply(&f.app, STRANGER).await,
        "Kirim DAFTAR <NIS>, contoh: DAFTAR 12345"
    );
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM wa_registrations").await,
        1
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_inbox WHERE needs_admin = 1"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn daftar_when_already_registered_welcomes_again() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "DAFTAR 001").await;
    assert_eq!(
        last_reply(&f.app, ANI).await,
        format!("Pendaftaran disetujui. Perintah yang bisa dipakai:\n{COMMANDS}")
    );
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM wa_registrations").await,
        0
    );
    // Another guardian's child still needs the admin.
    say(&f.app, "w2", ANI, "DAFTAR 003").await;
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM wa_registrations").await,
        1
    );
}

#[tokio::test]
async fn an_overlong_nis_is_not_echoed_whole() {
    let f = fixture().await;
    say(
        &f.app,
        "w1",
        STRANGER,
        &format!("DAFTAR {}", "9".repeat(5000)),
    )
    .await;
    assert!(last_reply(&f.app, STRANGER).await.chars().count() < 200);
    assert_eq!(
        number(&f.app, "SELECT length(body) FROM wa_inbox").await,
        4096
    );
}

#[tokio::test]
async fn stranger_cannot_read() {
    let f = fixture().await;
    bills_for(&f, f.ahmad).await;
    for (id, body) in [("w1", "SPP"), ("w2", "HAFALAN"), ("w3", "halo")] {
        say(&f.app, id, STRANGER, body).await;
        assert_eq!(last_reply(&f.app, STRANGER).await, UNREGISTERED);
    }
    let payload = messages(vec![image("w4", STRANGER)]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    assert_eq!(last_reply(&f.app, STRANGER).await, UNREGISTERED);
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM transfer_proofs").await,
        0
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_inbox WHERE needs_admin = 1"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn a_guardian_not_registered_counts_as_a_stranger() {
    let f = fixture().await;
    for (index, status) in ["belum", "berhenti"].into_iter().enumerate() {
        sqlx::query("UPDATE guardians SET wa_status = ? WHERE id = ?")
            .bind(status)
            .bind(f.ani)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
        for body in ["SPP", "HAFALAN", "BERHENTI"] {
            say(&f.app, &format!("{index}{body}"), ANI, body).await;
            assert_eq!(
                last_reply(&f.app, ANI).await,
                UNREGISTERED,
                "{status} {body}"
            );
        }
    }
    assert_eq!(
        string(
            &f.app,
            "SELECT wa_status FROM guardians WHERE full_name = 'Ani'"
        )
        .await,
        "berhenti"
    );
}

#[tokio::test]
async fn foreign_numbers_get_only_one_answer() {
    let f = fixture().await;
    // A Japanese number that would read as Indonesian without its plus.
    for (id, from) in [("w1", "819012345678"), ("w2", "60123456789")] {
        say(&f.app, id, from, "DAFTAR 001").await;
        assert_eq!(replies(&f.app, from).await, [FOREIGN]);
    }
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM wa_registrations").await,
        0
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_inbox WHERE from_number = '819012345678' \
             AND needs_admin = 0",
        )
        .await,
        1
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_outbox WHERE to_number LIKE '62%'"
        )
        .await,
        0
    );
}

async fn bills_for(f: &Fixture, santri: i64) {
    let fee = sqlx::query(
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES (?, 300000, 'sekali', '2026-01-01T00:00:00Z')",
    )
    .bind(format!("SPP {santri}"))
    .execute(&f.app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, status, \
         unique_code, source, created_at) VALUES (?, ?, '2026-01', 'SPP Januari', 300000, 300000, \
         'belum', ?, 'manual', '2026-01-01T00:00:00Z')",
    )
    .bind(santri)
    .bind(fee)
    .bind(6 + santri)
    .execute(&f.app.state.pool)
    .await
    .unwrap();
}

async fn bank_account(f: &Fixture) {
    sqlx::query(
        "INSERT INTO bank_accounts(bank_name, account_number, account_holder, created_at) \
         VALUES ('BSI', '7001234567', 'Pondok Uji', '2026-01-01T00:00:00Z')",
    )
    .execute(&f.app.state.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn spp_reply() {
    let f = fixture().await;
    bank_account(&f).await;
    say(&f.app, "w0", ANI, "SPP").await;
    assert_eq!(
        last_reply(&f.app, ANI).await,
        "Tidak ada tagihan yang belum lunas."
    );
    bills_for(&f, f.ahmad).await;
    bills_for(&f, f.fatimah).await;
    bills_for(&f, f.citra).await;
    say(&f.app, "w1", ANI, " spp ").await;
    let reply = last_reply(&f.app, ANI).await;
    assert_eq!(
        reply,
        "Ahmad:\n- SPP Januari: transfer Rp 300.007 (kode 007)\n\
         Fatimah:\n- SPP Januari: transfer Rp 300.008 (kode 008)\n\
         BSI 7001234567 a.n. Pondok Uji"
    );
    say(&f.app, "w2", ANI, "Tagihan").await;
    assert_eq!(last_reply(&f.app, ANI).await, reply);
}

#[tokio::test]
async fn a_long_spp_reply_is_cut_at_a_line() {
    let f = fixture().await;
    bank_account(&f).await;
    for _ in 0..150 {
        sqlx::query(
            "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
             VALUES (hex(randomblob(8)), 1, 'sekali', '2026-01-01T00:00:00Z')",
        )
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, status, \
         unique_code, source, created_at) SELECT ?, id, '2026-01', 'Uang kegiatan tahunan', \
         300000, 300000, 'belum', id, 'manual', '2026-01-01T00:00:00Z' FROM fee_types",
    )
    .bind(f.ahmad)
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    say(&f.app, "w1", ANI, "SPP").await;
    let reply = last_reply(&f.app, ANI).await;
    assert!(reply.chars().count() <= 4096);
    let shown = reply.matches("\n- ").count();
    assert!(shown > 50);
    assert!(reply.ends_with(&format!(
        "\ndan {} tagihan lain\nBSI 7001234567 a.n. Pondok Uji",
        150 - shown
    )));
}

#[tokio::test]
async fn hafalan_reply() {
    let f = fixture().await;
    hafalan_settings::apply_preset(&f.app.state.pool, f.admin, Preset::Dua)
        .await
        .unwrap();
    let zone = app_settings::zone(&f.app.state.pool).await.unwrap();
    let ten_days_ago = clock::local_today(zone) - Duration::days(10);
    sqlx::query(
        "INSERT INTO setoran(santri_id, recorded_on, ustadz_user_id, type_id, start_surah, \
         start_ayah, end_surah, end_ayah, grade_id, created_at) VALUES (?, ?, ?, \
         (SELECT id FROM setoran_types WHERE adds = 1 LIMIT 1), 1, 1, 1, 7, \
         (SELECT id FROM setoran_grades WHERE counts = 1 LIMIT 1), '2026-01-01T00:00:00Z')",
    )
    .bind(f.ahmad)
    .bind(ten_days_ago.to_string())
    .bind(f.admin)
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    say(&f.app, "w1", ANI, "hafalan").await;
    let reply = last_reply(&f.app, ANI).await;
    assert!(
        reply.starts_with(
            "Ahmad: 1 setoran, 7 ayat disetor dalam 4 minggu terakhir. Total hafalan ± "
        ),
        "{reply}"
    );
    assert!(
        reply.contains("\nFatimah: 0 setoran, 0 ayat disetor"),
        "{reply}"
    );
    assert!(!reply.contains("ayat baru"));
    assert!(!reply.contains("Citra"));
}

#[tokio::test]
async fn berhenti() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "Berhenti").await;
    assert_eq!(last_reply(&f.app, ANI).await, STOPPED);
    assert_eq!(
        string(
            &f.app,
            "SELECT wa_status FROM guardians WHERE full_name = 'Ani'"
        )
        .await,
        "berhenti"
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM audit_log WHERE action = 'stop' AND entity = 'guardian' \
             AND user_id IS NULL",
        )
        .await,
        1
    );
    bills_for(&f, f.ahmad).await;
    let bill = number(&f.app, "SELECT MAX(id) FROM bills").await;
    let mut tx = f
        .app
        .state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap();
    let queued = openrustsimponpes::wa::notify::bills_created_in(&mut tx, &[bill])
        .await
        .unwrap();
    assert_eq!(queued, 0);
}

async fn inbox_row(app: &TestApp) -> (i64, i64, Option<i64>) {
    sqlx::query_as("SELECT id, needs_admin, proof_id FROM wa_inbox ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn photo_to_proof() {
    let f = fixture().await;
    f.app.wa.media(PHOTO.to_vec());
    let payload = messages(vec![image("w1", CICI)]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    let proof: (String, Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT source, santri_id, guardian_id FROM transfer_proofs")
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap();
    assert_eq!(proof, ("wa".to_owned(), Some(f.citra), Some(f.cici)));
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM transfer_proofs").await,
        1
    );
    let (_, needs_admin, proof_id) = inbox_row(&f.app).await;
    assert_eq!(needs_admin, 0);
    assert!(proof_id.is_some());
    assert_eq!(replies(&f.app, CICI).await, [PHOTO_OK]);

    // With two children nobody can tell whom it is for.
    let payload = messages(vec![image("w2", ANI)]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    let santri: Option<i64> =
        sqlx::query_scalar("SELECT santri_id FROM transfer_proofs WHERE guardian_id = ?")
            .bind(f.ani)
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap();
    assert_eq!(santri, None);
}

#[tokio::test]
async fn the_webhook_answers_and_then_fetches_the_photo() {
    let f = fixture().await;
    f.app.wa.media(PHOTO.to_vec());
    let res = post_signed(&f.app, &messages(vec![image("w1", CICI)])).await;
    assert_eq!(res.status, StatusCode::OK);
    for _ in 0..200 {
        if !replies(&f.app, CICI).await.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(replies(&f.app, CICI).await, [PHOTO_OK]);
}

#[tokio::test]
async fn a_photo_that_cannot_be_stored_goes_to_the_admin() {
    let f = fixture().await;
    // Nothing to download, then something that is not an image.
    let payload = messages(vec![image("w1", CICI)]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    let (_, needs_admin, proof_id) = inbox_row(&f.app).await;
    assert_eq!((needs_admin, proof_id), (1, None));
    f.app.wa.media(b"bukan gambar".to_vec());
    let payload = messages(vec![image("w2", CICI)]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    let (_, needs_admin, proof_id) = inbox_row(&f.app).await;
    assert_eq!((needs_admin, proof_id), (1, None));
    assert_eq!(replies(&f.app, CICI).await, [PHOTO_BAD, PHOTO_BAD]);
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM transfer_proofs").await,
        0
    );
}

#[tokio::test]
async fn a_photo_interrupted_before_the_download_stays_in_the_inbox() {
    let f = fixture().await;
    let payload = messages(vec![image("w1", CICI)]);
    let earlier = OffsetDateTime::now_utc() - Duration::minutes(6);
    let ingested = webhook::ingest(&f.app.state, &payload, earlier).await;
    assert!(ingested.failed.is_none());
    assert_eq!(ingested.images.len(), 1);
    drop(ingested);
    let (_, needs_admin, proof_id) = inbox_row(&f.app).await;
    assert_eq!((needs_admin, proof_id), (1, None));
    login_admin(&f.app).await;
    let page = f.app.get("/wa/masuk").await;
    assert!(page.body.contains("Foto belum tersimpan"), "{}", page.body);
    assert!(page.body.contains("Cici"));
}

#[tokio::test]
async fn other_goes_to_inbox() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "assalamualaikum ustadz <script>").await;
    assert_eq!(
        last_reply(&f.app, ANI).await,
        format!("Pesan Anda sudah diteruskan ke admin pondok.\n{COMMANDS}")
    );
    let voice = json!({ "from": ANI, "id": "w2", "type": "audio", "audio": { "id": "a" } });
    handle_at(&f.app, &messages(vec![voice]), OffsetDateTime::now_utc()).await;
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_inbox WHERE needs_admin = 1"
        )
        .await,
        2
    );

    login_admin(&f.app).await;
    for path in ["/wa/pengaturan", "/wa/antrean", "/wa/kirim"] {
        let page = f.app.get(path).await;
        assert!(page.body.contains("Kotak masuk (2)"), "{path}");
    }
    let page = f.app.get("/wa/masuk").await;
    assert!(
        page.body
            .contains("assalamualaikum ustadz &#60;script&#62;")
    );
    assert!(!page.body.contains("<script>"));
    assert!(page.body.contains("Ani"));
    assert!(
        page.body
            .contains("Minta wali menulis pesan teks atau mengirim foto.")
    );
    assert!(!page.body.contains("Wali sudah berhenti berlangganan"));

    let first = number(&f.app, "SELECT MIN(id) FROM wa_inbox").await;
    let path = format!("/wa/masuk/{first}/balas");
    let res = f.app.post_form(&path, &[("text", "   ")]).await;
    assert!(res.body.contains("Tulis balasan 1 sampai 1.000 karakter"));
    let long = "a".repeat(1001);
    let res = f.app.post_form(&path, &[("text", &long)]).await;
    assert!(res.body.contains("Tulis balasan 1 sampai 1.000 karakter"));
    let res = f.app.post_form(&path, &[("text", "Waalaikumsalam")]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(last_reply(&f.app, ANI).await, "Waalaikumsalam");
    // Sent twice by a double tap: only one answer.
    f.app.post_form(&path, &[("text", "Waalaikumsalam")]).await;
    assert_eq!(replies(&f.app, ANI).await.len(), 3);

    let second = number(&f.app, "SELECT MAX(id) FROM wa_inbox").await;
    let res = f
        .app
        .post_form(&format!("/wa/masuk/{second}/selesai"), &[])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let page = f.app.get("/wa/masuk").await;
    assert!(page.body.contains("Kotak masuk kosong."));
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM audit_log WHERE entity = 'wa_inbox'"
        )
        .await,
        2
    );
}

#[tokio::test]
async fn a_reply_after_24_hours_is_refused() {
    let f = fixture().await;
    let payload = messages(vec![text("w1", ANI, "halo")]);
    let old = OffsetDateTime::now_utc() - Duration::hours(25);
    handle_at(&f.app, &payload, old).await;
    login_admin(&f.app).await;
    let id = number(&f.app, "SELECT id FROM wa_inbox").await;
    let res = f
        .app
        .post_form(&format!("/wa/masuk/{id}/balas"), &[("text", "Halo juga")])
        .await;
    assert!(res.body.contains(
        "Jendela 24 jam sudah lewat. Kirim pesan lewat template atau hubungi wali langsung."
    ));
    // What was typed is not lost.
    assert!(res.body.contains("Halo juga"));
    assert_eq!(replies(&f.app, ANI).await.len(), 1);
    assert_eq!(
        string(&f.app, "SELECT received_at FROM wa_inbox").await,
        db::timestamp(old).unwrap()
    );
}

#[tokio::test]
async fn the_inbox_is_for_admins() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "halo").await;
    f.app.login_as_bendahara().await;
    assert_eq!(f.app.get("/wa/masuk").await.status, StatusCode::FORBIDDEN);
    for path in ["/wa/masuk/1/balas", "/wa/masuk/1/selesai"] {
        let res = f.app.post_form(path, &[("text", "x")]).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    let page = f.app.get("/wa/kirim").await;
    assert!(!page.body.contains("Kotak masuk"));
}

#[tokio::test]
async fn failed_status_marks_outbox() {
    let f = fixture().await;
    for (id, status) in [("x1", "terkirim"), ("x2", "menunggu"), ("x3", "manual")] {
        sqlx::query(
            "INSERT INTO wa_outbox(kind, priority, to_number, body, status, next_attempt_at, \
             queued_at, created_at, wa_message_id) VALUES ('balasan', 1, ?, 'isi', ?, \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?)",
        )
        .bind(ANI)
        .bind(status)
        .bind(id)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    }
    let failed = |id: &str, status: &str| json!({ "id": id, "status": status, "errors": [{ "title": "Message undeliverable" }] });
    let payload = wrap(json!({ "statuses": [
        failed("x1", "delivered"),
        { "status": "failed" },
        failed("tidak-ada", "failed"),
        failed("x1", "failed"),
        { "id": "x2", "status": "failed" },
        failed("x3", "failed"),
    ] }));
    let res = post_signed(&f.app, &payload).await;
    assert_eq!(res.status, StatusCode::OK);
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT status, last_error FROM wa_outbox ORDER BY id")
            .fetch_all(&f.app.state.pool)
            .await
            .unwrap();
    assert_eq!(
        rows[0],
        ("gagal".to_owned(), Some("Message undeliverable".to_owned()))
    );
    assert_eq!(rows[1], ("menunggu".to_owned(), None));
    assert_eq!(rows[2], ("manual".to_owned(), None));
}

#[tokio::test]
async fn only_the_webhook_takes_requests_from_elsewhere() {
    let f = fixture().await;
    login_admin(&f.app).await;
    for path in ["/wa/kirim/1/sudah", "/wa/masuk/1/balas"] {
        let request = Request::post(path)
            .header(header::HOST, "pondok.test")
            .header(header::ORIGIN, "https://jahat.example")
            .body(Body::empty())
            .unwrap();
        assert_eq!(f.app.send(request).await.status, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn a_failed_message_tried_again_is_a_new_send() {
    let f = fixture().await;
    let mut form = settings::current(&f.app.state.pool).await.unwrap();
    form.daily_limit = "1".to_owned();
    form.meta_tagihan = "tagihan_pondok".to_owned();
    settings::save(&f.app.state.pool, f.admin, form)
        .await
        .unwrap();
    let ani = bill_message(&f, f.ani, ANI).await;
    let now = OffsetDateTime::now_utc();
    let tick = async |at| {
        worker::tick(&f.app.state.pool, f.app.state.wa.as_ref(), at)
            .await
            .unwrap()
    };
    assert_eq!(tick(now - Duration::hours(2)).await.sent, 1);
    let report = wrap(json!({ "statuses": [{ "id": "wamid.fake-1", "status": "failed" }] }));
    handle_at(&f.app, &report, now).await;
    assert!(
        outbox::retry(&f.app.state.pool, f.admin, ani)
            .await
            .unwrap()
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_outbox WHERE sent_at IS NULL AND wa_message_id IS NULL",
        )
        .await,
        1
    );
    // Meta reports the old failure once more.
    handle_at(&f.app, &report, now).await;
    assert_eq!(
        string(&f.app, "SELECT status FROM wa_outbox").await,
        "menunggu"
    );
    let at = OffsetDateTime::now_utc();
    assert_eq!(tick(at).await.sent, 1);
    assert_eq!(
        string(&f.app, "SELECT sent_at FROM wa_outbox").await,
        db::timestamp(at).unwrap()
    );
    bill_message(&f, f.cici, CICI).await;
    // Queued after `at`, maybe in the next second.
    let later = OffsetDateTime::now_utc();
    assert_eq!(tick(later).await.held_by_limit, 1);
}

async fn bill_message(f: &Fixture, guardian_id: i64, to: &str) -> i64 {
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    let santri_id =
        sqlx::query_scalar("SELECT santri_id FROM santri_guardians WHERE guardian_id = ?")
            .bind(guardian_id)
            .fetch_optional(&mut *conn)
            .await
            .unwrap();
    let new = NewMessage {
        santri_id,
        kind: MsgKind::Tagihan,
        guardian_id: Some(guardian_id),
        to_number: to.to_owned(),
        body: "tagihan".to_owned(),
        params: Some(vec!["a".to_owned()]),
        ..NewMessage::default()
    };
    outbox::enqueue_in(&mut conn, new).await.unwrap().unwrap()
}

#[tokio::test]
async fn a_stranger_gets_ten_replies_a_day() {
    let f = fixture().await;
    for i in 0..10 {
        say(&f.app, &format!("w{i}"), STRANGER, "halo").await;
    }
    say(&f.app, "w10", STRANGER, "halo").await;
    say(&f.app, "w11", STRANGER, "DAFTAR 001").await;
    assert_eq!(replies(&f.app, STRANGER).await.len(), 10);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 12);
    assert_eq!(
        number(&f.app, "SELECT COUNT(*) FROM wa_registrations").await,
        0
    );
    // The next day it is answered again.
    let payload = messages(vec![text("w12", STRANGER, "DAFTAR 001")]);
    let tomorrow = OffsetDateTime::now_utc() + Duration::hours(25);
    handle_at(&f.app, &payload, tomorrow).await;
    assert_eq!(replies(&f.app, STRANGER).await.len(), 11);
    // A registered wali has no such limit.
    for i in 0..12 {
        say(&f.app, &format!("a{i}"), ANI, "SPP").await;
    }
    assert_eq!(replies(&f.app, ANI).await.len(), 12);
}

#[tokio::test]
async fn the_time_of_a_message_is_metas() {
    let f = fixture().await;
    let now = OffsetDateTime::now_utc();
    let sent = now - Duration::hours(30);
    let cases = [
        (Some(sent.unix_timestamp().to_string()), sent),
        (Some((now.unix_timestamp() + 3600).to_string()), now),
        (Some("kemarin".to_owned()), now),
        (Some("-5".to_owned()), now),
        (Some("99999999999999999".to_owned()), now),
        (None, now),
    ];
    for (index, (timestamp, expected)) in cases.into_iter().enumerate() {
        let mut message = text(&format!("w{index}"), ANI, "halo");
        if let Some(timestamp) = timestamp {
            message["timestamp"] = timestamp.into();
        }
        handle_at(&f.app, &messages(vec![message]), now).await;
        let received: String =
            sqlx::query_scalar("SELECT received_at FROM wa_inbox ORDER BY id DESC LIMIT 1")
                .fetch_one(&f.app.state.pool)
                .await
                .unwrap();
        assert_eq!(received, db::timestamp(expected).unwrap(), "{index}");
    }
}

#[tokio::test]
async fn reactions_and_system_messages_are_ignored() {
    let f = fixture().await;
    let payload = messages(vec![
        json!({ "from": ANI, "id": "w1", "type": "reaction", "reaction": { "emoji": "x" } }),
        json!({ "from": ANI, "id": "w2", "type": "system", "system": { "body": "x" } }),
        json!({ "from": STRANGER, "id": "w3", "type": "reaction" }),
    ]);
    handle_at(&f.app, &payload, OffsetDateTime::now_utc()).await;
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 0);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_outbox").await, 0);
}

#[tokio::test]
async fn berhenti_closes_the_waiting_requests_of_the_number() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "DAFTAR 003").await;
    say(&f.app, "w2", STRANGER, "DAFTAR 003").await;
    say(&f.app, "w3", ANI, "BERHENTI").await;
    let rows: Vec<(String, String, Option<i64>, bool)> = sqlx::query_as(
        "SELECT from_number, status, decided_by, decided_at IS NOT NULL \
         FROM wa_registrations ORDER BY id",
    )
    .fetch_all(&f.app.state.pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            (ANI.to_owned(), "ditolak".to_owned(), None, true),
            (STRANGER.to_owned(), "menunggu".to_owned(), None, false),
        ]
    );
}

#[tokio::test]
async fn hafalan_lists_only_active_santri() {
    let f = fixture().await;
    let leave = async |id: i64| {
        sqlx::query("UPDATE santri SET status = 'keluar' WHERE id = ?")
            .bind(id)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
    };
    leave(f.fatimah).await;
    say(&f.app, "w1", ANI, "HAFALAN").await;
    let reply = last_reply(&f.app, ANI).await;
    assert!(reply.starts_with("Ahmad:"), "{reply}");
    assert!(!reply.contains("Fatimah"), "{reply}");
    leave(f.ahmad).await;
    say(&f.app, "w2", ANI, "HAFALAN").await;
    assert_eq!(last_reply(&f.app, ANI).await, NO_ACTIVE_CHILD);
}

#[tokio::test]
async fn daftar_in_a_sentence_from_a_registered_wali_is_free_text() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "daftar ulang kapan ya ustadz?").await;
    assert!(
        last_reply(&f.app, ANI)
            .await
            .starts_with("Pesan Anda sudah diteruskan")
    );
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_inbox WHERE needs_admin = 1"
        )
        .await,
        1
    );
    // One word is a NIS; so is anything from a stranger.
    say(&f.app, "w2", ANI, "DAFTAR 999").await;
    assert!(
        last_reply(&f.app, ANI)
            .await
            .starts_with("NIS 999 tidak ditemukan")
    );
    say(&f.app, "w3", STRANGER, "daftar ulang kapan").await;
    assert!(
        last_reply(&f.app, STRANGER)
            .await
            .starts_with("NIS ulang kapan tidak")
    );
}

#[tokio::test]
async fn a_dropped_connection_does_not_lose_the_photo() {
    let f = fixture().await;
    f.app.wa.media(PHOTO.to_vec());
    let mut list = vec![image("w0", CICI)];
    list.extend((1..100).map(|i| text(&format!("w{i}"), ANI, "halo")));
    let payload = messages(list);
    {
        let mut sending = std::pin::pin!(post_signed(&f.app, &payload));
        loop {
            tokio::select! {
                biased;
                _ = &mut sending => panic!("answered before the connection was dropped"),
                _ = tokio::time::sleep(std::time::Duration::from_millis(1)) => {}
            }
            if number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await > 0 {
                break;
            }
        }
    }
    for _ in 0..500 {
        if !replies(&f.app, CICI).await.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(replies(&f.app, CICI).await, [PHOTO_OK]);
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 100);
}

#[tokio::test]
async fn messages_for_another_phone_number_are_ignored() {
    let f = fixture().await;
    let with = |id: &str, metadata: Value| {
        wrap(json!({ "metadata": metadata, "messages": [text(id, ANI, "halo")] }))
    };
    let now = OffsetDateTime::now_utc();
    handle_at(
        &f.app,
        &with("w1", json!({ "phone_number_id": "999" })),
        now,
    )
    .await;
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 0);
    handle_at(
        &f.app,
        &with("w2", json!({ "phone_number_id": "1234567890" })),
        now,
    )
    .await;
    handle_at(&f.app, &with("w3", json!({})), now).await;
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 2);
}

#[tokio::test]
async fn the_inbox_tells_who_stopped_and_which_photo_is_coming() {
    let f = fixture().await;
    say(&f.app, "w1", ANI, "halo").await;
    say(&f.app, "w2", ANI, "BERHENTI").await;
    let payload = messages(vec![image("w3", CICI)]);
    let ingested = webhook::ingest(&f.app.state, &payload, OffsetDateTime::now_utc()).await;
    assert_eq!(ingested.images.len(), 1);
    login_admin(&f.app).await;
    let page = f.app.get("/wa/masuk").await;
    assert!(page.body.contains("Wali sudah berhenti berlangganan"));
    assert!(page.body.contains("Foto sedang diunduh."));
    assert!(!page.body.contains("Foto belum tersimpan"));
    assert!(page.body.contains("Kirim balasan"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_payload_at_the_same_moment_counts_once() {
    let f = fixture().await;
    let payload = messages(vec![text("w1", ANI, "SPP")]);
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (state, payload) = (f.app.state.clone(), payload.clone());
            tokio::spawn(async move {
                webhook::handle_payload(&state, &payload, OffsetDateTime::now_utc()).await
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(number(&f.app, "SELECT COUNT(*) FROM wa_inbox").await, 1);
    assert_eq!(replies(&f.app, ANI).await.len(), 1);
}

#[tokio::test]
async fn an_empty_status_id_names_no_message() {
    let f = fixture().await;
    sqlx::query(
        "INSERT INTO wa_outbox(kind, priority, to_number, body, status, next_attempt_at, \
         queued_at, created_at, wa_message_id) VALUES ('balasan', 1, '62', 'isi', 'terkirim', \
         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '')",
    )
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    let report = wrap(json!({ "statuses": [{ "id": "", "status": "failed" }] }));
    handle_at(&f.app, &report, OffsetDateTime::now_utc()).await;
    assert_eq!(
        string(&f.app, "SELECT status FROM wa_outbox").await,
        "terkirim"
    );
}

#[tokio::test]
async fn spp_shows_what_is_left_of_a_partly_paid_bill() {
    let f = fixture().await;
    bills_for(&f, f.ahmad).await;
    sqlx::query("UPDATE bills SET paid_amount = 100000, status = 'sebagian'")
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    say(&f.app, "w1", ANI, "SPP").await;
    let reply = last_reply(&f.app, ANI).await;
    assert!(reply.contains("transfer Rp 200.007 (kode 007)"), "{reply}");
}

#[tokio::test]
async fn replies_to_a_connected_wali_do_not_count_against_the_cap() {
    let f = fixture().await;
    for i in 0..11 {
        say(&f.app, &format!("s{i}"), ANI, "SPP").await;
    }
    say(&f.app, "b", ANI, "BERHENTI").await;
    say(&f.app, "d", ANI, "DAFTAR 001").await;
    assert_eq!(
        last_reply(&f.app, ANI).await,
        "Permintaan pendaftaran untuk NIS 001 sudah kami terima. Admin pondok akan memeriksanya."
    );
    // Now not connected: ten replies, of which one is made.
    for i in 0..12 {
        say(&f.app, &format!("h{i}"), ANI, "halo").await;
    }
    assert_eq!(replies(&f.app, ANI).await.len(), 11 + 1 + 10);
}

#[tokio::test]
async fn berhenti_from_a_number_that_only_waits_closes_its_requests() {
    let f = fixture().await;
    say(&f.app, "b0", STRANGER, "BERHENTI").await;
    assert_eq!(last_reply(&f.app, STRANGER).await, UNREGISTERED);
    say(&f.app, "w1", STRANGER, "DAFTAR 001").await;
    say(&f.app, "w2", STRANGER, "DAFTAR 003").await;
    say(&f.app, "b1", STRANGER, "berhenti").await;
    assert_eq!(last_reply(&f.app, STRANGER).await, STOPPED);
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_registrations WHERE status = 'ditolak' \
             AND decided_by IS NULL AND decided_at IS NOT NULL"
        )
        .await,
        2
    );
    say(&f.app, "b2", STRANGER, "BERHENTI").await;
    assert_eq!(last_reply(&f.app, STRANGER).await, UNREGISTERED);
}

#[tokio::test]
async fn berhenti_past_the_cap_still_closes_the_requests() {
    let f = fixture().await;
    say(&f.app, "w0", STRANGER, "DAFTAR 001").await;
    for i in 0..9 {
        say(&f.app, &format!("h{i}"), STRANGER, "halo").await;
    }
    say(&f.app, "b", STRANGER, "BERHENTI").await;
    assert_eq!(replies(&f.app, STRANGER).await.len(), 10);
    assert_eq!(
        number(
            &f.app,
            "SELECT COUNT(*) FROM wa_registrations WHERE status = 'menunggu'"
        )
        .await,
        0
    );
}

/// Replies made while the PC clock was ahead do not silence a number until that
/// time comes.
#[tokio::test]
async fn replies_dated_in_the_future_do_not_fill_the_cap() {
    let f = fixture().await;
    for i in 0..10 {
        say(&f.app, &format!("w{i}"), STRANGER, "halo").await;
    }
    let ahead = OffsetDateTime::now_utc() + Duration::days(3);
    sqlx::query("UPDATE wa_outbox SET created_at = ?")
        .bind(db::timestamp(ahead).unwrap())
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    say(&f.app, "w10", STRANGER, "DAFTAR 001").await;
    assert_eq!(replies(&f.app, STRANGER).await.len(), 11);
    let requests = "SELECT COUNT(*) FROM wa_registrations";
    assert_eq!(number(&f.app, requests).await, 1);
}

/// The replies are dated after the moment the payload came in.
#[tokio::test]
async fn the_cap_holds_within_one_payload() {
    let f = fixture().await;
    let many = (0..12).map(|i| text(&format!("w{i}"), STRANGER, "halo"));
    let arrived = OffsetDateTime::now_utc() - Duration::seconds(5);
    handle_at(&f.app, &messages(many.collect()), arrived).await;
    assert_eq!(replies(&f.app, STRANGER).await.len(), 10);
}

/// A bill message that Meta reports as failed after the account was corrected
/// is offered again, so it must name the new one.
#[tokio::test]
async fn a_late_failure_gets_the_account_of_now() {
    let f = fixture().await;
    bank_account(&f).await;
    bills_for(&f, f.citra).await;
    notify::bills_reminder(&f.app.state.pool, f.admin, f.citra)
        .await
        .unwrap();
    sqlx::query("UPDATE wa_outbox SET status = 'terkirim', wa_message_id = 'x1'")
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    let account = AccountInput::new("BNI", "99887766", "Pondok Baru").unwrap();
    app_settings::save_account(&f.app.state.pool, f.admin, Some(1), &account)
        .await
        .unwrap();
    let body = "SELECT body FROM wa_outbox";
    assert!(!string(&f.app, body).await.contains("99887766"));
    let report = wrap(json!({ "statuses": [{ "id": "x1", "status": "failed" }] }));
    handle_at(&f.app, &report, OffsetDateTime::now_utc()).await;
    let body = string(&f.app, body).await;
    assert!(body.contains("BNI 99887766 a.n. Pondok Baru"), "{body}");
    let param = "SELECT json_extract(params, '$[3]') FROM wa_outbox";
    assert_eq!(string(&f.app, param).await, "BNI 99887766 a.n. Pondok Baru");
}
