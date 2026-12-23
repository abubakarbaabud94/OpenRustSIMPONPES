mod common;

use std::sync::Arc;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::bills::{
    self, Bill, BillSource, BillStatus, CreateOutcome, NewBill,
};
use openrustsimponpes::finance::payments::{self, Method, NewPayment, PaymentError};
use openrustsimponpes::finance::{clock, settings};
use time::{Date, Month};

/// A day that is in the past whenever the tests run.
const PAID_ON: &str = "2026-01-05";

async fn bendahara() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.login_as_bendahara().await;
    (app, id)
}

async fn add_spp(app: &TestApp) -> i64 {
    sqlx::query(
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES ('SPP', 300000, 'bulanan', '2026-01-01T00:00:00Z')",
    )
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn new_bill(app: &TestApp, santri: i64, fee: i64, period: &str) -> i64 {
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let outcome = bills::create_in(
        &mut tx,
        None,
        NewBill {
            santri_id: santri,
            fee_type_id: fee,
            period: period.to_owned(),
            title: format!("SPP {}", clock::period_label(period)),
            gross_amount: 300_000,
            source: BillSource::Manual,
            reissue_cancelled: false,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    match outcome {
        CreateOutcome::Created(id) => id,
        other => panic!("not created: {other:?}"),
    }
}

/// A logged-in bendahara, a santri and their SPP of Rp 300.000.
async fn with_bill() -> (TestApp, i64, i64, i64) {
    let (app, user) = bendahara().await;
    let fee = add_spp(&app).await;
    let santri = app
        .create_santri("001", "Aisyah", "P", Some("Kelas 1A"))
        .await;
    let bill = new_bill(&app, santri, fee, "2026-01").await;
    (app, user, santri, bill)
}

async fn bill(app: &TestApp, id: i64) -> Bill {
    bills::find(&app.state.pool, id).await.unwrap().unwrap()
}

async fn count(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn payment_count(app: &TestApp) -> i64 {
    count(app, "SELECT COUNT(*) FROM payments").await
}

async fn text(app: &TestApp, sql: &'static str, id: i64) -> String {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn receipt_no(app: &TestApp, id: i64) -> String {
    text(app, "SELECT receipt_no FROM payments WHERE id = ?", id).await
}

fn pay_path(bill: i64) -> String {
    format!("/bayar/tagihan/{bill}")
}

/// Posts the payment form; `extra` overrides and adds fields.
async fn pay(app: &TestApp, bill: i64, amount: &str, extra: &[(&str, &str)]) -> TestResponse {
    let mut fields = vec![
        ("amount", amount),
        ("method", "tunai"),
        ("paid_on", PAID_ON),
    ];
    for &(name, value) in extra {
        fields.retain(|(n, _)| *n != name);
        fields.push((name, value));
    }
    app.post_form(&pay_path(bill), &fields).await
}

/// The id of the payment the response redirects to.
fn paid_id(res: &TestResponse) -> i64 {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    let to = res.headers[header::LOCATION].to_str().unwrap();
    to.strip_prefix("/pembayaran/")
        .unwrap_or_else(|| panic!("{to}"))
        .parse()
        .unwrap()
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

/// The value of the hidden token field.
fn token_in(body: &str) -> String {
    let from = body.split(r#"name="form_token" value=""#).nth(1);
    let token = from.unwrap_or_else(|| panic!("{body}"));
    token.split('"').next().unwrap().to_owned()
}

fn new_payment(bill_id: i64, amount: i64, paid_on: Date) -> NewPayment {
    NewPayment {
        bill_id,
        amount,
        rounding_amount: 0,
        method: Method::Tunai,
        paid_on,
        proof_id: None,
        form_token: None,
        note: None,
    }
}

async fn record(app: &TestApp, user: i64, new: NewPayment) -> Result<i64, PaymentError> {
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let id = payments::record_in(&mut tx, user, new).await?;
    tx.commit().await.unwrap();
    Ok(id)
}

#[tokio::test]
async fn cash_full_payment() {
    let (app, user, _, id) = with_bill().await;

    let page = app.get(&pay_path(id)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(r#"value="300.000""#), "{}", page.body);
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap());
    assert!(page.body.contains(&format!(r#"value="{today}""#)));
    let token = token_in(&page.body);
    assert_eq!(token.len(), 32);
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    assert_ne!(token, token_in(&app.get(&pay_path(id)).await.body));

    let res = pay(&app, id, "300.000", &[("form_token", &token)]).await;
    let payment = paid_id(&res);
    assert_eq!(bill(&app, id).await.status, BillStatus::Lunas);
    assert_eq!(receipt_no(&app, payment).await, "KW-2026-000001");
    assert_eq!(count(&app, "SELECT received_by FROM payments").await, user);

    let summary = app.get(&format!("/pembayaran/{payment}")).await;
    assert_eq!(summary.status, StatusCode::OK);
    for wanted in ["Rp 300.000", "KW-2026-000001", "Cetak kuitansi"] {
        assert!(summary.body.contains(wanted), "{wanted}: {}", summary.body);
    }

    let detail: serde_json::Value = serde_json::from_str(
        &text(
            &app,
            "SELECT detail FROM audit_log WHERE entity = 'payment' AND action = 'create' \
             AND entity_id = ?",
            payment,
        )
        .await,
    )
    .unwrap();
    assert_eq!(
        detail,
        serde_json::json!({
            "bill_id": id,
            "amount": 300_000,
            "rounding": 0,
            "method": "tunai",
            "receipt_no": "KW-2026-000001",
        })
    );

    let res = app.get(&format!("/keuangan/tagihan/{id}")).await;
    assert!(res.body.contains("KW-2026-000001"), "{}", res.body);
    assert!(!res.body.contains(&pay_path(id)), "{}", res.body);
}

#[tokio::test]
async fn installments() {
    let (app, _, _, id) = with_bill().await;
    let code = bill(&app, id).await.unique_code;

    let detail = app.get(&format!("/keuangan/tagihan/{id}")).await;
    assert!(detail.body.contains(&pay_path(id)), "{}", detail.body);

    paid_id(&pay(&app, id, "100.000", &[]).await);
    let after = bill(&app, id).await;
    assert_eq!(after.status, BillStatus::Sebagian);
    assert_eq!(after.remaining(), 200_000);
    assert_eq!(after.unique_code, code);
    let page = app.get(&pay_path(id)).await;
    assert!(page.body.contains("Rp 200.000"), "{}", page.body);
    assert!(page.body.contains(r#"value="200.000""#), "{}", page.body);

    paid_id(&pay(&app, id, "Rp 200.000", &[]).await);
    assert_eq!(bill(&app, id).await.status, BillStatus::Lunas);

    assert_refused(&app.get(&pay_path(id)).await, "Tagihan ini sudah lunas");
    assert_refused(&pay(&app, id, "1000", &[]).await, "Tagihan ini sudah lunas");
    assert_eq!(payment_count(&app).await, 2);
}

#[tokio::test]
async fn overpay_cash_refused() {
    let (app, _, _, id) = with_bill().await;
    let res = pay(&app, id, "400.000", &[]).await;
    assert_refused(&res, "Nominal melebihi sisa tagihan Rp 300.000");
    assert_eq!(payment_count(&app).await, 0);
    assert_eq!(bill(&app, id).await.status, BillStatus::Belum);
}

#[tokio::test]
async fn cancelled_bill_cannot_be_paid() {
    let (app, user, _, id) = with_bill().await;
    bills::cancel(&app.state.pool, user, id, "Salah")
        .await
        .unwrap();
    let res = pay(&app, id, "1000", &[]).await;
    assert_refused(&res, "Tagihan ini sudah dibatalkan");
    assert_eq!(payment_count(&app).await, 0);
}

#[tokio::test]
async fn bad_input_is_refused() {
    let (app, _, _, id) = with_bill().await;
    let zone = settings::zone(&app.state.pool).await.unwrap();
    let tomorrow = clock::local_today(zone).next_day().unwrap().to_string();
    let long = "a".repeat(201);
    for (amount, extra, message) in [
        ("1,5jt", vec![], "Tulis nominal dalam rupiah tanpa koma"),
        ("0", vec![], "Nominal harus lebih dari 0"),
        (
            "1000",
            vec![("paid_on", tomorrow.as_str())],
            "Tanggal bayar tidak boleh setelah hari ini",
        ),
        (
            "1000",
            vec![("paid_on", "1999-12-31")],
            "Tanggal bayar tidak boleh sebelum 1 Januari 2000",
        ),
        (
            "1000",
            vec![("paid_on", "05/01/2026")],
            "Tanggal bayar tidak valid",
        ),
        ("1000", vec![("method", "giro")], "Pilih metode pembayaran"),
        (
            "1000",
            vec![("note", long.as_str())],
            "Catatan maksimal 200 karakter",
        ),
        (
            "1000",
            vec![("method", "transfer"), ("rounding_amount", "10.000")],
            "Selisih lebih dari Rp 9.999 tidak bisa dicatat sebagai pembulatan",
        ),
        (
            "1000",
            vec![("method", "transfer"), ("rounding_amount", "1,5")],
            "Tulis nominal dalam rupiah tanpa koma",
        ),
    ] {
        let mut extra = extra;
        extra.push(("form_token", "0123456789abcdef0123456789abcdef"));
        let res = pay(&app, id, amount, &extra).await;
        assert_refused(&res, message);
        // The form keeps its token.
        assert_eq!(token_in(&res.body), "0123456789abcdef0123456789abcdef");
    }
    assert_eq!(payment_count(&app).await, 0);
}

#[tokio::test]
async fn transfer_records_code_difference_and_cash_does_not() {
    let (app, _, _, id) = with_bill().await;

    let cash = paid_id(&pay(&app, id, "100.000", &[("rounding_amount", "7")]).await);
    let transfer = [("method", "transfer"), ("rounding_amount", "9.999")];
    let first = paid_id(&pay(&app, id, "100.000", &transfer).await);
    let empty = [("method", "transfer"), ("rounding_amount", "")];
    let second = paid_id(&pay(&app, id, "50.000", &empty).await);
    let zero = [("method", "transfer"), ("rounding_amount", "0")];
    paid_id(&pay(&app, id, "50.000", &zero).await);

    let sql = "SELECT method || ' ' || rounding_amount FROM payments WHERE id = ?";
    assert_eq!(text(&app, sql, cash).await, "tunai 0");
    assert_eq!(text(&app, sql, first).await, "transfer 9999");
    assert_eq!(text(&app, sql, second).await, "transfer 0");
    // The difference does not reduce the bill.
    assert_eq!(bill(&app, id).await.status, BillStatus::Lunas);
}

#[tokio::test]
async fn double_submit_same_token() {
    let (app, _, _, id) = with_bill().await;
    let token = token_in(&app.get(&pay_path(id)).await.body);
    let fields = [("form_token", token.as_str())];
    // The first one pays the bill in full; the second must still end on it.
    let first = paid_id(&pay(&app, id, "300.000", &fields).await);
    let again = pay(&app, id, "300.000", &fields).await;
    assert_eq!(again.status, StatusCode::SEE_OTHER, "body: {}", again.body);
    let to = again.headers[header::LOCATION].to_str().unwrap().to_owned();
    assert_eq!(to, format!("/pembayaran/{first}?ulang=1"));
    assert_eq!(payment_count(&app).await, 1);
    assert_eq!(bill(&app, id).await.paid_amount, 300_000);

    // The page says that nothing new was stored; the plain page does not.
    let notice = "Pembayaran ini sudah tersimpan sebelumnya. \
                  Tidak ada pembayaran baru yang dicatat.";
    let page = app.get(&to).await;
    assert!(page.body.contains(notice), "{}", page.body);
    let page = app.get(&format!("/pembayaran/{first}")).await;
    assert!(!page.body.contains(notice), "{}", page.body);
}

#[tokio::test]
async fn payment_form_is_never_cached() {
    let (app, _, _, id) = with_bill().await;
    let form = app.get(&pay_path(id)).await;
    assert_eq!(form.headers[header::CACHE_CONTROL], "no-store");
    // Also when it comes back with a message and the same token.
    let refused = pay(&app, id, "999.000", &[]).await;
    assert!(refused.body.contains("form_token"), "{}", refused.body);
    assert_eq!(refused.headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn empty_token_is_stored_as_none() {
    let (app, _, _, id) = with_bill().await;
    paid_id(&pay(&app, id, "1000", &[("form_token", "")]).await);
    paid_id(&pay(&app, id, "1000", &[("form_token", "")]).await);
    let tokens = count(&app, "SELECT COUNT(form_token) FROM payments").await;
    assert_eq!((payment_count(&app).await, tokens), (2, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_payments_never_overpay() {
    let (app, user, santri, _) = with_bill().await;
    let fee = count(&app, "SELECT id FROM fee_types").await;
    let paid_on = Date::from_calendar_date(2026, Month::January, 5).unwrap();
    // Several rounds, so that the two really meet.
    for month in 2..=12 {
        let id = new_bill(&app, santri, fee, &format!("2026-{month:02}")).await;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let tasks = ["a", "b"].map(|token| {
            let pool = app.state.pool.clone();
            let barrier = barrier.clone();
            tokio::spawn(async move {
                let mut new = new_payment(id, 200_000, paid_on);
                new.form_token = Some(format!("{token}-{id}"));
                barrier.wait().await;
                let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
                let result = payments::record_in(&mut tx, user, new).await;
                if result.is_ok() {
                    tx.commit().await.unwrap();
                }
                result
            })
        });
        let mut succeeded = 0;
        for task in tasks {
            match task.await.unwrap() {
                Ok(_) => succeeded += 1,
                Err(PaymentError::Overpaid(remaining)) => assert_eq!(remaining, 100_000),
                Err(other) => panic!("{other:?}"),
            }
        }
        assert_eq!(succeeded, 1);
        assert_eq!(bill(&app, id).await.paid_amount, 200_000);
    }
}

#[tokio::test]
async fn receipt_page() {
    let (app, _, _, id) = with_bill().await;
    sqlx::query("UPDATE pondok_profile SET address = 'Jalan Santri 1'")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let payment = paid_id(&pay(&app, id, "300.000", &[("note", "Titipan ibu")]).await);

    let res = app.get(&format!("/pembayaran/{payment}/kuitansi")).await;
    assert_eq!(res.status, StatusCode::OK);
    for wanted in [
        "Pondok Uji",
        "Jalan Santri 1",
        "KW-2026-000001",
        "Aisyah",
        "001",
        "Kelas 1A",
        "SPP Januari 2026",
        "Rp 300.000",
        "Tiga ratus ribu rupiah",
        "Tunai",
        "5 Januari 2026",
        "Nama bendahara",
        "Sisa tagihan",
        "Rp 0",
        "Titipan ibu",
        "size: A5; margin: 10mm",
        "window.print()",
    ] {
        assert!(res.body.contains(wanted), "{wanted}: {}", res.body);
    }
    assert!(!res.body.contains("DIBATALKAN"), "{}", res.body);
    let css = app.get("/static/app.css").await.body;
    assert!(css.contains("@media print"), "{css}");
}

#[tokio::test]
async fn receipt_shows_what_remained_at_that_payment() {
    let (app, _, _, id) = with_bill().await;
    let first = paid_id(&pay(&app, id, "100.000", &[]).await);
    paid_id(&pay(&app, id, "150.000", &[]).await);
    let res = app.get(&format!("/pembayaran/{first}/kuitansi")).await;
    assert!(res.body.contains("Rp 200.000"), "{}", res.body);
    assert!(!res.body.contains("Rp 50.000"), "{}", res.body);
}

#[tokio::test]
async fn receipt_numbers_per_year() {
    let (app, user, _, id) = with_bill().await;
    let day = |year| Date::from_calendar_date(year, Month::March, 1).unwrap();
    let mut numbers = Vec::new();
    for year in [2025, 2026, 2025, 2026, 2024] {
        let payment = record(&app, user, new_payment(id, 1000, day(year)))
            .await
            .unwrap();
        numbers.push(receipt_no(&app, payment).await);
    }
    assert_eq!(
        numbers,
        [
            "KW-2025-000001",
            "KW-2026-000001",
            "KW-2025-000002",
            "KW-2026-000002",
            "KW-2024-000001",
        ]
    );
}

#[tokio::test]
async fn cash_payment_page_has_no_proof_warning() {
    let (app, _, _, id) = with_bill().await;
    let payment = paid_id(&pay(&app, id, "1000", &[]).await);
    let page = app.get(&format!("/pembayaran/{payment}")).await;
    assert!(!page.body.contains("bukti transfer"), "{}", page.body);
    assert!(!page.body.contains("/keuangan/transfer/"), "{}", page.body);
}

#[tokio::test]
async fn cancel_payment() {
    let (app, user, _, id) = with_bill().await;
    let payment = paid_id(&pay(&app, id, "300.000", &[]).await);
    let path = format!("/pembayaran/{payment}/batalkan");

    let res = app.post_form(&path, &[("reason", "  ")]).await;
    assert_refused(&res, "Alasan pembatalan wajib diisi");
    let long = "a".repeat(201);
    let res = app.post_form(&path, &[("reason", &long)]).await;
    assert_refused(&res, "Alasan pembatalan maksimal 200 karakter");
    assert_eq!(bill(&app, id).await.status, BillStatus::Lunas);

    let res = app.post_form(&path, &[("reason", "Salah santri")]).await;
    assert_eq!(paid_id(&res), payment);
    let after = bill(&app, id).await;
    assert_eq!(after.status, BillStatus::Belum);
    assert_eq!(after.status.label(), "Belum bayar");
    assert_eq!(after.paid_amount, 0);
    let by = count(
        &app,
        "SELECT cancelled_by FROM payments WHERE status = 'batal' AND cancelled_at IS NOT NULL",
    )
    .await;
    assert_eq!(by, user);
    let logged = count(
        &app,
        "SELECT COUNT(*) FROM audit_log WHERE entity = 'payment' AND action = 'cancel'",
    )
    .await;
    assert_eq!(logged, 1);

    let receipt = app.get(&format!("/pembayaran/{payment}/kuitansi")).await;
    assert!(receipt.body.contains("DIBATALKAN"), "{}", receipt.body);
    assert!(receipt.body.contains("Salah santri"), "{}", receipt.body);

    let res = app.post_form(&path, &[("reason", "Lagi")]).await;
    assert_refused(&res, "Pembayaran ini sudah dibatalkan");

    // A cancelled payment keeps its number.
    let next = paid_id(&pay(&app, id, "300.000", &[]).await);
    assert_eq!(receipt_no(&app, next).await, "KW-2026-000002");
}

#[tokio::test]
async fn cancel_reopens_with_new_code_if_taken() {
    let (app, _, santri, id) = with_bill().await;
    let fee = count(&app, "SELECT id FROM fee_types").await;
    let payment = paid_id(&pay(&app, id, "300.000", &[]).await);
    let other = new_bill(&app, santri, fee, "2026-02").await;
    let code = bill(&app, id).await.unique_code;
    assert_eq!(bill(&app, other).await.unique_code, code);

    let path = format!("/pembayaran/{payment}/batalkan");
    let res = app.post_form(&path, &[("reason", "Salah")]).await;
    assert_eq!(paid_id(&res), payment);
    let reopened = bill(&app, id).await;
    assert_eq!(reopened.status, BillStatus::Belum);
    assert_ne!(reopened.unique_code, code);
    assert_eq!(bill(&app, other).await.unique_code, code);
}

#[tokio::test]
async fn missing_things_are_not_found() {
    let (app, _) = bendahara().await;
    for path in [
        "/bayar/santri/99",
        "/bayar/tagihan/99",
        "/pembayaran/99",
        "/pembayaran/99/kuitansi",
    ] {
        assert_eq!(app.get(path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(
        pay(&app, 99, "1000", &[]).await.status,
        StatusCode::NOT_FOUND
    );
    let res = app
        .post_form("/pembayaran/99/batalkan", &[("reason", "x")])
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn ustadz_forbidden() {
    let (app, _, santri, id) = with_bill().await;
    let payment = paid_id(&pay(&app, id, "1000", &[]).await);
    app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    app.login("ustadz", "rahasia123").await;

    for path in [
        "/bayar".to_owned(),
        "/bayar?q=001".to_owned(),
        "/bayar/pratinjau?amount=1000".to_owned(),
        format!("/bayar/santri/{santri}"),
        pay_path(id),
        format!("/pembayaran/{payment}"),
        format!("/pembayaran/{payment}/kuitansi"),
    ] {
        assert_eq!(app.get(&path).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(
        pay(&app, id, "1000", &[]).await.status,
        StatusCode::FORBIDDEN
    );
    let res = app
        .post_form(
            &format!("/pembayaran/{payment}/batalkan"),
            &[("reason", "x")],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM payments WHERE status = 'sah'").await,
        1
    );
}

#[tokio::test]
async fn amount_preview() {
    let (app, _) = bendahara().await;
    let res = app.get("/bayar/pratinjau?amount=150000").await;
    assert!(
        res.body.contains("Akan dicatat: Rp 150.000"),
        "{}",
        res.body
    );
    let res = app.get("/bayar/pratinjau?amount=1%2C5jt").await;
    assert!(
        res.body.contains("Tulis nominal dalam rupiah tanpa koma"),
        "{}",
        res.body
    );
}

#[tokio::test]
async fn search_marks_open_bills_and_lists_active_first() {
    let (app, _, _, id) = with_bill().await;
    app.create_santri("002", "Aisah Lama", "P", None).await;
    let alumni = app.create_santri("003", "Ahmad Alumni", "L", None).await;
    sqlx::query("UPDATE santri SET status = 'lulus' WHERE id = ?")
        .bind(alumni)
        .execute(&app.state.pool)
        .await
        .unwrap();

    let page = app.get("/bayar").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("Aisyah"), "{}", page.body);

    let res = app.get("/bayar?q=a").await;
    let at = |name: &str| {
        res.body
            .find(name)
            .unwrap_or_else(|| panic!("{}", res.body))
    };
    assert!(at("Aisah Lama") < at("Aisyah"));
    assert!(at("Aisyah") < at("Ahmad Alumni"));
    assert_eq!(res.body.matches("Ada tagihan").count(), 1, "{}", res.body);
    assert!(at("Aisyah") < at("Ada tagihan"));

    paid_id(&pay(&app, id, "300.000", &[]).await);
    let res = app.get("/bayar?q=001").await;
    assert!(!res.body.contains("Ada tagihan"), "{}", res.body);
}

#[tokio::test]
async fn cash_flow_under_one_minute_steps() {
    let (app, _, santri, id) = with_bill().await;
    let menu = app.get("/keuangan").await;
    assert!(menu.body.contains(r#"href="/bayar""#), "{}", menu.body);

    let found = app.get("/bayar?q=aisyah").await;
    let to_santri = format!("/bayar/santri/{santri}");
    assert!(found.body.contains(&to_santri), "{}", found.body);

    let bills = app.get(&to_santri).await;
    assert!(bills.body.contains("SPP Januari 2026"), "{}", bills.body);
    assert!(bills.body.contains("Rp 300.000"), "{}", bills.body);
    assert!(bills.body.contains(&pay_path(id)), "{}", bills.body);

    let form = app.get(&pay_path(id)).await;
    let token = token_in(&form.body);
    let res = pay(&app, id, "300.000", &[("form_token", &token)]).await;
    let payment = paid_id(&res);
    let summary = app.get(&format!("/pembayaran/{payment}")).await;
    assert!(
        summary
            .body
            .contains(&format!("/pembayaran/{payment}/kuitansi")),
        "{}",
        summary.body
    );
}
