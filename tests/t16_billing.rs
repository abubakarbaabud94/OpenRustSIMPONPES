mod common;

use axum::http::{StatusCode, header};
use common::TestApp;
use openrustsimponpes::finance::billing::{self, GenerateReport};
use openrustsimponpes::finance::bills::{self, Bill, BillFilter, BillSource, BillStatus};
use openrustsimponpes::finance::{clock, settings};
use time::{Date, Month};

const BUTTON: &str = "/keuangan/tagihan/buat-bulan-ini";
const LIST: &str = "/keuangan/tagihan";

fn date(year: i32, month: u8, day: u8) -> Date {
    Date::from_calendar_date(year, Month::try_from(month).unwrap(), day).unwrap()
}

async fn add_fee(app: &TestApp, name: &str, amount: i64, recurrence: &str) -> i64 {
    sqlx::query(
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES (?, ?, ?, '2027-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(amount)
    .bind(recurrence)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn add_spp(app: &TestApp) -> i64 {
    add_fee(app, "SPP", 300_000, "bulanan").await
}

async fn exec(app: &TestApp, sql: &'static str, id: i64) {
    sqlx::query(sql)
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

async fn set(app: &TestApp, key: &str, value: &str) {
    let mut conn = app.state.pool.acquire().await.unwrap();
    settings::set_in(&mut conn, key, value).await.unwrap();
}

async fn last(app: &TestApp) -> Option<String> {
    settings::get(&app.state.pool, "last_generated_period")
        .await
        .unwrap()
}

async fn count(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

/// Every bill, oldest first.
async fn all_bills(app: &TestApp) -> Vec<Bill> {
    let (mut rows, _) = bills::list(&app.state.pool, &BillFilter::default())
        .await
        .unwrap();
    rows.sort_by_key(|bill| bill.id);
    rows
}

/// The periods of all bills, in the order they were made.
async fn periods(app: &TestApp) -> Vec<String> {
    all_bills(app).await.into_iter().map(|b| b.period).collect()
}

async fn run(app: &TestApp, today: Date) -> Vec<(String, GenerateReport)> {
    billing::generate_due(&app.state.pool, today).await.unwrap()
}

fn ran(result: &[(String, GenerateReport)]) -> Vec<&str> {
    result.iter().map(|(period, _)| period.as_str()).collect()
}

async fn this_period(app: &TestApp) -> (Date, String) {
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap());
    (today, clock::period_of(today))
}

/// Presses the button and returns the list page it leads to.
async fn press(app: &TestApp) -> String {
    let res = app.post_form(BUTTON, &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    let to = res.headers[header::LOCATION].to_str().unwrap();
    assert!(to.starts_with(LIST), "{to}");
    app.get(to).await.body
}

#[tokio::test]
async fn generates_on_billing_day() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    set(&app, "billing_day", "5").await;
    app.create_santri("001", "Aisyah", "P", None).await;
    app.create_santri("002", "Budi", "L", None).await;

    assert!(run(&app, date(2027, 1, 4)).await.is_empty());
    assert!(all_bills(&app).await.is_empty());
    assert_eq!(last(&app).await, None);

    let result = run(&app, date(2027, 1, 5)).await;
    assert_eq!(ran(&result), ["2027-01"]);
    assert_eq!(result[0].1.created, 2);
    let bills = all_bills(&app).await;
    assert_eq!(bills.len(), 2);
    for bill in &bills {
        assert_eq!(bill.title, "SPP Januari 2027");
        assert_eq!(bill.period, "2027-01");
        assert_eq!(bill.amount, 300_000);
        assert_eq!(bill.source, BillSource::Otomatis);
    }
    assert_eq!(last(&app).await.as_deref(), Some("2027-01"));
}

#[tokio::test]
async fn idempotent_same_day() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    for _ in 0..3 {
        run(&app, date(2027, 1, 5)).await;
    }
    assert_eq!(all_bills(&app).await.len(), 1);
    let sql = "SELECT COUNT(*) FROM audit_log WHERE action = 'generate'";
    assert_eq!(count(&app, sql).await, 1);
}

#[tokio::test]
async fn catches_up_missed_months() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    run(&app, date(2027, 1, 10)).await;

    let result = run(&app, date(2027, 4, 10)).await;
    assert_eq!(ran(&result), ["2027-02", "2027-03", "2027-04"]);
    assert_eq!(
        periods(&app).await,
        ["2027-01", "2027-02", "2027-03", "2027-04"]
    );
    assert_eq!(last(&app).await.as_deref(), Some("2027-04"));
}

#[tokio::test]
async fn catches_up_before_this_months_billing_day() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    set(&app, "billing_day", "5").await;
    set(&app, "last_generated_period", "2026-11").await;
    app.create_santri("001", "Aisyah", "P", None).await;

    let result = run(&app, date(2027, 2, 4)).await;
    assert_eq!(ran(&result), ["2026-12", "2027-01"]);
    assert_eq!(last(&app).await.as_deref(), Some("2027-01"));
}

#[tokio::test]
async fn catch_up_limited_to_12() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    set(&app, "last_generated_period", "2025-01").await;

    run(&app, date(2027, 4, 10)).await;
    let made = periods(&app).await;
    assert_eq!(made.len(), 12);
    assert_eq!(made[0], "2026-05");
    assert_eq!(made[11], "2027-04");
}

#[tokio::test]
async fn first_run_only_current_period() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    let result = run(&app, date(2027, 4, 10)).await;
    assert_eq!(ran(&result), ["2027-04"]);
    assert_eq!(periods(&app).await, ["2027-04"]);
}

#[tokio::test]
async fn invalid_last_period_counts_as_never_generated() {
    for stored in [
        "", "2027-13", "2027-1", "kemarin", "0001-01", "1999-12", "2101-01", "10000-01",
    ] {
        let app = TestApp::new().await;
        add_spp(&app).await;
        app.create_santri("001", "Aisyah", "P", None).await;
        set(&app, "last_generated_period", stored).await;
        let result = run(&app, date(2027, 4, 10)).await;
        assert_eq!(ran(&result), ["2027-04"], "{stored:?}");
        assert_eq!(last(&app).await.as_deref(), Some("2027-04"), "{stored:?}");
    }
}

#[tokio::test]
async fn never_moves_backwards_and_ignores_an_impossible_clock() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    set(&app, "last_generated_period", "2027-06").await;
    assert!(run(&app, date(2027, 4, 10)).await.is_empty());
    assert_eq!(last(&app).await.as_deref(), Some("2027-06"));

    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    assert!(run(&app, date(1970, 1, 10)).await.is_empty());
    assert!(run(&app, date(2101, 1, 10)).await.is_empty());
    assert!(all_bills(&app).await.is_empty());
    assert_eq!(last(&app).await, None);
}

#[tokio::test]
async fn skips_inactive_types_and_non_active_santri_and_sekali_types() {
    let app = TestApp::new().await;
    let spp = add_spp(&app).await;
    let old = add_fee(&app, "Katering", 100_000, "bulanan").await;
    exec(&app, "UPDATE fee_types SET active = 0 WHERE id = ?", old).await;
    add_fee(&app, "Pangkal", 500_000, "sekali").await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let gone = app.create_santri("002", "Budi", "L", None).await;
    exec(
        &app,
        "UPDATE santri SET status = 'keluar' WHERE id = ?",
        gone,
    )
    .await;

    run(&app, date(2027, 1, 10)).await;
    let bills = all_bills(&app).await;
    assert_eq!(bills.len(), 1);
    assert_eq!((bills[0].santri_id, bills[0].fee_type_id), (santri, spp));
}

#[tokio::test]
async fn respects_scope_and_discounts() {
    let app = TestApp::new().await;
    let fee = add_fee(&app, "Seragam", 450_000, "bulanan").await;
    exec(&app, "UPDATE fee_types SET gender = 'P' WHERE id = ?", fee).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let free = app.create_santri("002", "Fatimah", "P", None).await;
    app.create_santri("003", "Budi", "L", None).await;
    for (id, kind, value) in [(santri, "nominal", 50_000), (free, "persen", 100)] {
        sqlx::query(
            "INSERT INTO discounts(santri_id, fee_type_id, kind, value, reason, created_at) \
             VALUES (?, ?, ?, ?, 'Yatim', '2027-01-01T00:00:00Z')",
        )
        .bind(id)
        .bind(fee)
        .bind(kind)
        .bind(value)
        .execute(&app.state.pool)
        .await
        .unwrap();
    }

    let result = run(&app, date(2027, 1, 10)).await;
    let report = &result[0].1;
    assert_eq!(
        (report.created, report.exempt, report.skipped_scope),
        (1, 1, 1)
    );
    let bills = all_bills(&app).await;
    assert_eq!(bills.len(), 1);
    assert_eq!(bills[0].santri_id, santri);
    assert_eq!(bills[0].gross_amount, 450_000);
    assert_eq!(bills[0].amount, 400_000);
}

#[tokio::test]
async fn cancelled_bill_stays_cancelled_and_codes_stay_unique() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    add_spp(&app).await;
    add_fee(&app, "Makan", 200_000, "bulanan").await;
    app.create_santri("001", "Aisyah", "P", None).await;
    let (today, _) = this_period(&app).await;
    run(&app, today).await;
    let first = all_bills(&app).await;
    bills::cancel(&app.state.pool, user, first[0].id, "Salah")
        .await
        .unwrap();

    let list = press(&app).await;
    assert!(list.contains("0 tagihan dibuat, 2 sudah ada"), "{list}");
    let after = all_bills(&app).await;
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].status, BillStatus::Batal);
    let sql = "SELECT COUNT(DISTINCT unique_code) FROM bills";
    assert_eq!(count(&app, sql).await, 2);
}

#[tokio::test]
async fn button_generates_for_new_santri() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    let (today, period) = this_period(&app).await;
    run(&app, today).await;
    let new = app.create_santri("002", "Budi", "L", None).await;

    let page = app.get(LIST).await;
    assert!(page.body.contains(BUTTON), "{}", page.body);
    assert!(page.body.contains("Buat tagihan bulan ini"));

    let list = press(&app).await;
    assert!(list.contains("1 tagihan dibuat, 1 sudah ada"), "{list}");
    let bills = all_bills(&app).await;
    assert_eq!(bills.len(), 2);
    assert_eq!(bills[1].santri_id, new);
    assert_eq!(bills[1].period, period);
    assert_eq!(bills[1].source, BillSource::Otomatis);
    let by = "SELECT created_by FROM bills ORDER BY id DESC LIMIT 1";
    assert_eq!(count(&app, by).await, user);
}

/// The button's run on a chosen date. The years used with it are long past, so
/// the real clock never meets them.
async fn button_run(app: &TestApp, user: i64, today: Date) -> anyhow::Result<GenerateReport> {
    billing::generate_current(&app.state.pool, user, today).await
}

#[tokio::test]
async fn button_ignores_billing_day_and_keeps_later_period() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    set(&app, "billing_day", "28").await;
    assert!(run(&app, date(2001, 3, 2)).await.is_empty());

    let report = button_run(&app, user, date(2001, 3, 2)).await.unwrap();
    assert_eq!(report.created, 1);
    assert_eq!(periods(&app).await, ["2001-03"]);
    assert_eq!(last(&app).await.as_deref(), Some("2001-03"));

    set(&app, "last_generated_period", "2099-12").await;
    button_run(&app, user, date(2001, 4, 2)).await.unwrap();
    assert_eq!(periods(&app).await, ["2001-03", "2001-04"]);
    assert_eq!(last(&app).await.as_deref(), Some("2099-12"));
}

#[tokio::test]
async fn button_makes_up_missed_months_first() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    set(&app, "billing_day", "28").await;
    set(&app, "last_generated_period", "2000-12").await;

    let report = button_run(&app, user, date(2001, 3, 2)).await.unwrap();
    assert_eq!(report.created, 3);
    assert_eq!(report.existing, 0);
    assert_eq!(periods(&app).await, ["2001-01", "2001-02", "2001-03"]);
    assert_eq!(last(&app).await.as_deref(), Some("2001-03"));
}

#[tokio::test]
async fn pressing_the_button_bills_months_missed_until_now() {
    let app = TestApp::new().await;
    app.login_as_bendahara().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    let (today, current) = this_period(&app).await;
    // Months since year 0, to step back from the current one.
    let now = today.year() * 12 + i32::from(u8::from(today.month())) - 1;
    let ago = |n: i32| format!("{:04}-{:02}", (now - n) / 12, (now - n) % 12 + 1);
    set(&app, "last_generated_period", &ago(3)).await;

    let list = press(&app).await;
    assert!(list.contains("3 tagihan dibuat"), "{list}");
    assert_eq!(periods(&app).await, [ago(2), ago(1), current.clone()]);
    assert_eq!(last(&app).await.as_deref(), Some(current.as_str()));
}

#[tokio::test]
async fn button_refuses_an_impossible_clock() {
    const MESSAGE: &str = "Tanggal di komputer server tidak wajar. Periksa jam komputer.";
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    for today in [date(1970, 1, 10), date(2101, 1, 10)] {
        let error = button_run(&app, user, today).await.unwrap_err();
        assert_eq!(error.to_string(), MESSAGE);
    }
    assert!(all_bills(&app).await.is_empty());
    assert_eq!(last(&app).await, None);
    // Where the button leads after that refusal.
    let page = app.get(&format!("{LIST}?jam=1")).await;
    assert!(page.body.contains(MESSAGE), "{}", page.body);
}

#[tokio::test]
async fn button_is_for_finance_only() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    app.login("ustadz", "rahasia123").await;
    let res = app.post_form(BUTTON, &[]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert!(all_bills(&app).await.is_empty());
}

#[tokio::test]
async fn generation_audited() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    set(&app, "last_generated_period", "2000-12").await;
    run(&app, date(2001, 2, 10)).await;
    button_run(&app, user, date(2001, 3, 2)).await.unwrap();

    let rows: Vec<(Option<i64>, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT user_id, entity, entity_id, detail FROM audit_log \
         WHERE action = 'generate' ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    let expected = [
        (None, "2001-01", "otomatis"),
        (None, "2001-02", "otomatis"),
        (Some(user), "2001-03", "tombol"),
    ];
    for (row, (actor, period, source)) in rows.iter().zip(expected) {
        assert_eq!((row.0, row.1.as_str(), row.2), (actor, "bill", None));
        let detail: serde_json::Value = serde_json::from_str(&row.3).unwrap();
        assert_eq!(detail["period"], period);
        assert_eq!(detail["source"], source);
        assert_eq!(detail["created"], 1);
        assert_eq!(detail["existing"], 0);
        assert_eq!(detail["exempt"], 0);
        assert_eq!(detail["skipped_scope"], 0);
    }
}

#[tokio::test]
async fn catch_up_of_a_large_pondok_is_fast() {
    let app = TestApp::new().await;
    add_spp(&app).await;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO santri(id, nis, full_name, gender, created_at, updated_at) \
         SELECT i, 'N' || i, 'Santri ' || i, 'L', '2027-01-01T00:00:00Z', \
         '2027-01-01T00:00:00Z' FROM n",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    set(&app, "last_generated_period", "2027-01").await;

    let started = std::time::Instant::now();
    let result = run(&app, date(2027, 4, 10)).await;
    let elapsed = started.elapsed();
    println!("catch-up of 3 periods for 2000 santri: {elapsed:?}");
    assert_eq!(result.iter().map(|(_, r)| r.created).sum::<u64>(), 6000);
    // Only to catch a mistake that grows with the square of the santri: the
    // machines of the CI are slow.
    assert!(elapsed.as_secs_f64() < 30.0, "{elapsed:?}");
    let sql = "SELECT COUNT(DISTINCT unique_code) FROM bills";
    assert_eq!(count(&app, sql).await, 6000);
}

#[tokio::test]
async fn a_period_without_monthly_fees_is_not_marked_as_generated() {
    let app = TestApp::new().await;
    app.login_as_bendahara().await;
    app.create_santri("001", "Aisyah", "P", None).await;
    add_fee(&app, "Pangkal", 500_000, "sekali").await;
    let old = add_fee(&app, "Katering", 100_000, "bulanan").await;
    exec(&app, "UPDATE fee_types SET active = 0 WHERE id = ?", old).await;
    let (today, period) = this_period(&app).await;

    run(&app, today).await;
    press(&app).await;
    assert_eq!(last(&app).await, None);
    let sql = "SELECT COUNT(*) FROM audit_log WHERE action = 'generate'";
    assert_eq!(count(&app, sql).await, 0);

    // A fee added later that month is picked up by the next run.
    add_spp(&app).await;
    run(&app, today).await;
    assert_eq!(periods(&app).await, [period.as_str()]);
    assert_eq!(last(&app).await.as_deref(), Some(period.as_str()));
}

#[tokio::test]
async fn button_reports_used_up_codes() {
    const MESSAGE: &str = "Kode unik habis: lebih dari 9.999 tagihan belum lunas. \
                           Lunasi atau batalkan sebagian tagihan dulu.";
    let app = TestApp::new().await;
    app.login_as_bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    // One open bill for every code, inserted by one statement.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 9999) \
         INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, \
         status, unique_code, source, created_at) \
         SELECT ?, ?, 'L' || i, 'Lama', 1000, 1000, 'belum', i, 'manual', \
         '2027-01-01T00:00:00Z' FROM n",
    )
    .bind(santri)
    .bind(spp)
    .execute(&app.state.pool)
    .await
    .unwrap();

    let list = press(&app).await;
    assert!(list.contains(MESSAGE), "{list}");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM bills").await, 9999);
    assert_eq!(last(&app).await, None);
}

#[tokio::test]
async fn months_without_monthly_fees_are_never_billed_later() {
    let app = TestApp::new().await;
    let spp = add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    run(&app, date(2027, 1, 10)).await;

    exec(&app, "UPDATE fee_types SET active = 0 WHERE id = ?", spp).await;
    for month in [2, 3] {
        let result = run(&app, date(2027, month, 10)).await;
        assert_eq!(result[0].1, GenerateReport::default());
    }
    assert_eq!(last(&app).await.as_deref(), Some("2027-03"));
    let details: Vec<String> =
        sqlx::query_scalar("SELECT detail FROM audit_log WHERE action = 'generate' ORDER BY id")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(details.len(), 3);
    for detail in &details[1..] {
        let detail: serde_json::Value = serde_json::from_str(detail).unwrap();
        for key in ["created", "existing", "exempt", "skipped_scope"] {
            assert_eq!(detail[key], 0, "{detail}");
        }
    }

    exec(&app, "UPDATE fee_types SET active = 1 WHERE id = ?", spp).await;
    run(&app, date(2027, 4, 10)).await;
    assert_eq!(periods(&app).await, ["2027-01", "2027-04"]);
}
