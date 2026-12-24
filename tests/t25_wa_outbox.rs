mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::billing::{self, GroupSpec, Target};
use openrustsimponpes::finance::bills::{self, BillSource, CreateOutcome, NewBill};
use openrustsimponpes::finance::payments::{self, Method, NewPayment};
use openrustsimponpes::finance::transfers;
use openrustsimponpes::finance::{clock, settings};
use openrustsimponpes::wa::outbox::{self, MsgKind, NewMessage};
use openrustsimponpes::wali;

const PHOTO: &[u8] = include_bytes!("fixtures/bukti.jpg");
const BUTTON: &str = "/keuangan/tagihan/buat-bulan-ini";
const ANI: &str = "6281234567890";
const BUDI: &str = "6281234567891";
const STOPPED: &str = "Wali sudah berhenti berlangganan";

/// Ahmad with Ani (primary, registered) and Budi (registered); Citra with Dewi
/// (primary, not registered).
struct Fixture {
    app: TestApp,
    user: i64,
    ahmad: i64,
    citra: i64,
    ani: i64,
    budi: i64,
}

async fn guardian(app: &TestApp, name: &str, number: &str, status: &str) -> i64 {
    sqlx::query(
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
         VALUES (?, ?, ?, '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(number)
    .bind(status)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn link(app: &TestApp, santri: i64, guardian: i64, primary: bool) {
    sqlx::query(
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (?, ?, 'ibu', ?)",
    )
    .bind(santri)
    .bind(guardian)
    .bind(primary)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

async fn fixture_without_account() -> Fixture {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    let ahmad = app.create_santri("001", "Ahmad", "L", None).await;
    let citra = app.create_santri("002", "Citra", "P", None).await;
    let ani = guardian(&app, "Ani", ANI, "terdaftar").await;
    let budi = guardian(&app, "Budi", BUDI, "terdaftar").await;
    let dewi = guardian(&app, "Dewi", "6281234567892", "belum").await;
    link(&app, ahmad, ani, true).await;
    link(&app, ahmad, budi, false).await;
    link(&app, citra, dewi, true).await;
    Fixture {
        app,
        user,
        ahmad,
        citra,
        ani,
        budi,
    }
}

async fn fixture() -> Fixture {
    let f = fixture_without_account().await;
    sqlx::query(
        "INSERT INTO bank_accounts(bank_name, account_number, account_holder, created_at) \
         VALUES ('BSI', '7001234567', 'Pondok Uji', '2026-01-01T00:00:00Z')",
    )
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    f
}

async fn add_fee(app: &TestApp, name: &str, recurrence: &str) -> i64 {
    sqlx::query(
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES (?, 300000, ?, '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(recurrence)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

/// A bill made directly, which sends no message.
async fn new_bill(app: &TestApp, santri: i64, name: &str) -> i64 {
    let fee = add_fee(app, &format!("{name} {santri}"), "sekali").await;
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let outcome = bills::create_in(
        &mut tx,
        None,
        NewBill {
            santri_id: santri,
            fee_type_id: fee,
            period: "2026-01".to_owned(),
            title: name.to_owned(),
            gross_amount: 300_000,
            source: BillSource::Manual,
            reissue_cancelled: false,
        },
    )
    .await
    .unwrap();
    let CreateOutcome::Created(id) = outcome else {
        panic!("not created: {outcome:?}");
    };
    tx.commit().await.unwrap();
    id
}

#[derive(Debug, sqlx::FromRow)]
struct Message {
    id: i64,
    kind: String,
    priority: i64,
    guardian_id: Option<i64>,
    to_number: String,
    body: String,
    params: Option<String>,
    status: String,
    dedupe_key: Option<String>,
    bill_ids: Option<String>,
    santri_id: Option<i64>,
}

impl Message {
    fn params(&self) -> Vec<String> {
        serde_json::from_str(self.params.as_deref().unwrap()).unwrap()
    }
}

async fn messages(app: &TestApp) -> Vec<Message> {
    sqlx::query_as(
        "SELECT id, kind, priority, guardian_id, to_number, body, params, status, dedupe_key, \
         bill_ids, santri_id FROM wa_outbox ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

async fn text(app: &TestApp, sql: &'static str, id: i64) -> String {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn number(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn enqueue(app: &TestApp, kind: MsgKind, guardian: Option<i64>, body: &str) -> i64 {
    let mut conn = app.state.pool.acquire().await.unwrap();
    let santri_id =
        sqlx::query_scalar("SELECT santri_id FROM santri_guardians WHERE guardian_id = ?")
            .bind(guardian)
            .fetch_optional(&mut *conn)
            .await
            .unwrap();
    outbox::enqueue_in(
        &mut conn,
        NewMessage {
            santri_id,
            kind,
            guardian_id: guardian,
            to_number: ANI.to_owned(),
            body: body.to_owned(),
            ..NewMessage::default()
        },
    )
    .await
    .unwrap()
    .unwrap()
}

async fn status_of(app: &TestApp, id: i64) -> String {
    text(app, "SELECT status FROM wa_outbox WHERE id = ?", id).await
}

async fn as_admin(app: &TestApp) {
    app.create_user("admin", "rahasia123", &["admin"]).await;
    app.login("admin", "rahasia123").await;
}

fn location(res: &TestResponse) -> &str {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    res.headers[header::LOCATION].to_str().unwrap()
}

async fn pay(app: &TestApp, bill: i64, amount: &str) -> TestResponse {
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap()).to_string();
    app.post_form(
        &format!("/bayar/tagihan/{bill}"),
        &[("amount", amount), ("method", "tunai"), ("paid_on", &today)],
    )
    .await
}

#[tokio::test]
async fn recipient_rules() {
    let f = fixture().await;
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    let ani = outbox::recipient_for_santri_in(&mut conn, f.ahmad)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (ani.guardian_id, ani.name.as_str(), ani.wa_number.as_str()),
        (f.ani, "Ani", ANI)
    );
    let citra = outbox::recipient_for_santri_in(&mut conn, f.citra)
        .await
        .unwrap();
    assert!(citra.is_none());
}

#[tokio::test]
async fn enqueue_skips_a_known_dedupe_key() {
    let f = fixture().await;
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    let new = || NewMessage {
        kind: MsgKind::Hafalan,
        guardian_id: None,
        to_number: ANI.to_owned(),
        body: "a".to_owned(),
        params: None,
        dedupe_key: Some("x".to_owned()),
        ..NewMessage::default()
    };
    assert!(
        outbox::enqueue_in(&mut conn, new())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        outbox::enqueue_in(&mut conn, new())
            .await
            .unwrap()
            .is_none()
    );
    drop(conn);
    assert_eq!(messages(&f.app).await.len(), 1);
    assert_eq!(messages(&f.app).await[0].priority, 4);
}

#[tokio::test]
async fn bills_enqueue_once() {
    let f = fixture().await;
    // Six open bills take the codes 001 to 006, so that Ahmad's SPP gets 007.
    let zaid = f.app.create_santri("009", "Zaid", "L", None).await;
    for n in 1..=6 {
        new_bill(&f.app, zaid, &format!("Lain {n}")).await;
    }
    add_fee(&f.app, "SPP", "bulanan").await;
    location(&f.app.post_form(BUTTON, &[]).await);

    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    let m = &sent[0];
    assert_eq!(
        (
            m.kind.as_str(),
            m.priority,
            m.guardian_id,
            m.status.as_str()
        ),
        ("tagihan", 3, Some(f.ani), "menunggu")
    );
    assert_eq!(m.to_number, ANI);
    let params = m.params();
    assert_eq!(params.len(), 4);
    assert_eq!(params[0], "Ani");
    assert_eq!(params[1], "Ahmad");
    assert!(params[2].starts_with("SPP "), "{params:?}");
    assert!(params[2].ends_with(" Rp 300.007 (kode 007)"), "{params:?}");
    assert_eq!(params[3], "BSI 7001234567 a.n. Pondok Uji");
    assert!(m.body.contains(&params[2]) && m.body.contains(&params[3]));
    let bill: i64 = number(&f.app, "SELECT id FROM bills WHERE santri_id = 1").await;
    assert_eq!(m.dedupe_key.as_deref(), Some(&*format!("tagihan:1:{bill}")));

    location(&f.app.post_form(BUTTON, &[]).await);
    assert_eq!(messages(&f.app).await.len(), 1);
}

#[tokio::test]
async fn one_message_for_several_bills_of_a_run() {
    let f = fixture_without_account().await;
    add_fee(&f.app, "Makan", "bulanan").await;
    add_fee(&f.app, "SPP", "bulanan").await;
    location(&f.app.post_form(BUTTON, &[]).await);
    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 1);
    let daftar = &sent[0].params()[2];
    assert_eq!(daftar.matches("; ").count(), 1, "{daftar}");
    assert_eq!(sent[0].params()[3], "rekening pondok (hubungi bendahara)");
}

#[tokio::test]
async fn bills_by_hand_enqueue() {
    let f = fixture().await;
    let fee = add_fee(&f.app, "Kitab", "sekali").await;
    let spec = GroupSpec {
        fee_type_id: fee,
        target: Target::AllActive,
        period: "2026-01".to_owned(),
        gross_amount: None,
        title: None,
    };
    billing::generate_for(&f.app.state.pool, f.user, spec.clone())
        .await
        .unwrap();
    billing::generate_for(&f.app.state.pool, f.user, spec)
        .await
        .unwrap();
    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].kind, "tagihan");
}

#[tokio::test]
async fn payment_confirm() {
    let f = fixture().await;
    let bill = new_bill(&f.app, f.ahmad, "SPP Januari").await;
    let res = pay(&f.app, bill, "300000").await;
    let payment: i64 = location(&res).rsplit('/').next().unwrap().parse().unwrap();

    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 1);
    let m = &sent[0];
    assert_eq!((m.kind.as_str(), m.priority), ("konfirmasi", 2));
    assert_eq!(m.to_number, ANI);
    assert_eq!(
        m.dedupe_key.as_deref(),
        Some(&*format!("konfirmasi:{payment}"))
    );
    assert!(m.body.contains("KW-"), "{}", m.body);
    let params = m.params();
    assert_eq!(params[..4], ["Ani", "SPP Januari", "Ahmad", "Rp 300.000"]);
    // Written as other pages write dates.
    assert!(!params[4].contains('-'), "{params:?}");

    location(
        &f.app
            .post_form(
                &format!("/pembayaran/{payment}/batalkan"),
                &[("reason", "salah")],
            )
            .await,
    );
    assert_eq!(messages(&f.app).await.len(), 1);
}

/// The guardian is told what was received, the unique code included.
#[tokio::test]
async fn confirmations_of_a_transfer() {
    let f = fixture().await;
    let first = new_bill(&f.app, f.ahmad, "SPP").await;
    let second = new_bill(&f.app, f.ahmad, "Makan").await;
    let proof = transfers::store_proof(&f.app.state, None, Some(f.ahmad), None, "manual", PHOTO)
        .await
        .unwrap();
    let res = f
        .app
        .post_form(
            &format!("/keuangan/transfer/{proof}/terima"),
            &[
                ("nominal", "600007"),
                ("santri_id", &f.ahmad.to_string()),
                (&format!("alloc_{first}"), "300000"),
                (&format!("alloc_{second}"), "300000"),
                ("leftover", "pembulatan"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let mut amounts: Vec<String> = messages(&f.app)
        .await
        .iter()
        .map(|m| m.params()[3].clone())
        .collect();
    amounts.sort();
    assert_eq!(amounts, ["Rp 300.000", "Rp 300.007"]);
}

#[tokio::test]
async fn rejected_goes_to_sender() {
    let f = fixture().await;
    let by_wa =
        transfers::store_proof(&f.app.state, None, Some(f.ahmad), Some(f.budi), "wa", PHOTO)
            .await
            .unwrap();
    // Uploaded by hand: the primary contact.
    let by_hand = transfers::store_proof(&f.app.state, None, Some(f.ahmad), None, "manual", PHOTO)
        .await
        .unwrap();
    let nobody = transfers::store_proof(&f.app.state, None, None, None, "manual", PHOTO)
        .await
        .unwrap();
    for proof in [by_wa, by_hand, nobody] {
        location(
            &f.app
                .post_form(
                    &format!("/keuangan/transfer/{proof}/tolak"),
                    &[("reason", "Foto buram")],
                )
                .await,
        );
    }
    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[0].to_number, BUDI);
    assert_eq!(sent[0].guardian_id, Some(f.budi));
    assert_eq!((sent[0].kind.as_str(), sent[0].priority), ("ditolak", 2));
    assert_eq!(
        sent[0].dedupe_key.as_deref(),
        Some(&*format!("ditolak:{by_wa}"))
    );
    let params = sent[0].params();
    assert_eq!(params[0], "Budi");
    assert_eq!(params[2], "Foto buram");
    assert!(!params[1].contains('-'), "{params:?}");
    assert_eq!(sent[1].to_number, ANI);
}

#[tokio::test]
async fn atomic_with_finance() {
    let f = fixture().await;
    let bill = new_bill(&f.app, f.ahmad, "SPP").await;
    let res = pay(&f.app, bill, "300001").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(messages(&f.app).await.is_empty());

    // The message is part of the payment's transaction.
    let mut tx = f
        .app
        .state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap();
    let new = NewPayment {
        bill_id: bill,
        amount: 300_000,
        rounding_amount: 0,
        method: Method::Tunai,
        paid_on: clock::local_today(clock::Zone::Wib),
        proof_id: None,
        form_token: None,
        note: None,
    };
    payments::record_in(&mut tx, f.user, new).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(messages(&f.app).await.is_empty());
}

#[tokio::test]
async fn finance_works_without_whatsapp_data() {
    let f = fixture_without_account().await;
    let bill = new_bill(&f.app, f.citra, "SPP").await;
    location(&pay(&f.app, bill, "300000").await);
    assert!(messages(&f.app).await.is_empty());
}

#[tokio::test]
async fn manual_page() {
    let f = fixture().await;
    let id = enqueue(
        &f.app,
        MsgKind::Tagihan,
        Some(f.ani),
        "Halo Ani & <b>\nbaris é",
    )
    .await;
    let page = f.app.get("/wa/kirim").await;
    assert_eq!(page.status, StatusCode::OK);
    let link = format!("https://wa.me/{ANI}?text=Halo%20Ani%20%26%20%3Cb%3E%0Abaris%20%C3%A9");
    assert!(page.body.contains(&link), "{}", page.body);
    assert!(page.body.contains(r#"target="_blank" rel="noopener""#));
    assert!(page.body.contains("Sudah dikirim"));
    assert!(!page.body.contains("Coba lagi"));
    assert!(!page.body.contains("<b>"));
    assert!(!page.body.contains(r#"href="/wa/antrean""#));
    let menu = f.app.get("/keuangan").await;
    assert!(menu.body.contains(r#"href="/wa/kirim""#));

    let done = f.app.post_form(&format!("/wa/kirim/{id}/sudah"), &[]).await;
    assert!(location(&done).starts_with("/wa/kirim"));
    assert_eq!(status_of(&f.app, id).await, "manual");
    let marked: i64 = number(
        &f.app,
        "SELECT marked_by FROM wa_outbox WHERE sent_at IS NOT NULL",
    )
    .await;
    assert_eq!(marked, f.user);
    let audited = "SELECT COUNT(*) FROM audit_log WHERE entity = 'wa_outbox'";
    assert_eq!(number(&f.app, audited).await, 1);
    assert!(!f.app.get("/wa/kirim").await.body.contains("Halo Ani"));
    // A second tap changes nothing.
    location(&f.app.post_form(&format!("/wa/kirim/{id}/sudah"), &[]).await);
    assert_eq!(number(&f.app, audited).await, 1);
    let unknown = f.app.post_form("/wa/kirim/999/sudah", &[]).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    f.app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    f.app.login("ustadz", "rahasia123").await;
    for res in [
        f.app.get("/wa/kirim").await,
        f.app.get("/wa/antrean").await,
        f.app.post_form(&format!("/wa/kirim/{id}/sudah"), &[]).await,
        f.app.post_form(&format!("/wa/kirim/{id}/ulang"), &[]).await,
    ] {
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
}

#[tokio::test]
async fn bendahara_sees_only_finance_messages() {
    let f = fixture().await;
    let tagihan = enqueue(&f.app, MsgKind::Tagihan, Some(f.ani), "isi-tagihan").await;
    let konfirmasi = enqueue(&f.app, MsgKind::Konfirmasi, Some(f.ani), "isi-konfirmasi").await;
    let ditolak = enqueue(&f.app, MsgKind::Ditolak, Some(f.ani), "isi-ditolak").await;
    let hafalan = enqueue(&f.app, MsgKind::Hafalan, Some(f.ani), "isi-hafalan").await;
    let balasan = enqueue(&f.app, MsgKind::Balasan, None, "isi-balasan").await;

    let page = f.app.get("/wa/kirim").await.body;
    for shown in ["isi-tagihan", "isi-konfirmasi", "isi-ditolak"] {
        assert!(page.contains(shown), "{shown}");
    }
    assert!(!page.contains("isi-hafalan") && !page.contains("isi-balasan"));
    // Replies and payment news go before new bills.
    assert!(page.find("isi-konfirmasi") < page.find("isi-tagihan"));
    for id in [hafalan, balasan] {
        for action in ["sudah", "ulang"] {
            let res = f
                .app
                .post_form(&format!("/wa/kirim/{id}/{action}"), &[])
                .await;
            assert_eq!(res.status, StatusCode::FORBIDDEN);
        }
        assert_eq!(status_of(&f.app, id).await, "menunggu");
    }
    for id in [tagihan, konfirmasi, ditolak] {
        location(&f.app.post_form(&format!("/wa/kirim/{id}/sudah"), &[]).await);
    }
    let queue = f.app.get("/wa/antrean").await;
    assert_eq!(queue.status, StatusCode::FORBIDDEN);

    as_admin(&f.app).await;
    let page = f.app.get("/wa/kirim").await.body;
    assert!(page.contains("isi-hafalan") && page.contains("isi-balasan"));
    // A reply goes to whoever wrote, registered or not.
    assert!(!page.contains(STOPPED), "{page}");
    location(
        &f.app
            .post_form(&format!("/wa/kirim/{balasan}/sudah"), &[])
            .await,
    );

    let all = f.app.get("/wa/antrean").await.body;
    assert!(all.contains("isi-hafalan") && all.contains("isi-tagihan"));
    assert!(all.contains("Ditandai manual") && all.contains("Menunggu"));
    let waiting = f.app.get("/wa/antrean?status=menunggu").await.body;
    assert!(waiting.contains("isi-hafalan") && !waiting.contains("isi-tagihan"));
}

async fn exec(app: &TestApp, sql: &'static str, id: i64) {
    sqlx::query(sql)
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

async fn blocked(app: &TestApp, id: i64) -> Option<&'static str> {
    let mut conn = app.state.pool.acquire().await.unwrap();
    outbox::blocked_reason_in(&mut conn, id).await.unwrap()
}

/// The page and the queue of a message that must not go out any more.
async fn assert_blocked(f: &Fixture, id: i64, reason: &str) {
    assert_eq!(blocked(&f.app, id).await, Some(reason));
    let page = f.app.get("/wa/kirim").await.body;
    assert!(page.contains(reason), "{reason}: {page}");
    assert!(!page.contains("wa.me"), "{page}");
    assert!(!page.contains("Coba lagi<") && !page.contains("Sudah dikirim<"));
    assert!(page.contains("Keluarkan dari daftar"));
    location(&f.app.post_form(&format!("/wa/kirim/{id}/sudah"), &[]).await);
    let (status, error, sent): (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT status, last_error, sent_at FROM wa_outbox WHERE id = ?")
            .bind(id)
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), error.as_deref(), sent),
        ("manual", Some(reason), None)
    );
}

#[tokio::test]
async fn blocked_by_the_guardian() {
    let cases: [(&str, &str); 4] = [
        (
            "UPDATE guardians SET wa_status = 'berhenti', wa_number = '62899' WHERE id = ?",
            STOPPED,
        ),
        (
            "UPDATE guardians SET wa_status = 'menunggu' WHERE id = ?",
            "Wali belum terdaftar WhatsApp",
        ),
        (
            "DELETE FROM guardians WHERE id = ?",
            "Wali belum terdaftar WhatsApp",
        ),
        (
            "UPDATE guardians SET wa_number = '6289900000000' WHERE id = ?",
            "Nomor wali sudah diganti",
        ),
    ];
    for (change, reason) in cases {
        let f = fixture().await;
        let id = enqueue(&f.app, MsgKind::Hafalan, Some(f.ani), "isi").await;
        let reply = enqueue(&f.app, MsgKind::Balasan, Some(f.ani), "balas").await;
        assert_eq!(blocked(&f.app, id).await, None);
        exec(&f.app, change, f.ani).await;
        assert_eq!(blocked(&f.app, reply).await, None, "{change}");
        exec(&f.app, "DELETE FROM wa_outbox WHERE id = ?", reply).await;
        as_admin(&f.app).await;
        assert_blocked(&f, id, reason).await;
        let all = f.app.get("/wa/antrean").await.body;
        assert!(all.contains(reason), "{all}");
    }
}

#[tokio::test]
async fn blocked_when_a_bill_is_closed() {
    for status in ["lunas", "batal"] {
        let f = fixture().await;
        let first = new_bill(&f.app, f.ahmad, "SPP").await;
        let second = new_bill(&f.app, f.ahmad, "Makan").await;
        location(
            &f.app
                .post_form(&format!("/keuangan/santri/{}/kirim-tagihan", f.ahmad), &[])
                .await,
        );
        let m = &messages(&f.app).await[0];
        let ids: Vec<i64> = serde_json::from_str(m.bill_ids.as_deref().unwrap()).unwrap();
        assert_eq!(ids, [first, second]);
        assert_eq!(blocked(&f.app, m.id).await, None);
        sqlx::query("UPDATE bills SET status = ? WHERE id = ?")
            .bind(status)
            .bind(second)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
        assert_blocked(&f, m.id, "Tagihan sudah lunas atau dibatalkan").await;
    }
}

/// The confirmation of a payment is about a bill that is paid.
#[tokio::test]
async fn confirmation_is_not_blocked_by_its_paid_bill() {
    let f = fixture().await;
    let bill = new_bill(&f.app, f.ahmad, "SPP").await;
    location(&pay(&f.app, bill, "300000").await);
    let m = &messages(&f.app).await[0];
    assert_eq!(m.bill_ids, None);
    assert_eq!(blocked(&f.app, m.id).await, None);
}

#[tokio::test]
async fn manual_mode_lists_failed_messages_too() {
    let f = fixture().await;
    let failed = enqueue(&f.app, MsgKind::Tagihan, Some(f.ani), "isi-gagal").await;
    exec(
        &f.app,
        "UPDATE wa_outbox SET status = 'gagal', last_error = 'nomor salah' WHERE id = ?",
        failed,
    )
    .await;
    enqueue(&f.app, MsgKind::Tagihan, Some(f.ani), "isi-menunggu").await;
    let page = f.app.get("/wa/kirim").await.body;
    assert!(page.contains("isi-gagal") && page.contains("isi-menunggu"));
    assert!(page.contains("nomor salah") && !page.contains("Coba lagi"));
}

#[tokio::test]
async fn a_long_list_of_bills_is_cut() {
    let f = fixture().await;
    let mut ids = Vec::new();
    for n in 1..=20 {
        ids.push(new_bill(&f.app, f.ahmad, &format!("Iuran kegiatan santri {n:02}")).await);
    }
    location(
        &f.app
            .post_form(&format!("/keuangan/santri/{}/kirim-tagihan", f.ahmad), &[])
            .await,
    );
    let m = &messages(&f.app).await[0];
    let daftar = &m.params()[2];
    assert!(daftar.chars().count() <= 600, "{}", daftar.chars().count());
    let listed = daftar.matches("(kode ").count();
    assert!(listed > 1 && listed < 20);
    assert!(
        daftar.ends_with(&format!("; dan {} tagihan lain", 20 - listed)),
        "{daftar}"
    );
    // As many as fit: one more line would have been too long.
    assert!(daftar.chars().count() + daftar.find("; ").unwrap() + 2 > 600);
    assert!(m.body.contains(daftar.as_str()));
    // Bills that are not named still belong to the message.
    let kept: Vec<i64> = serde_json::from_str(m.bill_ids.as_deref().unwrap()).unwrap();
    assert_eq!(kept, ids);
}

#[tokio::test]
async fn new_bills_after_a_message_are_told_again() {
    let f = fixture().await;
    let spp = add_fee(&f.app, "SPP", "bulanan").await;
    let makan = add_fee(&f.app, "Makan", "bulanan").await;
    let one = |fee| GroupSpec {
        fee_type_id: fee,
        target: Target::Santri(f.ahmad),
        period: "2026-01".to_owned(),
        gross_amount: None,
        title: None,
    };
    billing::generate_for(&f.app.state.pool, f.user, one(spp))
        .await
        .unwrap();
    let first: i64 = number(&f.app, "SELECT id FROM bills").await;
    bills::cancel(&f.app.state.pool, f.user, first, "salah")
        .await
        .unwrap();
    billing::generate_for(&f.app.state.pool, f.user, one(spp))
        .await
        .unwrap();
    assert_eq!(messages(&f.app).await.len(), 2, "reissued");
    billing::generate_for(&f.app.state.pool, f.user, one(makan))
        .await
        .unwrap();
    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 3, "second bill of the month");
    assert!(sent[2].params()[2].starts_with("Makan "));
}

#[tokio::test]
async fn retry_in_api_mode() {
    let f = fixture().await;
    let waiting = enqueue(&f.app, MsgKind::Tagihan, Some(f.ani), "isi-menunggu").await;
    let failed = enqueue(&f.app, MsgKind::Tagihan, Some(f.ani), "isi-gagal").await;
    sqlx::query(
        "UPDATE wa_outbox SET status = 'gagal', attempts = 5, last_error = 'nomor salah', \
         queued_at = '2020-01-01T00:00:00Z', next_attempt_at = '2020-01-01T00:00:00Z' \
         WHERE id = ?",
    )
    .bind(failed)
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    set_mode(&f.app).await;

    let page = f.app.get("/wa/kirim").await.body;
    assert!(page.contains("isi-gagal") && !page.contains("isi-menunggu"));
    assert!(page.contains("Coba lagi") && page.contains("nomor salah"));

    location(
        &f.app
            .post_form(&format!("/wa/kirim/{failed}/ulang"), &[])
            .await,
    );
    let (status, attempts, queued, next, error): (String, i64, String, String, Option<String>) =
        sqlx::query_as(
            "SELECT status, attempts, queued_at, next_attempt_at, last_error FROM wa_outbox \
             WHERE id = ?",
        )
        .bind(failed)
        .fetch_one(&f.app.state.pool)
        .await
        .unwrap();
    assert_eq!((status.as_str(), attempts, error), ("menunggu", 0, None));
    assert!(
        queued.as_str() > "2026" && next == queued,
        "{queued} {next}"
    );
    // Only a failed message is tried again.
    location(
        &f.app
            .post_form(&format!("/wa/kirim/{waiting}/ulang"), &[])
            .await,
    );
    let audited = "SELECT COUNT(*) FROM audit_log WHERE entity = 'wa_outbox'";
    assert_eq!(number(&f.app, audited).await, 1);
}

async fn set_mode(app: &TestApp) {
    let mut conn = app.state.pool.acquire().await.unwrap();
    settings::set_in(&mut conn, "wa_mode", "api").await.unwrap();
}

#[tokio::test]
async fn pages_of_fifty() {
    let f = fixture().await;
    for n in 1..=51 {
        enqueue(
            &f.app,
            MsgKind::Tagihan,
            Some(f.ani),
            &format!("isi-{n:02}."),
        )
        .await;
    }
    let first = f.app.get("/wa/kirim").await.body;
    assert!(first.contains("isi-50.") && !first.contains("isi-51."));
    assert!(first.contains("/wa/kirim?page=2"));
    let second = f.app.get("/wa/kirim?page=2").await.body;
    assert!(second.contains("isi-51.") && !second.contains("isi-50."));
    let (rows, total) = outbox::list(&f.app.state.pool, Some("menunggu"), 2)
        .await
        .unwrap();
    assert_eq!((rows.len(), total), (1, 51));
    // Its only row cleared, the page before it is now the last.
    let id: i64 = number(&f.app, "SELECT MAX(id) FROM wa_outbox").await;
    assert_eq!(rows.len(), 1);
    let res = f
        .app
        .post_form(&format!("/wa/kirim/{id}/sudah?page=2"), &[])
        .await;
    assert_eq!(location(&res), "/wa/kirim?page=2");
    let after = f.app.get("/wa/kirim?page=2").await.body;
    assert!(after.contains("halaman 1 dari 1"), "{after}");
    assert!(after.contains("isi-"));
}

#[tokio::test]
async fn reminder_button() {
    let f = fixture().await;
    let path = format!("/keuangan/santri/{}/kirim-tagihan", f.ahmad);
    let detail = f.app.get(&format!("/santri/{}", f.ahmad)).await.body;
    assert!(!detail.contains("kirim-tagihan"), "nothing to remind of");
    new_bill(&f.app, f.ahmad, "SPP").await;
    new_bill(&f.app, f.ahmad, "Makan").await;
    new_bill(&f.app, f.citra, "SPP").await;
    let detail = f.app.get(&format!("/santri/{}", f.ahmad)).await.body;
    assert!(detail.contains("Kirim pesan tagihan ke wali") && detail.contains(&path));

    // Twice: a reminder may be repeated.
    for _ in 0..2 {
        let res = f.app.post_form(&path, &[]).await;
        let page = f.app.get(location(&res)).await.body;
        assert!(page.contains("Pesan tagihan masuk antrean"), "{page}");
    }
    let sent = messages(&f.app).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].dedupe_key, None);
    assert_eq!(sent[0].params()[2].matches("(kode ").count(), 2);
    assert!(sent[0].id != sent[1].id);

    let res = f
        .app
        .post_form(&format!("/keuangan/santri/{}/kirim-tagihan", f.citra), &[])
        .await;
    let page = f.app.get(location(&res)).await.body;
    assert!(
        page.contains("Wali kontak utama belum terdaftar WhatsApp"),
        "{page}"
    );
    assert_eq!(messages(&f.app).await.len(), 2);

    exec(
        &f.app,
        "UPDATE bills SET status = 'batal' WHERE santri_id = ?",
        f.ahmad,
    )
    .await;
    let res = f.app.post_form(&path, &[]).await;
    let page = f.app.get(location(&res)).await.body;
    assert!(
        page.contains("Tidak ada tagihan yang belum lunas"),
        "{page}"
    );
    assert!(!page.contains("belum terdaftar WhatsApp"));
    assert_eq!(messages(&f.app).await.len(), 2);

    let unknown = f
        .app
        .post_form("/keuangan/santri/999/kirim-tagihan", &[])
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    f.app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    f.app.login("ustadz", "rahasia123").await;
    assert_eq!(
        f.app.post_form(&path, &[]).await.status,
        StatusCode::FORBIDDEN
    );
}

const CONTACT_REPLACED: &str = "Kontak utama santri sudah diganti";

async fn remind(f: &Fixture) {
    let path = format!("/keuangan/santri/{}/kirim-tagihan", f.ahmad);
    location(&f.app.post_form(&path, &[]).await);
}

async fn reject(app: &TestApp, proof: i64) {
    let path = format!("/keuangan/transfer/{proof}/tolak");
    location(&app.post_form(&path, &[("reason", "Foto buram")]).await);
}

/// A bill, a confirmation and a proof uploaded by the treasurer all go to the
/// primary contact, and to nobody who is that no longer.
#[tokio::test]
async fn blocked_when_the_contact_is_replaced() {
    for detach in [true, false] {
        let f = fixture().await;
        let pool = &f.app.state.pool;
        let paid = new_bill(&f.app, f.ahmad, "Kitab").await;
        location(&pay(&f.app, paid, "300000").await);
        new_bill(&f.app, f.ahmad, "SPP").await;
        remind(&f).await;
        let state = &f.app.state;
        let proof = transfers::store_proof(state, None, Some(f.ahmad), None, "manual", PHOTO)
            .await
            .unwrap();
        reject(&f.app, proof).await;
        let sent = messages(&f.app).await;
        let kinds: Vec<&str> = sent.iter().map(|m| m.kind.as_str()).collect();
        assert_eq!(kinds, ["konfirmasi", "tagihan", "ditolak"]);
        for m in &sent {
            assert_eq!(m.santri_id, Some(f.ahmad), "{m:?}");
            assert_eq!(blocked(&f.app, m.id).await, None, "{m:?}");
        }
        if detach {
            wali::detach(pool, f.user, f.ahmad, f.ani).await.unwrap();
        } else {
            wali::set_primary(pool, f.user, f.ahmad, f.budi)
                .await
                .unwrap();
        }
        // The guardian's own state is told first.
        let status = "UPDATE guardians SET wa_status = 'berhenti' WHERE id = ?";
        exec(&f.app, status, f.ani).await;
        assert_eq!(blocked(&f.app, sent[0].id).await, Some(STOPPED));
        let status = "UPDATE guardians SET wa_status = 'terdaftar' WHERE id = ?";
        exec(&f.app, status, f.ani).await;
        for m in &sent {
            assert_blocked(&f, m.id, CONTACT_REPLACED).await;
        }
        // The new contact can be told.
        remind(&f).await;
        let m = &messages(&f.app).await[3];
        assert_eq!(m.guardian_id, Some(f.budi));
        assert_eq!(blocked(&f.app, m.id).await, None);
    }
}

/// Whoever sent a photo over WhatsApp hears about it, primary contact or not.
#[tokio::test]
async fn the_sender_of_a_photo_need_not_be_the_contact() {
    let f = fixture().await;
    for santri in [Some(f.ahmad), None] {
        let proof = transfers::store_proof(&f.app.state, None, santri, Some(f.budi), "wa", PHOTO)
            .await
            .unwrap();
        reject(&f.app, proof).await;
        let m = messages(&f.app).await.pop().unwrap();
        assert_eq!((m.guardian_id, m.santri_id), (Some(f.budi), santri));
        assert_eq!(blocked(&f.app, m.id).await, None);
        wali::detach(&f.app.state.pool, f.user, f.ahmad, f.budi)
            .await
            .ok();
        assert_eq!(blocked(&f.app, m.id).await, None);
    }
}

#[tokio::test]
async fn a_cancelled_payment_is_not_confirmed() {
    const CANCELLED: &str = "Pembayaran sudah dibatalkan";
    let f = fixture().await;
    let bill = new_bill(&f.app, f.ahmad, "SPP").await;
    let mut payments = Vec::new();
    for amount in ["100000", "200000"] {
        let res = pay(&f.app, bill, amount).await;
        payments.push(location(&res).rsplit('/').next().unwrap().to_owned());
    }
    let sent = messages(&f.app).await;
    let path = format!("/pembayaran/{}/batalkan", payments[0]);
    location(&f.app.post_form(&path, &[("reason", "salah")]).await);
    assert_eq!(blocked(&f.app, sent[0].id).await, Some(CANCELLED));
    // Only the payment it is about matters.
    assert_eq!(blocked(&f.app, sent[1].id).await, None);
    // A failed one cannot be tried again.
    let failed = "UPDATE wa_outbox SET status = 'gagal', last_error = 'x' WHERE id = ?";
    exec(&f.app, failed, sent[0].id).await;
    let pool = &f.app.state.pool;
    assert!(!outbox::retry(pool, f.user, sent[0].id).await.unwrap());
    exec(&f.app, "DELETE FROM wa_outbox WHERE id = ?", sent[1].id).await;
    assert_blocked(&f, sent[0].id, CANCELLED).await;
}

const OLD_ACCOUNT: &str = "BSI 7001234567 a.n. Pondok Uji";
const NO_ACCOUNT: &str = "rekening pondok (hubungi bendahara)";

async fn save_account(f: &Fixture, id: Option<i64>, bank: &str, number: &str, holder: &str) {
    let input = settings::AccountInput::new(bank, number, holder).unwrap();
    settings::save_account(&f.app.state.pool, f.user, id, &input)
        .await
        .unwrap()
        .unwrap();
}

async fn activate(f: &Fixture, id: i64, active: bool) {
    let found = settings::set_account_active(&f.app.state.pool, f.user, id, active).await;
    assert!(found.unwrap());
}

async fn set_text(app: &TestApp, text: &str) {
    sqlx::query(
        "INSERT INTO app_settings(key, value) VALUES ('wa_text_tagihan', ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(text)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

/// Bill messages that did not go out yet name the account of now.
#[tokio::test]
async fn unsent_bill_messages_follow_the_account() {
    let f = fixture().await;
    new_bill(&f.app, f.ahmad, "SPP 7001234567").await;
    // The pondok's own wording, which is another one by the time of the change.
    set_text(
        &f.app,
        "{daftar} ke {rekening}, sekali lagi {rekening}. BSI 7!",
    )
    .await;
    for _ in 0..4 {
        remind(&f).await;
    }
    set_text(&f.app, "lain").await;
    for (id, status) in [(2, "gagal"), (3, "terkirim"), (4, "manual")] {
        sqlx::query("UPDATE wa_outbox SET status = ? WHERE id = ?")
            .bind(status)
            .bind(id)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
    }
    let other = enqueue(&f.app, MsgKind::Balasan, Some(f.ani), OLD_ACCOUNT).await;
    let before = messages(&f.app).await;
    let check = async |account: &str| {
        for (m, old) in messages(&f.app).await.iter().zip(&before) {
            if m.id > 2 {
                assert_eq!((&m.body, &m.params), (&old.body, &old.params));
                continue;
            }
            assert_eq!(m.body, old.body.replace(OLD_ACCOUNT, account));
            assert_eq!(m.params()[..3], old.params()[..3]);
            assert_eq!(m.params()[3..], [account]);
        }
    };
    assert_eq!(before[0].body.matches(OLD_ACCOUNT).count(), 2);
    check(OLD_ACCOUNT).await;

    save_account(
        &f,
        Some(1),
        "Bank \"Syariah\"  X",
        "7001234568",
        "Pondok 'Uji'",
    )
    .await;
    check("Bank \"Syariah\" X 7001234568 a.n. Pondok 'Uji'").await;
    // Another account is not the one in the messages, until the first is off.
    save_account(&f, None, "BNI", "1122334455", "Yayasan").await;
    check("Bank \"Syariah\" X 7001234568 a.n. Pondok 'Uji'").await;
    save_account(&f, Some(2), "BNI", "1122334466", "Yayasan").await;
    check("Bank \"Syariah\" X 7001234568 a.n. Pondok 'Uji'").await;
    activate(&f, 1, false).await;
    check("BNI 1122334466 a.n. Yayasan").await;
    activate(&f, 2, false).await;
    check(NO_ACCOUNT).await;
    save_account(&f, None, "BRI", "5566778899", "Bendahara").await;
    check("BRI 5566778899 a.n. Bendahara").await;
    activate(&f, 1, true).await;
    check("Bank \"Syariah\" X 7001234568 a.n. Pondok 'Uji'").await;
    assert_eq!(status_of(&f.app, other).await, "menunggu");
}

#[tokio::test]
async fn the_account_and_the_messages_change_together() {
    let f = fixture().await;
    new_bill(&f.app, f.ahmad, "SPP").await;
    remind(&f).await;
    sqlx::query(
        "CREATE TRIGGER rusak BEFORE UPDATE ON wa_outbox BEGIN SELECT RAISE(ABORT, 'x'); END",
    )
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    let input = settings::AccountInput::new("BNI", "1122334455", "Yayasan").unwrap();
    let pool = &f.app.state.pool;
    let saved = settings::save_account(pool, f.user, Some(1), &input).await;
    assert!(saved.is_err());
    assert!(
        settings::set_account_active(pool, f.user, 1, false)
            .await
            .is_err()
    );
    let account = settings::find_account(pool, 1).await.unwrap().unwrap();
    assert_eq!((account.bank_name.as_str(), account.active), ("BSI", true));
}
