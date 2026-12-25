mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::fees::{
    self, DiscountKind, FeeType, Recurrence, applies_to, discount_amount,
};
use openrustsimponpes::finance::{clock, settings};

const PASSWORD: &str = "rahasia123";
const NAME_REQUIRED: &str = "Nama jenis tagihan wajib diisi";
const NAME_TOO_LONG: &str = "Nama jenis tagihan maksimal 100 karakter";
const NAME_TAKEN: &str = "Jenis tagihan dengan nama ini sudah ada";
const BAD_AMOUNT: &str = "Tulis nominal dalam rupiah tanpa koma, contoh 150.000";
const BAD_PERCENT: &str = "Persen potongan harus 1 sampai 100";
const REASON_REQUIRED: &str = "Alasan potongan wajib diisi";
const REASON_TOO_LONG: &str = "Alasan potongan maksimal 200 karakter";
const DUPLICATE: &str = "Santri ini sudah punya potongan untuk jenis tagihan ini";
const BAD_FEE: &str = "Pilih jenis tagihan dari daftar";
const LIST: &str = "/keuangan/jenis";
const NEW: &str = "/keuangan/jenis/baru";

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

async fn bendahara() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.login_as_bendahara().await;
    (app, id)
}

fn fee<'a>(
    name: &'a str,
    amount: &'a str,
    recurrence: &'a str,
    gender: &'a str,
) -> Vec<(&'a str, &'a str)> {
    vec![
        ("name", name),
        ("default_amount", amount),
        ("recurrence", recurrence),
        ("gender", gender),
    ]
}

fn discount<'a>(
    fee: &'a str,
    kind: &'a str,
    value: &'a str,
    reason: &'a str,
) -> [(&'a str, &'a str); 4] {
    [
        ("fee_type_id", fee),
        ("kind", kind),
        ("value", value),
        ("reason", reason),
    ]
}

async fn all_fees(app: &TestApp) -> Vec<FeeType> {
    fees::list(&app.state.pool).await.unwrap()
}

/// This month, the answer to when the first monthly fee begins.
async fn this_month(app: &TestApp) -> String {
    let zone = settings::zone(&app.state.pool).await.unwrap();
    clock::period_of(clock::local_today(zone))
}

/// Adds a monthly fee for everyone through the form; returns its id.
async fn add_fee(app: &TestApp, name: &str) -> i64 {
    let start = this_month(app).await;
    let mut fields = fee(name, "300000", "bulanan", "");
    fields.push(("start", &start));
    assert_redirects(&app.post_form(NEW, &fields).await, LIST);
    let found = all_fees(app).await;
    found.iter().find(|f| f.name == name).unwrap().id
}

async fn class_id(app: &TestApp, name: &str) -> i64 {
    sqlx::query("INSERT OR IGNORE INTO classes(name) VALUES (?)")
        .bind(name)
        .execute(&app.state.pool)
        .await
        .unwrap();
    sqlx::query_scalar("SELECT id FROM classes WHERE name = ?")
        .bind(name)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn fee_type_crud() {
    let (app, _) = bendahara().await;
    assert!(
        app.get("/keuangan")
            .await
            .body
            .contains(r#"href="/keuangan/jenis""#)
    );
    let a = class_id(&app, "1A").await.to_string();
    let b = class_id(&app, "1B").await.to_string();
    let form = app.get(NEW).await;
    assert!(form.body.contains(r#"name="class_id""#), "{}", form.body);

    let start = this_month(&app).await;
    let mut fields = fee(" SPP ", "Rp 300.000", "bulanan", "");
    fields.push(("start", &start));
    assert_redirects(&app.post_form(NEW, &fields).await, LIST);
    let page = app.get(LIST).await;
    assert!(
        page.body.contains("Rp 300.000 · Bulanan · Semua santri"),
        "{}",
        page.body
    );

    let mut fields = fee("Seragam", "450.000", "sekali", "P");
    fields.push(("class_id", &a));
    assert_redirects(&app.post_form(NEW, &fields).await, LIST);
    let page = app.get(LIST).await;
    assert!(
        page.body.contains("Sekali · Santri putri · Kelas 1A"),
        "{}",
        page.body
    );

    let long = "a".repeat(101);
    let cases = [
        (fee("spp", "1000", "bulanan", ""), NAME_TAKEN),
        (fee("  ", "1000", "bulanan", ""), NAME_REQUIRED),
        (fee(&long, "1000", "bulanan", ""), NAME_TOO_LONG),
        (fee("Makan", "1,5jt", "bulanan", ""), BAD_AMOUNT),
        (
            fee("Makan", "0", "bulanan", ""),
            "Nominal harus lebih dari 0",
        ),
        (
            fee("Makan", "1000", "harian", ""),
            "Pilih pengulangan dari daftar",
        ),
        (
            fee("Makan", "1000", "sekali", "X"),
            "Pilih jenis kelamin dari daftar",
        ),
    ];
    for (fields, message) in cases {
        assert_refused(&app.post_form(NEW, &fields).await, message);
    }
    let mut unknown = fee("Makan", "1000", "sekali", "");
    unknown.push(("class_id", "999"));
    assert_refused(&app.post_form(NEW, &unknown).await, "Kelas tidak ditemukan");
    assert_eq!(all_fees(&app).await.len(), 2);

    // Editing: its own name in another case is fine; two classes, no gender.
    let spp = all_fees(&app)
        .await
        .into_iter()
        .find(|f| f.name == "SPP")
        .unwrap();
    assert!(spp.active && spp.gender.is_none() && spp.class_ids.is_empty());
    let path = format!("{LIST}/{}", spp.id);
    let edit = app.get(&path).await;
    assert!(edit.body.contains(r#"value="300.000""#), "{}", edit.body);
    let mut fields = fee("spp", "350000", "bulanan", "");
    fields.extend([
        ("class_id", b.as_str()),
        ("class_id", a.as_str()),
        ("active", "on"),
    ]);
    assert_redirects(&app.post_form(&path, &fields).await, LIST);
    let page = app.get(LIST).await;
    assert!(
        page.body.contains("Rp 350.000 · Bulanan · Kelas 1A, 1B"),
        "{}",
        page.body
    );
    assert_refused(
        &app.post_form(&path, &fee("SERAGAM", "1000", "bulanan", ""))
            .await,
        NAME_TAKEN,
    );

    // Unticking every class widens it again.
    let mut fields = fee("spp", "350000", "bulanan", "L");
    fields.push(("active", "on"));
    assert_redirects(&app.post_form(&path, &fields).await, LIST);
    assert!(app.get(LIST).await.body.contains("Bulanan · Santri putra"));

    assert_eq!(
        app.get("/keuangan/jenis/999").await.status,
        StatusCode::NOT_FOUND
    );
    let res = app
        .post_form("/keuangan/jenis/999", &fee("Lain", "1000", "bulanan", ""))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn fee_type_cannot_be_deleted_only_deactivated() {
    let (app, _) = bendahara().await;
    let id = add_fee(&app, "SPP").await;
    let res = app.post_form(&format!("{LIST}/{id}/hapus"), &[]).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // The unticked checkbox is not sent.
    let res = app
        .post_form(
            &format!("{LIST}/{id}"),
            &fee("SPP", "300000", "bulanan", ""),
        )
        .await;
    assert_redirects(&res, LIST);
    let stored = fees::find(&app.state.pool, id).await.unwrap().unwrap();
    assert!(!stored.active);
    assert!(app.get(LIST).await.body.contains("Nonaktif"));

    // Not offered, and not accepted, for new discounts.
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let path = format!("/santri/{santri}/potongan/baru");
    let form = app.get(&path).await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(
        !form.body.contains(&format!(r#"<option value="{id}""#)),
        "{}",
        form.body
    );
    let res = app
        .post_form(&path, &discount(&id.to_string(), "persen", "50", "Yatim"))
        .await;
    assert_refused(&res, BAD_FEE);
}

#[test]
fn applies_to_scope() {
    let mut fee = FeeType {
        id: 1,
        name: "SPP".into(),
        default_amount: 1,
        recurrence: Recurrence::Bulanan,
        gender: None,
        class_ids: vec![],
        active: true,
    };
    assert!(applies_to(&fee, "L", None));
    assert!(applies_to(&fee, "P", Some(3)));

    fee.gender = Some("P".into());
    assert!(applies_to(&fee, "P", None));
    assert!(!applies_to(&fee, "L", None));

    fee.class_ids = vec![3, 4];
    assert!(applies_to(&fee, "P", Some(4)));
    assert!(!applies_to(&fee, "P", Some(5)));
    assert!(!applies_to(&fee, "P", None));
    assert!(!applies_to(&fee, "L", Some(3)));
}

#[test]
fn discount_amounts() {
    use DiscountKind::{Nominal, Persen};
    assert_eq!(discount_amount(300_000, Persen, 50), 150_000);
    assert_eq!(discount_amount(100_001, Persen, 50), 50_001);
    assert_eq!(discount_amount(100_001, Persen, 33), 33_000);
    assert_eq!(discount_amount(300_000, Persen, 100), 300_000);
    assert_eq!(discount_amount(300_000, Nominal, 50_000), 50_000);
    assert_eq!(discount_amount(300_000, Nominal, 500_000), 300_000);
}

#[tokio::test]
async fn discount_on_santri_page() {
    let app = TestApp::new().await;
    let ustadz = app.create_user("ustadz", PASSWORD, &["ustadz"]).await;
    app.login_as_bendahara().await;
    let spp = add_fee(&app, "SPP").await.to_string();
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let other = app.create_santri("002", "Budi", "L", None).await;
    sqlx::query("INSERT INTO halaqahs(name, ustadz_user_id) VALUES ('H1', ?)")
        .bind(ustadz)
        .execute(&app.state.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE santri SET halaqah_id = (SELECT id FROM halaqahs) WHERE id = ?")
        .bind(santri)
        .execute(&app.state.pool)
        .await
        .unwrap();

    let page_path = format!("/santri/{santri}");
    let path = format!("{page_path}/potongan/baru");
    let page = app.get(&page_path).await;
    assert!(page.body.contains("Potongan"), "{}", page.body);
    assert!(page.body.contains(&format!(r#"href="{path}""#)));
    let form = app.get(&path).await;
    assert!(
        form.body.contains(&format!(r#"<option value="{spp}""#)),
        "{}",
        form.body
    );

    let long = "a".repeat(201);
    let cases = [
        (discount(&spp, "persen", "0", "Yatim"), BAD_PERCENT),
        (discount(&spp, "persen", "101", "Yatim"), BAD_PERCENT),
        (discount(&spp, "persen", "2,5", "Yatim"), BAD_PERCENT),
        (discount(&spp, "nominal", "1,5jt", "Yatim"), BAD_AMOUNT),
        (discount(&spp, "persen", "50", "  "), REASON_REQUIRED),
        (discount(&spp, "persen", "50", &long), REASON_TOO_LONG),
        (discount("999", "persen", "50", "Yatim"), BAD_FEE),
        (discount("", "persen", "50", "Yatim"), BAD_FEE),
        (
            discount(&spp, "gratis", "50", "Yatim"),
            "Pilih bentuk potongan",
        ),
    ];
    for (fields, message) in cases {
        assert_refused(&app.post_form(&path, &fields).await, message);
    }
    let pool = &app.state.pool;
    assert!(fees::discounts_for(pool, santri).await.unwrap().is_empty());

    let res = app
        .post_form(&path, &discount(&spp, "persen", "50", " Yatim "))
        .await;
    assert_redirects(&res, &page_path);
    let page = app.get(&page_path).await;
    assert!(page.body.contains("SPP 50% (Yatim)"), "{}", page.body);
    assert_refused(
        &app.post_form(&path, &discount(&spp, "nominal", "1000", "Lain"))
            .await,
        DUPLICATE,
    );

    // A nominal discount for the other santri.
    let res = app
        .post_form(
            &format!("/santri/{other}/potongan/baru"),
            &discount(&spp, "nominal", "Rp 25.000", "Saudara"),
        )
        .await;
    assert_redirects(&res, &format!("/santri/{other}"));
    let page = app.get(&format!("/santri/{other}")).await;
    assert!(
        page.body.contains("SPP Rp 25.000 (Saudara)"),
        "{}",
        page.body
    );

    let id = fees::discounts_for(pool, santri).await.unwrap()[0].id;
    let delete = format!("{page_path}/potongan/{id}/hapus");

    // The ustadz of the halaqah sees the santri but nothing about money.
    let bendahara_jar = app.swap_cookies(Default::default());
    assert_redirects(&app.login("ustadz", PASSWORD).await, "/");
    let page = app.get(&page_path).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in ["Potongan", "potongan", "SPP", "Rp ", "Yatim", "50%"] {
        assert!(!page.body.contains(text), "{text}: {}", page.body);
    }
    for get in [path.as_str(), LIST, NEW, "/keuangan/jenis/1"] {
        assert_eq!(app.get(get).await.status, StatusCode::FORBIDDEN, "{get}");
    }
    for post in [path.as_str(), delete.as_str(), NEW, "/keuangan/jenis/1"] {
        let res = app
            .post_form(post, &discount(&spp, "persen", "10", "x"))
            .await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{post}");
    }
    app.swap_cookies(bendahara_jar);
    assert_eq!(fees::discounts_for(pool, santri).await.unwrap().len(), 1);

    // Missing santri, or a discount of another santri.
    let res = app.get("/santri/999/potongan/baru").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    for post in [
        "/santri/999/potongan/baru".to_owned(),
        format!("/santri/999/potongan/{id}/hapus"),
        format!("/santri/{other}/potongan/{id}/hapus"),
        format!("{page_path}/potongan/999/hapus"),
    ] {
        let res = app
            .post_form(&post, &discount(&spp, "persen", "10", "x"))
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{post}");
    }
    assert_eq!(fees::discounts_for(pool, santri).await.unwrap().len(), 1);

    assert_redirects(&app.post_form(&delete, &[]).await, &page_path);
    assert!(fees::discounts_for(pool, santri).await.unwrap().is_empty());
    assert!(!app.get(&page_path).await.body.contains("Yatim"));
}

/// (user_id, action, entity, entity_id, detail).
type AuditRow = (Option<i64>, String, String, Option<i64>, String);

#[tokio::test]
async fn fees_audited() {
    let (app, user) = bendahara().await;
    let spp = add_fee(&app, "SPP").await;
    let mut fields = fee("SPP", "350000", "bulanan", "");
    fields.push(("active", "on"));
    app.post_form(&format!("{LIST}/{spp}"), &fields).await;
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let path = format!("/santri/{santri}/potongan/baru");
    app.post_form(&path, &discount(&spp.to_string(), "persen", "50", "Yatim"))
        .await;
    let id = fees::discounts_for(&app.state.pool, santri).await.unwrap()[0].id;
    app.post_form(&format!("/santri/{santri}/potongan/{id}/hapus"), &[])
        .await;

    let rows: Vec<AuditRow> = sqlx::query_as(
        "SELECT user_id, action, entity, entity_id, detail FROM audit_log ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap();
    let summary: Vec<_> = rows
        .iter()
        .map(|row| (row.0, row.1.as_str(), row.2.as_str(), row.3))
        .collect();
    let by = Some(user);
    assert_eq!(
        summary,
        [
            (by, "create", "fee_type", Some(spp)),
            (by, "update", "fee_type", Some(spp)),
            (by, "create", "discount", Some(id)),
            (by, "delete", "discount", Some(id)),
        ]
    );
    assert!(rows[1].4.contains("350000"));
    assert!(rows[3].4.contains("Yatim"));
}

#[tokio::test]
async fn class_used_by_a_fee_type_cannot_be_deleted() {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    assert_redirects(&app.login("admin", PASSWORD).await, "/");
    let class = class_id(&app, "1A").await;
    let id = class.to_string();
    let start = this_month(&app).await;
    for name in ["Daftar", "Makan", "SPP", "Seragam"] {
        let mut fields = fee(name, "1000", "bulanan", "");
        fields.extend([("class_id", id.as_str()), ("start", &start)]);
        assert_redirects(&app.post_form(NEW, &fields).await, LIST);
    }
    // An inactive fee type counts too.
    let fees_now = all_fees(&app).await;
    let spp = fees_now.iter().find(|f| f.name == "SPP").unwrap().id;
    let mut fields = fee("SPP", "1000", "bulanan", "");
    fields.push(("class_id", &id));
    assert_redirects(
        &app.post_form(&format!("{LIST}/{spp}"), &fields).await,
        LIST,
    );

    let delete = format!("/kelas/{class}/hapus");
    assert_refused(
        &app.post_form(&delete, &[]).await,
        "Kelas ini masih dipakai jenis tagihan Daftar, Makan, Seragam.",
    );
    for stored in all_fees(&app).await {
        assert_eq!(stored.class_ids, [class], "{}", stored.name);
    }

    // Only the inactive one left.
    for stored in all_fees(&app).await {
        if stored.name != "SPP" {
            let path = format!("{LIST}/{}", stored.id);
            let fields = fee(&stored.name, "1000", "bulanan", "");
            assert_redirects(&app.post_form(&path, &fields).await, LIST);
        }
    }
    assert_refused(
        &app.post_form(&delete, &[]).await,
        "Kelas ini masih dipakai jenis tagihan SPP.",
    );

    let res = app
        .post_form(&format!("{LIST}/{spp}"), &fee("SPP", "1000", "bulanan", ""))
        .await;
    assert_redirects(&res, LIST);
    assert_redirects(&app.post_form(&delete, &[]).await, "/kelas");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM classes WHERE id = ?")
        .bind(class)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
