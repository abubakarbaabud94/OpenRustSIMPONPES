mod common;

use std::time::{Duration, Instant};

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::bills::{self, BillSource, CreateOutcome, NewBill};
use openrustsimponpes::finance::payments::{self, Method, NewPayment};
use openrustsimponpes::finance::reports::{self, ArrearsFilter, Cell, DayTotal, MonthTotal};
use openrustsimponpes::finance::transfers::{self, Acceptance, Leftover};
use openrustsimponpes::finance::{clock, money, settings};
use time::{Date, Month};

const PHOTO: &[u8] = include_bytes!("fixtures/bukti.jpg");
const BOM: &str = "\u{feff}";
/// A santri name that needs quoting in a CSV file.
const AWKWARD: &str = "Citra; \"Ci\"";

fn date(year: i32, month: u8, day: u8) -> Date {
    Date::from_calendar_date(year, Month::try_from(month).unwrap(), day).unwrap()
}

async fn today(app: &TestApp) -> Date {
    clock::local_today(settings::zone(&app.state.pool).await.unwrap())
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

async fn new_bill(app: &TestApp, santri: i64, fee: (i64, &str), period: &str, amount: i64) -> i64 {
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let outcome = bills::create_in(
        &mut tx,
        None,
        NewBill {
            santri_id: santri,
            fee_type_id: fee.0,
            period: period.to_owned(),
            title: format!("{} {}", fee.1, clock::period_label(period)),
            gross_amount: amount,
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

async fn cash(app: &TestApp, user: i64, bill: i64, amount: i64, paid_on: Date) -> i64 {
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let new = NewPayment {
        bill_id: bill,
        amount,
        rounding_amount: 0,
        method: Method::Tunai,
        paid_on,
        proof_id: None,
        form_token: None,
        note: None,
    };
    let id = payments::record_in(&mut tx, user, new).await.unwrap();
    tx.commit().await.unwrap();
    id
}

async fn transfer(
    app: &TestApp,
    user: i64,
    santri: i64,
    received: i64,
    allocations: &[(i64, i64)],
    leftover: Leftover,
    paid_on: Date,
) {
    let proof = transfers::store_proof(&app.state, None, Some(santri), None, "manual", PHOTO)
        .await
        .unwrap();
    let acceptance = Acceptance {
        received_amount: received,
        santri_id: santri,
        allocations: allocations.to_vec(),
        leftover,
        paid_on: Some(paid_on),
    };
    transfers::accept(&app.state.pool, user, proof, acceptance)
        .await
        .unwrap();
}

struct Fixture {
    app: TestApp,
    aisyah: i64,
    class_1a: i64,
    makan: i64,
    cancelled_receipt: String,
}

/// Money received: 5 January 2026 cash 300.000, transfer 150.000 split over two
/// bills with 7 rounding, and a cancelled cash payment of 100.000; 10 February
/// 2026 transfers of 200.000 (50.000 too much, still to be returned) and 50.000
/// (30.000 too much, returned).
/// Still owed: Aisyah 300.000 (100.000 of it from January), Citra 150.000,
/// Budi 100.000; plus a bill of 2099 that is not due yet.
async fn fixture() -> Fixture {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    let spp = (add_fee(&app, "SPP").await, "SPP");
    let makan = (add_fee(&app, "Makan").await, "Makan");
    let aisyah = app
        .create_santri("001", "Aisyah", "P", Some("Kelas 1A"))
        .await;
    let budi = app
        .create_santri("002", "Budi", "L", Some("Kelas 2B"))
        .await;
    let citra = app.create_santri("003", AWKWARD, "P", None).await;

    let b1 = new_bill(&app, aisyah, spp, "2026-01", 300_000).await;
    let b2 = new_bill(&app, aisyah, spp, "2026-02", 300_000).await;
    let b3 = new_bill(&app, aisyah, makan, "2026-01", 150_000).await;
    let b4 = new_bill(&app, budi, spp, "2026-01", 300_000).await;
    let b5 = new_bill(&app, budi, makan, "2026-01", 150_000).await;
    bills::cancel(&app.state.pool, user, b5, "Salah")
        .await
        .unwrap();
    new_bill(&app, budi, spp, "2099-01", 300_000).await;
    let b7 = new_bill(&app, citra, spp, "2026-01", 200_000).await;

    let jan = date(2026, 1, 5);
    let feb = date(2026, 2, 10);
    cash(&app, user, b1, 300_000, jan).await;
    let split = [(b2, 100_000), (b3, 50_000)];
    transfer(&app, user, aisyah, 150_007, &split, Leftover::Rounding, jan).await;
    let wrong = cash(&app, user, b4, 100_000, jan).await;
    payments::cancel(&app.state.pool, user, wrong, "Salah santri")
        .await
        .unwrap();
    let cancelled_receipt = payments::find(&app.state.pool, wrong)
        .await
        .unwrap()
        .unwrap()
        .receipt_no;
    transfer(
        &app,
        user,
        budi,
        250_000,
        &[(b4, 200_000)],
        Leftover::Refund,
        feb,
    )
    .await;
    transfer(
        &app,
        user,
        citra,
        80_000,
        &[(b7, 50_000)],
        Leftover::Refund,
        feb,
    )
    .await;
    let refund: i64 = sqlx::query_scalar("SELECT id FROM refunds WHERE santri_id = ?")
        .bind(citra)
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    transfers::mark_returned(&app.state.pool, user, refund, date(2026, 2, 11))
        .await
        .unwrap();

    let class_1a = sqlx::query_scalar("SELECT id FROM classes WHERE name = 'Kelas 1A'")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    Fixture {
        app,
        aisyah,
        class_1a,
        makan: makan.0,
        cancelled_receipt,
    }
}

/// (name, month, remaining) of each row, and the total.
async fn owed(app: &TestApp, filter: ArrearsFilter) -> (Vec<(String, String, i64)>, i64) {
    let (rows, total) = reports::arrears(&app.state.pool, &filter).await.unwrap();
    let rows = rows
        .into_iter()
        .map(|row| (row.name, row.period, row.remaining))
        .collect();
    (rows, total)
}

fn line(name: &str, period: &str, remaining: i64) -> (String, String, i64) {
    (name.to_owned(), period.to_owned(), remaining)
}

fn assert_contains(res: &TestResponse, wanted: &[&str]) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    for text in wanted {
        assert!(res.body.contains(text), "{text}: {}", res.body);
    }
}

/// The lines of a CSV download called `<name>-<today>.csv`, without the BOM.
async fn csv(app: &TestApp, path: &str, name: &str) -> Vec<String> {
    let res = app.get(path).await;
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert_eq!(res.headers[header::CONTENT_TYPE], "text/csv; charset=utf-8");
    assert_eq!(
        res.headers[header::CONTENT_DISPOSITION],
        format!("attachment; filename=\"{name}-{}.csv\"", today(app).await)
    );
    let body = res
        .body
        .strip_prefix(BOM)
        .unwrap_or_else(|| panic!("no BOM: {}", res.body));
    let body = body.strip_suffix("\r\n").expect("ends with CRLF");
    body.split("\r\n").map(str::to_owned).collect()
}

#[tokio::test]
async fn arrears_by_class_and_fee() {
    let f = fixture().await;

    // By default up to this month: not 2099, nothing paid or cancelled.
    let (rows, total) = owed(&f.app, ArrearsFilter::default()).await;
    assert_eq!(
        rows,
        [
            line("Aisyah", "2026-01", 100_000),
            line("Aisyah", "2026-02", 200_000),
            line(AWKWARD, "2026-01", 150_000),
            line("Budi", "2026-01", 100_000),
        ]
    );
    assert_eq!(total, 550_000);

    let by_class = ArrearsFilter {
        class_id: Some(f.class_1a),
        ..ArrearsFilter::default()
    };
    assert_eq!(owed(&f.app, by_class).await.1, 300_000);

    let by_fee = ArrearsFilter {
        fee_type_id: Some(f.makan),
        ..ArrearsFilter::default()
    };
    assert_eq!(
        owed(&f.app, by_fee).await,
        (vec![line("Aisyah", "2026-01", 100_000)], 100_000)
    );

    // Equal amounts are ordered by name.
    let january = ArrearsFilter {
        up_to_period: Some("2026-01".to_owned()),
        ..ArrearsFilter::default()
    };
    assert_eq!(
        owed(&f.app, january).await,
        (
            vec![
                line(AWKWARD, "2026-01", 150_000),
                line("Aisyah", "2026-01", 100_000),
                line("Budi", "2026-01", 100_000),
            ],
            350_000
        )
    );

    let page = f.app.get("/keuangan/laporan/tunggakan").await;
    assert_contains(
        &page,
        &[
            "Rp 550.000",
            "3 santri",
            "Rp 300.000",
            "SPP Februari 2026",
            "Unduh CSV",
        ],
    );
    assert!(!page.body.contains("Januari 2099"), "{}", page.body);
    let path = format!("/keuangan/laporan/tunggakan?class_id={}", f.class_1a);
    let page = f.app.get(&path).await;
    assert_contains(&page, &["Aisyah", "1 santri"]);
    assert!(!page.body.contains("Budi"), "{}", page.body);

    let lines = csv(
        &f.app,
        "/keuangan/laporan/tunggakan?format=csv",
        "tunggakan",
    )
    .await;
    assert_eq!(
        lines,
        [
            "NIS;Nama;Kelas;Kamar;Tagihan;Bulan;Sisa",
            "001;Aisyah;Kelas 1A;;Makan Januari 2026;2026-01;100000",
            "001;Aisyah;Kelas 1A;;SPP Februari 2026;2026-02;200000",
            "003;\"Citra; \"\"Ci\"\"\";;;SPP Januari 2026;2026-01;150000",
            "002;Budi;Kelas 2B;;SPP Januari 2026;2026-01;100000",
        ]
    );
    let path = format!(
        "/keuangan/laporan/tunggakan?format=csv&fee_type_id={}",
        f.makan
    );
    assert_eq!(csv(&f.app, &path, "tunggakan").await.len(), 2);
}

#[tokio::test]
async fn arrears_are_paginated_with_totals_of_everything() {
    let app = TestApp::new().await;
    app.login_as_bendahara().await;
    let spp = (add_fee(&app, "SPP").await, "SPP");
    for n in 1..=51 {
        let santri = app
            .create_santri(&format!("{n:03}"), &format!("Santri {n:03}"), "L", None)
            .await;
        new_bill(&app, santri, spp, "2026-01", 1000 * n).await;
    }
    let first = app.get("/keuangan/laporan/tunggakan").await;
    assert_contains(
        &first,
        &["51 santri", "Rp 1.326.000", "halaman 1 dari 2", "page=2"],
    );
    assert!(first.body.contains("Santri 051"), "{}", first.body);
    assert!(!first.body.contains("Santri 001"), "{}", first.body);
    let second = app.get("/keuangan/laporan/tunggakan?page=2").await;
    assert_contains(&second, &["Santri 001", "Rp 1.326.000", "halaman 2 dari 2"]);
    assert!(!second.body.contains("Santri 002"), "{}", second.body);
    // The file has every page.
    let lines = csv(&app, "/keuangan/laporan/tunggakan?format=csv", "tunggakan").await;
    assert_eq!(lines.len(), 52);
}

#[tokio::test]
async fn daily_and_monthly_totals() {
    let f = fixture().await;
    let days = reports::daily(&f.app.state.pool, date(2026, 1, 1), date(2026, 12, 31))
        .await
        .unwrap();
    assert_eq!(
        days,
        [
            DayTotal {
                date: "2026-01-05".to_owned(),
                cash: 300_000,
                transfer: 150_000,
                rounding: 7,
                total: 450_007,
            },
            DayTotal {
                date: "2026-02-10".to_owned(),
                cash: 0,
                transfer: 250_000,
                rounding: 0,
                total: 250_000,
            },
        ]
    );
    let months = reports::monthly(&f.app.state.pool, 2026).await.unwrap();
    assert_eq!(
        months,
        [
            MonthTotal {
                period: "2026-01".to_owned(),
                cash: 300_000,
                transfer: 150_000,
                rounding: 7,
                total: 450_007,
            },
            MonthTotal {
                period: "2026-02".to_owned(),
                cash: 0,
                transfer: 250_000,
                rounding: 0,
                total: 250_000,
            },
        ]
    );
    assert!(
        reports::monthly(&f.app.state.pool, 2025)
            .await
            .unwrap()
            .is_empty()
    );

    let path = "/keuangan/laporan/rekap?dari=2026-01-01&sampai=2026-02-28";
    let page = f.app.get(path).await;
    assert_contains(
        &page,
        &[
            "5 Januari 2026",
            "Rp 450.007",
            "Rp 700.007", // all money received
            "Rp 300.000",
            "Rp 400.000", // transfers
            "Rp 7",
            "Dibatalkan",
            "<s>Rp 100.000</s>",
            &f.cancelled_receipt,
            "Kelebihan bayar",
            "Belum dikembalikan",
            "Rp 50.000",
            "Sudah dikembalikan",
            "Rp 30.000",
        ],
    );
    // Neither the cancelled payment nor the money to give back is counted.
    for wrong in ["Rp 800.007", "Rp 780.007", "Rp 550.007"] {
        assert!(!page.body.contains(wrong), "{wrong}: {}", page.body);
    }

    let page = f.app.get("/keuangan/laporan/rekap?tahun=2026").await;
    assert_contains(
        &page,
        &["Januari 2026", "Februari 2026", "Rp 450.007", "Rp 700.007"],
    );

    assert_eq!(
        csv(&f.app, &format!("{path}&format=csv"), "rekap-harian").await,
        [
            "Tanggal;Tunai;Transfer;Selisih kode unik;Uang masuk",
            "2026-01-05;300000;150000;7;450007",
            "2026-02-10;0;250000;0;250000",
        ]
    );
    assert_eq!(
        csv(
            &f.app,
            "/keuangan/laporan/rekap?tahun=2026&format=csv",
            "rekap-bulanan"
        )
        .await,
        [
            "Bulan;Tunai;Transfer;Selisih kode unik;Uang masuk",
            "2026-01;300000;150000;7;450007",
            "2026-02;0;250000;0;250000",
        ]
    );
}

#[tokio::test]
async fn daily_uses_local_date() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    let spp = (add_fee(&app, "SPP").await, "SPP");
    let santri = app.create_santri("001", "Aisyah", "P", None).await;
    let bill = new_bill(&app, santri, spp, "2026-01", 300_000).await;
    let day = today(&app).await;
    cash(&app, user, bill, 1000, day).await;
    // Entered now, but received on the last day of last year.
    cash(&app, user, bill, 2000, date(2025, 12, 31)).await;

    let days = reports::daily(&app.state.pool, day, day).await.unwrap();
    assert_eq!(days.len(), 1);
    assert_eq!(
        (days[0].date.clone(), days[0].total),
        (day.to_string(), 1000)
    );

    // By default this month up to today.
    let page = app.get("/keuangan/laporan/rekap").await;
    let first = day.replace_day(1).unwrap();
    assert_contains(
        &page,
        &[
            &format!(r#"name="dari" value="{first}""#),
            &format!(r#"name="sampai" value="{day}""#),
            "Rp 1.000",
        ],
    );
    assert!(!page.body.contains("Rp 2.000"), "{}", page.body);
}

#[tokio::test]
async fn bad_report_input_gets_a_message() {
    let app = TestApp::new().await;
    app.login_as_bendahara().await;
    for (query, message) in [
        ("dari=2026-13-01&sampai=2026-12-31", "Tanggal tidak valid"),
        (
            "dari=2026-02-01&sampai=2026-01-01",
            "Tanggal awal tidak boleh setelah tanggal akhir",
        ),
        ("tahun=abc", "Tahun tidak valid"),
    ] {
        for format in ["", "&format=csv"] {
            let res = app
                .get(&format!("/keuangan/laporan/rekap?{query}{format}"))
                .await;
            assert_contains(&res, &[message]);
            assert!(!res.headers.contains_key(header::CONTENT_DISPOSITION));
        }
    }
    // Nonsense filters are ignored.
    let res = app
        .get("/keuangan/laporan/tunggakan?class_id=x&sampai=kapan&page=0")
        .await;
    assert_contains(&res, &["Tidak ada tunggakan"]);
}

#[test]
fn csv_format() {
    let rows = vec![
        vec![Cell::Text("a;b".into()), Cell::Number(1_250_000)],
        vec![Cell::Text("kata \"x\"".into()), Cell::Number(-5)],
        vec![Cell::Text("dua\nbaris".into()), Cell::Text("cr\rdi".into())],
        vec![Cell::Text("=1+1".into()), Cell::Text("+62".into())],
        vec![Cell::Text("-2".into()), Cell::Text("@x".into())],
        vec![Cell::Text("\tx".into()), Cell::Text("\rx".into())],
        vec![Cell::Text("=A1;B1".into()), Cell::Text("a=b".into())],
    ];
    let bytes = reports::to_csv(&["Nama", "Nominal"], &rows);
    assert_eq!(&bytes[..3], [0xEF, 0xBB, 0xBF]);
    assert_eq!(
        std::str::from_utf8(&bytes[3..]).unwrap(),
        "Nama;Nominal\r\n\
         \"a;b\";1250000\r\n\
         \"kata \"\"x\"\"\";-5\r\n\
         \"dua\nbaris\";\"cr\rdi\"\r\n\
         '=1+1;'+62\r\n\
         '-2;'@x\r\n\
         '\tx;\"'\rx\"\r\n\
         \"'=A1;B1\";a=b\r\n"
    );
}

#[tokio::test]
async fn santri_finance_section() {
    let f = fixture().await;
    let budi: i64 = sqlx::query_scalar("SELECT id FROM santri WHERE nis = '002'")
        .fetch_one(&f.app.state.pool)
        .await
        .unwrap();
    let (bills, history) = reports::santri_history(&f.app.state.pool, budi)
        .await
        .unwrap();
    assert_eq!((bills.len(), history.len()), (3, 2));

    let page = f.app.get(&format!("/santri/{budi}")).await;
    assert_contains(
        &page,
        &[
            "<h2>Keuangan</h2>",
            "SPP Januari 2026",
            "Makan Januari 2026",
            "Sebagian",
            "Dibatalkan",
            "Sisa Rp 100.000",
            &f.cancelled_receipt,
            "Potongan",
            "Kelebihan bayar",
            "Rp 50.000",
            &format!("/santri/{budi}/keuangan.csv"),
        ],
    );
    assert!(page.body.contains(r#"href="/pembayaran/"#), "{}", page.body);

    let lines = csv(
        &f.app,
        &format!("/santri/{budi}/keuangan.csv"),
        "keuangan-santri-002",
    )
    .await;
    assert_eq!(
        lines[0],
        "Jenis;Nomor kuitansi;Keterangan;Tanggal;Nominal;Sudah dibayar;Sisa;\
         Selisih kode unik;Metode;Status"
    );
    assert_eq!(
        lines[1..4],
        [
            "Tagihan;;SPP Januari 2026;;300000;200000;100000;;;Sebagian",
            "Tagihan;;Makan Januari 2026;;150000;0;0;;;Dibatalkan",
            "Tagihan;;SPP Januari 2099;;300000;0;300000;;;Belum bayar",
        ]
    );
    let paid: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("Pembayaran"))
        .collect();
    assert_eq!(paid.len(), 2, "{lines:?}");
    assert!(paid[0].ends_with(";SPP Januari 2026;2026-02-10;200000;;;0;Transfer;Sah"));
    assert!(paid[1].ends_with(";SPP Januari 2026;2026-01-05;100000;;;0;Tunai;Dibatalkan"));
    assert_eq!(
        lines.last().unwrap(),
        "Kelebihan bayar;;;2026-02-10;50000;;;;;Belum dikembalikan"
    );
    assert_eq!(
        f.app.get("/santri/999/keuangan.csv").await.status,
        StatusCode::NOT_FOUND
    );

    // An ustadz sees the santri of their halaqah, but nothing about money.
    let ustadz = f.app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    let halaqah = sqlx::query("INSERT INTO halaqahs(name, ustadz_user_id) VALUES ('H1', ?)")
        .bind(ustadz)
        .execute(&f.app.state.pool)
        .await
        .unwrap()
        .last_insert_rowid();
    sqlx::query("UPDATE santri SET halaqah_id = ?")
        .bind(halaqah)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    f.app.login("ustadz", "rahasia123").await;
    let page = f.app.get(&format!("/santri/{budi}")).await;
    assert_eq!(page.status, StatusCode::OK);
    for hidden in ["Keuangan", "SPP", "Rp ", "keuangan.csv", "Potongan"] {
        assert!(!page.body.contains(hidden), "{hidden}: {}", page.body);
    }
    let res = f
        .app
        .get(&format!("/santri/{}/keuangan.csv", f.aisyah))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn reports_forbidden_for_ustadz() {
    let f = fixture().await;
    f.app.create_user("ustadz", "rahasia123", &["ustadz"]).await;
    f.app.login("ustadz", "rahasia123").await;
    for path in [
        "/keuangan".to_owned(),
        "/keuangan/laporan/tunggakan".to_owned(),
        "/keuangan/laporan/tunggakan?format=csv".to_owned(),
        "/keuangan/laporan/rekap".to_owned(),
        "/keuangan/laporan/rekap?format=csv".to_owned(),
        "/keuangan/laporan/rekap?tahun=2026".to_owned(),
        "/keuangan/laporan/rekap?tahun=2026&format=csv".to_owned(),
        format!("/santri/{}/keuangan.csv", f.aisyah),
    ] {
        assert_eq!(
            f.app.get(&path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
}

#[tokio::test]
async fn finance_home_summary() {
    let f = fixture().await;
    let page = f.app.get("/keuangan").await;
    assert_contains(
        &page,
        &[
            r#"href="/keuangan/laporan/tunggakan""#,
            r#"href="/keuangan/laporan/rekap""#,
            "Uang masuk hari ini",
            "Uang masuk bulan ini",
            "Tunggakan",
            "Rp 550.000",
            "3 santri",
            "Transfer menunggu verifikasi",
            "Kelebihan belum dikembalikan",
            "Rp 50.000",
        ],
    );
}

#[tokio::test]
async fn finance_home_counts_today_and_this_month() {
    let app = TestApp::new().await;
    let user = app.login_as_bendahara().await;
    let spp = (add_fee(&app, "SPP").await, "SPP");
    let aisyah = app.create_santri("001", "Aisyah", "P", None).await;
    let id = new_bill(&app, aisyah, spp, "2026-01", 900_000).await;
    let today = today(&app).await;

    cash(&app, user, id, 10_000, today).await;
    let cancelled = cash(&app, user, id, 5_000, today).await;
    payments::cancel(&app.state.pool, user, cancelled, "Salah")
        .await
        .unwrap();
    // Earlier this month, unless today is the first; and in an earlier month.
    let mut month = 10_000;
    if today.day() > 1 {
        cash(&app, user, id, 2_000, today.replace_day(1).unwrap()).await;
        month += 2_000;
    }
    let last_month = today.replace_day(1).unwrap().previous_day().unwrap();
    cash(&app, user, id, 70_000, last_month).await;

    let page = app.get("/keuangan").await;
    for (label, amount) in [("hari ini", 10_000), ("bulan ini", month)] {
        let wanted = format!(
            "<dt>Uang masuk {label}</dt><dd>{}</dd>",
            money::format_rupiah(amount)
        );
        assert!(page.body.contains(&wanted), "{wanted}: {}", page.body);
    }
}

/// 2.000 santri with 24 months of bills (48.000) and 50.000 payments.
async fn fill(app: &TestApp) {
    let user = app.login_as_bendahara().await;
    add_fee(app, "SPP").await;
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let statements = [
        "INSERT INTO classes(id, name) VALUES (1, 'Kelas 1')",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO santri(id, nis, full_name, gender, class_id, created_at, updated_at) \
         SELECT i, printf('%05d', i), printf('Santri %05d', i), 'L', 1, \
         '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z' FROM n",
        // Months 0-19 are paid; 20-23 are open.
        "WITH RECURSIVE m(k) AS (SELECT 0 UNION ALL SELECT k + 1 FROM m WHERE k < 23) \
         INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, amount, \
         paid_amount, status, unique_code, source, created_at) \
         SELECT s.id, 1, printf('%04d-%02d', 2024 + k / 12, k % 12 + 1), 'SPP', 300000, 300000, \
         CASE WHEN k < 20 THEN 300000 ELSE 0 END, CASE WHEN k < 20 THEN 'lunas' ELSE 'belum' END, \
         CASE WHEN k < 20 THEN 1 ELSE (k - 20) * 2000 + s.id END, 'manual', \
         '2025-01-01T00:00:00Z' FROM m CROSS JOIN santri s",
        "INSERT INTO transfer_proofs(id, santri_id, file_name, source, status, created_at) \
         SELECT id, id, 'x.jpg', 'manual', 'diterima', '2025-01-01T00:00:00Z' FROM santri",
    ];
    for sql in statements {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    // One per paid bill (40.000), and 10.000 cancelled ones.
    for (status, rows) in [
        ("sah", "status = 'lunas'"),
        ("batal", "status = 'lunas' AND santri_id <= 500"),
    ] {
        let sql = format!(
            "INSERT INTO payments(receipt_no, bill_id, amount, method, paid_on, proof_id, \
             status, received_by, created_at) \
             SELECT '{status}-' || id, id, 300000, \
             CASE WHEN santri_id % 2 = 0 THEN 'tunai' ELSE 'transfer' END, \
             period || printf('-%02d', santri_id % 28 + 1), santri_id, '{status}', {user}, \
             '2025-01-01T00:00:00Z' FROM bills WHERE {rows}"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO refunds(santri_id, proof_id, amount, created_at) \
         SELECT id, id, 1000, '2025-01-01T00:00:00Z' FROM santri",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn timed<T>(what: &str, work: impl Future<Output = T>) -> T {
    let start = Instant::now();
    let result = work.await;
    let took = start.elapsed();
    println!("{what}: {took:?}");
    assert!(took < Duration::from_secs(2), "{what} took {took:?}");
    result
}

#[tokio::test]
async fn reports_are_fast_with_two_years_of_data() {
    let app = TestApp::new().await;
    fill(&app).await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM payments")
        .fetch_one(&app.state.pool)
        .await
        .unwrap();
    assert_eq!(count, 50_000);

    let pool = &app.state.pool;
    let filter = ArrearsFilter::default();
    let (rows, total) = timed("arrears", reports::arrears(pool, &filter))
        .await
        .unwrap();
    assert_eq!((rows.len(), total), (8000, 8000 * 300_000));
    let days = timed(
        "daily",
        reports::daily(pool, date(2024, 1, 1), date(2025, 12, 31)),
    )
    .await
    .unwrap();
    assert_eq!(days.iter().map(|d| d.total).sum::<i64>(), 40_000 * 300_000);
    let months = timed("monthly", reports::monthly(pool, 2024))
        .await
        .unwrap();
    assert_eq!(months.len(), 12);
    let (bills, history) = timed("history", reports::santri_history(pool, 7))
        .await
        .unwrap();
    assert_eq!((bills.len(), history.len()), (24, 40));

    for path in [
        "/keuangan",
        "/keuangan/laporan/tunggakan",
        "/keuangan/laporan/tunggakan?class_id=1&page=40",
        "/keuangan/laporan/tunggakan?format=csv",
        "/keuangan/laporan/rekap",
        "/keuangan/laporan/rekap?dari=2024-01-01&sampai=2025-12-31",
        "/keuangan/laporan/rekap?dari=2024-01-01&sampai=2025-12-31&format=csv",
        "/keuangan/laporan/rekap?tahun=2024",
        "/keuangan/laporan/rekap?tahun=2024&format=csv",
        "/santri/7",
        "/santri/7/keuangan.csv",
    ] {
        let res = timed(path, app.get(path)).await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
    }
}
