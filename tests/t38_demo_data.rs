//! The example data of the demo, and putting it back.

mod common;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse, copy_folder, sample};
use openrustsimponpes::app::AppState;
use openrustsimponpes::config::DataDir;
use openrustsimponpes::db;
use openrustsimponpes::demo::{self, ACCOUNTS, PASSWORD, reset, seed};
use openrustsimponpes::finance::{billing, clock, transfers};
use openrustsimponpes::wa::{notify, worker};
use sqlx::{AssertSqlSafe, SqlitePool};
use time::macros::date;
use time::{Date, Duration, OffsetDateTime};
use tokio::task::JoinSet;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfoto dari luar";

// --- Helpers -----------------------------------------------------------------

/// A copy of the shared example data, free to be changed.
async fn copy() -> (tempfile::TempDir, SqlitePool, Date) {
    let sample = sample().await;
    let tmp = tempfile::tempdir().unwrap();
    copy_folder(&sample.root, tmp.path());
    let pool = db::connect(&DataDir::new(tmp.path().to_path_buf()))
        .await
        .unwrap();
    (tmp, pool, sample.today)
}

async fn count(pool: &SqlitePool, from: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT COUNT(*) FROM {from}")))
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("{from}: {error}"))
}

async fn texts(pool: &SqlitePool, sql: &str) -> Vec<String> {
    sqlx::query_scalar(AssertSqlSafe(sql.to_owned()))
        .fetch_all(pool)
        .await
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
}

async fn tables(pool: &SqlitePool) -> Vec<String> {
    texts(
        pool,
        "SELECT name FROM sqlite_master WHERE type = 'table' \
         AND name <> '_sqlx_migrations' AND name NOT LIKE 'sqlite%' ORDER BY name",
    )
    .await
}

/// Every row of every table, but not what differs each time it is made.
async fn content(pool: &SqlitePool) -> BTreeMap<String, Vec<String>> {
    let mut found = BTreeMap::new();
    for table in tables(pool).await {
        let columns = texts(
            pool,
            &format!(
                "SELECT 'quote(\"' || name || '\")' FROM pragma_table_info('{table}') \
                 WHERE name NOT IN ('password_hash', 'file_name', 'media_id')"
            ),
        )
        .await
        .join(" || '|' || ");
        let by_key = format!("pragma_table_list WHERE name = '{table}' AND wr = 1");
        let order = match count(pool, &by_key).await {
            0 => "rowid",
            _ => "1",
        };
        let rows = texts(
            pool,
            &format!("SELECT {columns} FROM {table} ORDER BY {order}"),
        )
        .await;
        found.insert(table, rows);
    }
    found
}

#[track_caller]
fn assert_same(left: &BTreeMap<String, Vec<String>>, right: &BTreeMap<String, Vec<String>>) {
    assert!(left.keys().eq(right.keys()));
    for (table, rows) in left {
        let other = &right[table];
        assert_eq!(rows.len(), other.len(), "{table}");
        for (one, two) in rows.iter().zip(other) {
            assert_eq!(one, two, "{table}");
        }
    }
}

async fn sample_content() -> BTreeMap<String, Vec<String>> {
    let (_tmp, pool, _) = copy().await;
    let found = content(&pool).await;
    pool.close().await;
    found
}

/// The files below a folder, relative to it.
fn files(folder: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        if path.is_dir() {
            found.extend(files(&path).iter().map(|file| format!("{name}/{file}")));
        } else {
            found.insert(name);
        }
    }
    found
}

/// The photos the database names, as [`files`] of `uploads` lists them.
async fn photos(pool: &SqlitePool) -> BTreeSet<String> {
    texts(pool, "SELECT 'bukti/' || file_name FROM transfer_proofs")
        .await
        .into_iter()
        .collect()
}

async fn login(app: &TestApp, username: &str) {
    let res = app.login(username, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
}

#[track_caller]
fn assert_to_login(res: &TestResponse) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert_eq!(res.headers[header::LOCATION], "/login");
}

/// The checks that hold for the example data of any day.
async fn assert_sound(pool: &SqlitePool, today: Date) {
    assert_eq!(texts(pool, "PRAGMA integrity_check").await, ["ok"]);
    assert_eq!(count(pool, "pragma_foreign_key_check").await, 0);

    let sum = "(SELECT COALESCE(SUM(amount), 0) FROM payments \
               WHERE bill_id = bills.id AND status = 'sah')";
    assert_eq!(
        count(pool, &format!("bills WHERE paid_amount <> {sum}")).await,
        0
    );
    let status = "CASE WHEN paid_amount = 0 THEN 'belum' WHEN paid_amount < amount \
                  THEN 'sebagian' ELSE 'lunas' END";
    assert_eq!(
        count(pool, &format!("bills WHERE status <> {status}")).await,
        0
    );
    assert_eq!(
        count(pool, "bills WHERE amount <> gross_amount - discount_amount").await,
        0
    );

    let earliest = today - Duration::days(56);
    // The times are in UTC, the dates in WIB.
    let day = |column| format!("date({column}, '+7 hours')");
    let (paid, billed, sent) = (
        day("p.created_at"),
        day("b.created_at"),
        day("t.created_at"),
    );
    for wrong in [
        // The hours of today are still to come.
        &format!("setoran WHERE recorded_on NOT BETWEEN '{earliest}' AND '{today}'"),
        &format!("setoran WHERE recorded_on = '{today}'"),
        &format!("payments WHERE paid_on >= '{today}'"),
        // Nothing happens before the santri is there.
        "santri s JOIN bills b ON b.santri_id = s.id WHERE b.period || '-01' < s.entry_date",
        "santri s JOIN bills b ON b.santri_id = s.id JOIN payments p ON p.bill_id = b.id \
         WHERE p.paid_on < s.entry_date",
        "santri s JOIN setoran t ON t.santri_id = s.id WHERE t.recorded_on < s.entry_date",
        &format!(
            "santri s JOIN transfer_proofs t ON t.santri_id = s.id WHERE {sent} < s.entry_date"
        ),
        // Nobody pays a bill before there is one.
        &format!(
            "payments p JOIN bills b ON b.id = p.bill_id WHERE p.created_at < b.created_at \
             OR p.paid_on < {billed} OR p.paid_on > {paid}"
        ),
        "transfer_proofs WHERE decided_at < created_at",
        "payments p JOIN transfer_proofs t ON t.id = p.proof_id WHERE p.created_at < t.created_at",
        "payments WHERE cancelled_at < created_at",
        // Only who agreed gets messages, and nobody after saying stop.
        "wa_outbox o JOIN guardians g ON g.id = o.guardian_id \
         WHERE o.kind <> 'balasan' AND (g.opt_in_at IS NULL OR o.created_at < g.opt_in_at)",
        "wa_outbox o JOIN wa_inbox i ON i.guardian_id = o.guardian_id \
         WHERE i.body = 'BERHENTI' AND o.kind <> 'balasan' AND o.created_at > i.received_at",
        // The classes are for those of 12, 13 and 14 on the first of July.
        "santri s JOIN classes c ON c.id = s.class_id, academic_years y WHERE y.active = 1 \
         AND strftime('%Y', y.start_date) - strftime('%Y', s.birth_date) <> \
             CASE substr(c.name, 1, instr(c.name, ' ') - 1) \
             WHEN 'VII' THEN 12 WHEN 'VIII' THEN 13 ELSE 14 END",
        "santri WHERE strftime('%Y', entry_date) - strftime('%Y', birth_date) <> 12",
        // Who graduated is older than all who are here, and had three years.
        "santri WHERE status = 'lulus' AND (date(entry_date, '+3 years') > date(created_at) \
         OR strftime('%Y', birth_date) >= \
            (SELECT MIN(strftime('%Y', birth_date)) FROM santri WHERE status = 'aktif'))",
        // Brothers and sisters.
        "santri a JOIN santri_guardians k ON k.santri_id = a.id \
         JOIN santri_guardians l ON l.guardian_id = k.guardian_id AND l.santri_id <> a.id \
         JOIN santri b ON b.id = l.santri_id WHERE k.relation <> l.relation \
         OR abs(julianday(a.birth_date) - julianday(b.birth_date)) < 300",
        "guardians g JOIN users u ON u.full_name LIKE '%' || g.full_name",
    ] {
        assert_eq!(count(pool, wrong).await, 0, "{today}: {wrong}");
    }

    // The pondok began first of all, and nothing is later than the beginning of
    // `today`, whenever the program is started on it.
    let midnight = today.midnight().assume_offset(clock::Zone::Wib.offset());
    let end = db::timestamp(midnight + Duration::MINUTE).unwrap();
    let start = &texts(pool, "SELECT created_at FROM pondok_profile").await[0];
    for table in tables(pool).await {
        let columns = format!(
            "SELECT name FROM pragma_table_info('{table}') WHERE name LIKE '%\\_at' ESCAPE '\\'"
        );
        for column in texts(pool, &columns).await {
            let wrong = format!("{table} WHERE {column} >= '{end}' OR {column} < '{start}'");
            assert_eq!(count(pool, &wrong).await, 0, "{table}.{column}");
        }
    }
}

/// This month and the two before it, oldest first.
fn three_periods(today: Date) -> Vec<String> {
    let first = today.replace_day(1).unwrap();
    let before = first.previous_day().unwrap().replace_day(1).unwrap();
    let oldest = before.previous_day().unwrap();
    [oldest, before, first].map(clock::period_of).to_vec()
}

// --- The example data --------------------------------------------------------

#[tokio::test]
async fn the_sample_has_what_the_table_says() {
    let (_tmp, pool, today) = copy().await;
    assert_sound(&pool, today).await;
    let two_weeks = today - Duration::days(14);
    let last = "(SELECT MAX(recorded_on) FROM setoran WHERE santri_id = santri.id)";
    for (from, expected) in [
        ("santri WHERE status = 'aktif' AND gender = 'L'", 60),
        ("santri WHERE status = 'aktif' AND gender = 'P'", 60),
        ("santri WHERE status = 'lulus'", 3),
        ("santri WHERE status = 'keluar'", 2),
        ("santri WHERE nis BETWEEN '12001' AND '12124'", 124),
        ("santri WHERE nis = '12345' AND status = 'aktif'", 1),
        (
            "santri s JOIN santri_guardians l ON l.santri_id = s.id JOIN guardians g \
             ON g.id = l.guardian_id WHERE s.nis = '12345' AND g.wa_status = 'belum'",
            1,
        ),
        ("classes", 6),
        ("rooms", 8),
        ("halaqahs", 8),
        (
            "halaqahs h JOIN users u ON u.id = h.ustadz_user_id WHERE u.username = 'ustadz'",
            2,
        ),
        ("(SELECT DISTINCT ustadz_user_id FROM halaqahs)", 4),
        ("halaqahs WHERE ustadz_user_id IS NULL", 0),
        ("guardians", 110),
        ("guardians WHERE wa_status = 'terdaftar'", 90),
        ("guardians WHERE wa_status = 'berhenti'", 2),
        ("guardians WHERE wa_status = 'belum'", 18),
        (
            "fee_types WHERE active = 1 AND (name, default_amount, recurrence) IN (VALUES \
             ('SPP', 300000, 'bulanan'), ('Uang makan', 450000, 'bulanan'), \
             ('Daftar ulang', 750000, 'sekali'))",
            3,
        ),
        ("fee_types", 3),
        ("discounts", 6),
        ("payments WHERE status = 'batal'", 1),
        ("transfer_proofs WHERE status = 'menunggu'", 3),
        ("transfer_proofs WHERE status = 'ditolak'", 1),
        ("(SELECT DISTINCT santri_id FROM setoran)", 100),
        (&format!("santri WHERE {last} < '{two_weeks}'"), 5),
        ("setoran_types WHERE name IN ('Ziyadah', 'Murajaah')", 2),
        ("wa_registrations WHERE status = 'menunggu'", 2),
        ("wa_inbox WHERE needs_admin = 1 AND handled_at IS NULL", 2),
        ("wa_outbox WHERE status <> 'terkirim'", 0),
        ("app_settings WHERE key = 'wa_mode' AND value = 'api'", 1),
        ("app_settings WHERE key = 'demo' AND value = '1'", 1),
        ("app_settings WHERE key LIKE 'wa_meta_%' AND value <> ''", 4),
        ("bank_accounts WHERE active = 1", 1),
        ("academic_years WHERE active = 1", 1),
        ("sessions", 0),
        // Fourteen days of five prayers for two parts; one was forgotten.
        ("attendance_sheets", 139),
        ("(SELECT DISTINCT held_on FROM attendance_sheets)", 14),
        ("attendance_entries", 139 * 60),
        ("attendance_officers", 2),
        (
            "attendance_entries e JOIN santri s ON s.id = e.santri_id \
             WHERE e.status = 4 AND s.gender = 'L'",
            0,
        ),
    ] {
        assert_eq!(count(&pool, from).await, expected, "{from}");
    }
    let twice = count(
        &pool,
        "(SELECT 1 FROM santri_guardians GROUP BY guardian_id HAVING COUNT(*) = 2)",
    )
    .await;
    assert!(twice >= 8, "{twice}");
    for from in [
        "payments WHERE method = 'transfer' AND rounding_amount > 0",
        "payments WHERE method = 'tunai'",
        "bills WHERE status = 'sebagian'",
        "transfer_proofs WHERE status = 'diterima'",
        "wa_outbox WHERE kind = 'tagihan'",
        "wa_outbox WHERE kind = 'konfirmasi'",
        "wa_outbox WHERE kind = 'hafalan'",
        "wa_outbox WHERE kind = 'balasan'",
        "setoran s JOIN setoran_grades g ON g.id = s.grade_id WHERE g.name = 'Ulang'",
    ] {
        assert!(count(&pool, from).await > 0, "{from}");
    }
    // Each photo is there, and none that nobody asked for.
    let named = photos(&pool).await;
    assert_eq!(files(&sample().await.root.join("uploads")), named);
    // The folder holds nothing else, such as a log of the database.
    let mut all: BTreeSet<String> = named.iter().map(|name| format!("uploads/{name}")).collect();
    all.insert("data.db".to_owned());
    assert_eq!(files(&sample().await.root), all);
}

async fn assert_paid_shares(pool: &SqlitePool, today: Date) {
    let periods = three_periods(today);
    let billed = texts(
        pool,
        "SELECT DISTINCT b.period FROM bills b JOIN fee_types f ON f.id = b.fee_type_id \
         WHERE f.recurrence = 'bulanan' ORDER BY 1",
    )
    .await;
    assert_eq!(billed, periods);
    for (period, paid) in [(&periods[0], 85..=95), (&periods[2], 35..=45)] {
        let monthly = format!("bills WHERE period = '{period}' AND title <> 'Daftar ulang'");
        let all = count(pool, &monthly).await;
        let done = count(pool, &format!("{monthly} AND status = 'lunas'")).await;
        assert!(paid.contains(&(done * 100 / all)), "{period}: {done}/{all}");
    }
    // The office is not open at night.
    let hour = "strftime('%H', created_at, '+7 hours')";
    let night = format!("payments WHERE {hour} NOT BETWEEN '07' AND '16'");
    assert_eq!(count(pool, &night).await, 0, "{today}");
}

#[tokio::test]
async fn the_bills_are_paid_as_the_table_says() {
    let (_tmp, pool, today) = copy().await;
    assert_paid_shares(&pool, today).await;
}

/// Nothing is left for the background work to add or send.
#[tokio::test]
async fn the_sample_is_up_to_date() {
    let (_tmp, pool, today) = copy().await;
    assert!(
        billing::generate_due(&pool, today)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(notify::hafalan_due(&pool, today).await.unwrap(), 0);
    let sim = demo::sim::SimTransport::default();
    let now = OffsetDateTime::now_utc();
    let done = worker::tick(&pool, &sim, now).await.unwrap();
    assert_eq!(done, worker::TickReport::default());
}

#[tokio::test]
async fn works_on_any_day() {
    let mut builds = JoinSet::new();
    for today in [
        date!(2027 - 01 - 01),
        date!(2028 - 02 - 29),
        date!(2027 - 03 - 31),
        date!(2026 - 12 - 31),
        date!(2027 - 07 - 01),
        date!(2027 - 07 - 15),
        date!(2027 - 08 - 31),
    ] {
        builds.spawn(async move {
            let tmp = tempfile::tempdir().unwrap();
            let target = DataDir::new(tmp.path().join("contoh"));
            seed::build(&target, today).await.unwrap();
            let pool = db::connect(&target).await.unwrap();
            assert_sound(&pool, today).await;
            assert_paid_shares(&pool, today).await;
            assert_eq!(count(&pool, "santri WHERE status = 'aktif'").await, 120);
            assert!(count(&pool, "bills WHERE status = 'lunas'").await > 400);
            let year = format!(
                "academic_years WHERE active = 1 AND '{today}' BETWEEN start_date AND end_date"
            );
            assert_eq!(count(&pool, &year).await, 1);
            pool.close().await;
        });
    }
    while let Some(done) = builds.join_next().await {
        done.unwrap();
    }
}

#[tokio::test]
async fn all_numbers_are_fictional() {
    let (_tmp, pool, _) = copy().await;
    for (table, column) in [
        ("guardians", "wa_number"),
        ("wa_inbox", "from_number"),
        ("wa_registrations", "from_number"),
        ("wa_outbox", "to_number"),
    ] {
        let known = format!("{table} WHERE {column} IS NOT NULL");
        assert!(count(&pool, &known).await > 0, "{table}");
        let wrong = format!(
            "{table} WHERE {column} NOT LIKE '62800%' OR length({column}) NOT BETWEEN 10 AND 15 \
             OR {column} GLOB '*[^0-9]*'"
        );
        assert_eq!(count(&pool, &wrong).await, 0, "{table}");
    }
}

/// The simulator shows these, so each must be what it says.
#[tokio::test]
async fn the_example_guardians_are_what_they_say() {
    let (_tmp, pool, today) = copy().await;
    let [one, two, arrears, unknown, stopped, of_12345] = &seed::GUARDIANS;
    assert_eq!(of_12345.nis, "12345");
    for (guardian, status, children) in [
        (one, "terdaftar", 1),
        (two, "terdaftar", 2),
        (arrears, "terdaftar", 1),
        (unknown, "belum", 1),
        (stopped, "berhenti", 1),
        (of_12345, "belum", 1),
    ] {
        let number = guardian.wa_number;
        let of = "santri_guardians l JOIN guardians g ON g.id = l.guardian_id \
                  JOIN santri s ON s.id = l.santri_id";
        let known = format!("{of} WHERE g.wa_number = '{number}'");
        assert_eq!(count(&pool, &known).await, children, "{number}");
        let known = format!("{known} AND g.wa_status = '{status}' AND s.status = 'aktif'");
        assert_eq!(count(&pool, &known).await, children, "{number}");
        let named = format!(
            "{known} AND s.nis = '{}' AND l.is_primary = 1",
            guardian.nis
        );
        assert_eq!(count(&pool, &named).await, 1, "{number}");
    }
    // There is something to answer to HAFALAN.
    for guardian in [one, two, arrears] {
        let recited = format!(
            "setoran t JOIN santri s ON s.id = t.santri_id WHERE s.nis = '{}'",
            guardian.nis
        );
        assert!(count(&pool, &recited).await > 0, "{}", guardian.nis);
    }
    let open = format!(
        "bills b JOIN santri s ON s.id = b.santri_id WHERE b.status IN ('belum', 'sebagian') \
         AND b.period < '{}'",
        clock::period_of(today)
    );
    let late = |nis: &str| format!("{open} AND s.nis = '{nis}'");
    assert!(count(&pool, &late(arrears.nis)).await >= 4);
    assert_eq!(count(&pool, &late(one.nis)).await, 0);
}

/// A start that was broken off leaves a folder that starts again; one that was
/// finished is not touched any more.
#[tokio::test]
async fn the_first_start_puts_the_sample_there() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = DataDir::new(tmp.path().join("data-demo"));
    demo::mark_folder(&data_dir).unwrap();
    data_dir.ensure().unwrap();
    // A log of another database would spoil the new one.
    fs::write(data_dir.root.join("data.db-wal"), "sisa").unwrap();
    fs::create_dir(data_dir.uploads.join("bukti")).unwrap();
    fs::write(data_dir.uploads.join("bukti/lama.png"), PNG).unwrap();
    fs::create_dir(data_dir.tmp.join("contoh-lama")).unwrap();

    demo::prepare(&data_dir).await.unwrap();
    assert!(!data_dir.root.join("data.db-wal").exists());
    let pool = db::connect(&data_dir).await.unwrap();
    demo::check_open(&pool).await.unwrap();
    assert_same(&content(&pool).await, &sample_content().await);
    assert_eq!(files(&data_dir.uploads), photos(&pool).await);
    let left: Vec<_> = fs::read_dir(&data_dir.tmp).unwrap().collect();
    assert_eq!(left.len(), 1, "only what was there: {left:?}");

    sqlx::query("DELETE FROM guardians WHERE wa_number IS NULL")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    demo::prepare(&data_dir).await.unwrap();
    let pool = db::connect(&data_dir).await.unwrap();
    assert_eq!(count(&pool, "guardians").await, 107);
    pool.close().await;
}

// --- The pages ---------------------------------------------------------------

/// The addresses a page links to.
fn links(page: &str) -> Vec<String> {
    page.split("href=\"/")
        .skip(1)
        .filter_map(|rest| rest.split_once('"'))
        .map(|(path, _)| format!("/{}", path.replace("&amp;", "&").replace("&#38;", "&")))
        .filter(|path| !path.starts_with("/static/") && !path.starts_with("/simulator"))
        .collect()
}

/// Pages of the same kind, such as those of two santri, look the same here.
fn kind(path: &str) -> String {
    let path = path.split('?').next().unwrap();
    path.split('/')
        .map(
            |part| match part.starts_with(|c: char| c.is_ascii_digit()) {
                true => "#",
                false => part,
            },
        )
        .collect::<Vec<_>>()
        .join("/")
}

#[tokio::test]
async fn every_account_opens_its_pages() {
    let app = TestApp::new_demo().await;
    for account in &ACCOUNTS {
        app.swap_cookies(BTreeMap::new());
        login(&app, account.username).await;
        // Each kind of page that can be reached is opened once.
        let mut seen = BTreeSet::from(["/".to_owned()]);
        let mut todo = VecDeque::from(["/".to_owned()]);
        while let Some(path) = todo.pop_front() {
            let res = app.get(&path).await;
            assert_eq!(res.status, StatusCode::OK, "{}: {path}", account.username);
            for link in links(&res.body) {
                if seen.insert(kind(&link)) {
                    todo.push_back(link);
                }
            }
        }
        assert!(seen.contains("/santri/#"), "{seen:?}");
        let (finance, hafalan) = match account.role {
            "admin" => (true, true),
            "bendahara" => (true, false),
            _ => (false, true),
        };
        assert_eq!(seen.contains("/keuangan"), finance, "{}", account.username);
        assert_eq!(seen.contains("/hafalan"), hafalan, "{}", account.username);
        assert_eq!(seen.contains("/backup"), account.role == "admin");
    }
}

#[tokio::test]
async fn the_waiting_proofs_can_be_checked() {
    let app = TestApp::new_demo().await;
    login(&app, "bendahara").await;
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM transfer_proofs WHERE status = 'menunggu'")
            .fetch_all(&app.state.pool)
            .await
            .unwrap();
    for id in ids {
        let res = app.get(&format!("/bukti/{id}/foto")).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.headers[header::CONTENT_TYPE], "image/png");
        // After a reset the same address may show another photo.
        assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    }
}

// --- The reset ---------------------------------------------------------------

async fn change(app: &TestApp) -> i64 {
    let pool = &app.state.pool;
    sqlx::raw_sql(
        "UPDATE santri SET full_name = 'Nama Baru' WHERE nis = '12005'; \
         DELETE FROM guardians WHERE id = (SELECT MIN(id) FROM guardians); \
         INSERT INTO classes(name) VALUES ('Kelas baru'); \
         UPDATE pondok_profile SET name = 'Pondok lain', logo_path = 'uploads/logo.png'",
    )
    .execute(pool)
    .await
    .unwrap();
    fs::write(app.state.data_dir.uploads.join("logo.png"), PNG).unwrap();
    transfers::store_proof(&app.state, None, None, None, "manual", PNG)
        .await
        .unwrap()
}

#[tokio::test]
async fn reset_restores_the_sample() {
    let app = TestApp::new_demo().await;
    let uploads = app.state.data_dir.uploads.clone();
    login(&app, "bendahara").await;
    let other = app.swap_cookies(BTreeMap::new());
    login(&app, "admin").await;
    change(&app).await;
    let before = files(&uploads);
    assert_ne!(content(&app.state.pool).await, sample_content().await);

    let page = app.get("/demo").await;
    assert!(
        page.body.contains("action=\"/demo/reset\""),
        "{}",
        page.body
    );
    let old = app.swap_cookies(BTreeMap::new());
    app.swap_cookies(old.clone());
    assert_to_login(&app.post_form("/demo/reset", &[]).await);

    assert_same(&content(&app.state.pool).await, &sample_content().await);
    let after = files(&uploads);
    assert_eq!(after, photos(&app.state.pool).await);
    assert!(after.is_disjoint(&before), "the old photos are gone");
    assert_eq!(files(&app.state.data_dir.tmp), BTreeSet::new());

    // Nobody is logged in any more, and an open page leads to the login.
    for jar in [old, other] {
        app.swap_cookies(jar);
        let page = app.get("/santri").await;
        assert_eq!(page.status, StatusCode::SEE_OTHER, "{}", page.body);
        assert_eq!(page.headers[header::LOCATION], "/login?tujuan=%2Fsantri");
        let part = Request::get("/santri")
            .header("HX-Request", "true")
            .body(Body::empty())
            .unwrap();
        let part = app.send(part).await;
        assert_eq!(part.status, StatusCode::UNAUTHORIZED);
        assert_eq!(part.headers["HX-Redirect"], "/login");
    }
    // It is a demo still, and everybody can log in again.
    demo::check_database(&app.state.data_dir, true)
        .await
        .unwrap();
    login(&app, "admin").await;
}

#[tokio::test]
async fn a_failed_reset_changes_nothing() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    change(&app).await;
    let before = content(&app.state.pool).await;
    let photos = files(&app.state.data_dir.uploads);

    let today = sample().await.today;
    let failed = reset::reset_checked(
        &app.state,
        today,
        |_| Ok(()),
        || anyhow::bail!("listrik mati"),
    )
    .await;
    assert_eq!(failed.unwrap_err().to_string(), "listrik mati");
    // The photos must be safe on the disk before the data that names them.
    let failed = reset::reset_checked(
        &app.state,
        today,
        |_| anyhow::bail!("disk rusak"),
        || panic!("the data was taken over all the same"),
    )
    .await;
    assert_eq!(failed.unwrap_err().root_cause().to_string(), "disk rusak");

    assert_same(&content(&app.state.pool).await, &before);
    assert_eq!(files(&app.state.data_dir.uploads), photos);
    assert_eq!(files(&app.state.data_dir.tmp), BTreeSet::new());
    // Still logged in, and the next one works.
    assert_eq!(app.get("/santri").await.status, StatusCode::OK);
    reset::reset(&app.state, today).await.unwrap();
    assert_same(&content(&app.state.pool).await, &sample_content().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reset_during_use() {
    let app = Arc::new(TestApp::new_demo().await);
    login(&app, "admin").await;
    let mut requests = JoinSet::new();
    let paths = [
        "/",
        "/santri",
        "/keuangan",
        "/hafalan",
        "/keuangan/transfer",
    ];
    for n in 0..60 {
        let app = app.clone();
        requests.spawn(async move {
            // Spread over the time that the reset takes.
            tokio::time::sleep(std::time::Duration::from_millis(n * 40)).await;
            if n % 6 == 5 {
                let name = format!("Kelas {n}");
                app.post_form("/kelas/baru", &[("name", &name)]).await
            } else {
                app.get(paths[n as usize % paths.len()]).await
            }
        });
    }
    assert_to_login(&app.post_form("/demo/reset", &[]).await);
    let mut answers = BTreeMap::new();
    while let Some(res) = requests.join_next().await {
        let res = res.unwrap();
        *answers.entry(res.status).or_insert(0) += 1;
        assert!(
            [StatusCode::OK, StatusCode::SEE_OTHER].contains(&res.status),
            "{}: {}",
            res.status,
            res.body
        );
    }
    assert_eq!(answers.values().sum::<i32>(), 60);
    assert!(answers[&StatusCode::OK] > 0);
    assert_same(&content(&app.state.pool).await, &sample_content().await);
}

#[tokio::test]
async fn only_one_reset_at_a_time() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    let (one, two) = tokio::join!(
        app.post_form("/demo/reset", &[]),
        app.post_form("/demo/reset", &[])
    );
    // Either may come first.
    let (one, two) = match one.status {
        StatusCode::OK => (two, one),
        _ => (one, two),
    };
    assert_to_login(&one);
    assert_eq!(two.status, StatusCode::OK);
    assert!(two.body.contains("Reset sedang berjalan"), "{}", two.body);
}

/// The browser gave up waiting: the reset is finished all the same.
#[tokio::test]
async fn a_reset_nobody_waits_for_is_finished() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    change(&app).await;
    let wait = std::time::Duration::from_millis(100);
    let given_up = tokio::time::timeout(wait, app.post_form("/demo/reset", &[])).await;
    assert!(given_up.is_err());
    app.state.lifecycle.finish_tasks().await;
    assert_same(&content(&app.state.pool).await, &sample_content().await);
}

/// Somebody's photo is still on its way: the reset does not wait without end,
/// and does not make others wait for it.
#[tokio::test]
async fn a_reset_gives_way_to_a_slow_request() {
    let app = TestApp::new_demo().await;
    login(&app, "admin").await;
    change(&app).await;
    let before = content(&app.state.pool).await;
    let photos = files(&app.state.data_dir.uploads);
    let demo = app.state.demo.clone().unwrap();
    let slow = demo.in_use().await;
    let (res, ()) = tokio::join!(app.post_form("/demo/reset", &[]), async {
        for _ in 0..20 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            assert_eq!(app.get("/santri").await.status, StatusCode::OK);
        }
    });
    drop(slow);
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("sedang dipakai"), "{}", res.body);
    assert_same(&content(&app.state.pool).await, &before);
    assert_eq!(files(&app.state.data_dir.uploads), photos);
}

#[tokio::test]
async fn a_late_reset_moves_the_dates() {
    let today = sample().await.today;
    let tmp = tempfile::tempdir().unwrap();
    let target = DataDir::new(tmp.path().join("contoh"));
    let then = today - Duration::days(122);
    seed::build(&target, then).await.unwrap();
    let app = TestApp::new_demo().await;
    let state = AppState {
        pool: db::connect(&target).await.unwrap(),
        data_dir: Arc::new(target),
        ..app.state.clone()
    };
    state.data_dir.ensure().unwrap();
    let newest = "SELECT MAX(period) FROM bills";
    assert_eq!(texts(&state.pool, newest).await, [clock::period_of(then)]);

    reset::reset(&state, today).await.unwrap();

    assert_eq!(texts(&state.pool, newest).await, [clock::period_of(today)]);
    assert_same(&content(&state.pool).await, &sample_content().await);
    state.pool.close().await;
}

#[tokio::test]
async fn only_the_demo_has_reset() {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    login(&app, "admin").await;
    let res = app.post_form("/demo/reset", &[]).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let refused = reset::reset(&app.state, date!(2027 - 01 - 01)).await;
    assert!(refused.is_err());
    assert_eq!(count(&app.state.pool, "santri").await, 0);

    let app = TestApp::new_demo().await;
    let before = content(&app.state.pool).await;
    assert!(!app.get("/demo").await.body.contains("/demo/reset"));
    assert_to_login(&app.post_form("/demo/reset", &[]).await);
    for username in ["bendahara", "ustadz"] {
        login(&app, username).await;
        assert!(!app.get("/demo").await.body.contains("/demo/reset"));
        let res = app.post_form("/demo/reset", &[]).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
    let after = content(&app.state.pool).await;
    assert_eq!(before["santri"], after["santri"]);
    assert_eq!(before["users"], after["users"]);
}
