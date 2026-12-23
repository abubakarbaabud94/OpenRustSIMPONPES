mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::bills::{
    self, Bill, BillSource, BillStatus, CreateOutcome, NewBill,
};
use openrustsimponpes::finance::transfers::{
    self, Acceptance, Leftover, ProofError, TransferError,
};
use openrustsimponpes::finance::{clock, reports, settings};

const PHOTO: &[u8] = include_bytes!("fixtures/bukti.jpg");
const TOO_LARGE: &str = "Foto terlalu besar (maksimal 5 MB)";
const NOT_PHOTO: &str = "File harus berupa foto (JPG, PNG, atau WebP)";
const PROCESSED: &str = "Bukti ini sudah diproses";

async fn bendahara() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.login_as_bendahara().await;
    (app, id)
}

async fn add_fee(app: &TestApp, name: &str) -> i64 {
    sqlx::query(
        "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
         VALUES (?, 100000, 'bulanan', '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

/// A bill of `amount` for a new fee type called `name`, with the unique code `code`.
async fn new_bill(app: &TestApp, santri: i64, name: &str, amount: i64, code: i64) -> i64 {
    let fee = add_fee(app, &format!("{name} {santri} {code}")).await;
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let outcome = bills::create_in(
        &mut tx,
        None,
        NewBill {
            santri_id: santri,
            fee_type_id: fee,
            period: "2026-01".to_owned(),
            title: format!("{name} Januari 2026"),
            gross_amount: amount,
            source: BillSource::Manual,
            reissue_cancelled: false,
        },
    )
    .await
    .unwrap();
    let CreateOutcome::Created(id) = outcome else {
        panic!("not created: {outcome:?}");
    };
    sqlx::query("UPDATE bills SET unique_code = ? WHERE id = ?")
        .bind(code)
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn santri(app: &TestApp, nis: &str, name: &str) -> i64 {
    app.create_santri(nis, name, "P", None).await
}

/// A bendahara, a santri and their SPP of Rp 300.000 with code 007.
async fn with_bill() -> (TestApp, i64, i64, i64) {
    let (app, user) = bendahara().await;
    let santri = santri(&app, "001", "Aisyah").await;
    let bill = new_bill(&app, santri, "SPP", 300_000, 7).await;
    (app, user, santri, bill)
}

async fn bill(app: &TestApp, id: i64) -> Bill {
    bills::find(&app.state.pool, id).await.unwrap().unwrap()
}

async fn number(app: &TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&app.state.pool)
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

async fn status_of(app: &TestApp, proof: i64) -> String {
    text(
        app,
        "SELECT status FROM transfer_proofs WHERE id = ?",
        proof,
    )
    .await
}

async fn upload(app: &TestApp, santri: &str, name: &str, content: &[u8]) -> TestResponse {
    app.post_multipart(
        "/keuangan/transfer/unggah",
        &[("santri_id", santri)],
        Some(("foto", name, content)),
    )
    .await
}

/// Stores a proof without going through the upload page.
async fn proof(app: &TestApp, santri: Option<i64>) -> i64 {
    transfers::store_proof(&app.state, None, santri, None, "manual", PHOTO)
        .await
        .unwrap()
}

fn detail_path(proof: i64) -> String {
    format!("/keuangan/transfer/{proof}")
}

async fn accept(
    app: &TestApp,
    proof: i64,
    received: &str,
    santri: i64,
    allocations: &[(i64, &str)],
    leftover: &str,
) -> TestResponse {
    let santri = santri.to_string();
    let names: Vec<String> = allocations
        .iter()
        .map(|(bill, _)| format!("alloc_{bill}"))
        .collect();
    let mut fields = vec![("nominal", received), ("santri_id", santri.as_str())];
    for (name, (_, amount)) in names.iter().zip(allocations) {
        fields.push((name, amount));
    }
    if !leftover.is_empty() {
        fields.push(("leftover", leftover));
    }
    app.post_form(&format!("{}/terima", detail_path(proof)), &fields)
        .await
}

async fn reject(app: &TestApp, proof: i64, reason: &str) -> TestResponse {
    app.post_form(
        &format!("{}/tolak", detail_path(proof)),
        &[("reason", reason)],
    )
    .await
}

fn assert_done(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION].to_str().unwrap(), to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

/// Nothing has been decided or recorded.
async fn assert_untouched(app: &TestApp, proof: i64) {
    assert_eq!(status_of(app, proof).await, "menunggu");
    assert_eq!(number(app, "SELECT COUNT(*) FROM payments").await, 0);
    assert_eq!(number(app, "SELECT COUNT(*) FROM refunds").await, 0);
    assert_eq!(number(app, "SELECT SUM(paid_amount) FROM bills").await, 0);
    let audited = "SELECT COUNT(*) FROM audit_log WHERE action IN ('accept','reject') \
                   OR entity = 'payment'";
    assert_eq!(number(app, audited).await, 0);
}

fn proof_files(app: &TestApp) -> Vec<String> {
    let dir = app.state.data_dir.uploads.join("bukti");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn upload_proof_and_queue() {
    let (app, _, santri, _) = with_bill().await;

    let menu = app.get("/keuangan").await;
    assert!(menu.body.contains(r#"href="/keuangan/transfer""#));
    assert!(menu.body.contains(r#"href="/keuangan/kelebihan""#));
    let form = app.get("/keuangan/transfer/unggah").await;
    assert_eq!(form.status, StatusCode::OK);
    assert!(form.body.contains("multipart/form-data"), "{}", form.body);
    let found = app.get("/keuangan/transfer/unggah?q=aisy").await;
    assert!(found.body.contains("NIS 001"), "{}", found.body);

    let res = upload(&app, &santri.to_string(), "../../x y.PNG", PHOTO).await;
    let id = number(&app, "SELECT MAX(id) FROM transfer_proofs").await;
    assert_done(&res, &detail_path(id));
    // The name of the client is not used; the content decides the extension.
    let file = text(
        &app,
        "SELECT file_name FROM transfer_proofs WHERE id = ?",
        id,
    )
    .await;
    let (stem, extension) = file.split_once('.').unwrap();
    assert_eq!(extension, "jpg");
    assert_eq!(stem.len(), 32);
    assert!(stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    assert_eq!(proof_files(&app), [file]);

    let queue = app.get("/keuangan/transfer").await;
    assert!(queue.body.contains("Menunggu verifikasi"));
    assert!(queue.body.contains("Aisyah"), "{}", queue.body);
    assert_eq!(queue.body.matches(r#"class="proof-row""#).count(), 1);
    let detail = app.get(&detail_path(id)).await;
    let src = format!(r#"src="/bukti/{id}/foto""#);
    assert!(detail.body.contains(&src), "{}", detail.body);

    let photo = app.get(&format!("/bukti/{id}/foto")).await;
    assert_eq!(photo.status, StatusCode::OK);
    assert_eq!(photo.headers[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(photo.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        photo.headers[header::CACHE_CONTROL],
        "private, max-age=3600"
    );

    let res = upload(&app, "", "bukti.jpg", b"ini bukan foto").await;
    assert_refused(&res, NOT_PHOTO);
    let mut big = PHOTO.to_vec();
    big.resize(5 * 1024 * 1024 + 1, 0);
    assert_refused(&upload(&app, "", "besar.jpg", &big).await, TOO_LARGE);
    big.resize(6 * 1024 * 1024, 0);
    assert_refused(&upload(&app, "", "besar.jpg", &big).await, TOO_LARGE);
    let res = app
        .post_multipart("/keuangan/transfer/unggah", &[("santri_id", "")], None)
        .await;
    assert_refused(&res, "Pilih foto bukti transfer");
    assert_eq!(
        number(&app, "SELECT COUNT(*) FROM transfer_proofs").await,
        1
    );
    assert_eq!(proof_files(&app).len(), 1);

    app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    app.login("ustadz", "rahasia123").await;
    for path in [
        format!("/bukti/{id}/foto"),
        "/keuangan/transfer".to_owned(),
        "/keuangan/transfer/unggah".to_owned(),
        detail_path(id),
        format!("{}/cocokkan?nominal=1", detail_path(id)),
        "/keuangan/kelebihan".to_owned(),
    ] {
        assert_eq!(app.get(&path).await.status, StatusCode::FORBIDDEN, "{path}");
    }
    let res = upload(&app, "", "bukti.jpg", PHOTO).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(reject(&app, id, "x").await.status, StatusCode::FORBIDDEN);
    let res = accept(&app, id, "1", santri, &[], "").await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(status_of(&app, id).await, "menunggu");
}

#[tokio::test]
async fn image_types_and_stored_names_are_checked() {
    let (app, _) = bendahara().await;
    let png = b"\x89PNG\r\n\x1a\nrest".as_slice();
    let webp = b"RIFF\x04\x00\x00\x00WEBPrest".as_slice();
    for (content, extension, kind) in [(png, ".png", "image/png"), (webp, ".webp", "image/webp")] {
        let id = transfers::store_proof(&app.state, None, None, None, "wa", content)
            .await
            .unwrap();
        let file = text(
            &app,
            "SELECT file_name FROM transfer_proofs WHERE id = ?",
            id,
        )
        .await;
        assert!(file.ends_with(extension), "{file}");
        let request = Request::get(format!("/bukti/{id}/foto"))
            .body(Body::empty())
            .unwrap();
        let photo = app.send(request).await;
        assert_eq!(photo.headers[header::CONTENT_TYPE], kind);
    }
    let riff = b"RIFF\x04\x00\x00\x00WAVErest";
    let res = transfers::store_proof(&app.state, None, None, None, "wa", riff).await;
    assert!(matches!(res, Err(ProofError::NotImage)), "{res:?}");

    // A stored name that is not ours is not opened.
    let secret = app.state.data_dir.uploads.join("secret.jpg");
    std::fs::write(&secret, PHOTO).unwrap();
    let id = proof(&app, None).await;
    sqlx::query("UPDATE transfer_proofs SET file_name = '../secret.jpg' WHERE id = ?")
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
    let res = app.get(&format!("/bukti/{id}/foto")).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = app.get("/bukti/999/foto").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn exact_match_suggested() {
    let (app, _, santri_id, id) = with_bill().await;
    let other = santri(&app, "002", "Budi").await;
    new_bill(&app, other, "SPP", 300_000, 8).await;
    let proof = proof(&app, None).await;

    let found = transfers::matches(&app.state.pool, 300_007).await.unwrap();
    assert_eq!(found.iter().map(|b| b.id).collect::<Vec<_>>(), [id]);

    let res = app
        .get(&format!("{}/cocokkan?nominal=300.007", detail_path(proof)))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.body.contains("<html"), "a fragment: {}", res.body);
    for wanted in [
        "Cocok dengan kode unik",
        "Aisyah",
        "NIS 001",
        "SPP Januari 2026",
        "Selisih Rp 7",
        &format!(r#"name="alloc_{id}" value="300.000""#),
        &format!(r#"name="santri_id" value="{santri_id}""#),
        r#"value="pembulatan" checked"#,
    ] {
        assert!(res.body.contains(wanted), "{wanted}: {}", res.body);
    }
    assert!(!res.body.contains("Budi"), "{}", res.body);

    // Without htmx the page itself shows the same.
    let page = app
        .get(&format!("{}?nominal=300.007", detail_path(proof)))
        .await;
    assert!(page.body.contains(r#"value="300.000""#), "{}", page.body);

    // No match: a santri has to be chosen and nothing is filled in.
    let res = app
        .get(&format!(
            "{}/cocokkan?nominal=1.000&q=budi",
            detail_path(proof)
        ))
        .await;
    assert!(res.body.contains("Tidak ada tagihan yang cocok"));
    assert!(
        res.body
            .contains(&format!(r#"name="ganti" value="{other}""#)),
        "{}",
        res.body
    );
    let res = app
        .get(&format!(
            "{}/cocokkan?nominal=1.000&pilih={other}",
            detail_path(proof)
        ))
        .await;
    assert!(res.body.contains("SPP Januari 2026"), "{}", res.body);
    assert!(!res.body.contains("checked"), "{}", res.body);

    let res = app
        .get(&format!("{}/cocokkan?nominal=1,5jt", detail_path(proof)))
        .await;
    assert!(res.body.contains("Tulis nominal dalam rupiah"));
}

#[tokio::test]
async fn accept_single_bill_with_rounding() {
    let (app, user, santri, id) = with_bill().await;
    let proof = proof(&app, None).await;
    let res = accept(
        &app,
        proof,
        "300.007",
        santri,
        &[(id, "300.000")],
        "pembulatan",
    )
    .await;
    assert_done(&res, &detail_path(proof));

    assert_eq!(bill(&app, id).await.status, BillStatus::Lunas);
    assert_eq!(status_of(&app, proof).await, "diterima");
    let (amount, rounding, method, proof_id, paid_on): (i64, i64, String, i64, String) =
        sqlx::query_as("SELECT amount, rounding_amount, method, proof_id, paid_on FROM payments")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    let today = clock::local_today(settings::zone(&app.state.pool).await.unwrap());
    assert_eq!(
        (amount, rounding, method.as_str(), proof_id, paid_on),
        (300_000, 7, "transfer", proof, today.to_string())
    );
    let (received, santri_id, by): (i64, i64, i64) = sqlx::query_as(
        "SELECT received_amount, santri_id, decided_by FROM transfer_proofs \
         WHERE decided_at IS NOT NULL",
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert_eq!((received, santri_id, by), (300_007, santri, user));

    let detail = app.get(&detail_path(proof)).await;
    for wanted in ["Diterima", "Rp 300.007", "KW-", "Aisyah"] {
        assert!(detail.body.contains(wanted), "{wanted}: {}", detail.body);
    }
    assert!(!detail.body.contains("/terima"), "{}", detail.body);
    let queue = app.get("/keuangan/transfer").await;
    assert_eq!(queue.body.matches(r#"class="proof-row""#).count(), 0);
    let done = app.get("/keuangan/transfer?status=diterima").await;
    assert_eq!(done.body.matches(r#"class="proof-row""#).count(), 1);
}

#[tokio::test]
async fn accept_split_across_bills() {
    let (app, _, santri, spp) = with_bill().await;
    let makan = new_bill(&app, santri, "Makan", 200_000, 9).await;
    let proof = proof(&app, Some(santri)).await;
    let allocations = [(spp, "300.000"), (makan, "200.000")];
    let res = accept(&app, proof, "500.000", santri, &allocations, "").await;
    assert_done(&res, &detail_path(proof));
    assert_eq!(number(&app, "SELECT COUNT(*) FROM payments").await, 2);
    assert_eq!(
        number(&app, "SELECT SUM(rounding_amount) FROM payments").await,
        0
    );
    assert_eq!(number(&app, "SELECT COUNT(*) FROM refunds").await, 0);
    for id in [spp, makan] {
        assert_eq!(bill(&app, id).await.status, BillStatus::Lunas);
    }
}

#[tokio::test]
async fn overpayment_to_refund() {
    let (app, user, santri, id) = with_bill().await;
    let proof = proof(&app, None).await;
    let res = accept(
        &app,
        proof,
        "350.000",
        santri,
        &[(id, "300.000")],
        "kelebihan",
    )
    .await;
    assert_done(&res, &detail_path(proof));
    assert_eq!(
        number(&app, "SELECT rounding_amount FROM payments").await,
        0
    );
    let (amount, of, from): (i64, i64, i64) =
        sqlx::query_as("SELECT amount, santri_id, proof_id FROM refunds")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!((amount, of, from), (50_000, santri, proof));
    let refund = number(&app, "SELECT id FROM refunds").await;

    let list = app.get("/keuangan/kelebihan").await;
    let path = format!("/keuangan/kelebihan/{refund}/dikembalikan");
    for wanted in [
        "Aisyah",
        "Rp 50.000",
        "Harus dikembalikan",
        "Tandai sudah dikembalikan",
        &path,
        &format!(r#"href="{}""#, detail_path(proof)),
    ] {
        assert!(list.body.contains(wanted), "{wanted}: {}", list.body);
    }

    let res = app.post_form(&path, &[("returned_on", "2999-01-01")]).await;
    assert_refused(&res, "Tanggal pengembalian tidak boleh setelah hari ini");
    let res = app.post_form(&path, &[("returned_on", "kemarin")]).await;
    assert_refused(&res, "Tanggal pengembalian tidak valid");

    let res = app.post_form(&path, &[("returned_on", "2026-01-06")]).await;
    assert_done(&res, "/keuangan/kelebihan");
    let (status, on, by): (String, String, i64) =
        sqlx::query_as("SELECT status, returned_on, returned_by FROM refunds")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), on.as_str(), by),
        ("sudah_dikembalikan", "2026-01-06", user)
    );
    let list = app.get("/keuangan/kelebihan").await;
    assert!(list.body.contains("Sudah dikembalikan"), "{}", list.body);
    assert!(list.body.contains("6 Januari 2026"), "{}", list.body);
    assert!(!list.body.contains(&path), "{}", list.body);
    let res = app.post_form(&path, &[("returned_on", "2026-01-06")]).await;
    assert_refused(&res, "Kelebihan ini sudah ditandai dikembalikan");
}

#[tokio::test]
async fn rounding_limit() {
    let (app, _, santri, id) = with_bill().await;
    let proof = proof(&app, None).await;
    let allocation = [(id, "300.000")];
    let res = accept(&app, proof, "350.000", santri, &allocation, "pembulatan").await;
    assert_refused(
        &res,
        "Selisih lebih dari Rp 9.999 tidak bisa dicatat sebagai pembulatan",
    );
    // What was typed stays on the form.
    assert!(res.body.contains(r#"value="350.000""#), "{}", res.body);
    assert_untouched(&app, proof).await;
    let res = accept(&app, proof, "300.007", santri, &allocation, "").await;
    assert_refused(&res, "Pilih perlakuan untuk selisih");
    assert_untouched(&app, proof).await;
    let res = accept(&app, proof, "309.999", santri, &allocation, "pembulatan").await;
    assert_done(&res, &detail_path(proof));
}

const NOTHING_CHOSEN: &str = "Pilih tagihan, atau catat seluruhnya sebagai kelebihan bayar";

#[tokio::test]
async fn whole_amount_to_refund() {
    let (app, user, santri, id) = with_bill().await;
    let proof = proof(&app, Some(santri)).await;
    // The form says how, also for money that belongs to no bill.
    let page = app.get(&detail_path(proof)).await;
    assert!(
        page.body.contains("kosongkan semua alokasi"),
        "{}",
        page.body
    );
    let empty = [(id, "")];
    let res = accept(&app, proof, "350.000", santri, &empty, "kelebihan").await;
    assert_done(&res, &detail_path(proof));

    assert_eq!(status_of(&app, proof).await, "diterima");
    assert_eq!(number(&app, "SELECT COUNT(*) FROM payments").await, 0);
    assert_eq!(number(&app, "SELECT paid_amount FROM bills").await, 0);
    assert_eq!(number(&app, "SELECT COUNT(*) FROM refunds").await, 1);
    let (amount, of, from, by): (i64, i64, i64, i64) =
        sqlx::query_as("SELECT amount, santri_id, proof_id, created_by FROM refunds")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!((amount, of, from, by), (350_000, santri, proof, user));
    let audited = "SELECT COUNT(*) FROM audit_log WHERE action = 'accept'";
    assert_eq!(number(&app, audited).await, 1);

    // It is listed under today's date of the pondok.
    let zone = settings::zone(&app.state.pool).await.unwrap();
    let today = clock::local_today(zone);
    let listed = reports::overpayments(&app.state.pool, today, today)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].received_on, today.to_string());
}

/// A refund without a payment is dated when it was recorded, as a local date.
#[tokio::test]
async fn refund_without_payment_has_a_local_date() {
    let (app, user, santri, _) = with_bill().await;
    let proof = proof(&app, Some(santri)).await;
    // 06:30 on 2 January in WIB.
    sqlx::query(
        "INSERT INTO refunds(santri_id, proof_id, amount, created_by, created_at) \
         VALUES (?, ?, 1000, ?, '2026-01-01T23:30:00Z')",
    )
    .bind(santri)
    .bind(proof)
    .bind(user)
    .execute(&app.state.pool)
    .await
    .unwrap();
    let listed = reports::overpayments_of(&app.state.pool, santri)
        .await
        .unwrap();
    assert_eq!(listed[0].received_on, "2026-01-02");
}

#[tokio::test]
async fn nothing_allocated_is_not_rounding() {
    let (app, _, santri, id) = with_bill().await;
    let proof = proof(&app, Some(santri)).await;
    // Also an amount small enough to be a rounding, and no choice at all.
    for (received, leftover) in [("350.000", "pembulatan"), ("7", "pembulatan"), ("7", "")] {
        for allocations in [&[][..], &[(id, "0")][..]] {
            let res = accept(&app, proof, received, santri, allocations, leftover).await;
            assert_refused(&res, NOTHING_CHOSEN);
            assert_untouched(&app, proof).await;
        }
    }
}

/// Received amount, allocations and the message expected.
type Case<'a> = (&'a str, &'a [(i64, &'a str)], &'a str);

#[tokio::test]
async fn allocation_validation() {
    let (app, _, santri_id, spp) = with_bill().await;
    let makan = new_bill(&app, santri_id, "Makan", 200_000, 9).await;
    let other = santri(&app, "002", "Budi").await;
    let theirs = new_bill(&app, other, "SPP", 300_000, 8).await;
    let proof = proof(&app, None).await;

    let cases: [Case; 5] = [
        (
            "400.000",
            &[(spp, "300.000"), (makan, "200.000")],
            "Jumlah alokasi melebihi nominal diterima",
        ),
        (
            "500.000",
            &[(spp, "300.000"), (theirs, "100.000")],
            "bukan milik santri ini",
        ),
        (
            "600.000",
            &[(spp, "300.000"), (makan, "200.001")],
            "Alokasi melebihi sisa tagihan Makan Januari 2026",
        ),
        ("300.000", &[(spp, "1,5jt")], "Tulis nominal dalam rupiah"),
        ("", &[(spp, "300.000")], "Tulis nominal dalam rupiah"),
    ];
    for (received, allocations, message) in cases {
        let res = accept(&app, proof, received, santri_id, allocations, "kelebihan").await;
        assert_refused(&res, message);
        assert_untouched(&app, proof).await;
    }

    // A paid bill is not open any more.
    sqlx::query("UPDATE bills SET status = 'batal' WHERE id = ?")
        .bind(makan)
        .execute(&app.state.pool)
        .await
        .unwrap();
    let allocations = [(spp, "300.000"), (makan, "200.000")];
    let res = accept(&app, proof, "500.000", santri_id, &allocations, "").await;
    assert_refused(&res, "sudah lunas atau dibatalkan");
    assert_untouched(&app, proof).await;
}

#[tokio::test]
async fn reject_with_reason() {
    let (app, user, ..) = with_bill().await;
    let proof = proof(&app, None).await;
    assert_refused(
        &reject(&app, proof, "  ").await,
        "Alasan penolakan wajib diisi",
    );
    let long = "a".repeat(201);
    assert_refused(
        &reject(&app, proof, &long).await,
        "Alasan penolakan maksimal 200 karakter",
    );
    assert_untouched(&app, proof).await;

    let res = reject(&app, proof, "Foto buram").await;
    assert_done(&res, &detail_path(proof));
    assert_eq!(status_of(&app, proof).await, "ditolak");
    assert_eq!(number(&app, "SELECT COUNT(*) FROM payments").await, 0);
    assert_eq!(
        number(&app, "SELECT decided_by FROM transfer_proofs").await,
        user
    );
    let list = app.get("/keuangan/transfer?status=ditolak").await;
    assert!(list.body.contains("Foto buram"), "{}", list.body);
}

#[tokio::test]
async fn decided_proof_is_final() {
    let (app, _, santri, id) = with_bill().await;
    let accepted = proof(&app, None).await;
    let rejected = proof(&app, None).await;
    let allocation = [(id, "100.000")];
    let res = accept(&app, accepted, "100.000", santri, &allocation, "").await;
    assert_done(&res, &detail_path(accepted));
    assert_done(
        &reject(&app, rejected, "Palsu").await,
        &detail_path(rejected),
    );

    for proof in [accepted, rejected] {
        let res = accept(&app, proof, "100.000", santri, &allocation, "").await;
        assert_refused(&res, PROCESSED);
        assert_refused(&reject(&app, proof, "Lagi").await, PROCESSED);
    }
    assert_eq!(number(&app, "SELECT COUNT(*) FROM payments").await, 1);
    assert_eq!(status_of(&app, accepted).await, "diterima");
    assert_eq!(status_of(&app, rejected).await, "ditolak");
}

#[tokio::test]
async fn transfer_without_proof() {
    let (app, _, _, id) = with_bill().await;
    let res = app
        .post_form(
            &format!("/bayar/tagihan/{id}"),
            &[
                ("amount", "300.000"),
                ("method", "transfer"),
                ("paid_on", "2026-01-05"),
            ],
        )
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let count = "SELECT COUNT(*) FROM payments WHERE method = 'transfer' AND proof_id IS NULL";
    assert_eq!(number(&app, count).await, 1);
}

#[tokio::test]
async fn transfers_audited() {
    let (app, user, santri, id) = with_bill().await;
    let accepted = proof(&app, None).await;
    let rejected = proof(&app, None).await;
    accept(
        &app,
        accepted,
        "350.000",
        santri,
        &[(id, "300.000")],
        "kelebihan",
    )
    .await;
    reject(&app, rejected, "Palsu").await;
    let refund = number(&app, "SELECT id FROM refunds").await;
    app.post_form(
        &format!("/keuangan/kelebihan/{refund}/dikembalikan"),
        &[("returned_on", "2026-01-06")],
    )
    .await;

    let detail = async |action: &str, entity: &str, entity_id: i64| {
        let (by, detail): (i64, String) = sqlx::query_as(
            "SELECT user_id, detail FROM audit_log \
             WHERE action = ? AND entity = ? AND entity_id = ?",
        )
        .bind(action)
        .bind(entity)
        .bind(entity_id)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
        assert_eq!(by, user);
        serde_json::from_str::<serde_json::Value>(&detail).unwrap()
    };
    assert_eq!(
        detail("accept", "transfer_proof", accepted).await,
        serde_json::json!({
            "santri_id": santri,
            "received_amount": 350_000,
            "allocations": [{ "bill_id": id, "amount": 300_000 }],
            "rounding": 0,
            "refund": 50_000,
        })
    );
    assert_eq!(
        detail("reject", "transfer_proof", rejected).await,
        serde_json::json!({ "reason": "Palsu" })
    );
    assert_eq!(
        detail("return", "refund", refund).await,
        serde_json::json!({ "amount": 50_000, "returned_on": "2026-01-06" })
    );
}

#[tokio::test]
async fn payment_from_a_proof_warns_before_cancelling() {
    let (app, _, santri, id) = with_bill().await;
    let proof = proof(&app, None).await;
    let res = accept(&app, proof, "300.000", santri, &[(id, "300.000")], "").await;
    assert_done(&res, &detail_path(proof));
    let payment = number(&app, "SELECT id FROM payments").await;
    let path = format!("/pembayaran/{payment}");

    let warning = format!(
        "Pembayaran ini dari bukti transfer #{proof}. Uangnya sudah diterima; catat ulang ke \
         tagihan yang benar lewat Bayar (Transfer) atau catat sebagai kelebihan bayar."
    );
    let link = format!(r#"href="{}""#, detail_path(proof));
    let page = app.get(&path).await;
    // On the page, and again on the cancel form.
    assert_eq!(page.body.matches(&warning).count(), 2, "{}", page.body);
    let form = page.body.split("/batalkan").nth(1).expect("cancel form");
    assert!(form.contains(&warning), "{}", page.body);
    assert!(page.body.contains(&link), "{}", page.body);

    // Still said after the cancellation, when the money has to be recorded again.
    app.post_form(&format!("{path}/batalkan"), &[("reason", "Salah tagihan")])
        .await;
    let page = app.get(&path).await;
    assert_eq!(page.body.matches(&warning).count(), 1, "{}", page.body);
    assert!(page.body.contains(&link), "{}", page.body);
}

#[tokio::test]
async fn typed_transfer_date_survives_rematching() {
    let (app, _, santri, _) = with_bill().await;
    let proof = proof(&app, Some(santri)).await;
    let cocok = format!("{}/cocokkan", detail_path(proof));

    // Both inputs that replace the fragment send the date along.
    let page = app.get(&detail_path(proof)).await;
    let includes: Vec<&str> = page
        .body
        .split(r#"hx-include=""#)
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap())
        .collect();
    assert_eq!(includes.len(), 2, "{}", page.body);
    for include in includes {
        assert!(include.contains("[name='paid_on']"), "{include}");
    }

    let res = app
        .get(&format!("{cocok}?nominal=300.007&paid_on=2026-01-05"))
        .await;
    assert!(
        res.body.contains(r#"name="paid_on" value="2026-01-05""#),
        "{}",
        res.body
    );
    // Choosing a santri submits the form, so the date as typed now is sent;
    // no date is baked into a link at render time.
    assert!(!res.body.contains("paid_on="), "{}", res.body);
    assert!(
        res.body
            .contains(&format!(r#"name="ganti" value="{santri}""#)),
        "{}",
        res.body
    );
    assert!(
        res.body
            .contains(&format!(r#"formaction="{}""#, detail_path(proof))),
        "{}",
        res.body
    );

    // While no santri is shown (a half-typed amount) the date is not lost.
    let other = self::proof(&app, None).await;
    let res = app
        .get(&format!(
            "{}/cocokkan?nominal=30&paid_on=2026-01-05",
            detail_path(other)
        ))
        .await;
    assert!(
        res.body
            .contains(r#"type="hidden" name="paid_on" value="2026-01-05""#),
        "{}",
        res.body
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_accepts_record_once() {
    let (app, user, santri, _) = with_bill().await;
    // Several rounds, so that the two really meet.
    for round in 0..10 {
        let id = new_bill(
            &app,
            santri,
            &format!("Putaran {round}"),
            100_000,
            100 + round,
        )
        .await;
        let proof = proof(&app, Some(santri)).await;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let tasks = [(); 2].map(|()| {
            let pool = app.state.pool.clone();
            let barrier = barrier.clone();
            tokio::spawn(async move {
                let acceptance = Acceptance {
                    received_amount: 100_000,
                    santri_id: santri,
                    // Half of the bill, so that only the proof stops the second.
                    allocations: vec![(id, 50_000)],
                    leftover: Leftover::Refund,
                    paid_on: None,
                };
                barrier.wait().await;
                transfers::accept(&pool, user, proof, acceptance).await
            })
        });
        let mut succeeded = 0;
        for task in tasks {
            match task.await.unwrap() {
                Ok(_) => succeeded += 1,
                Err(TransferError::Processed) => {}
                Err(other) => panic!("{other:?}"),
            }
        }
        assert_eq!(succeeded, 1);
        assert_eq!(bill(&app, id).await.paid_amount, 50_000);
    }
    assert_eq!(number(&app, "SELECT COUNT(*) FROM payments").await, 10);
    assert_eq!(number(&app, "SELECT COUNT(*) FROM refunds").await, 10);
}

#[tokio::test]
async fn split_rounding_is_on_the_first_payment_only() {
    let (app, _, santri, spp) = with_bill().await;
    let makan = new_bill(&app, santri, "Makan", 200_000, 9).await;
    let proof = proof(&app, Some(santri)).await;
    let allocations = [(spp, "300.000"), (makan, "200.000")];
    let res = accept(&app, proof, "500.007", santri, &allocations, "pembulatan").await;
    assert_done(&res, &detail_path(proof));
    let rounding: Vec<(i64, i64)> =
        sqlx::query_as("SELECT bill_id, rounding_amount FROM payments ORDER BY id")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(rounding, [(spp, 7), (makan, 0)]);
}

#[tokio::test]
async fn ustadz_cannot_mark_a_refund_returned() {
    let (app, _, santri, id) = with_bill().await;
    let proof = proof(&app, None).await;
    accept(
        &app,
        proof,
        "350.000",
        santri,
        &[(id, "300.000")],
        "kelebihan",
    )
    .await;
    let refund = number(&app, "SELECT id FROM refunds").await;
    app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    app.login("ustadz", "rahasia123").await;

    let res = app
        .post_form(
            &format!("/keuangan/kelebihan/{refund}/dikembalikan"),
            &[("returned_on", "2026-01-06")],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let waiting = "SELECT COUNT(*) FROM refunds WHERE status = 'harus_dikembalikan'";
    assert_eq!(number(&app, waiting).await, 1);
}

#[tokio::test]
async fn choosing_a_santri_keeps_the_date_typed_last() {
    let (app, _, first, _) = with_bill().await;
    let second = santri(&app, "002", "Fatimah").await;
    new_bill(&app, second, "SPP", 300_000, 8).await;
    let proof = proof(&app, Some(first)).await;
    // The page was drawn for the first santri; the bendahara then typed a
    // new date and pressed the second santri's button.
    let res = app
        .get(&format!(
            "{}?nominal=300.008&pilih={first}&ganti={second}&paid_on=2026-01-28",
            detail_path(proof)
        ))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains("Alokasi untuk Fatimah"), "{}", res.body);
    assert!(
        res.body.contains(r#"name="paid_on" value="2026-01-28""#),
        "{}",
        res.body
    );
    assert!(
        res.body
            .contains(&format!(r#"name="pilih" value="{second}""#)),
        "{}",
        res.body
    );
}
