//! The simulator of the demo: what a guardian writes on its page goes the way of
//! a real WhatsApp message, and what the pondok sends shows up there.

mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::db;
use openrustsimponpes::demo::{PASSWORD, reset, seed, sim};
use openrustsimponpes::finance::settings::{self as app_settings};
use openrustsimponpes::finance::{clock, money};
use openrustsimponpes::wa::worker;
use time::{Duration, OffsetDateTime};

const PHOTO: &[u8] = include_bytes!("fixtures/bukti.jpg");
const NOT_A_SAMPLE: &str = "Pakai nomor contoh yang diawali 0800. Jangan isi nomor WA sungguhan.";
const MANUAL: &str =
    "Mode WhatsApp sekarang Manual. Di mode ini pesan dari wali tidak masuk ke program.";
const RECEIVED: &str = "Bukti diterima, menunggu verifikasi bendahara.";

const ONE: &seed::Guardian = &seed::GUARDIANS[0];
const TWO: &seed::Guardian = &seed::GUARDIANS[1];
const ARREARS: &seed::Guardian = &seed::GUARDIANS[2];
const UNKNOWN: &seed::Guardian = &seed::GUARDIANS[3];
const STOPPED: &seed::Guardian = &seed::GUARDIANS[4];
const OF_12345: &seed::Guardian = &seed::GUARDIANS[5];

async fn login(app: &TestApp, username: &str) {
    let res = app.login(username, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
}

fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains(text), "{text:?} is not in {}", res.body);
}

fn assert_hides(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(!res.body.contains(text), "{text:?} is in {}", res.body);
}

async fn number(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn received(app: &TestApp) -> i64 {
    number(app, "SELECT COUNT(*) FROM wa_inbox").await
}

async fn set(app: &TestApp, key: &str, value: &str) {
    let conn = &mut *app.state.pool.acquire().await.unwrap();
    app_settings::set_in(conn, key, value).await.unwrap();
}

/// Sends a text as the simulator does, and lets the worker answer.
async fn say(app: &TestApp, from: &str, text: &str) {
    let res = app
        .post_form("/simulator/teks", &[("nomor", from), ("teks", text)])
        .await;
    assert_sent(&res, from);
    tick(app).await;
}

fn assert_sent(res: &TestResponse, from: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let to = format!("/simulator?nomor={from}#hp");
    assert_eq!(res.headers[header::LOCATION], to.as_str());
}

async fn tick(app: &TestApp) {
    let now = OffsetDateTime::now_utc();
    worker::tick(&app.state.pool, app.state.wa.as_ref(), now)
        .await
        .unwrap();
}

async fn conversation(app: &TestApp, of: &str) -> TestResponse {
    app.get(&format!("/simulator/percakapan?nomor={of}")).await
}

/// The latest message in the conversation, without its time.
async fn latest(app: &TestApp, of: &str) -> String {
    let page = conversation(app, of).await.body;
    let (_, text) = page.rsplit_once("<div class=\"text\">").expect("a message");
    text.split("</div>").next().unwrap().to_owned()
}

async fn santri_id(app: &TestApp, nis: &str) -> i64 {
    number(app, &format!("SELECT id FROM santri WHERE nis = '{nis}'")).await
}

/// The bills the treasurer makes for one santri.
async fn new_bill(app: &TestApp, nis: &str) -> i64 {
    let fee = number(app, "SELECT id FROM fee_types WHERE name = 'SPP'").await;
    let zone = app_settings::zone(&app.state.pool).await.unwrap();
    // Not billed yet: the month after the next one.
    let period = clock::period_of(clock::local_today(zone) + Duration::days(62));
    let fields = [
        ("fee_type_id", fee.to_string()),
        ("target", "santri".to_owned()),
        ("santri", nis.to_owned()),
        ("period", period),
    ];
    let before = number(app, "SELECT MAX(id) FROM bills").await;
    let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let res = app.post_form("/keuangan/tagihan/baru", &fields).await;
    let bill = number(app, "SELECT MAX(id) FROM bills").await;
    assert_eq!(bill, before + 1, "{}", res.body);
    bill
}

#[tokio::test]
async fn register_approve_and_ask() {
    let app = TestApp::new_demo().await;
    let from = OF_12345.wa_number;
    assert_shows(&conversation(&app, from).await, "Nomor ini belum terdaftar");
    say(&app, from, "DAFTAR 12345").await;
    let page = conversation(&app, from).await;
    assert_shows(&page, "DAFTAR 12345");
    assert_shows(&page, "Permintaan pendaftaran untuk NIS 12345");
    assert_shows(&page, "href=\"/wa/pendaftaran\"");
    assert_shows(&page, " sebagai admin untuk menyetujui.");

    login(&app, "admin").await;
    assert_shows(&app.get("/wa/pendaftaran").await, from);
    let request = number(&app, "SELECT MAX(id) FROM wa_registrations").await;
    let guardian = format!("SELECT id FROM guardians WHERE wa_number = '{from}'");
    let guardian = number(&app, &guardian).await.to_string();
    let path = format!("/wa/pendaftaran/{request}/setujui");
    let form = [("guardian_id", guardian.as_str()), ("nomor_tampil", from)];
    let res = app.post_form(&path, &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    tick(&app).await;
    let page = conversation(&app, from).await;
    assert_shows(&page, "Pendaftaran disetujui.");
    assert_hides(&page, "/wa/pendaftaran");

    login(&app, "bendahara").await;
    let bill = new_bill(&app, "12345").await;
    say(&app, from, "SPP").await;
    let (left, code): (i64, i64) =
        sqlx::query_as("SELECT amount - paid_amount, unique_code FROM bills WHERE id = ?")
            .bind(bill)
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    let answer = latest(&app, from).await;
    let asked = format!(
        "transfer {} (kode {code:03})",
        money::format_rupiah(left + code)
    );
    assert!(answer.contains(&asked), "{asked}: {answer}");
    assert!(answer.contains("7001234567 a.n. "), "{answer}");

    say(&app, from, "HAFALAN").await;
    let answer = latest(&app, from).await;
    assert!(answer.contains("dalam 4 minggu terakhir"), "{answer}");
}

/// Sends the example photo of a guardian; returns the id of the proof.
async fn send_example(app: &TestApp, from: &str) -> i64 {
    let fields = [("nomor", from), ("contoh", "1")];
    let res = app.post_multipart("/simulator/foto", &fields, None).await;
    assert_sent(&res, from);
    tick(app).await;
    number(app, "SELECT MAX(id) FROM transfer_proofs").await
}

#[tokio::test]
async fn a_photo_becomes_a_proof() {
    let app = TestApp::new_demo().await;
    login(&app, "bendahara").await;
    let from = ARREARS.wa_number;
    let santri = santri_id(&app, ARREARS.nis).await;

    // The example, which asks for the first open bill to the last rupiah.
    let proof = send_example(&app, from).await;
    let page = conversation(&app, from).await;
    assert_shows(&page, "Foto bukti dikirim");
    assert_shows(&page, "href=\"/keuangan/transfer\"");
    assert_eq!(latest(&app, from).await, RECEIVED);
    // The page has no login, so it must not lead to the photo.
    assert_hides(&page, "/bukti/");
    let path = format!("/keuangan/transfer/{proof}");
    let queue = app.get("/keuangan/transfer").await;
    assert_shows(&queue, &format!("href=\"{path}\""));
    let photo = photo(&app, proof).await;
    assert!(photo.starts_with(b"\x89PNG") && photo.len() <= 30_000);

    let (bill, left, code): (i64, i64, i64) = sqlx::query_as(
        "SELECT id, amount - paid_amount, unique_code FROM bills WHERE santri_id = ? \
         AND status IN ('belum', 'sebagian') ORDER BY period, id LIMIT 1",
    )
    .bind(santri)
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    let alloc = format!("alloc_{bill}");
    let fields = [
        ("nominal", (left + code).to_string()),
        ("santri_id", santri.to_string()),
        (alloc.as_str(), left.to_string()),
        ("leftover", "pembulatan".to_owned()),
    ];
    let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let res = app.post_form(&format!("{path}/terima"), &fields).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    tick(&app).await;
    let answer = latest(&app, from).await;
    assert!(answer.contains("sudah kami terima"), "{answer}");

    // One of their own, which is refused.
    let file = Some(("foto", "IMG 1.jpg", PHOTO));
    let fields = [("nomor", from)];
    let res = app.post_multipart("/simulator/foto", &fields, file).await;
    assert_sent(&res, from);
    let proof = number(&app, "SELECT MAX(id) FROM transfer_proofs").await;
    let path = format!("/keuangan/transfer/{proof}/tolak");
    let res = app.post_form(&path, &[("reason", "Foto buram")]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    tick(&app).await;
    let answer = latest(&app, from).await;
    assert!(
        answer.contains("belum bisa kami terima: Foto buram"),
        "{answer}"
    );
}

/// The photo of a proof, as the treasurer sees it.
async fn photo(app: &TestApp, proof: i64) -> Vec<u8> {
    let path = format!("/bukti/{proof}/foto");
    let request = Request::get(path).body(Body::empty()).unwrap();
    let res = app.respond(request).await;
    assert_eq!(res.status(), StatusCode::OK);
    to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

/// Names the first santri of [`TWO`] behind the second, so that the order of the
/// names is not that of the ids. Returns both ids, by name, with their NIS.
async fn turn_children(app: &TestApp) -> Vec<(i64, String)> {
    let children = "SELECT s.id, s.nis FROM santri s JOIN santri_guardians l ON l.santri_id = s.id \
                    JOIN guardians g ON g.id = l.guardian_id WHERE g.wa_number = ? ORDER BY s.id DESC";
    let children: Vec<(i64, String)> = sqlx::query_as(children)
        .bind(TWO.wa_number)
        .fetch_all(&app.state.pool)
        .await
        .unwrap();
    for ((id, _), name) in children.iter().zip(["ahmad", "Zaid"]) {
        sqlx::query("UPDATE santri SET full_name = ? WHERE id = ?")
            .bind(name)
            .bind(id)
            .execute(&app.state.pool)
            .await
            .unwrap();
    }
    assert_eq!(children.len(), 2);
    children
}

#[tokio::test]
async fn the_example_photo_is_for_the_first_bill_of_the_answer() {
    let app = TestApp::new_demo().await;
    login(&app, "bendahara").await;
    let children = turn_children(&app).await;
    for (_, nis) in &children {
        new_bill(&app, nis).await;
    }
    let set_bills = async |status: &str| {
        sqlx::query("UPDATE bills SET status = ? WHERE santri_id = ? AND paid_amount = 0")
            .bind(status)
            .bind(children[1].0)
            .execute(&app.state.pool)
            .await
            .unwrap();
    };
    let minute = || OffsetDateTime::now_utc().unix_timestamp() / 60;
    loop {
        let started = minute();
        let both = send_example(&app, TWO.wa_number).await;
        // Only the santri whose name comes first still has bills.
        set_bills("batal").await;
        let first = send_example(&app, TWO.wa_number).await;
        set_bills("belum").await;
        // The time is on the photos too, so both must be of the same minute.
        if minute() == started {
            assert!(photo(&app, both).await == photo(&app, first).await);
            break;
        }
    }
}

#[tokio::test]
async fn the_register_button_names_a_santri_of_the_guardian() {
    let app = TestApp::new_demo().await;
    let children = turn_children(&app).await;
    let register = async |of: &str, nis: &str| {
        let page = app.get(&format!("/simulator?nomor={of}")).await;
        assert_shows(
            &page,
            &format!("value=\"DAFTAR {nis}\">DAFTAR {nis}</button>"),
        );
        assert_eq!(page.body.matches("value=\"DAFTAR ").count(), 1);
    };
    for guardian in [ONE, ARREARS, UNKNOWN, STOPPED, OF_12345] {
        register(guardian.wa_number, guardian.nis).await;
    }
    // Of two children the one whose name comes first, as in the answers.
    register(TWO.wa_number, &children[0].1).await;
    register("6280099998888", "12345").await;
    // The hint asks for the same one.
    say(&app, TWO.wa_number, "BERHENTI").await;
    let page = conversation(&app, TWO.wa_number).await;
    assert_shows(&page, &format!("Kirim DAFTAR {} untuk", children[0].1));
}

#[tokio::test]
async fn only_the_example_guardians_are_named() {
    let app = TestApp::new_demo().await;
    let pool = &app.state.pool;
    let name = async |of: &str| -> String {
        sqlx::query_scalar("SELECT full_name FROM guardians WHERE wa_number = ?")
            .bind(of)
            .fetch_one(pool)
            .await
            .unwrap()
    };
    let list = app.get("/simulator").await;
    for guardian in &seed::GUARDIANS {
        assert_shows(&list, &name(guardian.wa_number).await);
    }
    let one = name(ONE.wa_number).await;
    let phone = |of: &str| format!("/simulator?nomor={of}");
    let page = app.get(&phone(ONE.wa_number)).await;
    assert_shows(&page, &format!("HP {one}"));
    assert_shows(&page, ONE.wa_number);

    // Everybody may open the page, so nobody else is named.
    let sql = "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
               VALUES ('Nama Sungguhan', '6280099998888', 'belum', '2027-01-01T00:00:00Z')";
    sqlx::query(sql).execute(pool).await.unwrap();
    let page = app.get(&phone("6280099998888")).await;
    assert_hides(&page, "Nama Sungguhan");
    assert_shows(&page, "HP wali 6280099998888");

    // An example guardian may be renamed, get another number or be deleted.
    for (sql, of) in [
        (
            "UPDATE guardians SET full_name = 'Wali <Baru>' WHERE wa_number = ?",
            ONE,
        ),
        (
            "UPDATE guardians SET wa_number = '6280077776666' WHERE wa_number = ?",
            ARREARS,
        ),
        ("DELETE FROM guardians WHERE wa_number = ?", UNKNOWN),
    ] {
        let mut conn = pool.acquire().await.unwrap();
        if of.wa_number == UNKNOWN.wa_number {
            sqlx::query(
                "DELETE FROM santri_guardians WHERE guardian_id = \
                 (SELECT id FROM guardians WHERE wa_number = ?)",
            )
            .bind(of.wa_number)
            .execute(&mut *conn)
            .await
            .unwrap();
        }
        sqlx::query(sql)
            .bind(of.wa_number)
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    assert_shows(
        &app.get(&phone(ONE.wa_number)).await,
        "HP Wali &#60;Baru&#62;",
    );
    for of in [ARREARS, UNKNOWN] {
        let page = app.get(&phone(of.wa_number)).await;
        assert_shows(&page, &format!("HP wali {}", of.wa_number));
        assert_shows(&page, &format!("value=\"DAFTAR {}\"", of.nis));
        assert_shows(&app.get("/simulator").await, &phone(of.wa_number));
    }
}

#[tokio::test]
async fn a_number_that_is_no_example_has_no_simulator() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    set(&app, "wa_mode", "manual").await;
    let id = number(
        &app,
        "SELECT id FROM guardians WHERE wa_number = '6280039506172'",
    )
    .await;
    assert_eq!(ONE.wa_number, "6280039506172");
    sqlx::query("UPDATE guardians SET wa_number = '6281234567890' WHERE id = ?")
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
    new_bill(&app, ONE.nis).await;
    let page = app.get("/wa/kirim").await;
    assert_shows(&page, "6281234567890");
    assert_hides(&page, "/simulator?nomor=");
    assert_hides(&page, "wa.me");
    assert_shows(
        &page,
        "Tidak bisa dibuka di simulator, karena nomornya bukan nomor contoh (0800).",
    );
    assert_shows(&page, "Sudah dikirim</button>");
}

#[tokio::test]
async fn only_photos_are_sent() {
    let app = TestApp::new_demo().await;
    let from = ONE.wa_number;
    let before = received(&app).await;
    let fields = [("nomor", from)];
    let large = [PHOTO, &vec![0; 5 * 1024 * 1024]].concat();
    let huge = vec![0; 7 * 1024 * 1024];
    for (file, message) in [
        (None, "Pilih foto dulu."),
        (Some(("foto", "", &b""[..])), "Pilih foto dulu."),
        (
            Some(("foto", "a.pdf", &b"%PDF-1.7"[..])),
            "File harus berupa foto (JPG, PNG, atau WebP)",
        ),
        (
            Some(("foto", "a.jpg", &large[..])),
            "Foto terlalu besar (maksimal 5 MB)",
        ),
        (
            Some(("foto", "a.jpg", &huge[..])),
            "Foto terlalu besar (maksimal 5 MB)",
        ),
    ] {
        let res = app.post_multipart("/simulator/foto", &fields, file).await;
        assert_shows(&res, message);
        // The phone is still there, if its number was read.
        assert!(res.body.contains("id=\"hp\"") || file.is_some_and(|f| f.2 == huge));
    }
    assert_eq!(received(&app).await, before);
}

#[tokio::test]
async fn stop_is_respected() {
    let app = TestApp::new_demo().await;
    login(&app, "bendahara").await;
    let from = TWO.wa_number;
    say(&app, from, "BERHENTI").await;
    let answer = latest(&app, from).await;
    assert!(
        answer.contains("tidak akan lagi menerima pesan"),
        "{answer}"
    );
    assert_shows(&conversation(&app, from).await, "sudah berhenti");

    let bill = new_bill(&app, TWO.nis).await;
    tick(&app).await;
    assert_eq!(latest(&app, from).await, answer);
    // The same bill reaches one who did not stop.
    let other = new_bill(&app, ONE.nis).await;
    assert_ne!(bill, other);
    tick(&app).await;
    let answer = latest(&app, ONE.wa_number).await;
    assert!(answer.contains("Tagihan pondok untuk"), "{answer}");
}

#[tokio::test]
async fn a_free_message_reaches_the_inbox_and_is_answered() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    let from = ONE.wa_number;
    say(&app, from, "Kapan libur?\r\nTerima kasih").await;
    let page = conversation(&app, from).await;
    assert_shows(&page, "Kapan libur?\nTerima kasih</div>");
    assert_shows(&page, "Pesan Anda sudah diteruskan ke admin pondok.");
    assert_shows(&page, "href=\"/wa/masuk\"");
    assert_shows(&app.get("/wa/masuk").await, "Kapan libur?");

    let id = number(&app, "SELECT MAX(id) FROM wa_inbox").await;
    let path = format!("/wa/masuk/{id}/balas");
    let res = app.post_form(&path, &[("text", "Libur Sabtu.")]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    // It is on its way until the worker takes it.
    assert_shows(&conversation(&app, from).await, "sedang dikirim");
    tick(&app).await;
    assert_eq!(latest(&app, from).await, "Libur Sabtu.");
    let page = conversation(&app, from).await;
    assert_hides(&page, "/wa/masuk");
    assert_hides(&page, "sedang dikirim");
}

#[tokio::test]
async fn cash_payment_reaches_the_guardian() {
    let app = TestApp::new_demo().await;
    login(&app, "bendahara").await;
    let bill = new_bill(&app, ONE.nis).await;
    let left = format!("SELECT amount - paid_amount FROM bills WHERE id = {bill}");
    let left = number(&app, &left).await;
    let zone = app_settings::zone(&app.state.pool).await.unwrap();
    let fields = [
        ("amount", left.to_string()),
        ("method", "tunai".to_owned()),
        ("paid_on", clock::local_today(zone).to_string()),
    ];
    let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let res = app
        .post_form(&format!("/bayar/tagihan/{bill}"), &fields)
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    tick(&app).await;
    let answer = latest(&app, ONE.wa_number).await;
    let paid = format!("sebesar {}", money::format_rupiah(left));
    assert!(answer.contains(&paid), "{answer}");
}

#[tokio::test]
async fn manual_mode_takes_no_messages_but_shows_sent_ones() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    let from = ONE.wa_number;
    let page = app.get(&format!("/simulator?nomor={from}")).await;
    assert_shows(&page, "name=\"teks\"");
    assert_hides(&page, MANUAL);
    let open = conversation(&app, from).await.body;
    let bills = |page: &TestResponse| page.body.matches("Tagihan pondok untuk").count();

    set(&app, "wa_mode", "manual").await;
    let before = received(&app).await;
    let fields = [("nomor", from), ("teks", "SPP")];
    let page = app.post_form("/simulator/teks", &fields).await;
    assert_shows(&page, MANUAL);
    assert_hides(&page, "name=\"teks\"");
    let fields = [("nomor", from), ("contoh", "1")];
    let page = app.post_multipart("/simulator/foto", &fields, None).await;
    assert_shows(&page, MANUAL);
    assert_eq!(received(&app).await, before);
    // A page that was open is loaded again, as what can be done has changed.
    let res = app.get(&refresh_path(&open)).await;
    assert_eq!(res.headers["HX-Refresh"], "true");

    let page = conversation(&app, from).await;
    // No strip without a hint in it.
    assert_hides(&page, "class=\"next\"");
    let shown = bills(&page);
    let page = app.get(&format!("/simulator?nomor={from}")).await;
    assert_hides(&page, "class=\"next\" role");
    assert_shows(&page, "pilih API resmi, lalu tekan Simpan");
    let bill = new_bill(&app, ONE.nis).await;
    let page = conversation(&app, from).await;
    assert_shows(&page, "class=\"next\"");
    assert_eq!(bills(&page), shown);
    assert_shows(&page, "href=\"/wa/kirim\"");
    let page = app.get("/wa/kirim").await;
    assert_shows(&page, ">Buka simulator</a>");
    assert_shows(&page, &format!("href=\"/simulator?nomor={from}\""));
    assert_hides(&page, "Buka WhatsApp");
    let message = number(&app, "SELECT MAX(id) FROM wa_outbox").await;
    let sent = |id: i64| format!("/wa/kirim/{id}/sudah");
    app.post_form(&sent(message), &[]).await;
    assert_eq!(bills(&conversation(&app, from).await), shown + 1);

    // One that is only taken off the list was never sent.
    let other = new_bill(&app, TWO.nis).await;
    assert_ne!(bill, other);
    let message = number(&app, "SELECT MAX(id) FROM wa_outbox").await;
    let before = conversation(&app, TWO.wa_number).await.body;
    sqlx::query("UPDATE bills SET status = 'lunas', paid_amount = amount WHERE id = ?")
        .bind(other)
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.post_form(&sent(message), &[]).await;
    let after = conversation(&app, TWO.wa_number).await.body;
    let bubbles = |page: &str| page.matches("<div class=\"text\">").count();
    assert_eq!(bubbles(&after), bubbles(&before));
}

#[tokio::test]
async fn message_text_is_escaped() {
    let app = TestApp::new_demo().await;
    let from = ONE.wa_number;
    say(&app, from, "<script>alert(1)</script>").await;
    for page in [
        conversation(&app, from).await,
        app.get(&format!("/simulator?nomor={from}")).await,
    ] {
        assert_hides(&page, "<script>alert");
        assert_shows(&page, "&#60;script&#62;alert(1)");
    }
    let page = app.get("/simulator?nomor=%22%3E%3Cscript%3Ealert").await;
    assert_shows(&page, NOT_A_SAMPLE);
    assert_hides(&page, "<script>alert");
}

#[tokio::test]
async fn real_numbers_are_refused() {
    let app = TestApp::new_demo().await;
    let before = received(&app).await;
    for typed in ["081234567890", "+62 812-3456-7890", "+12025550123", "abc"] {
        let fields = [("nomor", typed), ("teks", "SPP")];
        let res = app.post_form("/simulator/teks", &fields).await;
        assert_shows(&res, NOT_A_SAMPLE);
        let fields = [("nomor", typed), ("contoh", "1")];
        let res = app.post_multipart("/simulator/foto", &fields, None).await;
        assert_shows(&res, NOT_A_SAMPLE);
        let query = serde_urlencoded::to_string([("nomor", typed)]).unwrap();
        let res = app.get(&format!("/simulator?{query}")).await;
        assert_shows(&res, NOT_A_SAMPLE);
        assert_hides(&res, "id=\"hp\"");
        let res = app.get(&format!("/simulator/percakapan?{query}")).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(received(&app).await, before);
    // A sample number of the wrong length is told so.
    let res = app.get("/simulator?nomor=080012").await;
    assert_shows(&res, "Nomor contoh harus 10 sampai 15 angka");
}

#[tokio::test]
async fn sample_numbers_are_understood_in_every_form() {
    let app = TestApp::new_demo().await;
    let before = received(&app).await;
    for typed in [
        "080099998888",
        "+62 800-9999-8888",
        "62800 9999 8888",
        " 0800.9999.8888 ",
    ] {
        let fields = [("nomor", typed), ("teks", "Halo")];
        let res = app.post_form("/simulator/teks", &fields).await;
        assert_sent(&res, "6280099998888");
        let query = serde_urlencoded::to_string([("nomor", typed)]).unwrap();
        let page = app.get(&format!("/simulator?{query}")).await;
        assert_shows(&page, "HP wali 6280099998888");
    }
    assert_eq!(received(&app).await, before + 4);
    tick(&app).await;
    let page = conversation(&app, "6280099998888").await;
    assert_shows(
        &page,
        "Nomor ini belum terdaftar. Kirim DAFTAR &#60;NIS&#62;",
    );
}

#[tokio::test]
async fn the_page_offers_the_example_guardians() {
    let app = TestApp::new_demo().await;
    let page = app.get("/simulator").await;
    assert_hides(&page, "id=\"hp\"");
    assert_shows(&page, "MODE DEMO");
    for guardian in &seed::GUARDIANS {
        assert_shows(
            &page,
            &format!("/simulator?nomor={}#hp", guardian.wa_number),
        );
        assert_shows(&page, guardian.about);
    }
    assert_shows(&page, "Nomor lain");
    assert_shows(&app.get("/demo").await, "href=\"/simulator\"");
    let page = app
        .get(&format!("/simulator?nomor={}", STOPPED.wa_number))
        .await;
    for button in ["SPP", "HAFALAN", "DAFTAR 12041", "BERHENTI"] {
        assert_shows(&page, &format!("value=\"{button}\""));
    }
    assert_shows(&page, "Kirim contoh foto bukti");
    assert_shows(&page, "sudah berhenti");
    // Back in the browser must not bring an old form back.
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn empty_and_too_long_texts_are_not_sent() {
    let app = TestApp::new_demo().await;
    let from = ONE.wa_number;
    let before = received(&app).await;
    let send = async |text: &str| {
        app.post_form("/simulator/teks", &[("nomor", from), ("teks", text)])
            .await
    };
    for empty in ["", " \r\n\t "] {
        assert_shows(&send(empty).await, "Tulis pesannya dulu.");
    }
    let long = "é".repeat(4097);
    let res = send(&long).await;
    assert_shows(&res, "Pesan terlalu panjang (maksimal 4096 huruf)");
    assert_shows(&res, &long);
    assert_eq!(received(&app).await, before);
    assert_sent(&send(&long[2..]).await, from);
    assert_eq!(latest(&app, from).await, &long[2..]);
}

/// The hidden ticket of a page that was opened.
async fn ticket(app: &TestApp, of: &str) -> String {
    let page = app.get(&format!("/simulator?nomor={of}")).await.body;
    let (_, rest) = page.split_once("name=\"tiket\" value=\"").unwrap();
    rest.split('"').next().unwrap().to_owned()
}

#[tokio::test]
async fn a_double_click_sends_once() {
    let app = TestApp::new_demo().await;
    let from = ONE.wa_number;
    let before = received(&app).await;
    let first = ticket(&app, from).await;
    let send = async |ticket: &str, text: &str| {
        let fields = [("nomor", from), ("tiket", ticket), ("teks", text)];
        assert_sent(&app.post_form("/simulator/teks", &fields).await, from);
    };
    tokio::join!(send(&first, "SPP"), send(&first, "SPP"));
    assert_eq!(received(&app).await, before + 1);
    // Another button of the same page, and the same one of the next page.
    send(&first, "HAFALAN").await;
    let second = ticket(&app, from).await;
    assert_ne!(first, second);
    send(&second, "SPP").await;
    assert_eq!(received(&app).await, before + 3);

    let fields = [("nomor", from), ("tiket", &second), ("contoh", "1")];
    for _ in 0..2 {
        let res = app.post_multipart("/simulator/foto", &fields, None).await;
        assert_sent(&res, from);
    }
    assert_eq!(received(&app).await, before + 4);
}

/// Where an open page asks for news.
fn refresh_path(page: &str) -> String {
    let (_, rest) = page.split_once("hx-get=\"").unwrap();
    let path = rest.split('"').next().unwrap();
    path.replace("&#38;", "&").replace("&amp;", "&")
}

#[tokio::test]
async fn an_open_page_only_changes_with_the_conversation() {
    let app = TestApp::new_demo().await;
    let from = ONE.wa_number;
    let page = app.get(&format!("/simulator?nomor={from}")).await;
    let path = refresh_path(&page.body);
    let res = app.get(&path).await;
    assert_eq!(
        (res.status, res.body.as_str()),
        (StatusCode::NO_CONTENT, "")
    );
    say(&app, from, "SPP").await;
    let res = app.get(&path).await;
    assert_shows(&res, "SPP</div>");
    // What is typed is not in the part that is replaced.
    assert_hides(&res, "<form");
    assert_ne!(refresh_path(&res.body), path);
    let res = app.get(&refresh_path(&res.body)).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_page_tells_what_keeps_an_answer_back() {
    let app = TestApp::new_demo().await;
    login(&app, "bendahara").await;
    let from = TWO.wa_number;
    let now = OffsetDateTime::now_utc();
    let stamp = |time| db::timestamp(time).unwrap();

    // The daily limit was used up for somebody else.
    set(&app, "wa_daily_limit", "1").await;
    sqlx::query(
        "UPDATE wa_outbox SET sent_at = CASE to_number WHEN ?1 THEN ?2 ELSE ?3 END, \
         status = 'terkirim' WHERE kind <> 'balasan' AND to_number IN (?1, ?4)",
    )
    .bind(from)
    .bind(stamp(now - Duration::days(3)))
    .bind(stamp(now - Duration::hours(1)))
    .bind(ONE.wa_number)
    .execute(&app.state.pool)
    .await
    .unwrap();
    new_bill(&app, TWO.nis).await;
    tick(&app).await;
    let limited = "Batas kirim 1 nomor dalam 24 jam sudah tercapai";
    assert_shows(&conversation(&app, from).await, limited);
    // Answers still go out.
    say(&app, from, "SPP").await;
    assert_shows(&conversation(&app, from).await, "transfer Rp");
    set(&app, "wa_daily_limit", "250").await;
    assert_hides(&conversation(&app, from).await, "Batas kirim");
    tick(&app).await;

    // A problem with the account.
    set(&app, "wa_account_error", "Token ditolak Meta.").await;
    let until = stamp(OffsetDateTime::now_utc() + Duration::minutes(10));
    set(&app, "wa_paused_until", &until).await;
    say(&app, from, "HAFALAN").await;
    let paused = "Pengiriman pesan sedang dijeda: Token ditolak Meta.";
    assert_shows(&conversation(&app, from).await, paused);

    // It lasted until the 24 hours were over.
    sqlx::query("DELETE FROM app_settings WHERE key IN ('wa_account_error', 'wa_paused_until')")
        .execute(&app.state.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE wa_inbox SET received_at = ? WHERE from_number = ?")
        .bind(stamp(now - Duration::hours(25)))
        .bind(from)
        .execute(&app.state.pool)
        .await
        .unwrap();
    tick(&app).await;
    let page = conversation(&app, from).await;
    assert_shows(&page, "Jendela 24 jam sudah lewat");
    assert_hides(&page, "dijeda");
    say(&app, from, "SPP").await;
    assert_hides(&conversation(&app, from).await, "Jendela 24 jam");

    // A number that is not registered gets ten answers a day.
    let from = UNKNOWN.wa_number;
    for _ in 0..9 {
        say(&app, from, "Halo").await;
    }
    let capped = "hanya dibalas 10 kali dalam 24 jam";
    assert_hides(&conversation(&app, from).await, capped);
    say(&app, from, "Halo").await;
    assert_shows(&conversation(&app, from).await, capped);
}

#[tokio::test]
async fn messages_arrive_whatever_the_phone_number_id_is() {
    let app = TestApp::new_demo().await;
    let before = received(&app).await;
    for id in ["998877", ""] {
        set(&app, "wa_phone_number_id", id).await;
        say(&app, ONE.wa_number, "SPP").await;
    }
    assert_eq!(received(&app).await, before + 2);
}

#[tokio::test]
async fn only_the_latest_fifty_are_shown_in_order() {
    let app = TestApp::new_demo().await;
    let from = "6280099998888";
    for n in 0..60 {
        sqlx::query(
            "INSERT INTO wa_inbox(wa_message_id, from_number, kind, body, received_at) \
             VALUES (?1, ?2, 'teks', ?1, ?3)",
        )
        .bind(format!("pesan-{n:02}"))
        .bind(from)
        // Two in each second.
        .bind(format!("2027-01-05T03:00:{:02}Z", n / 2))
        .execute(&app.state.pool)
        .await
        .unwrap();
    }
    let page = conversation(&app, from).await.body;
    let shown: Vec<&str> = page
        .split("<div class=\"text\">")
        .skip(1)
        .map(|rest| rest.split("</div>").next().unwrap())
        .collect();
    let wanted: Vec<String> = (10..60).map(|n| format!("pesan-{n:02}")).collect();
    assert_eq!(shown, wanted);
    // In the time of the pondok, the date once.
    assert!(page.contains("10.00"), "{page}");
    assert_eq!(page.matches("5 Januari 2027").count(), 1, "{page}");
}

#[tokio::test]
async fn the_simulator_goes_on_after_a_reset() {
    let app = TestApp::new_demo().await;
    let from = OF_12345.wa_number;
    let open = app.get(&format!("/simulator?nomor={from}")).await.body;
    let old = ticket(&app, from).await;
    let send = async || {
        let fields = [("nomor", from), ("tiket", &old), ("teks", "DAFTAR 12345")];
        assert_sent(&app.post_form("/simulator/teks", &fields).await, from);
        tick(&app).await;
    };
    send().await;
    let path = refresh_path(&conversation(&app, from).await.body);
    let today = clock::local_today(clock::Zone::Wib);
    reset::reset(&app.state, today).await.unwrap();
    // An open page shows the example data again, and its form still works.
    let res = app.get(&path).await;
    assert_hides(&res, "DAFTAR 12345</div>");
    assert_eq!(
        app.get(&refresh_path(&open)).await.status,
        StatusCode::NO_CONTENT
    );
    send().await;
    assert_shows(&conversation(&app, from).await, "DAFTAR 12345</div>");
}

#[tokio::test]
async fn other_sites_cannot_send() {
    let app = TestApp::new_demo().await;
    let before = received(&app).await;
    for path in ["/simulator/teks", "/simulator/foto"] {
        let request = Request::post(path)
            .header(header::HOST, "192.168.1.5:8081")
            .header(header::ORIGIN, "https://situs-lain.example")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(format!("nomor={}&teks=SPP", ONE.wa_number)))
            .unwrap();
        assert_eq!(app.send(request).await.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(received(&app).await, before);
}

#[tokio::test]
async fn there_is_no_simulator_outside_the_demo() {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    login(&app, "admin").await;
    let fields = [("nomor", ONE.wa_number), ("teks", "SPP"), ("contoh", "1")];
    for res in [
        app.get(&format!("/simulator?nomor={}", ONE.wa_number))
            .await,
        conversation(&app, ONE.wa_number).await,
        app.post_form("/simulator/teks", &fields).await,
        app.post_multipart("/simulator/foto", &fields, None).await,
    ] {
        assert_eq!(res.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(received(&app).await, 0);
}

#[test]
fn payloads_look_like_those_of_meta() {
    let now = OffsetDateTime::from_unix_timestamp(1_798_000_000).unwrap();
    let text = sim::text_payload("555", "6280012345678", "Halo", now);
    let value = &text["entry"][0]["changes"][0]["value"];
    assert_eq!(value["metadata"]["phone_number_id"], "555");
    let message = &value["messages"][0];
    assert_eq!(message["from"], "6280012345678");
    assert_eq!(message["timestamp"], "1798000000");
    assert_eq!(message["type"], "text");
    assert_eq!(message["text"]["body"], "Halo");
    let image = sim::image_payload("555", "6280012345678", "media-1", "SPP", now);
    let other = &image["entry"][0]["changes"][0]["value"]["messages"][0];
    assert_eq!(other["type"], "image");
    assert_eq!(other["image"]["id"], "media-1");
    assert_eq!(other["image"]["caption"], "SPP");
    let ids = [&message["id"], &other["id"]].map(|id| id.as_str().unwrap());
    assert!(ids[0].starts_with("wamid.") && ids[0] != ids[1], "{ids:?}");
}
