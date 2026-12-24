mod common;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use common::TestApp;
use futures_util::StreamExt;
use openrustsimponpes::db;
use openrustsimponpes::finance::settings as app_settings;
use openrustsimponpes::wa::outbox::{self, MsgKind, NewMessage};
use openrustsimponpes::wa::settings::{self, SettingsForm};
use openrustsimponpes::wa::transport::{
    Content, GraphTransport, Outgoing, SendError, Transport, TransportFuture, request_body,
};
use openrustsimponpes::wa::worker::{self, TickReport};
use time::{Duration, OffsetDateTime};

const ANI: &str = "6281234567890";
const BUDI: &str = "6281234567891";
const CICI: &str = "6281234567892";
const TOKEN: &str = "EAAGtokenrahasia1234";

/// API mode with complete credentials and every template named.
struct Fixture {
    app: TestApp,
    admin: i64,
    ani: i64,
    budi: i64,
    cici: i64,
}

/// A registered guardian, the primary contact of a santri of their own.
async fn guardian(app: &TestApp, name: &str, number: &str) -> i64 {
    let santri = app
        .create_santri(&format!("A{number}"), &format!("Anak {name}"), "L", None)
        .await;
    let id = sqlx::query(
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
         VALUES (?, ?, 'terdaftar', '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(number)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (?, ?, 'ibu', 1)",
    )
    .bind(santri)
    .bind(id)
    .execute(&app.state.pool)
    .await
    .unwrap();
    id
}

async fn save(app: &TestApp, admin: i64, change: impl FnOnce(&mut SettingsForm)) {
    let mut form = settings::current(&app.state.pool).await.unwrap();
    // Waiting messages may be sent.
    form.waiting = "kirim".into();
    form.waiting_count = "1000".into();
    change(&mut form);
    settings::save(&app.state.pool, admin, form).await.unwrap();
}

async fn fixture() -> Fixture {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", "rahasia123", &["admin"]).await;
    save(&app, admin, |form| {
        form.mode = "api".to_owned();
        form.token = TOKEN.to_owned();
        form.app_secret = "rahasiaaplikasi".to_owned();
        form.phone_number_id = "1234567890".to_owned();
        form.meta_tagihan = "tagihan_pondok".to_owned();
        form.meta_konfirmasi = "konfirmasi_pondok".to_owned();
        form.meta_ditolak = "ditolak_pondok".to_owned();
        form.meta_hafalan = "hafalan_pondok".to_owned();
    })
    .await;
    let ani = guardian(&app, "Ani", ANI).await;
    let budi = guardian(&app, "Budi", BUDI).await;
    let cici = guardian(&app, "Cici", CICI).await;
    Fixture {
        app,
        admin,
        ani,
        budi,
        cici,
    }
}

fn message(kind: MsgKind, guardian: Option<i64>, to: &str, body: &str) -> NewMessage {
    let params = (kind != MsgKind::Balasan).then(|| vec![body.to_owned()]);
    NewMessage {
        kind,
        guardian_id: guardian,
        to_number: to.to_owned(),
        body: body.to_owned(),
        params,
        ..NewMessage::default()
    }
}

/// Queues a message; one the pondok starts is about the guardian's santri.
async fn add(app: &TestApp, mut new: NewMessage) -> i64 {
    let mut conn = app.state.pool.acquire().await.unwrap();
    if new.kind != MsgKind::Balasan {
        new.santri_id =
            sqlx::query_scalar("SELECT santri_id FROM santri_guardians WHERE guardian_id = ?")
                .bind(new.guardian_id)
                .fetch_optional(&mut *conn)
                .await
                .unwrap();
    }
    outbox::enqueue_in(&mut conn, new).await.unwrap().unwrap()
}

async fn enqueue(app: &TestApp, kind: MsgKind, guardian: i64, to: &str, body: &str) -> i64 {
    add(app, message(kind, Some(guardian), to, body)).await
}

/// An incoming message, which opens the 24 hour window for replies.
async fn inbox(app: &TestApp, from: &str, at: OffsetDateTime) {
    sqlx::query(
        "INSERT INTO wa_inbox(wa_message_id, from_number, kind, body, received_at) \
         VALUES (?, ?, 'teks', 'halo', ?)",
    )
    .bind(format!("wamid.in.{from}.{}", at.unix_timestamp_nanos()))
    .bind(from)
    .bind(db::timestamp(at).unwrap())
    .execute(&app.state.pool)
    .await
    .unwrap();
}

#[derive(Debug, sqlx::FromRow)]
struct Stored {
    status: String,
    attempts: i64,
    next_attempt_at: String,
    last_error: Option<String>,
    wa_message_id: Option<String>,
    sent_at: Option<String>,
}

async fn stored(app: &TestApp, id: i64) -> Stored {
    sqlx::query_as(
        "SELECT status, attempts, next_attempt_at, last_error, wa_message_id, sent_at \
         FROM wa_outbox WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&app.state.pool)
    .await
    .unwrap()
}

async fn assert_failed(app: &TestApp, id: i64, reason: &str) {
    let row = stored(app, id).await;
    assert_eq!(
        (row.status.as_str(), row.last_error.as_deref()),
        ("gagal", Some(reason))
    );
}

async fn run(app: &TestApp, now: OffsetDateTime) -> TickReport {
    worker::tick(&app.state.pool, app.wa.as_ref(), now)
        .await
        .unwrap()
}

/// Take it after queueing the messages a tick should find: times are stored in
/// whole seconds, so one queued later may be due only in the next second.
fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

fn report(sent: u32, retried: u32, failed: u32, held_by_limit: u32) -> TickReport {
    TickReport {
        sent,
        retried,
        failed,
        held_by_limit,
    }
}

/// The text of a text message, or the first parameter of a template.
fn said(outgoing: &Outgoing) -> String {
    match &outgoing.content {
        Content::Text(text) => text.clone(),
        Content::Template { params, .. } => params[0].clone(),
    }
}

fn all_said(app: &TestApp) -> Vec<String> {
    app.wa.sent().iter().map(said).collect()
}

fn retry_error() -> SendError {
    SendError::Retry("jaringan putus".to_owned())
}

#[tokio::test]
async fn sends_in_priority_order() {
    let f = fixture().await;
    inbox(&f.app, ANI, now()).await;
    let ids = [
        enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "tagihan").await,
        enqueue(&f.app, MsgKind::Hafalan, f.ani, ANI, "hafalan").await,
        enqueue(&f.app, MsgKind::Konfirmasi, f.ani, ANI, "konfirmasi").await,
        enqueue(&f.app, MsgKind::Balasan, f.ani, ANI, "balasan").await,
    ];
    let now = now();
    assert_eq!(run(&f.app, now).await, report(4, 0, 0, 0));
    assert_eq!(
        all_said(&f.app),
        ["balasan", "konfirmasi", "tagihan", "hafalan"]
    );
    for id in ids {
        let row = stored(&f.app, id).await;
        assert_eq!((row.status.as_str(), row.attempts), ("terkirim", 1));
        assert!(row.wa_message_id.is_some());
        assert_eq!(row.sent_at, Some(db::timestamp(now).unwrap()));
    }
}

#[tokio::test]
async fn template_vs_text() {
    let f = fixture().await;
    inbox(&f.app, ANI, now()).await;
    let params: Vec<String> = (1..=6).map(|n| format!("p{n}")).collect();
    let mut confirmation = message(MsgKind::Konfirmasi, Some(f.ani), ANI, "isi");
    confirmation.params = Some(params.clone());
    add(&f.app, confirmation).await;
    enqueue(&f.app, MsgKind::Balasan, f.ani, ANI, "Halo\nIbu").await;
    run(&f.app, now()).await;
    let sent = f.app.wa.sent();
    assert_eq!(sent[0].to, ANI);
    assert_eq!(sent[0].content, Content::Text("Halo\nIbu".to_owned()));
    assert_eq!(
        sent[1].content,
        Content::Template {
            name: "konfirmasi_pondok".to_owned(),
            lang: "id".to_owned(),
            params,
        }
    );

    save(&f.app, f.admin, |form| form.meta_konfirmasi = String::new()).await;
    let id = enqueue(&f.app, MsgKind::Konfirmasi, f.ani, ANI, "lagi").await;
    assert_eq!(run(&f.app, now()).await, report(0, 0, 1, 0));
    assert_failed(
        &f.app,
        id,
        "Nama template Meta untuk konfirmasi belum diisi",
    )
    .await;
    assert_eq!(f.app.wa.sent().len(), 2);
}

#[tokio::test]
async fn retry_backoff() {
    let f = fixture().await;
    let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    let start = now();
    let at = |minutes| db::timestamp(start + Duration::minutes(minutes)).unwrap();

    f.app.wa.fail_next(1, retry_error());
    assert_eq!(run(&f.app, start).await, report(0, 1, 0, 0));
    let row = stored(&f.app, id).await;
    assert_eq!((row.status.as_str(), row.attempts), ("menunggu", 1));
    assert_eq!(row.next_attempt_at, at(1));
    assert_eq!(row.last_error.as_deref(), Some("jaringan putus"));
    // Not due yet.
    assert_eq!(run(&f.app, start).await, report(0, 0, 0, 0));

    f.app.wa.fail_next(1, retry_error());
    run(&f.app, start + Duration::minutes(1)).await;
    let row = stored(&f.app, id).await;
    assert_eq!((row.attempts, row.next_attempt_at), (2, at(3)));

    run(&f.app, start + Duration::minutes(3)).await;
    let row = stored(&f.app, id).await;
    assert_eq!((row.status.as_str(), row.attempts), ("terkirim", 3));
    assert_eq!(row.last_error, None);
}

#[tokio::test]
async fn backoff_is_at_most_an_hour() {
    let f = fixture().await;
    for (before, minutes) in [(5, 32), (6, 60), (200, 60)] {
        let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
        sqlx::query("UPDATE wa_outbox SET attempts = ? WHERE id = ?")
            .bind(before)
            .bind(id)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
        f.app.wa.fail_next(1, retry_error());
        let start = now();
        run(&f.app, start).await;
        assert_eq!(
            stored(&f.app, id).await.next_attempt_at,
            db::timestamp(start + Duration::minutes(minutes)).unwrap()
        );
    }
}

#[tokio::test]
async fn fatal_fails() {
    let f = fixture().await;
    let error = "(#132001) Template name does not exist";
    f.app.wa.fail_next(1, SendError::Fatal(error.to_owned()));
    let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    assert_eq!(run(&f.app, now()).await, report(0, 0, 1, 0));
    assert_failed(&f.app, id, error).await;
}

#[tokio::test]
async fn window_closed() {
    let f = fixture().await;
    inbox(&f.app, ANI, now() - Duration::hours(25)).await;
    let old = enqueue(&f.app, MsgKind::Balasan, f.ani, ANI, "a").await;
    let never = add(&f.app, message(MsgKind::Balasan, None, BUDI, "b")).await;
    assert_eq!(run(&f.app, now()).await, report(0, 0, 2, 0));
    for id in [old, never] {
        assert_failed(&f.app, id, "Jendela 24 jam sudah lewat").await;
    }
    assert!(f.app.wa.sent().is_empty());
}

#[tokio::test]
async fn stopped_guardian() {
    let f = fixture().await;
    let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    sqlx::query("UPDATE guardians SET wa_status = 'berhenti' WHERE id = ?")
        .bind(f.ani)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    assert_eq!(run(&f.app, now()).await, report(0, 0, 1, 0));
    assert_failed(&f.app, id, "Wali sudah berhenti berlangganan").await;
    assert!(f.app.wa.sent().is_empty());
}

#[tokio::test]
async fn daily_limit() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.daily_limit = "2".to_owned()).await;
    inbox(&f.app, ANI, now()).await;
    inbox(&f.app, CICI, now()).await;
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "ani").await;
    enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "budi").await;
    let third = enqueue(&f.app, MsgKind::Tagihan, f.cici, CICI, "cici").await;
    enqueue(&f.app, MsgKind::Balasan, f.ani, ANI, "balasan").await;
    let start = now();
    assert_eq!(run(&f.app, start).await, report(3, 0, 0, 1));
    assert_eq!(all_said(&f.app), ["balasan", "ani", "budi"]);
    assert_eq!(stored(&f.app, third).await.status, "menunggu");

    // A reply is not held by the limit, even to a number not yet counted.
    enqueue(&f.app, MsgKind::Balasan, f.cici, CICI, "balas cici").await;
    assert_eq!(run(&f.app, now()).await, report(1, 0, 0, 1));
    // And it did not count: the third is still held. A counted number is not.
    enqueue(&f.app, MsgKind::Konfirmasi, f.budi, BUDI, "budi lagi").await;
    let last = now();
    assert_eq!(run(&f.app, last).await, report(1, 0, 0, 1));

    let later = last + Duration::hours(24) + Duration::minutes(1);
    assert_eq!(run(&f.app, later).await, report(1, 0, 0, 0));
    assert_eq!(stored(&f.app, third).await.status, "terkirim");
}

#[tokio::test]
async fn replies_do_not_count_towards_the_limit() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.daily_limit = "1".to_owned()).await;
    inbox(&f.app, ANI, now()).await;
    enqueue(&f.app, MsgKind::Balasan, f.ani, ANI, "balasan").await;
    enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "budi").await;
    assert_eq!(run(&f.app, now()).await, report(2, 0, 0, 0));
}

#[tokio::test]
async fn held_messages_do_not_use_up_the_tick() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.daily_limit = "1".to_owned()).await;
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "pertama").await;
    run(&f.app, now()).await;
    for n in 0..55 {
        enqueue(
            &f.app,
            MsgKind::Tagihan,
            f.budi,
            BUDI,
            &format!("ditahan {n}"),
        )
        .await;
    }
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "di belakang").await;
    assert_eq!(run(&f.app, now()).await, report(1, 0, 0, 55));
    assert_eq!(all_said(&f.app), ["pertama", "di belakang"]);
}

#[tokio::test]
async fn fifty_sends_per_tick() {
    let f = fixture().await;
    for n in 0..55 {
        enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, &format!("a{n}")).await;
    }
    assert_eq!(run(&f.app, now()).await, report(50, 0, 0, 0));
    assert_eq!(run(&f.app, now()).await, report(5, 0, 0, 0));
}

#[tokio::test]
async fn three_retries_in_a_row_stop_the_tick() {
    let f = fixture().await;
    for n in 0..5 {
        enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, &format!("a{n}")).await;
    }
    f.app.wa.fail_next(10, retry_error());
    let start = now();
    assert_eq!(run(&f.app, start).await, report(0, 3, 0, 0));
    // The two left alone are still due.
    assert_eq!(run(&f.app, start).await, report(0, 2, 0, 0));
}

/// Fails in the order given, then succeeds.
struct Script(Mutex<Vec<Option<SendError>>>);

impl Transport for Script {
    fn send<'a>(&'a self, _: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async move {
            let mut steps = self.0.lock().unwrap();
            match (!steps.is_empty()).then(|| steps.remove(0)).flatten() {
                Some(error) => Err(error),
                None => Ok("wamid.script".to_owned()),
            }
        })
    }

    fn download_media<'a>(&'a self, _: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async { Err(SendError::Fatal("tidak dipakai".to_owned())) })
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }
}

#[tokio::test]
async fn only_retries_in_a_row_count() {
    let f = fixture().await;
    for n in 0..7 {
        enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, &format!("a{n}")).await;
    }
    let retry = || Some(retry_error());
    let script = Script(Mutex::new(vec![
        retry(),
        retry(),
        None,
        retry(),
        retry(),
        Some(SendError::Fatal("salah".to_owned())),
        retry(),
    ]));
    let done = worker::tick(&f.app.state.pool, &script, now())
        .await
        .unwrap();
    assert_eq!(done, report(1, 5, 1, 0));
}

async fn set_times(app: &TestApp, id: i64, queued: Duration, attempted: Option<Duration>) {
    let at = |ago: Duration| db::timestamp(now() - ago).unwrap();
    sqlx::query(
        "UPDATE wa_outbox SET queued_at = ?1, created_at = ?1, first_attempt_at = ?2 WHERE id = ?3",
    )
    .bind(at(queued))
    .bind(attempted.map(at))
    .bind(id)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn expiry() {
    let f = fixture().await;
    let tried = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "dicoba").await;
    set_times(&f.app, tried, Duration::days(3), Some(Duration::hours(49))).await;
    let recent = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "baru dicoba").await;
    set_times(
        &f.app,
        recent,
        Duration::days(20),
        Some(Duration::hours(47)),
    )
    .await;
    let waited = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "menunggu 13 hari").await;
    set_times(&f.app, waited, Duration::days(13), None).await;
    let never = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "tidak pernah").await;
    set_times(&f.app, never, Duration::days(15), None).await;
    assert_eq!(run(&f.app, now()).await, report(2, 0, 2, 0));
    assert_failed(&f.app, tried, "Tidak terkirim dalam 48 jam").await;
    assert_failed(&f.app, never, "Tidak terkirim dalam 14 hari").await;
    assert_eq!(all_said(&f.app), ["baru dicoba", "menunggu 13 hari"]);
}

#[tokio::test]
async fn the_first_retry_starts_the_48_hours() {
    let f = fixture().await;
    let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    let start = now();
    for after in [0, 1] {
        f.app.wa.fail_next(1, retry_error());
        run(&f.app, start + Duration::minutes(after)).await;
    }
    let first: Option<String> =
        sqlx::query_scalar("SELECT first_attempt_at FROM wa_outbox WHERE id = ?")
            .bind(id)
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap();
    assert_eq!(first, Some(db::timestamp(start).unwrap()));
    let later = start + Duration::hours(48) + Duration::seconds(1);
    assert_eq!(run(&f.app, later).await, report(0, 0, 1, 0));
    assert_failed(&f.app, id, "Tidak terkirim dalam 48 jam").await;
}

/// What the limit holds back goes out on the following days.
#[tokio::test]
async fn held_messages_go_out_over_the_next_days() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.daily_limit = "2".to_owned()).await;
    for n in 0..5 {
        let number = format!("62800000000{n}");
        let id = guardian(&f.app, &format!("Wali {n}"), &number).await;
        enqueue(&f.app, MsgKind::Tagihan, id, &number, &format!("w{n}")).await;
    }
    let day = Duration::hours(24) + Duration::minutes(1);
    let start = now();
    assert_eq!(run(&f.app, start).await, report(2, 0, 0, 3));
    assert_eq!(run(&f.app, start + day).await, report(2, 0, 0, 1));
    assert_eq!(run(&f.app, start + day * 2).await, report(1, 0, 0, 0));
    assert_eq!(all_said(&f.app), ["w0", "w1", "w2", "w3", "w4"]);
}

#[tokio::test]
async fn manual_mode_idle() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.mode = "manual".to_owned()).await;
    let waiting = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "menunggu").await;
    let old = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "lama").await;
    sqlx::query("UPDATE wa_outbox SET queued_at = '2020-01-01T00:00:00Z' WHERE id = ?")
        .bind(old)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    assert_eq!(run(&f.app, now()).await, report(0, 0, 0, 0));
    assert!(f.app.wa.sent().is_empty());
    assert_eq!(stored(&f.app, old).await.status, "menunggu");

    // Back in API mode, the same rules hold for what waited.
    save(&f.app, f.admin, |form| form.mode = "api".to_owned()).await;
    assert_eq!(run(&f.app, now()).await, report(1, 0, 1, 0));
    assert_eq!(stored(&f.app, waiting).await.status, "terkirim");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_double_send_in_parallel() {
    let f = fixture().await;
    for n in 0..20 {
        enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, &format!("a{n:02}")).await;
    }
    let now = now();
    let tick = || {
        let (pool, wa) = (f.app.state.pool.clone(), f.app.wa.clone());
        tokio::spawn(async move { worker::tick(&pool, wa.as_ref(), now).await.unwrap() })
    };
    let (a, b) = tokio::join!(tick(), tick());
    assert_eq!(a.unwrap().sent + b.unwrap().sent, 20);
    let mut said = all_said(&f.app);
    said.sort();
    said.dedup();
    assert_eq!((said.len(), f.app.wa.sent().len()), (20, 20));
}

/// What the database says while a message is on its way, then lets an admin
/// mark it as sent by hand, then answers.
struct MarkedMeanwhile {
    pool: sqlx::SqlitePool,
    admin: i64,
    id: i64,
    answer: Result<String, SendError>,
    claimed_until: Arc<Mutex<String>>,
}

impl Transport for MarkedMeanwhile {
    fn send<'a>(&'a self, _: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async move {
            let next: String =
                sqlx::query_scalar("SELECT next_attempt_at FROM wa_outbox WHERE id = ?")
                    .bind(self.id)
                    .fetch_one(&self.pool)
                    .await
                    .unwrap();
            *self.claimed_until.lock().unwrap() = next;
            // Writing works, so no transaction is open during the call.
            assert!(
                outbox::mark_manual(&self.pool, self.admin, self.id)
                    .await
                    .unwrap()
            );
            self.answer.clone()
        })
    }

    fn download_media<'a>(&'a self, _: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async { Err(SendError::Fatal("tidak dipakai".to_owned())) })
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }
}

#[tokio::test]
async fn marked_manual_during_a_send() {
    let f = fixture().await;
    for (answer, message_id) in [
        (Ok("wamid.ok".to_owned()), Some("wamid.ok")),
        (Err(retry_error()), None),
        (Err(SendError::Fatal("salah".to_owned())), None),
    ] {
        let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
        let transport = MarkedMeanwhile {
            pool: f.app.state.pool.clone(),
            admin: f.admin,
            id,
            answer,
            claimed_until: Arc::default(),
        };
        let start = now();
        worker::tick(&f.app.state.pool, &transport, start)
            .await
            .unwrap();
        assert_eq!(
            *transport.claimed_until.lock().unwrap(),
            db::timestamp(start + Duration::minutes(10)).unwrap()
        );
        let row = stored(&f.app, id).await;
        assert_eq!(row.status, "manual");
        assert_eq!(row.wa_message_id.as_deref(), message_id);
        assert_eq!(row.last_error, None);
    }
}

/// A bill of 300,000 for a new santri.
async fn bill(app: &TestApp) -> i64 {
    let santri = app.create_santri("001", "Ahmad", "L", None).await;
    let fee = sqlx::query(
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES ('SPP', 300000, 'bulanan', '2026-01-01T00:00:00Z')",
    )
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, status, \
         unique_code, source, created_at) VALUES (?, ?, '2026-01', 'SPP', 300000, 300000, \
         'belum', 1, 'manual', '2026-01-01T00:00:00Z')",
    )
    .bind(santri)
    .bind(fee)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn payment(app: &TestApp, user: i64, bill: i64, at: OffsetDateTime, status: &str) {
    sqlx::query(
        "INSERT INTO payments(receipt_no, bill_id, amount, method, paid_on, status, received_by, \
         created_at) VALUES (?, ?, 1000, 'tunai', '2026-01-01', ?, ?, ?)",
    )
    .bind(format!("K-{bill}-{status}-{}", at.unix_timestamp()))
    .bind(bill)
    .bind(status)
    .bind(user)
    .bind(db::timestamp(at).unwrap())
    .execute(&app.state.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn partly_paid_bill_blocks_the_message() {
    const PARTLY: &str = "Tagihan sudah dibayar sebagian";
    let f = fixture().await;
    let bill = bill(&f.app).await;
    let mut new = message(MsgKind::Tagihan, Some(f.ani), ANI, "isi-tagihan");
    new.bill_ids = Some(vec![bill]);
    // Neither a payment made before the message nor a cancelled one matters.
    payment(&f.app, f.admin, bill, now() - Duration::hours(1), "sah").await;
    payment(&f.app, f.admin, bill, now() + Duration::minutes(1), "batal").await;
    let fine = add(&f.app, new.clone()).await;
    run(&f.app, now()).await;
    assert_eq!(stored(&f.app, fine).await.status, "terkirim");

    let id = add(&f.app, new.clone()).await;
    payment(&f.app, f.admin, bill, now() + Duration::minutes(2), "sah").await;
    f.app.login("admin", "rahasia123").await;
    save(&f.app, f.admin, |form| form.mode = "manual".to_owned()).await;
    let page = f.app.get("/wa/kirim").await.body;
    assert!(page.contains(PARTLY), "{page}");
    assert!(page.contains("Keluarkan dari daftar") && !page.contains(">Buka WhatsApp</a>"));

    save(&f.app, f.admin, |form| form.mode = "api".to_owned()).await;
    assert_eq!(run(&f.app, now()).await, report(0, 0, 1, 0));
    assert_failed(&f.app, id, PARTLY).await;

    // Nor can it be tried again, even by a direct request.
    let res = f.app.post_form(&format!("/wa/kirim/{id}/ulang"), &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_failed(&f.app, id, PARTLY).await;
    assert!(!outbox::retry(&f.app.state.pool, f.admin, id).await.unwrap());

    // A bill paid in full comes first.
    sqlx::query("UPDATE bills SET status = 'lunas' WHERE id = ?")
        .bind(bill)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    assert_eq!(
        outbox::blocked_reason_in(&mut conn, id).await.unwrap(),
        Some("Tagihan sudah lunas atau dibatalkan")
    );
}

/// One unreadable row must not stop the rest of the queue.
#[tokio::test]
async fn unreadable_params_fail_that_message_only() {
    let f = fixture().await;
    let bad = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "rusak").await;
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "baik").await;
    sqlx::query("UPDATE wa_outbox SET params = 'bukan json' WHERE id = ?")
        .bind(bad)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    assert_eq!(run(&f.app, now()).await, report(1, 0, 1, 0));
    assert_failed(&f.app, bad, "Isi template tidak tersedia").await;
}

#[test]
fn request_bodies() {
    let text = Outgoing {
        to: ANI.to_owned(),
        content: Content::Text("Halo\nIbu".to_owned()),
    };
    assert_eq!(
        request_body(&text),
        serde_json::json!({
            "messaging_product": "whatsapp",
            "to": ANI,
            "type": "text",
            "text": { "body": "Halo\nIbu" },
        })
    );
    let template = Outgoing {
        to: ANI.to_owned(),
        content: Content::Template {
            name: "tagihan_pondok".to_owned(),
            lang: "id".to_owned(),
            params: vec!["Ani".to_owned(), "Ahmad".to_owned()],
        },
    };
    assert_eq!(
        request_body(&template),
        serde_json::json!({
            "messaging_product": "whatsapp",
            "to": ANI,
            "type": "template",
            "template": {
                "name": "tagihan_pondok",
                "language": { "code": "id" },
                "components": [{
                    "type": "body",
                    "parameters": [
                        { "type": "text", "text": "Ani" },
                        { "type": "text", "text": "Ahmad" },
                    ],
                }],
            },
        })
    );
}

/// What a stand-in for Meta on this machine saw: path, token and body.
type Seen = Arc<Mutex<Vec<(String, Option<String>, String)>>>;

/// Serves `answer` for every request and returns its address.
async fn server(
    answer: impl Fn(&str, &str) -> Response + Clone + Send + Sync + 'static,
) -> (String, Seen) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Seen::default();
    let (log, own) = (seen.clone(), base.clone());
    let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: String| {
        let token = headers
            .get(header::AUTHORIZATION)
            .map(|value| value.to_str().unwrap().to_owned());
        log.lock()
            .unwrap()
            .push((uri.path().to_owned(), token, body));
        let response = answer(uri.path(), &own);
        async move { response }
    });
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, seen)
}

fn reply(status: u16, body: impl Into<String>) -> Response {
    (StatusCode::from_u16(status).unwrap(), body.into()).into_response()
}

fn hello() -> Outgoing {
    Outgoing {
        to: ANI.to_owned(),
        content: Content::Text("Halo".to_owned()),
    }
}

/// The settings are read on every call, so they can be changed meanwhile.
#[tokio::test]
async fn graph_sends_with_the_current_settings() {
    let (base, seen) = server(|_, _| reply(200, r#"{"messages":[{"id":"wamid.1"}]}"#)).await;
    let app = TestApp::new().await;
    let graph = GraphTransport::with_base_url(app.state.pool.clone(), &format!("{base}/"));
    assert_eq!(
        graph.send(&hello()).await,
        Err(SendError::Retry("Pengaturan API belum lengkap".to_owned()))
    );
    assert!(seen.lock().unwrap().is_empty());

    let mut conn = app.state.pool.acquire().await.unwrap();
    for (key, value) in [
        ("wa_token", TOKEN),
        ("wa_app_secret", "rahasiaaplikasi"),
        ("wa_phone_number_id", "555"),
        ("wa_verify_token", "cek"),
    ] {
        app_settings::set_in(&mut conn, key, value).await.unwrap();
    }
    drop(conn);
    assert_eq!(graph.send(&hello()).await, Ok("wamid.1".to_owned()));
    let seen = seen.lock().unwrap();
    let (path, token, body) = &seen[0];
    assert_eq!(path, "/v26.0/555/messages");
    assert_eq!(token.as_deref(), Some(&*format!("Bearer {TOKEN}")));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(body).unwrap(),
        request_body(&hello())
    );
}

/// A transport with complete credentials, talking to `base`.
async fn graph(base: &str) -> (TestApp, GraphTransport) {
    let f = fixture().await;
    let graph = GraphTransport::with_base_url(f.app.state.pool.clone(), base);
    (f.app, graph)
}

#[tokio::test]
async fn graph_tells_retry_from_fatal() {
    let answers: Arc<Mutex<(u16, String)>> = Arc::default();
    let current = answers.clone();
    let (base, _) = server(move |_, _| {
        let (status, body) = current.lock().unwrap().clone();
        reply(status, body)
    })
    .await;
    let (_app, graph) = graph(&base).await;
    let send = async |status: u16, body: &str| {
        *answers.lock().unwrap() = (status, body.to_owned());
        graph.send(&hello()).await.unwrap_err()
    };
    let error = |code: u32, message: &str| {
        format!(r#"{{"error":{{"code":{code},"message":"{message}"}}}}"#)
    };

    assert_eq!(
        send(400, &error(132001, "Template name does not exist")).await,
        SendError::Fatal("(#132001) Template name does not exist".to_owned())
    );
    // Meta often puts the code in the text already.
    assert_eq!(
        send(401, &error(190, "(#190) Invalid token")).await,
        SendError::Account("(#190) Invalid token".to_owned())
    );
    assert!(matches!(send(401, "").await, SendError::Account(_)));
    for code in [190, 10, 200, 299, 368, 131031, 131042, 133010] {
        for status in [400, 403, 500] {
            assert!(
                matches!(
                    send(status, &error(code, "akun")).await,
                    SendError::Account(_)
                ),
                "{status} {code}"
            );
        }
    }
    for code in [9, 11, 199, 300] {
        assert!(
            matches!(send(403, &error(code, "lain")).await, SendError::Fatal(_)),
            "{code}"
        );
    }
    assert_eq!(
        send(404, "bukan json").await,
        SendError::Fatal("HTTP 404 dari Meta".to_owned())
    );
    for status in [408, 429, 500, 503] {
        assert!(
            matches!(send(status, "").await, SendError::Retry(_)),
            "{status}"
        );
    }
    for code in [130429, 131048, 131056, 80007] {
        assert!(
            matches!(send(400, &error(code, "limit")).await, SendError::Retry(_)),
            "{code}"
        );
    }
    assert!(matches!(send(200, "{}").await, SendError::Fatal(_)));
    // Accepted, but the answer is cut off or garbled: sent, the id unknown.
    *answers.lock().unwrap() = (200, "{\"messages\":[{\"id".to_owned());
    assert_eq!(graph.send(&hello()).await, Ok(String::new()));

    // Neither echoed back nor endless.
    let echo = error(1, &format!("token {TOKEN} {}", "x".repeat(1000)));
    let SendError::Fatal(text) = send(400, &echo).await else {
        panic!("not fatal");
    };
    assert!(!text.contains(TOKEN), "{text}");
    assert!(text.chars().count() <= 300, "{}", text.len());
}

#[tokio::test]
async fn graph_without_a_server_is_a_retry() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let (_app, graph) = graph(&base).await;
    let Err(SendError::Retry(text)) = graph.send(&hello()).await else {
        panic!("not a retry");
    };
    assert!(
        !text.contains(TOKEN) && !text.contains("127.0.0.1"),
        "{text}"
    );
}

#[tokio::test]
async fn graph_downloads_media_up_to_5_mb() {
    const LIMIT: usize = 5 * 1024 * 1024;
    let (other, other_seen) = server(|_, _| reply(200, "dari server lain")).await;
    let elsewhere = other.clone();
    let (base, seen) = server(move |path, own| {
        let meta = |to: &str| reply(200, format!(r#"{{"url":"{own}/berkas/{to}"}}"#));
        // Sent in pieces, without a Content-Length.
        let pieces = |size: usize| {
            let chunks = (0..size)
                .step_by(65536)
                .map(move |at| Ok::<_, std::io::Error>(vec![7u8; 65536.min(size - at)]));
            Body::from_stream(futures_util::stream::iter(chunks)).into_response()
        };
        match path.rsplit_once('/').unwrap() {
            ("/v26.0", id) => meta(id),
            ("/berkas", "pas") => pieces(LIMIT),
            ("/berkas", "besar") => pieces(LIMIT + 1),
            ("/berkas", "pindah") => {
                let location = format!("{elsewhere}/berkas/pindah");
                (StatusCode::FOUND, [(header::LOCATION, location)]).into_response()
            }
            _ => reply(404, ""),
        }
    })
    .await;
    let (_app, graph) = graph(&base).await;

    assert_eq!(
        graph.download_media("pas").await.map(|bytes| bytes.len()),
        Ok(LIMIT)
    );
    let token = format!("Bearer {TOKEN}");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|request| request.1.as_deref() == Some(token.as_str()))
    );
    assert_eq!(
        graph.download_media("besar").await,
        Err(SendError::Fatal("Berkas lebih dari 5 MB".to_owned()))
    );
    assert_eq!(
        graph.download_media("pindah").await,
        Ok(b"dari server lain".to_vec())
    );
    assert_eq!(other_seen.lock().unwrap()[0].1, None);
    // An id cannot name another path.
    let before = seen.lock().unwrap().len();
    assert!(matches!(
        graph.download_media("../me").await,
        Err(SendError::Fatal(_))
    ));
    assert_eq!(seen.lock().unwrap().len(), before);
}

#[tokio::test]
async fn fake_transport_media() {
    let app = TestApp::new().await;
    assert!(app.state.wa.download_media("1").await.is_err());
    app.wa.media(vec![1, 2, 3]);
    assert_eq!(app.state.wa.download_media("1").await, Ok(vec![1, 2, 3]));
}

#[tokio::test]
async fn graph_counts_a_broken_answer_after_2xx_as_sent() {
    let (base, _) = server(|_, _| {
        let pieces = [
            Ok(b"{\"messages\":".to_vec()),
            Err(std::io::Error::other("putus")),
        ];
        // The pause lets the status line go out before the connection breaks.
        let slowly = futures_util::stream::iter(pieces).then(|piece| async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            piece
        });
        Body::from_stream(slowly).into_response()
    })
    .await;
    let (_app, graph) = graph(&base).await;
    assert_eq!(graph.send(&hello()).await, Ok(String::new()));
}

fn account_error() -> SendError {
    SendError::Account("(#190) Token sudah kedaluwarsa.".to_owned())
}

const BANNER: &str = "Pengiriman WhatsApp berhenti sementara: (#190) Token sudah kedaluwarsa. \
                      Periksa pengaturan WhatsApp.";
const PAGES: [&str; 3] = ["/wa/kirim", "/wa/antrean", "/wa/pengaturan"];

async fn setting(app: &TestApp, key: &str) -> Option<String> {
    sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn account_errors_pause_instead_of_failing() {
    let f = fixture().await;
    let first = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "pertama").await;
    let second = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "kedua").await;
    f.app.wa.fail_next(1, account_error());
    let start = now() + Duration::seconds(5);
    assert_eq!(run(&f.app, start).await, report(0, 0, 0, 0));
    for id in [first, second] {
        let row = stored(&f.app, id).await;
        assert_eq!((row.status.as_str(), row.attempts), ("menunggu", 0));
        assert!(row.next_attempt_at <= db::timestamp(start).unwrap());
    }
    let clocks: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM wa_outbox WHERE first_attempt_at IS NOT NULL")
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap();
    assert_eq!(clocks, 0);
    assert_eq!(
        setting(&f.app, "wa_paused_until").await,
        Some(db::timestamp(start + Duration::minutes(15)).unwrap())
    );

    // Nothing is tried during the pause, which is kept in the database.
    let during = start + Duration::minutes(14);
    assert_eq!(run(&f.app, during).await, report(0, 0, 0, 0));
    assert!(f.app.wa.sent().is_empty());

    f.app.login("admin", "rahasia123").await;
    for path in PAGES {
        let page = f.app.get(path).await.body;
        assert!(page.contains(BANNER), "{path}: {page}");
    }

    let after = start + Duration::minutes(15);
    assert_eq!(run(&f.app, after).await, report(2, 0, 0, 0));
    assert_eq!(setting(&f.app, "wa_account_error").await, None);
    assert_eq!(setting(&f.app, "wa_paused_until").await, None);
    for path in PAGES {
        assert!(!f.app.get(path).await.body.contains("berhenti sementara"));
    }
}

#[tokio::test]
async fn saving_the_settings_ends_the_pause() {
    let f = fixture().await;
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    f.app.wa.fail_next(1, account_error());
    let start = now() + Duration::seconds(5);
    run(&f.app, start).await;
    save(&f.app, f.admin, |_| {}).await;
    assert_eq!(setting(&f.app, "wa_account_error").await, None);
    assert_eq!(run(&f.app, start).await, report(1, 0, 0, 0));
}

/// The PC clock was set back.
#[tokio::test]
async fn a_pause_or_delay_far_ahead_is_over() {
    let f = fixture().await;
    let far = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "jauh").await;
    let near = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "dekat").await;
    let start = now() + Duration::seconds(5);
    for (id, minutes) in [(far, 62), (near, 61)] {
        sqlx::query("UPDATE wa_outbox SET next_attempt_at = ? WHERE id = ?")
            .bind(db::timestamp(start + Duration::minutes(minutes)).unwrap())
            .bind(id)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
    }
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    let until = db::timestamp(start + Duration::minutes(16)).unwrap();
    app_settings::set_in(&mut conn, "wa_paused_until", &until)
        .await
        .unwrap();
    drop(conn);
    assert_eq!(run(&f.app, start).await, report(1, 0, 0, 0));
    assert_eq!(all_said(&f.app), ["jauh"]);
}

async fn fail(app: &TestApp, id: i64) {
    sqlx::query(
        "UPDATE wa_outbox SET status = 'gagal', attempts = 3, last_error = 'salah', \
         queued_at = '2020-01-01T00:00:00Z', first_attempt_at = '2020-01-01T00:00:00Z' \
         WHERE id = ?",
    )
    .bind(id)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn retry_all_failed_messages() {
    const RETRY_ALL: &str = "/wa/kirim/ulang-semua";
    let f = fixture().await;
    let tagihan = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "tagihan").await;
    let hafalan = enqueue(&f.app, MsgKind::Hafalan, f.ani, ANI, "hafalan").await;
    let blocked = enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "diblokir").await;
    let waiting = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "menunggu").await;
    for id in [tagihan, hafalan, blocked] {
        fail(&f.app, id).await;
    }
    sqlx::query("UPDATE guardians SET wa_status = 'berhenti' WHERE id = ?")
        .bind(f.budi)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    let audits = "SELECT COUNT(*) FROM audit_log WHERE entity = 'wa_outbox'";
    let count = async || -> i64 {
        sqlx::query_scalar(audits)
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap()
    };

    // The treasurer only reaches the messages about money.
    f.app.login_as_bendahara().await;
    assert!(f.app.get("/wa/kirim").await.body.contains(RETRY_ALL));
    let res = f.app.post_form(RETRY_ALL, &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let to = res.headers[header::LOCATION].to_str().unwrap();
    assert!(
        f.app
            .get(to)
            .await
            .body
            .contains("1 pesan akan dicoba lagi")
    );
    let row = stored(&f.app, tagihan).await;
    assert_eq!((row.status.as_str(), row.attempts), ("menunggu", 0));
    assert_eq!(row.last_error, None);
    let (queued, first): (String, Option<String>) =
        sqlx::query_as("SELECT queued_at, first_attempt_at FROM wa_outbox WHERE id = ?")
            .bind(tagihan)
            .fetch_one(&f.app.state.pool)
            .await
            .unwrap();
    assert!(queued.as_str() > "2026" && first.is_none(), "{queued}");
    assert_eq!(stored(&f.app, hafalan).await.status, "gagal");
    assert_eq!(stored(&f.app, blocked).await.status, "gagal");
    assert_eq!(count().await, 1);

    f.app.login("admin", "rahasia123").await;
    f.app.post_form(RETRY_ALL, &[]).await;
    assert_eq!(stored(&f.app, hafalan).await.status, "menunggu");
    assert_eq!(stored(&f.app, blocked).await.status, "gagal");
    assert_eq!(stored(&f.app, waiting).await.status, "menunggu");
    assert_eq!(count().await, 2);
    // The single button still works beside it.
    fail(&f.app, hafalan).await;
    f.app
        .post_form(&format!("/wa/kirim/{hafalan}/ulang"), &[])
        .await;
    assert_eq!(stored(&f.app, hafalan).await.status, "menunggu");

    save(&f.app, f.admin, |form| form.mode = "manual".to_owned()).await;
    assert!(!f.app.get("/wa/kirim").await.body.contains(RETRY_ALL));
}

/// An admin marks the message as sent while it is on its way through the API:
/// its number is counted all the same, also without an id from Meta.
#[tokio::test]
async fn marked_manual_during_a_send_still_counts() {
    for answer in ["wamid.ok", ""] {
        let f = fixture().await;
        save(&f.app, f.admin, |form| form.daily_limit = "1".to_owned()).await;
        let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
        let transport = MarkedMeanwhile {
            pool: f.app.state.pool.clone(),
            admin: f.admin,
            id,
            answer: Ok(answer.to_owned()),
            claimed_until: Arc::default(),
        };
        worker::tick(&f.app.state.pool, &transport, now())
            .await
            .unwrap();
        enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "b").await;
        let later = now() + Duration::seconds(5);
        assert_eq!(run(&f.app, later).await, report(0, 0, 0, 1), "{answer:?}");
    }
}

#[tokio::test]
async fn a_failed_write_of_a_result_is_tried_again() {
    let f = fixture().await;
    let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    for sql in [
        "CREATE TABLE busy(n INTEGER)",
        "INSERT INTO busy VALUES (0)",
        "CREATE TRIGGER busy_twice BEFORE UPDATE OF wa_message_id ON wa_outbox BEGIN \
         UPDATE busy SET n = n + 1; \
         SELECT RAISE(FAIL, 'sibuk') WHERE (SELECT n FROM busy) <= 2; END",
    ] {
        sqlx::query(sql).execute(&f.app.state.pool).await.unwrap();
    }
    assert_eq!(run(&f.app, now()).await, report(1, 0, 0, 0));
    assert_eq!(stored(&f.app, id).await.status, "terkirim");
}

/// Queues a reply while the first message is being sent.
struct ReplyMeanwhile<'a> {
    app: &'a TestApp,
    said: Mutex<Vec<String>>,
}

impl Transport for ReplyMeanwhile<'_> {
    fn send<'a>(&'a self, outgoing: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async move {
            let first = self.said.lock().unwrap().is_empty();
            self.said.lock().unwrap().push(said(outgoing));
            if first {
                let reply = message(MsgKind::Balasan, None, ANI, "balasan");
                add(self.app, reply).await;
            }
            Ok("wamid.reply".to_owned())
        })
    }

    fn download_media<'a>(&'a self, _: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async { Err(SendError::Fatal("tidak dipakai".to_owned())) })
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }
}

#[tokio::test]
async fn a_new_reply_goes_ahead_of_waiting_messages() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.daily_limit = "1".to_owned()).await;
    inbox(&f.app, ANI, now()).await;
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "satu").await;
    enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "ditahan").await;
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "dua").await;
    let transport = ReplyMeanwhile {
        app: &f.app,
        said: Mutex::default(),
    };
    let done = worker::tick(&f.app.state.pool, &transport, now() + Duration::seconds(5))
        .await
        .unwrap();
    assert_eq!(done, report(3, 0, 0, 1));
    assert_eq!(*transport.said.lock().unwrap(), ["satu", "balasan", "dua"]);
}

/// Never answers: the program is stopped while the message is on its way.
struct Hangs(tokio::sync::Notify);

impl Transport for Hangs {
    fn send<'a>(&'a self, _: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async {
            self.0.notify_one();
            std::future::pending().await
        })
    }

    fn download_media<'a>(&'a self, _: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(std::future::pending())
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }
}

#[tokio::test]
async fn a_send_cut_off_is_sent_again_after_ten_minutes() {
    let f = fixture().await;
    let id = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "a").await;
    let start = now();
    let hangs = Hangs(tokio::sync::Notify::new());
    tokio::select! {
        _ = worker::tick(&f.app.state.pool, &hangs, start) => panic!("the tick ended"),
        () = hangs.0.notified() => {}
    }
    assert_eq!(stored(&f.app, id).await.status, "menunggu");
    for minutes in [0, 9] {
        let early = start + Duration::minutes(minutes);
        assert_eq!(run(&f.app, early).await, report(0, 0, 0, 0));
    }
    let after = start + Duration::minutes(10);
    assert_eq!(run(&f.app, after).await, report(1, 0, 0, 0));
}

/// Someone who is no longer the primary contact gets nothing about the santri,
/// not even what was queued before.
#[tokio::test]
async fn a_replaced_contact_gets_nothing_more() {
    const REPLACED: &str = "Kontak utama santri sudah diganti";
    for change in [
        "DELETE FROM santri_guardians WHERE guardian_id = ?",
        "UPDATE santri_guardians SET is_primary = 0 WHERE guardian_id = ?",
    ] {
        let f = fixture().await;
        let bill = enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "tagihan").await;
        let recap = enqueue(&f.app, MsgKind::Hafalan, f.ani, ANI, "hafalan").await;
        enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "budi").await;
        sqlx::query(change)
            .bind(f.ani)
            .execute(&f.app.state.pool)
            .await
            .unwrap();
        assert_eq!(run(&f.app, now()).await, report(1, 0, 2, 0));
        assert_eq!(all_said(&f.app), ["budi"]);
        assert_failed(&f.app, bill, REPLACED).await;
        assert_failed(&f.app, recap, REPLACED).await;
        let retried = outbox::retry_all(&f.app.state.pool, f.admin, false).await;
        assert_eq!(retried.unwrap().again, 0);
    }
}

/// What was sent while the PC clock was ahead does not fill the limit until
/// that time comes.
#[tokio::test]
async fn sends_dated_in_the_future_do_not_fill_the_limit() {
    let f = fixture().await;
    save(&f.app, f.admin, |form| form.daily_limit = "1".to_owned()).await;
    enqueue(&f.app, MsgKind::Tagihan, f.budi, BUDI, "budi").await;
    assert_eq!(run(&f.app, now()).await, report(1, 0, 0, 0));
    sqlx::query("UPDATE wa_outbox SET sent_at = ?")
        .bind(db::timestamp(now() + Duration::days(3)).unwrap())
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    enqueue(&f.app, MsgKind::Tagihan, f.ani, ANI, "ani").await;
    assert_eq!(run(&f.app, now()).await, report(1, 0, 0, 0));
    // That one does count.
    enqueue(&f.app, MsgKind::Tagihan, f.cici, CICI, "cici").await;
    assert_eq!(run(&f.app, now()).await, report(0, 0, 0, 1));
}
