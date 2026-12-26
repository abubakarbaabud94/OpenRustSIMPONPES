//! Attendance at the congregational prayers.

mod common;

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::finance::clock::{self, Zone};
use sqlx::AssertSqlSafe;
use time::{Date, Duration};

const PASSWORD: &str = "rahasia123";

fn today() -> Date {
    clock::local_today(Zone::Wib)
}

struct Pondok {
    app: TestApp,
    /// Boys: in room A, in room B, without a room.
    boys: [i64; 3],
    girls: [i64; 2],
    officer: i64,
    jars: BTreeMap<&'static str, BTreeMap<String, String>>,
}

impl Pondok {
    /// `petugas` takes the boys, `putri` the girls, `lain` is another ustadz.
    async fn new() -> Self {
        let app = TestApp::new().await;
        app.create_user("admin", PASSWORD, &["admin"]).await;
        let officer = app.create_user("petugas", PASSWORD, &["ustadz"]).await;
        let girls_officer = app.create_user("putri", PASSWORD, &["ustadz"]).await;
        app.create_user("lain", PASSWORD, &["ustadz"]).await;
        app.create_user("uang", PASSWORD, &["bendahara"]).await;
        let boys = [
            app.create_santri("001", "Ahmad", "L", None).await,
            app.create_santri("002", "Bilal", "L", None).await,
            app.create_santri("003", "Cahya", "L", None).await,
        ];
        let girls = [
            app.create_santri("101", "Aisyah", "P", None).await,
            app.create_santri("102", "Fatimah", "P", None).await,
        ];
        let mut jars = BTreeMap::new();
        for name in ["admin", "petugas", "putri", "lain", "uang"] {
            app.swap_cookies(BTreeMap::new());
            assert_eq!(
                app.login(name, PASSWORD).await.status,
                StatusCode::SEE_OTHER
            );
            jars.insert(name, app.swap_cookies(BTreeMap::new()));
        }
        let pondok = Self {
            app,
            boys,
            girls,
            officer,
            jars,
        };
        pondok
            .sql("INSERT INTO rooms(id, name) VALUES (1, 'Kamar A'), (2, 'Kamar B')")
            .await;
        pondok
            .sql(&format!(
                "UPDATE santri SET room_id = 1 WHERE id = {}",
                boys[0]
            ))
            .await;
        pondok
            .sql(&format!(
                "UPDATE santri SET room_id = 2 WHERE id = {}",
                boys[1]
            ))
            .await;
        let (officer, girls_officer) = (officer.to_string(), girls_officer.to_string());
        let mut fields: Vec<(&str, &str)> = ["subuh", "zuhur", "asar", "magrib", "isya"]
            .map(|prayer| ("salat", prayer))
            .to_vec();
        fields.extend([
            ("putra", officer.as_str()),
            ("putri", girls_officer.as_str()),
        ]);
        let res = pondok.post("admin", "/absensi/pengaturan", &fields).await;
        assert_redirects(&res, "/absensi/pengaturan?disimpan=1");
        pondok
    }

    fn become_user(&self, name: &str) {
        self.app.swap_cookies(self.jars[name].clone());
    }

    async fn get(&self, name: &str, path: &str) -> TestResponse {
        self.become_user(name);
        self.app.get(path).await
    }

    async fn post(&self, name: &str, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        self.become_user(name);
        self.app.post_form(path, fields).await
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(AssertSqlSafe(sql.to_owned()))
            .execute(&self.app.state.pool)
            .await
            .unwrap();
    }

    async fn number(&self, sql: &str) -> i64 {
        sqlx::query_scalar(AssertSqlSafe(sql.to_owned()))
            .fetch_one(&self.app.state.pool)
            .await
            .unwrap()
    }

    /// Sends a sheet as the page does: everybody listed, present unless marked.
    async fn save(
        &self,
        name: &str,
        path: &str,
        version: i64,
        listed: &[i64],
        marks: &[(i64, &str)],
    ) -> TestResponse {
        let version = version.to_string();
        let names: Vec<String> = listed.iter().map(|id| format!("s{id}")).collect();
        let mut fields = vec![("versi", version.as_str())];
        for (id, field) in listed.iter().zip(&names) {
            let mark = marks.iter().find(|(marked, _)| marked == id);
            fields.push((field, mark.map_or("hadir", |(_, mark)| mark)));
        }
        self.post(name, path, &fields).await
    }

    /// Sends a sheet that must be stored.
    async fn taken(&self, path: &str, listed: &[i64], marks: &[(i64, &str)]) {
        let res = self.save("admin", path, 0, listed, marks).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER, "{path}: {}", res.body);
    }

    async fn status(&self, santri: i64) -> i64 {
        self.number(&format!(
            "SELECT status FROM attendance_entries WHERE santri_id = {santri}"
        ))
        .await
    }

    async fn sheets(&self) -> i64 {
        self.number("SELECT COUNT(*) FROM attendance_sheets").await
    }
}

#[track_caller]
fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn sheet(date: Date, prayer: &str, part: &str) -> String {
    format!("/absensi/{date}/{prayer}/{part}")
}

fn checked(page: &TestResponse, santri: i64, mark: &str) -> bool {
    page.body
        .contains(&format!(r#"name="s{santri}" value="{mark}" checked"#))
}

#[tokio::test]
async fn a_sheet_is_taken_and_corrected() {
    let p = Pondok::new().await;
    let path = sheet(today(), "subuh", "putra");
    let page = p.get("petugas", &path).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
    // By room, those without one last; nobody of the other part.
    let place = |text: &str| page.body.find(text).unwrap_or_else(|| panic!("no {text}"));
    assert!(place("Kamar A") < place("Ahmad"));
    assert!(place("Ahmad") < place("Kamar B"));
    assert!(place("Bilal") < place("Tanpa kamar"));
    assert!(place("Tanpa kamar") < place("Cahya"));
    assert!(!page.body.contains("Aisyah"));
    assert!(p.boys.iter().all(|id| checked(&page, *id, "hadir")));

    let marks = [(p.boys[0], "alpa"), (p.boys[1], "sakit")];
    let res = p.save("petugas", &path, 0, &p.boys, &marks).await;
    let day = format!("/absensi?tanggal={}", today());
    assert_redirects(&res, &format!("{day}&disimpan=subuh-putra"));
    let home = p
        .get("petugas", &format!("{day}&disimpan=subuh-putra"))
        .await;
    assert!(home.body.contains("Absen Subuh Putra tersimpan"));
    assert!(home.body.contains("1 alpa, 1 uzur"), "{}", home.body);
    assert!(home.body.contains("Belum dicatat"));

    let page = p.get("petugas", &path).await;
    assert!(checked(&page, p.boys[0], "alpa"));
    assert!(checked(&page, p.boys[1], "sakit"));
    assert!(checked(&page, p.boys[2], "hadir"));
    assert!(page.body.contains("Tidak hadir: 2 dari 3"));

    let marks = [(p.boys[0], "masbuk")];
    let res = p.save("admin", &path, 1, &p.boys, &marks).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(p.status(p.boys[0]).await, 1);
    assert_eq!(p.status(p.boys[1]).await, 0);

    // The log says how many, but neither who nor why.
    let log: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, detail FROM audit_log WHERE entity = 'attendance_sheet' ORDER BY id",
    )
    .fetch_all(&p.app.state.pool)
    .await
    .unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!((log[0].0.as_str(), log[1].0.as_str()), ("create", "update"));
    let detail: serde_json::Value = serde_json::from_str(&log[1].1).unwrap();
    let expected = serde_json::json!({
        "date": today().to_string(), "prayer": "subuh", "part": "putra", "santri": 2
    });
    assert_eq!(detail, expected);
}

#[tokio::test]
async fn only_the_officers_of_a_part_open_it() {
    let p = Pondok::new().await;
    let boys = sheet(today(), "subuh", "putra");
    let girls = sheet(today(), "subuh", "putri");
    let boy = format!("/absensi/santri/{}", p.boys[0]);
    let girl = format!("/absensi/santri/{}", p.girls[0]);
    for (name, path, status) in [
        ("petugas", "/absensi", 200),
        ("petugas", boys.as_str(), 200),
        ("petugas", &girls, 403),
        ("petugas", "/absensi/rekap", 200),
        ("petugas", "/absensi/rekap?bagian=putri", 403),
        ("petugas", &boy, 200),
        ("petugas", &girl, 403),
        ("petugas", "/absensi/pengaturan", 403),
        ("putri", &girls, 200),
        ("putri", &boys, 403),
        ("putri", &girl, 200),
        ("admin", &boys, 200),
        ("admin", &girls, 200),
        ("admin", "/absensi/pengaturan", 200),
        ("lain", "/absensi", 403),
        ("lain", &boys, 403),
        ("lain", "/absensi/rekap", 403),
        ("lain", &boy, 403),
        ("uang", "/absensi", 403),
        ("uang", "/absensi/rekap", 403),
        ("admin", "/absensi/2026-13-01/subuh/putra", 404),
        ("admin", "/absensi/2026-01-01/dhuhur/putra", 404),
        ("admin", "/absensi/2026-01-01/subuh/semua", 404),
    ] {
        assert_eq!(p.get(name, path).await.status, status, "{name} {path}");
    }
    let refused = p.save("petugas", &girls, 0, &p.girls, &[]).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let refused = p.post("petugas", &format!("{boys}/hapus"), &[]).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    let refused = p
        .post("petugas", "/absensi/pengaturan", &[("salat", "subuh")])
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(p.sheets().await, 0);

    let link = r#"<a href="/absensi">"#;
    for (name, shown) in [
        ("admin", true),
        ("petugas", true),
        ("lain", false),
        ("uang", false),
    ] {
        let home = p.get(name, "/").await;
        assert_eq!(home.body.contains(link), shown, "{name}");
    }
    p.app.swap_cookies(BTreeMap::new());
    let res = p.app.get("/absensi").await;
    assert_redirects(&res, "/login?tujuan=%2Fabsensi");
}

#[tokio::test]
async fn an_officer_without_the_role_or_the_appointment_is_out() {
    let p = Pondok::new().await;
    let id = p.officer;
    p.sql(&format!(
        "UPDATE user_roles SET role = 'bendahara' WHERE user_id = {id}"
    ))
    .await;
    assert_eq!(p.get("petugas", "/absensi").await.status, 403);
    p.sql(&format!(
        "UPDATE user_roles SET role = 'ustadz' WHERE user_id = {id}"
    ))
    .await;
    assert_eq!(p.get("petugas", "/absensi").await.status, 200);
    let res = p
        .post("admin", "/absensi/pengaturan", &[("salat", "subuh")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(p.get("petugas", "/absensi").await.status, 403);
    // Only an active ustadz can be appointed.
    let treasurer = p
        .number("SELECT id FROM users WHERE username = 'uang'")
        .await
        .to_string();
    let fields = [
        ("salat", "subuh"),
        ("putra", treasurer.as_str()),
        ("putri", "999"),
    ];
    p.post("admin", "/absensi/pengaturan", &fields).await;
    assert_eq!(
        p.number("SELECT COUNT(*) FROM attendance_officers").await,
        0
    );
    let page = p.get("admin", "/absensi").await;
    assert!(page.body.contains("Belum ada petugas absen"));
}

#[tokio::test]
async fn a_second_officer_does_not_overwrite() {
    let p = Pondok::new().await;
    let path = sheet(today(), "asar", "putra");
    let mine = [(p.boys[0], "alpa")];
    let res = p.save("petugas", &path, 0, &p.boys, &mine).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    // The same click twice is no conflict.
    let res = p.save("petugas", &path, 0, &p.boys, &mine).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(p.sheets().await, 1);

    let other = [(p.boys[1], "izin")];
    let res = p.save("admin", &path, 0, &p.boys, &other).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert!(res.body.contains("baru saja disimpan orang lain"));
    // What was marked is still there, and still not stored on a second try.
    assert!(checked(&res, p.boys[1], "izin"));
    assert!(res.body.contains(r#"name="versi" value="0""#));
    assert_eq!(p.status(p.boys[0]).await, 5);
    assert_eq!(p.status(p.boys[1]).await, 0);

    // On the open page of htmx only the message comes back.
    p.become_user("admin");
    let send = |version: &str| {
        let body = format!("versi={version}&s{}=izin", p.boys[1]);
        Request::post(&path)
            .header("HX-Request", "true")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let part = p.app.send(send("0")).await;
    assert_eq!(part.status, StatusCode::OK);
    assert!(part.body.starts_with("Belum tersimpan"), "{}", part.body);
    let done = p.app.send(send("1")).await;
    let to = format!("/absensi?tanggal={}&disimpan=asar-putra", today());
    assert_eq!(done.headers["HX-Redirect"], to.as_str());
    assert_eq!(p.status(p.boys[1]).await, 2);
    // Whoever is not in the form stays as they were.
    assert_eq!(p.status(p.boys[0]).await, 5);
}

#[tokio::test]
async fn the_list_is_that_of_the_first_time() {
    let p = Pondok::new().await;
    let path = sheet(today(), "isya", "putra");
    // Came and went after the page was opened.
    let late = p.app.create_santri("004", "Dzaki", "L", None).await;
    p.sql(&format!(
        "UPDATE santri SET status = 'keluar' WHERE id = {}",
        p.boys[2]
    ))
    .await;
    let listed = [&p.boys[..], &[p.girls[0], 99999]].concat();
    p.taken(&path, &listed, &[]).await;
    let entries = "SELECT COUNT(*) FROM attendance_entries";
    assert_eq!(p.number(entries).await, 2);
    // Later changes do not touch it.
    p.sql(&format!(
        "UPDATE santri SET room_id = 2, status = 'lulus' WHERE id = {}",
        p.boys[0]
    ))
    .await;
    let page = p.get("petugas", &path).await;
    assert!(page.body.contains("Kamar A") && page.body.contains("Ahmad"));
    assert!(!page.body.contains("Dzaki"));
    let res = p
        .save("petugas", &path, 1, &[p.boys[0], late], &[(late, "alpa")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(p.number(entries).await, 2);

    let nobody = p
        .save("admin", &sheet(today(), "asar", "putra"), 0, &[], &[])
        .await;
    assert_eq!(nobody.status, StatusCode::CONFLICT);
    assert!(nobody.body.contains("Tidak ada santri di lembar ini"));
    assert_eq!(p.sheets().await, 1);
}

#[tokio::test]
async fn haid_is_for_girls_and_uzur_for_everybody_else() {
    let p = Pondok::new().await;
    let boys = sheet(today(), "subuh", "putra");
    let girls = sheet(today(), "subuh", "putri");
    let bad = p
        .save("admin", &boys, 0, &p.boys, &[(p.boys[0], "haid")])
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let bad = p
        .save("admin", &boys, 0, &p.boys, &[(p.boys[0], "bolos")])
        .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(p.sheets().await, 0);
    assert!(!p.get("admin", &boys).await.body.contains("Haid"));
    assert!(p.get("admin", &girls).await.body.contains("Haid"));

    p.taken(
        &girls,
        &p.girls,
        &[(p.girls[0], "haid"), (p.girls[1], "izin")],
    )
    .await;
    let recap = "/absensi/rekap?bagian=putri";
    let csv = format!("{recap}&format=csv");
    let day = format!("/absensi?tanggal={}", today());
    for path in [&day, recap, &csv] {
        let page = p.get("admin", path).await;
        assert_eq!(page.status, StatusCode::OK);
        // The recap explains what uzur is, in the same words for everybody.
        let body = page
            .body
            .replace("Uzur adalah izin, sakit, atau haid.", "")
            .to_lowercase();
        assert!(body.contains("uzur"), "{path}");
        for reason in ["haid", "izin", "sakit"] {
            assert!(!body.contains(reason), "{path}: {reason}");
        }
    }
    let history = p
        .get("putri", &format!("/absensi/santri/{}", p.girls[0]))
        .await;
    assert!(history.body.contains("Haid"));
    let log = "SELECT COUNT(*) FROM audit_log WHERE detail LIKE '%haid%' OR detail LIKE '%Aisyah%' \
               AND entity LIKE 'attendance%'";
    assert_eq!(p.number(log).await, 0);
}

#[tokio::test]
async fn the_recap_counts() {
    let p = Pondok::new().await;
    let [ahmad, bilal, cahya] = p.boys;
    let yesterday = today() - Duration::DAY;
    p.taken(
        &sheet(yesterday, "subuh", "putra"),
        &p.boys,
        &[(ahmad, "alpa"), (cahya, "sakit")],
    )
    .await;
    p.taken(
        &sheet(yesterday, "isya", "putra"),
        &p.boys,
        &[(ahmad, "masbuk"), (cahya, "izin")],
    )
    .await;
    p.taken(
        &sheet(today(), "subuh", "putra"),
        &p.boys,
        &[(bilal, "alpa"), (ahmad, "alpa"), (cahya, "sakit")],
    )
    .await;
    // Too long ago for the usual thirty days.
    let old = today() - Duration::days(30);
    p.taken(&sheet(old, "subuh", "putra"), &p.boys, &[(bilal, "alpa")])
        .await;

    let csv = p.get("petugas", "/absensi/rekap?format=csv").await;
    let expected = "\u{feff}NIS;Nama;Kamar;Hadir;Masbuk;Uzur;Alpa;Kehadiran\r\n\
         001;Ahmad;Kamar A;0;1;0;2;33%\r\n\
         002;Bilal;Kamar B;2;0;0;1;66%\r\n\
         003;Cahya;;0;0;3;0;\r\n";
    assert_eq!(csv.body, expected);
    let name = format!("attachment; filename=\"absensi-putra-{}.csv\"", today());
    assert_eq!(csv.headers[header::CONTENT_DISPOSITION], name.as_str());

    let page = p.get("petugas", "/absensi/rekap").await;
    assert!(page.body.contains("3 salat tercatat"));
    assert!(page.body.find("Ahmad") < page.body.find("Bilal"));
    let page = p
        .get("petugas", &format!("/absensi/rekap?dari={old}&kamar=2"))
        .await;
    assert!(page.body.contains("4 salat tercatat") && page.body.contains("2 alpa"));
    assert!(!page.body.contains("Ahmad"));
    for (query, message) in [
        ("dari=2026-02-30", "Tanggal tidak valid"),
        ("sampai=9999-12-31", "Tanggal tidak valid"),
        ("sampai=0000-01-01", "Tanggal tidak valid"),
        ("dari=2026-02-02&sampai=2026-02-01", "tidak boleh setelah"),
    ] {
        let page = p.get("petugas", &format!("/absensi/rekap?{query}")).await;
        assert!(page.body.contains(message), "{query}");
    }

    let page = p.get("petugas", &format!("/absensi/santri/{ahmad}")).await;
    assert!(page.body.contains("33%"));
    assert_eq!(page.body.matches("<strong>Alpa</strong>").count(), 2);
    assert_eq!(page.body.matches("<strong>Masbuk</strong>").count(), 1);
}

#[tokio::test]
async fn dates_have_limits() {
    let p = Pondok::new().await;
    let tomorrow = sheet(today() + Duration::DAY, "subuh", "putra");
    for name in ["petugas", "admin"] {
        assert_eq!(p.get(name, &tomorrow).await.status, 400);
        let res = p.save(name, &tomorrow, 0, &p.boys, &[]).await;
        assert!(res.body.contains("belum tiba"), "{}", res.body);
    }
    let week = sheet(today() - Duration::days(7), "subuh", "putra");
    let longer = sheet(today() - Duration::days(8), "subuh", "putra");
    let res = p.save("petugas", &week, 0, &p.boys, &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(p.get("petugas", &longer).await.status, 400);
    let res = p.save("petugas", &longer, 0, &p.boys, &[]).await;
    assert!(res.body.contains("hanya admin"));
    assert_eq!(p.sheets().await, 1);
    p.taken(&longer, &p.boys, &[]).await;
    // The officer still sees it.
    let page = p.get("petugas", &longer).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("hanya admin") && !page.body.contains(r#"id="simpan""#));
    let page = p
        .get(
            "petugas",
            &format!("/absensi?tanggal={}", today() + Duration::DAY),
        )
        .await;
    assert!(page.body.contains("belum tiba"));
}

#[tokio::test]
async fn the_prayers_are_chosen() {
    let p = Pondok::new().await;
    let subuh = sheet(today(), "subuh", "putra");
    p.taken(&subuh, &p.boys, &[]).await;
    assert_eq!(
        p.get("admin", &sheet(today(), "duha", "putra"))
            .await
            .status,
        400
    );
    let res = p
        .post("admin", "/absensi/pengaturan", &[("salat", "duha")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let home = p.get("admin", "/absensi").await.body;
    assert!(home.contains("Duha") && !home.contains("Zuhur"));
    // What was taken before stays, and can be corrected.
    assert!(home.contains(&subuh));
    let res = p
        .save("admin", &subuh, 1, &p.boys, &[(p.boys[0], "alpa")])
        .await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let res = p
        .save("admin", &sheet(today(), "zuhur", "putra"), 0, &p.boys, &[])
        .await;
    assert!(res.body.contains("tidak diabsen"));
    let res = p
        .post("admin", "/absensi/pengaturan", &[("salat", "dhuhur")])
        .await;
    assert!(res.body.contains("Pilih minimal satu salat"));
    assert!(p.get("admin", "/absensi").await.body.contains("Duha"));
}

#[tokio::test]
async fn the_excused_can_be_copied() {
    let p = Pondok::new().await;
    let yesterday = today() - Duration::DAY;
    let copied = |page: &TestResponse, name: &str, mark: &str| {
        page.body.contains(&format!(
            r#"aria-label="{name}" data-cari="{}"#,
            name.to_lowercase()
        )) && page
            .body
            .split(&format!(r#"aria-label="{name}""#))
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap()
            .contains(&format!(r#"data-salin="{mark}""#))
    };
    let zuhur = sheet(today(), "zuhur", "putri");
    p.taken(
        &sheet(yesterday, "asar", "putri"),
        &p.girls,
        &[(p.girls[1], "sakit")],
    )
    .await;
    // Before the same prayer of the day before, so more than 24 hours ago.
    p.taken(
        &sheet(yesterday, "subuh", "putri"),
        &p.girls,
        &[(p.girls[0], "izin")],
    )
    .await;
    let page = p.get("putri", &zuhur).await;
    let date = page.body.split("Salin uzur dari ").nth(1).unwrap();
    assert!(date.starts_with("Asar "), "{date}");
    assert!(copied(&page, "Fatimah", "sakit"));
    assert!(copied(&page, "Aisyah", ""));
    // The latest one counts, also when it comes later in the day before.
    p.taken(
        &sheet(today(), "subuh", "putri"),
        &p.girls,
        &[(p.girls[0], "haid"), (p.girls[1], "alpa")],
    )
    .await;
    let page = p.get("putri", &zuhur).await;
    assert!(page.body.contains("Salin uzur dari Subuh"));
    assert!(copied(&page, "Aisyah", "haid"));
    // Alpa is no reason to be away again.
    assert!(copied(&page, "Fatimah", ""));
    assert!(
        !p.get("petugas", &sheet(today(), "zuhur", "putra"))
            .await
            .body
            .contains("Salin uzur")
    );
}

#[tokio::test]
async fn an_admin_takes_a_wrong_sheet_away() {
    let p = Pondok::new().await;
    let path = sheet(today(), "magrib", "putra");
    p.taken(&path, &p.boys, &[(p.boys[0], "alpa")]).await;
    let old = p.get("admin", &path).await;
    assert!(old.body.contains("Ya, hapus lembar ini"));
    assert!(!p.get("petugas", &path).await.body.contains("hapus"));
    for _ in 0..2 {
        let res = p.post("admin", &format!("{path}/hapus"), &[]).await;
        assert_redirects(&res, &format!("/absensi?tanggal={}", today()));
    }
    assert_eq!(p.sheets().await, 0);
    assert_eq!(p.number("SELECT COUNT(*) FROM attendance_entries").await, 0);
    let deleted =
        "SELECT COUNT(*) FROM audit_log WHERE action = 'delete' AND entity = 'attendance_sheet'";
    assert_eq!(p.number(deleted).await, 1);
    // A page still open does not bring it back.
    let res = p.save("petugas", &path, 1, &p.boys, &[]).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(p.sheets().await, 0);
    // A room can go although sheets name it.
    p.taken(&path, &p.boys, &[]).await;
    p.sql("UPDATE santri SET room_id = NULL").await;
    let res = p.post("admin", "/kamar/1/hapus", &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert!(p.get("petugas", &path).await.body.contains("Tanpa kamar"));
}
