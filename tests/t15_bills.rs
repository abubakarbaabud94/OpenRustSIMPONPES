mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::billing::{self, GenerateReport, GroupSpec, Target};
use openrustsimponpes::finance::bills::{
    self, Bill, BillFilter, BillSource, BillStatus, CreateOutcome, NewBill,
};
use openrustsimponpes::finance::{clock, settings};

const NEW: &str = "/keuangan/tagihan/baru";
const LIST: &str = "/keuangan/tagihan";
const JAN: &str = "2027-01";

async fn bendahara() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.login_as_bendahara().await;
    (app, id)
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

async fn add_discount(app: &TestApp, santri: i64, fee: i64, kind: &str, value: i64) {
    sqlx::query(
        "INSERT INTO discounts(santri_id, fee_type_id, kind, value, reason, created_at) \
         VALUES (?, ?, ?, ?, 'Yatim', '2027-01-01T00:00:00Z')",
    )
    .bind(santri)
    .bind(fee)
    .bind(kind)
    .bind(value)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

async fn exec(app: &TestApp, sql: &'static str, id: i64) {
    sqlx::query(sql)
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

async fn class_id(app: &TestApp, name: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM classes WHERE name = ?")
        .bind(name)
        .fetch_one(&app.state.pool)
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

async fn bill(app: &TestApp, id: i64) -> Bill {
    bills::find(&app.state.pool, id).await.unwrap().unwrap()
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
            title: format!("Tagihan {period}"),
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

async fn pay(app: &TestApp, bill: i64, user: i64, amount: i64) {
    sqlx::query(
        "INSERT INTO payments(receipt_no, bill_id, amount, method, paid_on, received_by, \
         created_at) VALUES ('KW-' || ?1 || '-' || ?3, ?1, ?3, 'tunai', '2027-01-05', ?2, \
         '2027-01-05T00:00:00Z')",
    )
    .bind(bill)
    .bind(user)
    .bind(amount)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

async fn refresh(app: &TestApp, id: i64) {
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    bills::refresh_status_in(&mut tx, id).await.unwrap();
    tx.commit().await.unwrap();
}

/// The manual form, with everything optional left empty.
fn form<'a>(
    fee: &'a str,
    target: &'a str,
    extra: &[(&'a str, &'a str)],
) -> Vec<(&'a str, &'a str)> {
    let mut fields = vec![("fee_type_id", fee), ("target", target), ("period", JAN)];
    fields.extend_from_slice(extra);
    fields
}

/// Follows the redirect after a successful creation and returns the list page.
async fn created(app: &TestApp, res: &TestResponse) -> String {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    let to = res.headers[header::LOCATION].to_str().unwrap();
    assert!(to.starts_with(LIST), "{to}");
    app.get(to).await.body
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

#[tokio::test]
async fn manual_bill_for_one_santri() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await.to_string();
    let santri = app.create_santri("001", "Aisyah", "P", None).await;

    let page = app.get(NEW).await;
    assert!(page.body.contains("SPP"), "{}", page.body);
    assert!(page.body.contains(r#"type="month""#));
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap());
    assert!(
        page.body
            .contains(&format!(r#"value="{}""#, clock::period_of(today)))
    );

    let fields = form(&spp, "santri", &[("santri", "001")]);
    let res = app.post_form(NEW, &fields).await;
    let list = created(&app, &res).await;
    assert!(list.contains("1 tagihan dibuat"), "{list}");
    assert!(list.contains("Rp 300.001"), "{list}");
    assert!(list.contains("kode 001"), "{list}");

    let stored = all_bills(&app).await;
    assert_eq!(stored.len(), 1);
    let first = &stored[0];
    assert_eq!(first.santri_id, santri);
    assert_eq!(first.title, "SPP Januari 2027");
    assert_eq!(first.status, BillStatus::Belum);
    assert_eq!(first.status.label(), "Belum bayar");
    assert_eq!(first.code_label(), "001");
    assert_eq!(first.transfer_amount(), 300_001);
    assert_eq!(first.source, BillSource::Manual);
    let by: i64 = count(&app, "SELECT created_by FROM bills").await;
    assert_eq!(by, user);

    let detail = app.get(&format!("{LIST}/{}", first.id)).await;
    assert!(detail.body.contains("Belum bayar"), "{}", detail.body);
    assert!(detail.body.contains("Rp 300.001"));

    let res = app.post_form(NEW, &fields).await;
    assert_refused(&res, "Sudah ada tagihan SPP Januari 2027 untuk santri ini");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM bills").await, 1);
}

#[tokio::test]
async fn single_santri_is_found_by_name_and_confirmed() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await.to_string();
    let first = app.create_santri("001", "Aisyah Putri", "P", None).await;
    app.create_santri("002", "Aisyah Rahma", "P", None).await;

    let res = app
        .post_form(NEW, &form(&spp, "santri", &[("santri", "aisyah")]))
        .await;
    assert_refused(&res, "Pilih salah satu santri di bawah");
    assert!(res.body.contains("Aisyah Putri") && res.body.contains("Aisyah Rahma"));
    assert_eq!(count(&app, "SELECT COUNT(*) FROM bills").await, 0);

    let id = first.to_string();
    let chosen = [
        ("santri", "aisyah"),
        ("santri_query", "aisyah"),
        ("santri_id", id.as_str()),
    ];
    let res = app.post_form(NEW, &form(&spp, "santri", &chosen)).await;
    created(&app, &res).await;
    assert_eq!(all_bills(&app).await[0].santri_id, first);

    // A choice made for another search text is not used.
    let stale = [
        ("santri", "tidak ada"),
        ("santri_query", "aisyah"),
        ("santri_id", id.as_str()),
    ];
    let res = app.post_form(NEW, &form(&spp, "santri", &stale)).await;
    assert_refused(&res, "Santri tidak ditemukan");
}

#[tokio::test]
async fn manual_form_validation() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await.to_string();
    let off = add_fee(&app, "Lama", 1000, "bulanan").await;
    exec(&app, "UPDATE fee_types SET active = 0 WHERE id = ?", off).await;
    let off = off.to_string();
    let gone = app.create_santri("001", "Aisyah", "P", None).await;
    exec(
        &app,
        "UPDATE santri SET status = 'keluar' WHERE id = ?",
        gone,
    )
    .await;
    let long = "a".repeat(101);
    let one = [("santri", "001")];

    let page = app.get(NEW).await;
    assert!(!page.body.contains("Lama"), "{}", page.body);

    let cases = [
        (form("", "semua", &[]), "Pilih jenis tagihan dari daftar"),
        (
            form(&off, "semua", &[]),
            "Jenis tagihan ini sedang nonaktif",
        ),
        (form(&spp, "x", &[]), "Pilih santri yang akan ditagih"),
        (form(&spp, "santri", &one), "Santri tidak ditemukan"),
        (form(&spp, "kelas", &[]), "Pilih kelas"),
        (
            form(&spp, "kelas", &[("class_id", "99")]),
            "Kelas tidak ditemukan",
        ),
        (
            form(&spp, "semua", &[("amount", "1,5jt")]),
            "Tulis nominal dalam rupiah tanpa koma",
        ),
        (
            form(&spp, "semua", &[("title", &long)]),
            "Judul tagihan maksimal 100 karakter",
        ),
        (
            vec![
                ("fee_type_id", spp.as_str()),
                ("target", "semua"),
                ("period", "2027-13"),
            ],
            "Pilih bulan tagihan",
        ),
    ];
    for (fields, message) in cases {
        let res = app.post_form(NEW, &fields).await;
        assert_refused(&res, message);
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM bills").await, 0);
}

#[tokio::test]
async fn manual_bills_for_class_and_gender() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await.to_string();
    let a = app.create_santri("001", "Aisyah", "P", Some("1A")).await;
    let b = app.create_santri("002", "Budi", "L", Some("1A")).await;
    let gone = app.create_santri("003", "Citra", "P", Some("1A")).await;
    exec(
        &app,
        "UPDATE santri SET status = 'keluar' WHERE id = ?",
        gone,
    )
    .await;
    let d = app.create_santri("004", "Dedi", "L", Some("1B")).await;
    let class = class_id(&app, "1A").await.to_string();

    let res = app
        .post_form(NEW, &form(&spp, "kelas", &[("class_id", &class)]))
        .await;
    let list = created(&app, &res).await;
    assert!(list.contains("2 tagihan dibuat"), "{list}");
    assert!(!list.contains("sudah ada"));
    let owners: Vec<i64> = all_bills(&app).await.iter().map(|b| b.santri_id).collect();
    assert_eq!(owners, [a, b]);

    let res = app.post_form(NEW, &form(&spp, "putra", &[])).await;
    let list = created(&app, &res).await;
    assert!(list.contains("1 tagihan dibuat, 1 sudah ada"), "{list}");
    assert_eq!(all_bills(&app).await[2].santri_id, d);

    let res = app.post_form(NEW, &form(&spp, "putri", &[])).await;
    let list = created(&app, &res).await;
    assert!(list.contains("0 tagihan dibuat, 1 sudah ada"), "{list}");

    let res = app.post_form(NEW, &form(&spp, "semua", &[])).await;
    let list = created(&app, &res).await;
    assert!(list.contains("0 tagihan dibuat, 3 sudah ada"), "{list}");
}

fn spec(fee: i64, target: Target) -> GroupSpec {
    GroupSpec {
        fee_type_id: fee,
        target,
        period: JAN.to_owned(),
        gross_amount: None,
        title: None,
    }
}

#[tokio::test]
async fn generator_follows_the_fee_scope() {
    let (app, user) = bendahara().await;
    let fee = add_fee(&app, "Seragam", 450_000, "bulanan").await;
    exec(&app, "UPDATE fee_types SET gender = 'P' WHERE id = ?", fee).await;
    let a = app.create_santri("001", "Aisyah", "P", None).await;
    let b = app.create_santri("002", "Budi", "L", None).await;
    // A discount does not make an out-of-scope fee apply.
    add_discount(&app, b, fee, "persen", 50).await;

    let report = billing::generate_for(&app.state.pool, user, spec(fee, Target::AllActive))
        .await
        .unwrap();
    assert_eq!(
        report,
        GenerateReport {
            created: 1,
            existing: 0,
            exempt: 0,
            skipped_scope: 1
        }
    );
    assert_eq!(all_bills(&app).await[0].santri_id, a);

    // One santri chosen by hand may be outside the scope; the title is trimmed.
    let mut one = spec(fee, Target::Santri(b));
    one.title = Some("  Seragam tambahan  ".to_owned());
    one.gross_amount = Some(100_000);
    let report = billing::generate_for(&app.state.pool, user, one)
        .await
        .unwrap();
    assert_eq!(report.created, 1);
    let second = &all_bills(&app).await[1];
    assert_eq!(second.title, "Seragam tambahan");
    assert_eq!(second.gross_amount, 100_000);
    assert_eq!(second.amount, 50_000);
}

#[tokio::test]
async fn once_only_fee_uses_the_month_of_creation() {
    let (app, user) = bendahara().await;
    let fee = add_fee(&app, "Uang pangkal", 1_000_000, "sekali").await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    billing::generate_for(&app.state.pool, user, spec(fee, Target::Santri(santri)))
        .await
        .unwrap();
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap());
    let stored = all_bills(&app).await;
    assert_eq!(stored[0].period, clock::period_of(today));
    assert_eq!(stored[0].title, "Uang pangkal");

    let fee = fee.to_string();
    let res = app
        .post_form(NEW, &form(&fee, "santri", &[("santri", "001")]))
        .await;
    assert_refused(&res, "Sudah ada tagihan Uang pangkal untuk santri ini");
}

#[tokio::test]
async fn discount_applied_and_exempt() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await;
    let half = app.create_santri("001", "Aisyah", "P", None).await;
    let free = app.create_santri("002", "Budi", "L", None).await;
    add_discount(&app, half, spp, "persen", 50).await;
    add_discount(&app, free, spp, "persen", 100).await;

    let spp = spp.to_string();
    let res = app.post_form(NEW, &form(&spp, "semua", &[])).await;
    let list = created(&app, &res).await;
    assert!(
        list.contains("1 tagihan dibuat, 1 santri dibebaskan"),
        "{list}"
    );

    let stored = all_bills(&app).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].gross_amount, 300_000);
    assert_eq!(stored[0].amount, 150_000);
    assert_eq!(stored[0].discount_amount, 150_000);
    assert_eq!(stored[0].discount_reason.as_deref(), Some("Yatim"));
    let detail = app.get(&format!("{LIST}/{}", stored[0].id)).await;
    assert!(detail.body.contains("Yatim"), "{}", detail.body);

    let res = app
        .post_form(NEW, &form(&spp, "santri", &[("santri", "002")]))
        .await;
    let list = created(&app, &res).await;
    assert!(
        list.contains("0 tagihan dibuat, 1 santri dibebaskan"),
        "{list}"
    );
}

#[tokio::test]
async fn codes_unique_among_open_bills() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let mut ids = Vec::new();
    for period in ["2027-01", "2027-02", "2027-03"] {
        ids.push(new_bill(&app, santri, spp, period).await);
    }
    let mut codes = Vec::new();
    for &id in &ids {
        codes.push(bill(&app, id).await.code_label());
    }
    assert_eq!(codes, ["001", "002", "003"]);

    exec(
        &app,
        "UPDATE bills SET status = 'lunas', paid_amount = amount WHERE id = ?",
        ids[1],
    )
    .await;
    let next = new_bill(&app, santri, spp, "2027-04").await;
    assert_eq!(bill(&app, next).await.code_label(), "002");
}

#[tokio::test]
async fn code_goes_to_four_digits() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    sqlx::query(
        "WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 999) \
         INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, \
         status, unique_code, source, created_at) \
         SELECT ?, ?, 'P' || i, 'Lama', 1000, 1000, 'belum', i, 'manual', \
         '2027-01-01T00:00:00Z' FROM n",
    )
    .bind(santri)
    .bind(spp)
    .execute(&app.state.pool)
    .await
    .unwrap();

    let id = new_bill(&app, santri, spp, JAN).await;
    let stored = bill(&app, id).await;
    assert_eq!(stored.unique_code, 1000);
    assert_eq!(stored.code_label(), "1000");
}

#[tokio::test]
async fn reopened_bill_gets_new_code_if_taken() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;

    let a = new_bill(&app, santri, spp, "2027-01").await;
    pay(&app, a, user, 100_000).await;
    refresh(&app, a).await;
    let partly = bill(&app, a).await;
    assert_eq!(partly.status, BillStatus::Sebagian);
    assert_eq!(partly.paid_amount, 100_000);
    assert_eq!(partly.remaining(), 200_000);
    assert_eq!(partly.unique_code, 1);

    pay(&app, a, user, 200_000).await;
    refresh(&app, a).await;
    assert_eq!(bill(&app, a).await.status, BillStatus::Lunas);

    let b = new_bill(&app, santri, spp, "2027-02").await;
    assert_eq!(bill(&app, b).await.unique_code, 1);

    exec(
        &app,
        "UPDATE payments SET status = 'batal' WHERE bill_id = ?",
        a,
    )
    .await;
    refresh(&app, a).await;
    let reopened = bill(&app, a).await;
    assert_eq!(reopened.status, BillStatus::Belum);
    assert_eq!(reopened.paid_amount, 0);
    assert_eq!(reopened.unique_code, 2);
    assert_eq!(bill(&app, b).await.unique_code, 1);

    // A bill that reopens with its code still free keeps it.
    let c = new_bill(&app, santri, spp, "2027-03").await;
    pay(&app, c, user, 300_000).await;
    refresh(&app, c).await;
    exec(
        &app,
        "UPDATE payments SET status = 'batal' WHERE bill_id = ?",
        c,
    )
    .await;
    refresh(&app, c).await;
    assert_eq!(bill(&app, c).await.unique_code, 3);
}

#[tokio::test]
async fn cancel_bill() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let id = new_bill(&app, santri, spp, "2027-01").await;
    let path = format!("{LIST}/{id}/batalkan");

    let res = app.post_form(&path, &[("reason", "  ")]).await;
    assert_refused(&res, "Alasan pembatalan wajib diisi");
    assert_eq!(bill(&app, id).await.status, BillStatus::Belum);

    let res = app.post_form(&path, &[("reason", " Salah input ")]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert_eq!(res.headers[header::LOCATION], format!("{LIST}/{id}"));
    assert_eq!(bill(&app, id).await.status, BillStatus::Batal);
    let detail = app.get(&format!("{LIST}/{id}")).await.body;
    assert!(detail.contains("Dibatalkan"), "{detail}");
    assert!(detail.contains("Salah input"));
    assert!(!detail.contains(&path), "{detail}");

    let res = app.post_form(&path, &[("reason", "lagi")]).await;
    assert_refused(&res, "Tagihan ini sudah dibatalkan");

    let paid = new_bill(&app, santri, spp, "2027-02").await;
    pay(&app, paid, user, 100_000).await;
    refresh(&app, paid).await;
    let res = app
        .post_form(&format!("{LIST}/{paid}/batalkan"), &[("reason", "x")])
        .await;
    assert_refused(
        &res,
        "Tagihan yang sudah dibayar tidak bisa dibatalkan. Batalkan pembayarannya dulu.",
    );
    assert_eq!(bill(&app, paid).await.status, BillStatus::Sebagian);

    let res = app
        .post_form(&format!("{LIST}/999/batalkan"), &[("reason", "x")])
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.get(&format!("{LIST}/999")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn cancelled_bill_can_be_issued_again() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let other = app.create_santri("002", "Budi", "L", None).await;
    let spp_text = spp.to_string();
    let wrong = [("santri", "001"), ("amount", "30.000")];
    let res = app.post_form(NEW, &form(&spp_text, "santri", &wrong)).await;
    created(&app, &res).await;
    let first = all_bills(&app).await[0].id;
    bills::cancel(&app.state.pool, user, first, "Salah nominal")
        .await
        .unwrap();
    // Another open bill takes the freed code.
    new_bill(&app, other, spp, JAN).await;

    let right = [("santri", "001")];
    let res = app.post_form(NEW, &form(&spp_text, "santri", &right)).await;
    let list = created(&app, &res).await;
    assert!(list.contains("1 tagihan dibuat"), "{list}");
    let stored = all_bills(&app).await;
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[0].status, BillStatus::Batal);
    assert_eq!(stored[2].santri_id, santri);
    assert_eq!(stored[2].period, JAN);
    assert_eq!(stored[2].amount, 300_000);
    assert_eq!(stored[2].status, BillStatus::Belum);
    assert_eq!(stored[2].unique_code, 2);

    // The new one counts again, and is the one the message names.
    let titled = [("santri", "001"), ("title", "Lain")];
    let res = app
        .post_form(NEW, &form(&spp_text, "santri", &titled))
        .await;
    assert_refused(&res, "Sudah ada tagihan SPP Januari 2027 untuk santri ini");
}

#[tokio::test]
async fn group_runs_skip_cancelled_bills() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    let a = app.create_santri("001", "Aisyah", "P", Some("1A")).await;
    app.create_santri("002", "Budi", "L", Some("1A")).await;
    let class = class_id(&app, "1A").await;
    let spp_text = spp.to_string();
    let class_text = class.to_string();
    let fields = form(&spp_text, "kelas", &[("class_id", &class_text)]);
    let res = app.post_form(NEW, &fields).await;
    created(&app, &res).await;
    let cancelled = all_bills(&app).await[0].id;
    bills::cancel(&app.state.pool, user, cancelled, "Pindah pondok")
        .await
        .unwrap();

    let res = app.post_form(NEW, &fields).await;
    let list = created(&app, &res).await;
    assert!(list.contains("0 tagihan dibuat, 2 sudah ada"), "{list}");
    for target in [Target::Gender("P".to_owned()), Target::AllActive] {
        let report = billing::generate_for(&app.state.pool, user, spec(spp, target))
            .await
            .unwrap();
        assert_eq!(report.created, 0);
    }
    assert_eq!(all_bills(&app).await.len(), 2);

    // Billing that santri by hand issues it again.
    let res = app
        .post_form(NEW, &form(&spp_text, "santri", &[("santri", "001")]))
        .await;
    let list = created(&app, &res).await;
    assert!(list.contains("1 tagihan dibuat"), "{list}");
    let stored = all_bills(&app).await;
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[2].santri_id, a);
    assert_eq!(stored[2].status, BillStatus::Belum);
}

#[tokio::test]
async fn duplicate_check_uses_the_key_index() {
    let (app, _) = bendahara().await;
    let sql = format!("EXPLAIN QUERY PLAN {}", bills::DUPLICATE_CHECK);
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(1)
        .bind(1)
        .bind(JAN)
        .bind(false)
        .fetch_all(&app.state.pool)
        .await
        .unwrap();
    let plan: Vec<&str> = plan.iter().map(|row| row.3.as_str()).collect();
    let plan = plan.join("; ");
    assert!(plan.contains("bills_key"), "{plan}");
    assert!(!plan.contains("SCAN bills"), "{plan}");
}

#[tokio::test]
async fn large_group_run_is_fast() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    let mut tx = app.state.pool.begin().await.unwrap();
    for sql in [
        "WITH RECURSIVE n(i) AS (VALUES (1) UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO santri(id, nis, full_name, gender, created_at, updated_at) \
         SELECT i, 'N' || i, 'Santri ' || i, 'L', '2027-01-01T00:00:00Z', \
         '2027-01-01T00:00:00Z' FROM n",
        // Ten months of paid bills for everyone.
        "WITH RECURSIVE m(p) AS (VALUES (1) UNION ALL SELECT p + 1 FROM m WHERE p < 10) \
         INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, \
         paid_amount, status, unique_code, source, created_at) \
         SELECT s.id, ?1, 'H' || m.p, 'Lama', 1000, 1000, 1000, 'lunas', 1, 'manual', \
         '2027-01-01T00:00:00Z' FROM santri s CROSS JOIN m",
        // And one still open for everyone.
        "INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, \
         status, unique_code, source, created_at) \
         SELECT id, ?1, 'O', 'Lama', 1000, 1000, 'belum', id, 'manual', \
         '2027-01-01T00:00:00Z' FROM santri",
    ] {
        sqlx::query(sql).bind(spp).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    assert_eq!(count(&app, "SELECT COUNT(*) FROM bills").await, 22_000);

    let started = std::time::Instant::now();
    let report = billing::generate_for(&app.state.pool, user, spec(spp, Target::AllActive))
        .await
        .unwrap();
    let elapsed = started.elapsed();
    println!("group run of 2000 santri: {elapsed:?}");
    assert_eq!(report.created, 2000);
    assert!(elapsed.as_secs_f64() < 3.0, "{elapsed:?}");
    let highest = count(
        &app,
        "SELECT MAX(unique_code) FROM bills WHERE status = 'belum'",
    )
    .await;
    assert_eq!(highest, 4000);
}

#[tokio::test]
async fn notice_reports_santri_outside_the_scope() {
    let (app, _) = bendahara().await;
    let fee = add_fee(&app, "Seragam", 450_000, "bulanan").await;
    exec(&app, "UPDATE fee_types SET gender = 'P' WHERE id = ?", fee).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    app.create_santri("002", "Budi", "L", None).await;
    let fee = fee.to_string();
    let res = app.post_form(NEW, &form(&fee, "semua", &[])).await;
    let list = created(&app, &res).await;
    assert!(
        list.contains("1 tagihan dibuat, 1 santri di luar cakupan jenis tagihan"),
        "{list}"
    );
}

#[tokio::test]
async fn refused_duplicate_is_not_audited() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await.to_string();
    app.create_santri("001", "Aisyah", "P", None).await;
    let fields = form(&spp, "santri", &[("santri", "001")]);
    let res = app.post_form(NEW, &fields).await;
    created(&app, &res).await;
    let res = app.post_form(NEW, &fields).await;
    assert_refused(&res, "Sudah ada tagihan SPP Januari 2027 untuk santri ini");
    let sql = "SELECT COUNT(*) FROM audit_log WHERE entity = 'bill'";
    assert_eq!(count(&app, sql).await, 1);
}

#[tokio::test]
async fn generator_refuses_a_nominal_that_is_not_positive() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    for amount in [0, -1] {
        let mut spec = spec(spp, Target::AllActive);
        spec.gross_amount = Some(amount);
        let error = billing::generate_for(&app.state.pool, user, spec)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "Nominal harus lebih dari 0");
    }
    assert_eq!(
        count(&app, "SELECT COUNT(*) FROM audit_log WHERE entity = 'bill'").await,
        0
    );
}

#[tokio::test]
async fn too_many_name_matches_are_not_listed() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await.to_string();
    for i in 1..=51 {
        app.create_santri(&format!("N{i:03}"), &format!("Ahmad {i}"), "L", None)
            .await;
    }
    // The exact name of one of them, but not all matches were looked at.
    for text in ["ahmad", "Ahmad 1"] {
        let res = app
            .post_form(NEW, &form(&spp, "santri", &[("santri", text)]))
            .await;
        if text == "ahmad" {
            assert_refused(
                &res,
                "Terlalu banyak santri cocok, ketik nama lebih lengkap atau pakai NIS",
            );
            assert!(!res.body.contains(r#"name="santri_id""#), "{}", res.body);
        } else {
            // "Ahmad 1" matches 1 and 10..19 only, so it is found.
            created(&app, &res).await;
        }
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM bills").await, 1);
}

#[tokio::test]
async fn bill_list_filters() {
    let app = TestApp::new().await;
    app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    app.login_as_bendahara().await;
    let spp = add_spp(&app).await;
    let makan = add_fee(&app, "Makan", 200_000, "bulanan").await;
    let a = app.create_santri("001", "Aisyah", "P", Some("1A")).await;
    let b = app.create_santri("002", "Budi", "L", Some("1B")).await;
    new_bill(&app, a, spp, "2027-01").await;
    new_bill(&app, a, makan, "2027-02").await;
    let paid = new_bill(&app, b, spp, "2027-02").await;
    exec(
        &app,
        "UPDATE bills SET status = 'lunas', paid_amount = amount WHERE id = ?",
        paid,
    )
    .await;

    let filtered = async |filter: BillFilter| -> Vec<(i64, i64, String)> {
        let (rows, total) = bills::list(&app.state.pool, &filter).await.unwrap();
        assert_eq!(total, rows.len() as u64);
        let mut keys: Vec<_> = rows
            .into_iter()
            .map(|r| (r.santri_id, r.fee_type_id, r.period))
            .collect();
        keys.sort();
        keys
    };
    let key = |s, f, p: &str| (s, f, p.to_owned());
    let class_a = class_id(&app, "1A").await;
    let found = filtered(BillFilter {
        class_id: Some(class_a),
        ..BillFilter::default()
    })
    .await;
    assert_eq!(found, [key(a, spp, "2027-01"), key(a, makan, "2027-02")]);
    let found = filtered(BillFilter {
        fee_type_id: Some(makan),
        ..BillFilter::default()
    })
    .await;
    assert_eq!(found, [key(a, makan, "2027-02")]);
    let found = filtered(BillFilter {
        period: Some("2027-02".to_owned()),
        status: Some(BillStatus::Lunas),
        ..BillFilter::default()
    })
    .await;
    assert_eq!(found, [key(b, spp, "2027-02")]);
    let found = filtered(BillFilter {
        q: Some("002".to_owned()),
        ..BillFilter::default()
    })
    .await;
    assert_eq!(found, [key(b, spp, "2027-02")]);

    let open = bills::open_for_santri(&app.state.pool, a).await.unwrap();
    assert_eq!(open.len(), 2);
    assert_eq!(open[0].period, "2027-01");
    assert!(
        bills::open_for_santri(&app.state.pool, b)
            .await
            .unwrap()
            .is_empty()
    );

    assert!(
        app.get("/keuangan")
            .await
            .body
            .contains(r#"href="/keuangan/tagihan""#)
    );
    let page = app.get(&format!("{LIST}?status=lunas&q=bud")).await.body;
    assert!(page.contains("Budi") && !page.contains("Aisyah"), "{page}");
    assert!(page.contains("Lunas"));
    // A paid bill has no transfer amount.
    assert!(!page.contains("kode "), "{page}");
    let page = app
        .get(&format!(
            "{LIST}?class_id={class_a}&fee_type_id={makan}&period=2027-02&status="
        ))
        .await
        .body;
    assert!(page.contains("1 tagihan, halaman 1 dari 1"), "{page}");

    let request = axum::http::Request::get(format!("{LIST}?q=aisyah"))
        .header("HX-Request", "true")
        .body(axum::body::Body::empty())
        .unwrap();
    let partial = app.send(request).await.body;
    assert!(
        partial.trim_start().starts_with(r#"<div id="results""#),
        "{partial}"
    );

    app.swap_cookies(Default::default());
    app.login("ustadz", "rahasia123").await;
    for path in [LIST.to_owned(), NEW.to_owned(), format!("{LIST}/{paid}")] {
        assert_eq!(app.get(&path).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let spp = spp.to_string();
    let res = app.post_form(NEW, &form(&spp, "semua", &[])).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = app
        .post_form(&format!("{LIST}/{paid}/batalkan"), &[("reason", "x")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn bill_list_is_paginated() {
    let (app, _) = bendahara().await;
    let spp = add_spp(&app).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    for month in 1..=51 {
        new_bill(&app, santri, spp, &format!("P{month}")).await;
    }
    let page = app.get(LIST).await.body;
    assert!(page.contains("51 tagihan, halaman 1 dari 2"), "{page}");
    assert!(
        page.contains(r#"href="/keuangan/tagihan?page=2""#),
        "{page}"
    );
    let page = app.get(&format!("{LIST}?page=2")).await.body;
    assert!(page.contains("halaman 2 dari 2"), "{page}");
}

#[tokio::test]
async fn bills_audited() {
    let (app, user) = bendahara().await;
    let spp = add_spp(&app).await;
    app.create_santri("001", "Aisyah", "P", None).await;
    app.create_santri("002", "Budi", "L", None).await;
    let spp_text = spp.to_string();
    let res = app.post_form(NEW, &form(&spp_text, "semua", &[])).await;
    created(&app, &res).await;

    let entries: Vec<(i64, String, Option<i64>, String)> = sqlx::query_as(
        "SELECT user_id, action, entity_id, detail FROM audit_log WHERE entity = 'bill'",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(entries.len(), 1);
    let (by, action, entity_id, detail) = &entries[0];
    assert_eq!((*by, action.as_str(), *entity_id), (user, "generate", None));
    let detail: serde_json::Value = serde_json::from_str(detail).unwrap();
    assert_eq!(detail["fee_type_id"], spp);
    assert_eq!(detail["period"], JAN);
    assert_eq!(detail["target"], "semua");
    assert_eq!(detail["created"], 2);
    assert_eq!(detail["existing"], 0);
    assert_eq!(detail["exempt"], 0);

    let id = all_bills(&app).await[0].id;
    let res = app
        .post_form(&format!("{LIST}/{id}/batalkan"), &[("reason", "Salah")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let (action, detail): (String, String) = sqlx::query_as(
        "SELECT action, detail FROM audit_log WHERE entity = 'bill' AND entity_id = ?",
    )
    .bind(id)
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert_eq!(action, "cancel");
    assert!(detail.contains("Salah"), "{detail}");
}
