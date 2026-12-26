mod common;

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use common::{TestApp, TestResponse};
use openrustsimponpes::auth::{CurrentUser, Role};
use openrustsimponpes::finance::{clock, settings as app_settings};
use openrustsimponpes::hafalan::rekap;
use openrustsimponpes::hafalan::setoran::{self, NewSetoran};
use openrustsimponpes::hafalan::settings::{self, Preset};
use openrustsimponpes::quran::{self, Ayah};
use time::{Date, Month};

const PASSWORD: &str = "rahasia123";
const BAD_DAYS: &str = "Jumlah hari 1 sampai 60";

struct Pondok {
    app: TestApp,
    admin: i64,
    u1: i64,
    ahmad: i64,
    budi: i64,
    citra: i64,
    dewi: i64,
    halaqah_a: i64,
}

async fn halaqah(app: &TestApp, name: &str, ustadz: i64, santri: &[i64]) -> i64 {
    let id = sqlx::query("INSERT INTO halaqahs(name, ustadz_user_id) VALUES (?, ?)")
        .bind(name)
        .bind(ustadz)
        .execute(&app.state.pool)
        .await
        .unwrap()
        .last_insert_rowid();
    for &one in santri {
        sqlx::query("UPDATE santri SET halaqah_id = ? WHERE id = ?")
            .bind(id)
            .bind(one)
            .execute(&app.state.pool)
            .await
            .unwrap();
    }
    id
}

/// Preset Dua, halaqah A (u1: Ahmad, Budi, Citra) and B (u2: Dewi).
async fn pondok() -> Pondok {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", PASSWORD, &["admin"]).await;
    let u1 = app.create_user("u1", PASSWORD, &["ustadz"]).await;
    let u2 = app.create_user("u2", PASSWORD, &["ustadz"]).await;
    app.create_user("bendahara", PASSWORD, &["bendahara"]).await;
    let ahmad = app.create_santri("101", "Ahmad", "L", None).await;
    let budi = app.create_santri("102", "Budi", "L", None).await;
    let citra = app.create_santri("103", "Citra", "P", None).await;
    let dewi = app.create_santri("201", "Dewi", "P", None).await;
    let halaqah_a = halaqah(&app, "Halaqah A", u1, &[ahmad, budi, citra]).await;
    halaqah(&app, "Halaqah B", u2, &[dewi]).await;
    settings::apply_preset(&app.state.pool, admin, Preset::Dua)
        .await
        .unwrap();
    Pondok {
        app,
        admin,
        u1,
        ahmad,
        budi,
        citra,
        dewi,
        halaqah_a,
    }
}

fn user(id: i64, roles: &[Role]) -> CurrentUser {
    CurrentUser {
        attendance: Vec::new(),
        id,
        username: format!("user{id}"),
        full_name: format!("User {id}"),
        roles: roles.to_vec(),
    }
}

async fn login(app: &TestApp, name: &str) {
    let res = app.login(name, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "login {name}");
}

async fn today(app: &TestApp) -> Date {
    clock::local_today(app_settings::zone(&app.state.pool).await.unwrap())
}

fn date(year: i32, month: Month, day: u8) -> Date {
    Date::from_calendar_date(year, month, day).unwrap()
}

/// Records as ustadz u1 and returns the id.
async fn record_on(
    p: &Pondok,
    santri_id: i64,
    on: Date,
    kind: &str,
    start: (u8, u16),
    end: (u8, u16),
    grade: &str,
) -> i64 {
    let pool = &p.app.state.pool;
    let type_id = sqlx::query_scalar("SELECT id FROM setoran_types WHERE name = ?")
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap();
    let grade_id = sqlx::query_scalar("SELECT id FROM setoran_grades WHERE name = ?")
        .bind(grade)
        .fetch_one(pool)
        .await
        .unwrap();
    let ayah = |(surah, ayah)| Ayah { surah, ayah };
    let new = NewSetoran {
        santri_id,
        recorded_on: on,
        type_id,
        range: quran::range(ayah(start), ayah(end)).unwrap(),
        grade_id,
        note: None,
        form_token: None,
    };
    setoran::record(pool, &user(p.u1, &[Role::Ustadz]), new)
        .await
        .unwrap()
}

async fn cancel(p: &Pondok, id: i64) {
    let actor = user(p.u1, &[Role::Ustadz]);
    setoran::cancel(&p.app.state.pool, &actor, id, "salah santri")
        .await
        .unwrap();
}

fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(text), "{text}: {}", res.body);
}

fn rekap_path(santri: i64) -> String {
    format!("/hafalan/santri/{santri}")
}

#[tokio::test]
async fn total_rules() {
    let p = pondok().await;
    let now = today(&p.app).await;
    let a = p.ahmad;
    record_on(&p, a, now, "Ziyadah", (78, 1), (78, 20), "Mumtaz").await;
    record_on(&p, a, now, "Ziyadah", (78, 15), (78, 40), "Jayyid").await;
    record_on(&p, a, now, "Ziyadah", (79, 1), (79, 46), "Ulang").await;
    record_on(&p, a, now, "Murajaah", (1, 1), (1, 7), "Mumtaz").await;
    let wrong = record_on(&p, a, now, "Ziyadah", (80, 1), (80, 42), "Mumtaz").await;
    cancel(&p, wrong).await;
    let total = rekap::total(&p.app.state.pool, a).await.unwrap();
    assert_eq!(total.ayat, 40);
    assert!(total.completed_juz.is_empty());
    let label = total.label();
    assert!(label.starts_with("± "), "{label}");
    assert!(label.contains("40 ayat"), "{label}");
    assert!(label.contains(" juz · ± "), "{label}");
}

#[tokio::test]
async fn completed_juz_listed() {
    let p = pondok().await;
    let now = today(&p.app).await;
    record_on(&p, p.ahmad, now, "Ziyadah", (78, 1), (114, 6), "Mumtaz").await;
    let total = rekap::total(&p.app.state.pool, p.ahmad).await.unwrap();
    assert_eq!(total.completed_juz, [30]);
    assert_eq!(total.label(), "± 1,0 juz · ± 23,0 halaman · 564 ayat");
    login(&p.app, "u1").await;
    let page = p.app.get(&rekap_path(p.ahmad)).await;
    assert_shows(&page, "Juz selesai: 30");
    assert_shows(&page, &total.label());
}

#[tokio::test]
async fn weekly_buckets() {
    let p = pondok().await;
    let a = p.ahmad;
    let monday = date(2026, Month::January, 12);
    let sunday = date(2026, Month::January, 11);
    let earlier = date(2026, Month::January, 5);
    record_on(&p, a, monday, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    record_on(&p, a, sunday, "Murajaah", (1, 1), (1, 7), "Mumtaz").await;
    record_on(&p, a, earlier, "Ziyadah", (78, 11), (78, 15), "Jayyid").await;
    let gone = record_on(&p, a, earlier, "Ziyadah", (78, 16), (78, 20), "Mumtaz").await;
    cancel(&p, gone).await;
    let today = date(2026, Month::January, 14);
    let weeks = rekap::weekly(&p.app.state.pool, a, today, 3).await.unwrap();
    let mondays: Vec<Date> = weeks.iter().map(|w| w.monday).collect();
    assert_eq!(mondays, [date(2025, Month::December, 29), earlier, monday]);
    let counts: Vec<u32> = weeks.iter().map(|w| w.setoran).collect();
    assert_eq!(counts, [0, 2, 1]);
    let ayat: Vec<u32> = weeks.iter().map(|w| w.new_ayat).collect();
    assert_eq!(ayat, [0, 5, 10]);
}

#[tokio::test]
async fn summary_since_counts() {
    let p = pondok().await;
    let a = p.ahmad;
    let now = today(&p.app).await;
    let ago = |days| now - time::Duration::days(days);
    let pool = &p.app.state.pool;
    let from = ago(27);

    let empty = rekap::summary_since(pool, a, from).await.unwrap();
    assert_eq!((empty.setoran, empty.new_ayat, empty.last), (0, 0, None));

    record_on(&p, a, ago(28), "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    // Before the period: nothing in it, but the last date is still known.
    let old = rekap::summary_since(pool, a, from).await.unwrap();
    assert_eq!((old.setoran, old.new_ayat, old.last), (0, 0, Some(ago(28))));

    record_on(&p, a, from, "Ziyadah", (78, 11), (78, 15), "Mumtaz").await;
    record_on(&p, a, ago(2), "Ziyadah", (78, 16), (78, 40), "Ulang").await;
    record_on(&p, a, ago(1), "Murajaah", (1, 1), (1, 7), "Mumtaz").await;
    let gone = record_on(&p, a, now, "Ziyadah", (79, 1), (79, 9), "Mumtaz").await;
    cancel(&p, gone).await;
    let found = rekap::summary_since(pool, a, from).await.unwrap();
    assert_eq!((found.setoran, found.new_ayat), (3, 5));
    assert_eq!(found.last, Some(ago(1)));
    assert_eq!(found.total.ayat, 15);
}

/// Ahmad recited today, Budi five days ago, Citra never.
async fn idle_pondok() -> Pondok {
    let p = pondok().await;
    let now = today(&p.app).await;
    record_on(&p, p.ahmad, now, "Ziyadah", (1, 1), (1, 7), "Mumtaz").await;
    let five = now - time::Duration::days(5);
    record_on(&p, p.budi, five, "Ziyadah", (1, 1), (1, 7), "Mumtaz").await;
    // A cancelled one does not count.
    let gone = record_on(&p, p.citra, now, "Ziyadah", (1, 1), (1, 7), "Mumtaz").await;
    cancel(&p, gone).await;
    p
}

async fn idle(p: &Pondok, days: u16) -> Vec<String> {
    let actor = user(p.u1, &[Role::Ustadz]);
    let now = today(&p.app).await;
    rekap::halaqah_idle(&p.app.state.pool, &actor, None, now, days)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.full_name)
        .collect()
}

#[tokio::test]
async fn idle_list() {
    let p = idle_pondok().await;
    assert_eq!(idle(&p, 3).await, ["Budi", "Citra"]);
    assert_eq!(idle(&p, 7).await, ["Citra"]);
    // The first day of the period is today - days + 1.
    assert_eq!(idle(&p, 6).await, ["Citra"]);
    assert_eq!(idle(&p, 5).await, ["Budi", "Citra"]);

    login(&p.app, "u1").await;
    let five = today(&p.app).await - time::Duration::days(5);
    let page = p.app.get("/hafalan/halaqah").await;
    assert_shows(&page, "Budi");
    assert_shows(&page, "Citra");
    assert_shows(&page, "belum pernah setor");
    assert_shows(&page, "terakhir ");
    assert_shows(&page, &format!(" {}", five.year()));
    assert_shows(&page, &format!("/hafalan/santri/{}/setor", p.budi));
    assert_shows(&page, "value=\"3\"");
    assert!(!page.body.contains("Ahmad"), "{}", page.body);
    assert!(!page.body.contains(BAD_DAYS), "{}", page.body);

    for (asked, used) in [("99", "60"), ("0", "1"), ("-4", "1"), ("banyak", "3")] {
        let page = p.app.get(&format!("/hafalan/halaqah?hari={asked}")).await;
        assert_shows(&page, BAD_DAYS);
        assert_shows(&page, &format!("value=\"{used}\""));
    }
    let week = p.app.get("/hafalan/halaqah?hari=7").await;
    assert_shows(&week, "Citra");
    assert!(!week.body.contains("Budi"), "{}", week.body);
}

#[tokio::test]
async fn idle_order_oldest_then_never_then_name() {
    let p = pondok().await;
    let now = today(&p.app).await;
    let ago = |days| now - time::Duration::days(days);
    record_on(&p, p.citra, ago(20), "Ziyadah", (1, 1), (1, 7), "Mumtaz").await;
    record_on(&p, p.budi, ago(10), "Ziyadah", (1, 1), (1, 7), "Mumtaz").await;
    assert_eq!(idle(&p, 3).await, ["Citra", "Budi", "Ahmad"]);
    // Santri who have left are not asked for.
    sqlx::query("UPDATE santri SET status = 'keluar' WHERE id = ?")
        .bind(p.budi)
        .execute(&p.app.state.pool)
        .await
        .unwrap();
    assert_eq!(idle(&p, 3).await, ["Citra", "Ahmad"]);
}

#[tokio::test]
async fn admin_picks_halaqah() {
    let p = idle_pondok().await;
    let now = today(&p.app).await;
    let admin = user(p.admin, &[Role::Admin]);
    let all = rekap::halaqah_idle(&p.app.state.pool, &admin, None, now, 3)
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
    login(&p.app, "admin").await;
    let page = p.app.get("/hafalan/halaqah").await;
    assert_shows(&page, "Semua halaqah");
    assert_shows(&page, "Dewi");
    assert_shows(&page, "Budi");
    let one = p
        .app
        .get(&format!("/hafalan/halaqah?id={}&hari=3", p.halaqah_a))
        .await;
    assert_shows(&one, "Budi");
    assert!(!one.body.contains("Dewi"), "{}", one.body);
    let res = p.app.get("/hafalan/halaqah?id=999").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_shows(&p.app.get("/hafalan/halaqah?id=&hari=3").await, "Dewi");
}

#[tokio::test]
async fn santri_page() {
    let p = pondok().await;
    let day = date(2026, Month::January, 5);
    record_on(&p, p.ahmad, day, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    let gone = record_on(&p, p.ahmad, day, "Ziyadah", (78, 11), (78, 20), "Jayyid").await;
    cancel(&p, gone).await;
    let now = today(&p.app).await;
    record_on(&p, p.ahmad, now, "Murajaah", (1, 1), (1, 7), "Maqbul").await;
    login(&p.app, "u1").await;
    let page = p.app.get(&rekap_path(p.ahmad)).await;
    for text in [
        "10 ayat",
        "Juz selesai: belum ada",
        "<svg",
        "viewBox=",
        "<table",
        "5 Januari 2026",
        "An-Naba&#39; 1–10",
        "Mumtaz",
        "Murajaah",
        "Nama u1",
        "dibatalkan",
        "<s>An-Naba&#39; 11–20</s>",
        &format!("/hafalan/santri/{}/setor", p.ahmad),
    ] {
        assert_shows(&page, text);
    }
    // Twelve weeks, in the chart and in the table.
    assert_eq!(page.body.matches("<rect").count(), 12, "{}", page.body);
    assert_eq!(page.body.matches("<th scope=\"row\">").count(), 12);
    let monday = now - time::Duration::days(i64::from(now.weekday().number_days_from_monday()));
    let label = format!(">{}/{}</text>", monday.day(), u8::from(monday.month()));
    assert_shows(&page, &label);
    assert!(!page.body.contains("Berikutnya"), "{}", page.body);

    for _ in 0..19 {
        record_on(&p, p.ahmad, now, "Murajaah", (1, 1), (1, 7), "Maqbul").await;
    }
    let first = p.app.get(&rekap_path(p.ahmad)).await;
    assert_shows(&first, "?page=2");
    assert!(!first.body.contains("dibatalkan"), "{}", first.body);
    let second = p.app.get(&format!("{}?page=2", rekap_path(p.ahmad))).await;
    assert_shows(&second, "?page=1");
    assert_shows(&second, "5 Januari 2026");
}

#[tokio::test]
async fn links_from_other_pages() {
    let p = pondok().await;
    let now = today(&p.app).await;
    record_on(&p, p.ahmad, now, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    for name in ["u1", "admin"] {
        login(&p.app, name).await;
        assert_shows(&p.app.get("/hafalan").await, "href=\"/hafalan/halaqah\"");
        let detail = p.app.get(&format!("/santri/{}", p.ahmad)).await;
        assert_shows(&detail, "id=\"hafalan\"");
        assert_shows(&detail, "10 ayat");
        assert_shows(&detail, &format!("href=\"{}\"", rekap_path(p.ahmad)));
        assert_shows(&detail, "Rekap hafalan");
    }
}

#[tokio::test]
async fn access() {
    let p = idle_pondok().await;
    login(&p.app, "u2").await;
    let res = p.app.get(&rekap_path(p.ahmad)).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = p.app.get(&rekap_path(9999)).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let own = p.app.get("/hafalan/halaqah").await;
    assert_shows(&own, "Dewi");
    assert!(!own.body.contains("Ahmad"), "{}", own.body);
    assert!(!own.body.contains("Budi"), "{}", own.body);
    assert!(!own.body.contains("Semua halaqah"), "{}", own.body);
    let other = format!("/hafalan/halaqah?id={}", p.halaqah_a);
    assert_eq!(p.app.get(&other).await.status, StatusCode::FORBIDDEN);
    assert_shows(&p.app.get(&rekap_path(p.dewi)).await, "Dewi");

    login(&p.app, "bendahara").await;
    for path in [rekap_path(p.ahmad), "/hafalan/halaqah".to_owned()] {
        assert_eq!(
            p.app.get(&path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    let detail = p.app.get(&format!("/santri/{}", p.ahmad)).await;
    assert_shows(&detail, "Ahmad");
    assert!(!detail.body.contains("id=\"hafalan\""), "{}", detail.body);
    assert!(!detail.body.contains("Rekap hafalan"), "{}", detail.body);

    // An ustadz who is also bendahara sees every santri, but no other's hafalan.
    p.app
        .create_user("u3", PASSWORD, &["ustadz", "bendahara"])
        .await;
    login(&p.app, "u3").await;
    let detail = p.app.get(&format!("/santri/{}", p.ahmad)).await;
    assert_shows(&detail, "Ahmad");
    assert!(!detail.body.contains("id=\"hafalan\""), "{}", detail.body);
}

async fn timed<T>(what: &str, limit: Duration, work: impl Future<Output = T>) -> T {
    let start = Instant::now();
    let result = work.await;
    let took = start.elapsed();
    println!("{what}: {took:?}");
    assert!(took < limit, "{what} took {took:?}");
    result
}

/// 2.000 santri in one halaqah and 300.000 setoran: 1.000 for the first santri,
/// and the latest of every even-numbered one more than ten days old.
#[tokio::test]
async fn volume() {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", PASSWORD, &["admin"]).await;
    let ustadz = app.create_user("u1", PASSWORD, &["ustadz"]).await;
    settings::apply_preset(&app.state.pool, admin, Preset::Dua)
        .await
        .unwrap();
    let now = today(&app).await;
    let mut tx = app.state.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let statements = [
        format!("INSERT INTO halaqahs(id, name, ustadz_user_id) VALUES (1, 'Besar', {ustadz})"),
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO santri(id, nis, full_name, gender, halaqah_id, created_at, updated_at) \
         SELECT i, printf('%05d', i), printf('Santri %05d', i), 'L', 1, \
         '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z' FROM n"
            .to_owned(),
        format!(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 299999), \
             m(i, santri) AS (SELECT i, CASE WHEN i < 1000 THEN 1 ELSE 2 + i % 1999 END FROM n) \
             INSERT INTO setoran(santri_id, recorded_on, ustadz_user_id, type_id, start_surah, \
             start_ayah, end_surah, end_ayah, grade_id, created_at) \
             SELECT santri, date('{now}', '-' || \
             (i % 365 + CASE WHEN santri % 2 = 0 THEN 10 ELSE 0 END) || ' days'), {ustadz}, \
             1, 2, i % 280 + 1, 2, i % 280 + 6, 1, '2025-01-01T00:00:00Z' FROM m"
        ),
    ];
    for sql in statements {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let pool = &app.state.pool;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM setoran")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, 300_000);
    let second = Duration::from_secs(1);
    let actor = user(ustadz, &[Role::Ustadz]);
    let rows = timed(
        "halaqah_idle",
        second,
        rekap::halaqah_idle(pool, &actor, Some(1), now, 3),
    )
    .await
    .unwrap();
    assert!((1000..2000).contains(&rows.len()), "{}", rows.len());
    let total = timed("total", second, rekap::total(pool, 1)).await.unwrap();
    assert!(total.ayat >= 280, "{}", total.ayat);
    timed("weekly", second, rekap::weekly(pool, 1, now, 12))
        .await
        .unwrap();
    for (name, limit) in [("u1", 2), ("admin", 2)] {
        login(&app, name).await;
        let limit = Duration::from_secs(limit);
        for path in ["/hafalan/halaqah", "/hafalan/santri/1", "/santri/1"] {
            let res = timed(path, limit, app.get(path)).await;
            assert_eq!(res.status, StatusCode::OK, "{path}");
        }
    }
}

/// 0 is how the list page names "Tanpa halaqah"; here it means no choice.
#[tokio::test]
async fn halaqah_zero_means_all() {
    let p = idle_pondok().await;
    login(&p.app, "admin").await;
    assert_shows(&p.app.get("/hafalan/halaqah?id=0&hari=3").await, "Dewi");
    login(&p.app, "u1").await;
    let res = p.app.get("/hafalan/halaqah?id=0&hari=3").await;
    assert_shows(&res, "Budi");
    assert!(!res.body.contains("Dewi"), "{}", res.body);
}
