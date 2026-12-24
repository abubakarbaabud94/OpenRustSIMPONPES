mod common;

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use common::TestApp;
use openrustsimponpes::finance::scheduler;
use openrustsimponpes::hafalan::rekap;
use openrustsimponpes::hafalan::settings::{self as hafalan_settings, Preset};
use openrustsimponpes::wa::notify;
use openrustsimponpes::wa::transport::{Outgoing, Transport, TransportFuture};
use openrustsimponpes::wa::worker;
use sqlx::AssertSqlSafe;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use time::{Date, Month};

const PASSWORD: &str = "rahasia123";
const ANI: &str = "6281234567890";

fn date(year: i32, month: Month, day: u8) -> Date {
    Date::from_calendar_date(year, month, day).unwrap()
}

fn january(day: u8) -> Date {
    date(2026, Month::January, day)
}

fn february(day: u8) -> Date {
    date(2026, Month::February, day)
}

/// Ahmad with Ani (primary, registered).
struct Fixture {
    app: TestApp,
    ustadz: i64,
    ahmad: i64,
}

async fn execute(app: &TestApp, sql: String) -> i64 {
    sqlx::query(AssertSqlSafe(sql))
        .execute(&app.state.pool)
        .await
        .unwrap()
        .last_insert_rowid()
}

async fn set(app: &TestApp, key: &str, value: &str) {
    execute(
        app,
        format!(
            "INSERT INTO app_settings(key, value) VALUES ('{key}', '{value}') \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value"
        ),
    )
    .await;
}

async fn guardian(app: &TestApp, santri: i64, number: &str, status: &str, primary: bool) {
    let id = execute(
        app,
        format!(
            "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) \
             VALUES ('Ani', '{number}', '{status}', '2026-01-01T00:00:00Z')"
        ),
    )
    .await;
    execute(
        app,
        format!(
            "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
             VALUES ({santri}, {id}, 'ibu', {})",
            i32::from(primary)
        ),
    )
    .await;
}

async fn fixture() -> Fixture {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", PASSWORD, &["admin"]).await;
    let ustadz = app.create_user("u1", PASSWORD, &["ustadz"]).await;
    hafalan_settings::apply_preset(&app.state.pool, admin, Preset::Dua)
        .await
        .unwrap();
    let ahmad = app.create_santri("001", "Ahmad", "L", None).await;
    guardian(&app, ahmad, ANI, "terdaftar", true).await;
    Fixture { app, ustadz, ahmad }
}

async fn weekly() -> Fixture {
    let f = fixture().await;
    set(&f.app, "wa_rekap", "mingguan").await;
    f
}

/// A counted setoran of `ayat` ayat of Al-Baqarah from `start`.
async fn setoran(f: &Fixture, on: Date, start: u16, ayat: u16) {
    let end = start + ayat - 1;
    execute(
        &f.app,
        format!(
            "INSERT INTO setoran(santri_id, recorded_on, ustadz_user_id, type_id, start_surah, \
             start_ayah, end_surah, end_ayah, grade_id, created_at) \
             SELECT {}, '{on}', {}, t.id, 2, {start}, 2, {end}, g.id, '2026-01-01T00:00:00Z' \
             FROM setoran_types t, setoran_grades g \
             WHERE t.adds = 1 AND g.name = 'Mumtaz' LIMIT 1",
            f.ahmad, f.ustadz
        ),
    )
    .await;
}

async fn run(f: &Fixture, today: Date) -> u32 {
    notify::hafalan_due(&f.app.state.pool, today).await.unwrap()
}

#[derive(Debug, sqlx::FromRow)]
struct Message {
    kind: String,
    priority: i64,
    status: String,
    to_number: String,
    body: String,
    params: String,
    dedupe_key: String,
    santri_id: Option<i64>,
}

impl Message {
    fn params(&self) -> Vec<String> {
        serde_json::from_str(&self.params).unwrap()
    }
}

async fn messages(app: &TestApp) -> Vec<Message> {
    sqlx::query_as(
        "SELECT kind, priority, status, to_number, body, params, dedupe_key, santri_id \
         FROM wa_outbox ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

/// The period of each message, in order.
async fn periods(app: &TestApp) -> Vec<String> {
    messages(app)
        .await
        .iter()
        .map(|message| message.params()[2].clone())
        .collect()
}

#[tokio::test]
async fn off_by_default() {
    let f = fixture().await;
    setoran(&f, january(7), 1, 5).await;
    assert_eq!(run(&f, january(12)).await, 0);
    assert_eq!(run(&f, february(1)).await, 0);
    assert!(messages(&f.app).await.is_empty());
}

#[tokio::test]
async fn weekly_on_monday() {
    let f = weekly().await;
    setoran(&f, january(4), 1, 2).await; // the week before
    setoran(&f, january(7), 10, 5).await;
    setoran(&f, january(12), 20, 3).await; // today
    assert_eq!(run(&f, january(12)).await, 1);
    let found = messages(&f.app).await;
    let message = &found[0];
    assert_eq!(message.kind, "hafalan");
    assert_eq!(message.priority, 4);
    assert_eq!(message.status, "menunggu");
    assert_eq!(message.to_number, ANI);
    assert_eq!(
        message.dedupe_key,
        format!("hafalan:{}:2026-01-05", f.ahmad)
    );
    let total = rekap::total(&f.app.state.pool, f.ahmad)
        .await
        .unwrap()
        .label();
    assert!(total.contains("10 ayat"), "{total}");
    let params = message.params();
    assert_eq!(
        params,
        [
            "Ani",
            "Ahmad",
            "minggu 5 Januari – 11 Januari 2026",
            "1",
            "5",
            total.as_str()
        ]
    );
    assert_eq!(
        message.body,
        format!(
            "Assalamu'alaikum Ani. Rekap hafalan Ahmad minggu 5 Januari – 11 Januari 2026: \
             1 setoran, 5 ayat disetor. Total hafalan {total}. \
             Jazakumullah khairan."
        )
    );
    assert_eq!(run(&f, january(12)).await, 0);
    assert_eq!(messages(&f.app).await.len(), 1);
}

#[tokio::test]
async fn both_ends_of_the_week_count() {
    let f = weekly().await;
    setoran(&f, january(5), 1, 2).await;
    setoran(&f, january(11), 10, 3).await;
    assert_eq!(run(&f, january(12)).await, 1);
    let params = messages(&f.app).await[0].params();
    assert_eq!(params[3..5], ["2", "5"]);
}

#[tokio::test]
async fn catch_up_within_six_days() {
    let f = weekly().await;
    assert_eq!(run(&f, january(14)).await, 1);
    assert_eq!(run(&f, january(18)).await, 0);
    assert_eq!(run(&f, january(19)).await, 1);
    assert_eq!(
        periods(&f.app).await,
        [
            "minggu 5 Januari – 11 Januari 2026",
            "minggu 12 Januari – 18 Januari 2026"
        ]
    );
}

#[tokio::test]
async fn monthly_first() {
    let f = fixture().await;
    set(&f.app, "wa_rekap", "bulanan").await;
    setoran(&f, date(2025, Month::December, 31), 1, 1).await;
    setoran(&f, january(1), 10, 2).await;
    setoran(&f, january(31), 20, 3).await;
    setoran(&f, february(1), 30, 4).await;
    assert_eq!(run(&f, february(1)).await, 1);
    let found = messages(&f.app).await;
    assert_eq!(found[0].params()[2..5], ["bulan Januari 2026", "2", "5"]);
    assert_eq!(
        found[0].dedupe_key,
        format!("hafalan:{}:2026-01-01:bulanan", f.ahmad)
    );
    assert_eq!(run(&f, february(1)).await, 0);
    assert_eq!(run(&f, february(2)).await, 0);
}

#[tokio::test]
async fn monthly_catch_up_ends_after_the_seventh() {
    let f = fixture().await;
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, february(8)).await, 0);
    assert_eq!(run(&f, january(31)).await, 0);
    assert_eq!(run(&f, february(7)).await, 1);
    assert_eq!(periods(&f.app).await, ["bulan Januari 2026"]);
}

#[tokio::test]
async fn switching_the_frequency_neither_skips_nor_repeats() {
    let f = weekly().await;
    assert_eq!(run(&f, february(2)).await, 1);
    // January has not had its monthly recap, although a run was made since.
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, february(3)).await, 1);
    // The week was done before the change.
    set(&f.app, "wa_rekap", "mingguan").await;
    assert_eq!(run(&f, february(4)).await, 0);
    set(&f.app, "wa_rekap", "mati").await;
    assert_eq!(run(&f, february(4)).await, 0);
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, february(5)).await, 0);
    assert_eq!(
        periods(&f.app).await,
        ["minggu 26 Januari – 1 Februari 2026", "bulan Januari 2026"]
    );
}

/// June 2026 begins on a Monday, so a week and the month begin on the same day.
#[tokio::test]
async fn a_week_and_a_month_that_begin_together_are_both_sent() {
    let f = weekly().await;
    assert_eq!(run(&f, date(2026, Month::June, 8)).await, 1);
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, date(2026, Month::July, 1)).await, 1);
    assert_eq!(
        periods(&f.app).await,
        ["minggu 1 Juni – 7 Juni 2026", "bulan Juni 2026"]
    );
}

#[tokio::test]
async fn only_registered_primary() {
    let f = weekly().await;
    let without = f.app.create_santri("002", "Budi", "L", None).await;
    let unregistered = f.app.create_santri("003", "Citra", "P", None).await;
    guardian(&f.app, unregistered, "6281234567891", "belum", true).await;
    let secondary = f.app.create_santri("004", "Dewi", "P", None).await;
    guardian(&f.app, secondary, "6281234567892", "terdaftar", false).await;
    let stopped = f.app.create_santri("005", "Eka", "P", None).await;
    guardian(&f.app, stopped, "6281234567893", "berhenti", true).await;
    let gone = f.app.create_santri("006", "Fajar", "L", None).await;
    guardian(&f.app, gone, "6281234567894", "terdaftar", true).await;
    execute(
        &f.app,
        format!("UPDATE santri SET status = 'keluar' WHERE id = {gone}"),
    )
    .await;
    assert!(without > 0);
    assert_eq!(run(&f, january(12)).await, 1);
    let found = messages(&f.app).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].to_number, ANI);
}

#[tokio::test]
async fn wording() {
    let f = weekly().await;
    assert_eq!(run(&f, january(12)).await, 1);
    let body = &messages(&f.app).await[0].body;
    assert!(body.contains("0 setoran, 0 ayat disetor."), "{body}");
    assert!(!body.contains("ayat baru"), "{body}");
}

#[tokio::test]
async fn an_impossible_year_does_nothing() {
    let f = weekly().await;
    assert_eq!(run(&f, date(1970, Month::January, 5)).await, 0);
    assert_eq!(run(&f, date(2101, Month::January, 3)).await, 0);
    assert!(messages(&f.app).await.is_empty());
    assert_eq!(run(&f, january(12)).await, 1);
}

#[tokio::test]
async fn two_runs_at_once_queue_once() {
    let f = weekly().await;
    let (a, b) = tokio::join!(run(&f, january(12)), run(&f, january(12)));
    assert_eq!(a + b, 1);
    assert_eq!(messages(&f.app).await.len(), 1);
}

#[tokio::test]
async fn summary_between_stops_at_its_end() {
    let f = fixture().await;
    setoran(&f, january(7), 1, 5).await;
    setoran(&f, january(12), 20, 3).await;
    let pool = &f.app.state.pool;
    let found = rekap::summary_between(pool, f.ahmad, january(5), january(7))
        .await
        .unwrap();
    assert_eq!((found.setoran, found.new_ayat), (1, 5));
    assert_eq!(found.total.ayat, 8);
    let since = rekap::summary_since(pool, f.ahmad, january(5))
        .await
        .unwrap();
    assert_eq!((since.setoran, since.new_ayat), (2, 8));
}

#[tokio::test]
async fn manual_mode_leaves_them_to_the_admin() {
    let f = weekly().await;
    assert_eq!(run(&f, january(12)).await, 1);
    f.app.login("admin", PASSWORD).await;
    let res = f.app.get("/wa/kirim").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("ayat disetor"), "{}", res.body);
    f.app.login_as_bendahara().await;
    let res = f.app.get("/wa/kirim").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.body.contains("ayat disetor"), "{}", res.body);
}

/// A bill is due on any day of the month from the first.
async fn monthly_fee(app: &TestApp) {
    execute(
        app,
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES ('SPP', 300000, 'bulanan', '2026-01-01T00:00:00Z')"
            .to_owned(),
    )
    .await;
    set(app, "billing_day", "1").await;
}

async fn bills(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM bills")
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_scheduler_makes_bills_and_recaps() {
    let f = weekly().await;
    monthly_fee(&f.app).await;
    scheduler::run_once(&f.app.state.pool, january(12)).await;
    assert_eq!(bills(&f.app).await, 1);
    assert_eq!(periods(&f.app).await.len(), 2); // the bill's message and the recap
}

#[tokio::test]
async fn failing_bills_do_not_stop_the_recap() {
    let f = weekly().await;
    monthly_fee(&f.app).await;
    execute(&f.app, "ALTER TABLE fee_types RENAME TO gone".to_owned()).await;
    scheduler::run_once(&f.app.state.pool, january(12)).await;
    let found = messages(&f.app).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, "hafalan");
}

#[tokio::test]
async fn a_failing_recap_does_not_stop_the_bills() {
    let f = weekly().await;
    monthly_fee(&f.app).await;
    execute(&f.app, "ALTER TABLE setoran RENAME TO gone".to_owned()).await;
    scheduler::run_once(&f.app.state.pool, january(12)).await;
    assert_eq!(bills(&f.app).await, 1);
    assert_eq!(messages(&f.app).await.len(), 1);
}

#[tokio::test]
async fn the_settings_page_says_when_the_first_recap_is_made() {
    let f = fixture().await;
    f.app.login("admin", PASSWORD).await;
    let res = f.app.get("/wa/pengaturan").await;
    for text in [
        "Saat dinyalakan, rekap periode terakhir langsung dibuat bila belum pernah dibuat.",
        "tanggal 1 sampai 7",
    ] {
        assert!(res.body.contains(text), "{text}: {}", res.body);
    }
}

/// 2.000 santri, each with a registered primary contact, and 300.000 setoran.
#[tokio::test]
async fn volume() {
    let f = weekly().await;
    let ustadz = f.ustadz;
    let mut tx = f
        .app
        .state
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap();
    let statements = [
        "DELETE FROM santri_guardians".to_owned(),
        "DELETE FROM santri".to_owned(),
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO santri(id, nis, full_name, gender, created_at, updated_at) \
         SELECT i, printf('%05d', i), printf('Santri %05d', i), 'L', \
         '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z' FROM n"
            .to_owned(),
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO guardians(id, full_name, wa_number, wa_status, created_at) \
         SELECT 1000 + i, printf('Wali %05d', i), printf('628%09d', i), 'terdaftar', \
         '2025-01-01T00:00:00Z' FROM n"
            .to_owned(),
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         SELECT id, 1000 + id, 'ibu', 1 FROM santri"
            .to_owned(),
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 299999) \
             INSERT INTO setoran(santri_id, recorded_on, ustadz_user_id, type_id, start_surah, \
             start_ayah, end_surah, end_ayah, grade_id, created_at) \
             SELECT 1 + i % 2000, date('2026-01-11', '-' || (i / 2000 % 365) || ' days'), \
             {ustadz}, 1, 2, i % 280 + 1, 2, i % 280 + 6, 1, '2025-01-01T00:00:00Z' FROM n"
        ),
    ];
    for sql in statements {
        sqlx::query(AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let start = Instant::now();
    assert_eq!(run(&f, january(12)).await, 2000);
    let taken = start.elapsed();
    println!("hafalan_due for 2000 santri: {taken:?}");
    // Only to catch a mistake that grows with the square of the santri.
    assert!(taken < Duration::from_secs(30), "{taken:?}");
    let params = messages(&f.app).await[0].params();
    assert_eq!(params[3..5], ["7", "42"]);

    // The next week, every one of them replaces an unsent recap.
    let start = Instant::now();
    assert_eq!(run(&f, january(19)).await, 2000);
    let taken = start.elapsed();
    println!("hafalan_due replacing 2000 recaps: {taken:?}");
    assert!(taken < Duration::from_secs(30), "{taken:?}");
    let replaced = "SELECT COUNT(*) FROM wa_outbox WHERE status = 'manual'";
    let replaced: i64 = sqlx::query_scalar(replaced)
        .fetch_one(&f.app.state.pool)
        .await
        .unwrap();
    assert_eq!(replaced, 2000);
}

/// Status, reason and whether it was sent of each recap, in order.
async fn states(app: &TestApp) -> Vec<(String, Option<String>, Option<String>)> {
    sqlx::query_as("SELECT status, last_error, sent_at FROM wa_outbox ORDER BY id")
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

async fn statuses(app: &TestApp) -> Vec<String> {
    states(app).await.into_iter().map(|(s, ..)| s).collect()
}

const REPLACED: &str = "Diganti rekap yang lebih baru";

#[tokio::test]
async fn a_newer_recap_replaces_the_unsent_ones() {
    let f = weekly().await;
    assert_eq!(run(&f, january(5)).await, 1);
    assert_eq!(run(&f, january(12)).await, 1);
    execute(
        &f.app,
        "UPDATE wa_outbox SET status = 'gagal', last_error = 'x' WHERE id = 2".to_owned(),
    )
    .await;
    // Another kind of message for the same number stays.
    execute(
        &f.app,
        format!(
            "INSERT INTO wa_outbox(kind, priority, to_number, body, next_attempt_at, queued_at, \
             created_at) VALUES ('tagihan', 3, '{ANI}', 't', '2026-01-01T00:00:00Z', \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"
        ),
    )
    .await;
    assert_eq!(run(&f, january(19)).await, 1);
    let replaced = ("manual".to_owned(), Some(REPLACED.to_owned()), None);
    let waiting = ("menunggu".to_owned(), None, None);
    assert_eq!(
        states(&f.app).await,
        [replaced.clone(), replaced, waiting.clone(), waiting]
    );
}

#[tokio::test]
async fn sent_recaps_and_other_santri_are_left_alone() {
    let f = weekly().await;
    let budi = f.app.create_santri("002", "Budi", "L", None).await;
    guardian(&f.app, budi, "6281234567891", "terdaftar", true).await;
    assert_eq!(run(&f, january(5)).await, 2);
    execute(
        &f.app,
        "UPDATE wa_outbox SET status = 'terkirim' WHERE id = 1".to_owned(),
    )
    .await;
    // Budi gets no new one.
    execute(
        &f.app,
        format!("UPDATE santri SET status = 'keluar' WHERE id = {budi}"),
    )
    .await;
    assert_eq!(run(&f, january(12)).await, 1);
    assert_eq!(statuses(&f.app).await, ["terkirim", "menunggu", "menunggu"]);
}

#[tokio::test]
async fn an_older_period_never_replaces_a_newer_one() {
    let f = weekly().await;
    // The week ends on 1 February, the month before it.
    assert_eq!(run(&f, february(2)).await, 1);
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, february(3)).await, 1);
    assert_eq!(statuses(&f.app).await, ["menunggu", "menunggu"]);
}

#[tokio::test]
async fn weeks_and_months_replace_each_other() {
    let f = weekly().await;
    assert_eq!(run(&f, date(2026, Month::June, 8)).await, 1);
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, date(2026, Month::July, 1)).await, 1);
    assert_eq!(statuses(&f.app).await, ["manual", "menunggu"]);
    set(&f.app, "wa_rekap", "mingguan").await;
    assert_eq!(run(&f, date(2026, Month::July, 6)).await, 1);
    assert_eq!(statuses(&f.app).await, ["manual", "manual", "menunggu"]);
}

/// Makes the next recap while the worker is sending.
struct RecapWhileSending {
    pool: SqlitePool,
}

impl Transport for RecapWhileSending {
    fn send<'a>(&'a self, _: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async move {
            notify::hafalan_due(&self.pool, january(19)).await.unwrap();
            Ok("wamid.1".to_owned())
        })
    }

    fn download_media<'a>(&'a self, _: &'a str) -> TransportFuture<'a, Vec<u8>> {
        unimplemented!()
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { unimplemented!("not used by the worker") })
    }
}

#[tokio::test]
async fn a_recap_being_sent_is_left_alone() {
    let f = weekly().await;
    assert_eq!(run(&f, january(5)).await, 1);
    assert_eq!(run(&f, january(12)).await, 1);
    set(&f.app, "wa_mode", "api").await;
    set(&f.app, "wa_meta_hafalan", "rekap").await;
    // The first one was tried before, so it has an error; the second waits for
    // its next attempt and is replaced.
    let soon = OffsetDateTime::now_utc() + time::Duration::minutes(8);
    execute(
        &f.app,
        "UPDATE wa_outbox SET status = 'menunggu', attempts = 1, last_error = 'x', \
         next_attempt_at = '2000-01-01T00:00:00Z' WHERE id = 1"
            .to_owned(),
    )
    .await;
    execute(
        &f.app,
        format!(
            "UPDATE wa_outbox SET attempts = 4, last_error = 'x', next_attempt_at = '{}' \
             WHERE id = 2",
            openrustsimponpes::db::timestamp(soon).unwrap()
        ),
    )
    .await;
    let transport = RecapWhileSending {
        pool: f.app.state.pool.clone(),
    };
    let mut sent = 0;
    // The new one is queued during the first tick, after its time was taken. If
    // a second has passed by then, it is due only for the next tick.
    for _ in 0..2 {
        sent += worker::tick(&f.app.state.pool, &transport, OffsetDateTime::now_utc())
            .await
            .unwrap()
            .sent;
    }
    // The first and the new one; the first was not replaced while on its way.
    assert_eq!(sent, 2);
    assert_eq!(statuses(&f.app).await, ["terkirim", "manual", "terkirim"]);
}

#[tokio::test]
async fn done_early_on_monday_in_wit_stays_done_on_sunday_in_wib() {
    let f = weekly().await;
    assert_eq!(run(&f, january(12)).await, 1);
    assert_eq!(run(&f, january(11)).await, 0);
    assert_eq!(run(&f, january(12)).await, 0);
}

#[tokio::test]
async fn a_marker_in_the_future_is_ignored() {
    let f = weekly().await;
    set(&f.app, "wa_last_hafalan_mingguan", "2036-01-07").await;
    assert_eq!(run(&f, january(12)).await, 1);
    assert_eq!(run(&f, january(12)).await, 0);
}

#[tokio::test]
async fn across_a_new_year() {
    let f = weekly().await;
    setoran(&f, date(2026, Month::December, 28), 1, 2).await;
    setoran(&f, date(2027, Month::January, 3), 10, 3).await;
    assert_eq!(run(&f, date(2027, Month::January, 4)).await, 1);
    set(&f.app, "wa_rekap", "bulanan").await;
    assert_eq!(run(&f, date(2027, Month::January, 4)).await, 1);
    let found = messages(&f.app).await;
    assert_eq!(
        found[0].params()[2..5],
        ["minggu 28 Desember – 3 Januari 2027", "2", "5"]
    );
    assert_eq!(found[1].params()[2..5], ["bulan Desember 2026", "1", "2"]);
}

#[tokio::test]
async fn february_in_a_leap_and_a_common_year() {
    for (year, last, label) in [
        (2026, 28, "bulan Februari 2026"),
        (2028, 29, "bulan Februari 2028"),
    ] {
        let f = fixture().await;
        set(&f.app, "wa_rekap", "bulanan").await;
        setoran(&f, date(year, Month::January, 31), 1, 1).await;
        setoran(&f, date(year, Month::February, 1), 10, 2).await;
        setoran(&f, date(year, Month::February, last), 20, 3).await;
        setoran(&f, date(year, Month::March, 1), 30, 4).await;
        assert_eq!(run(&f, date(year, Month::March, 1)).await, 1);
        assert_eq!(messages(&f.app).await[0].params()[2..5], [label, "2", "5"]);
    }
}

#[tokio::test]
async fn a_guardian_of_two_children_gets_two_messages() {
    let f = weekly().await;
    let budi = f.app.create_santri("002", "Budi", "L", None).await;
    execute(
        &f.app,
        format!(
            "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
             SELECT {budi}, id, 'ibu', 1 FROM guardians"
        ),
    )
    .await;
    assert_eq!(run(&f, january(12)).await, 2);
    let found = messages(&f.app).await;
    let children: Vec<String> = found.iter().map(|m| m.params()[1].clone()).collect();
    let about: Vec<Option<i64>> = found.iter().map(|m| m.santri_id).collect();
    assert_eq!(about, [Some(f.ahmad), Some(budi)]);
    assert_eq!(children, ["Ahmad", "Budi"]);
    assert!(found.iter().all(|message| message.to_number == ANI));
}

/// Runs the recap, and makes `change` after it has read what it needs and
/// before it writes: the write lock is held until then.
async fn run_with_change(f: &Fixture, change: &'static str) -> u32 {
    let pool = f.app.state.pool.clone();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let task = tokio::spawn({
        let pool = pool.clone();
        async move { notify::hafalan_due(&pool, january(12)).await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!task.is_finished());
    sqlx::query(change).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    task.await.unwrap()
}

#[tokio::test]
async fn berhenti_between_reading_and_writing() {
    let f = weekly().await;
    let queued = run_with_change(&f, "UPDATE guardians SET wa_status = 'berhenti'").await;
    assert_eq!(queued, 0);
    assert!(messages(&f.app).await.is_empty());
}

#[tokio::test]
async fn a_number_changed_between_reading_and_writing() {
    let f = weekly().await;
    let queued = run_with_change(&f, "UPDATE guardians SET wa_number = '6285700000000'").await;
    assert_eq!(queued, 1);
    assert_eq!(messages(&f.app).await[0].to_number, "6285700000000");
}
