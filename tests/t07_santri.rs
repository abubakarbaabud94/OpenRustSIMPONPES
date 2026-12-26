mod common;

use std::collections::BTreeMap;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::auth::{CurrentUser, Role};
use openrustsimponpes::santri::{self, SantriFilter};

const PASSWORD: &str = "rahasia123";

async fn app_with_admin() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.create_user("admin", PASSWORD, &["admin"]).await;
    app.login("admin", PASSWORD).await;
    (app, id)
}

/// Switches to a new user with these roles.
async fn login_as(app: &TestApp, username: &str, roles: &[&str]) -> i64 {
    let id = app.create_user(username, PASSWORD, roles).await;
    app.swap_cookies(BTreeMap::new());
    app.login(username, PASSWORD).await;
    id
}

fn actor(id: i64, roles: &[Role]) -> CurrentUser {
    CurrentUser {
        attendance: Vec::new(),
        id,
        username: "x".into(),
        full_name: "X".into(),
        roles: roles.to_vec(),
    }
}

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{}", res.body);
}

async fn scalar(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn insert(app: &TestApp, sql: &str) -> i64 {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&app.state.pool)
        .await
        .unwrap()
        .last_insert_rowid()
}

async fn add_class(app: &TestApp, name: &str) -> i64 {
    insert(app, &format!("INSERT INTO classes(name) VALUES ('{name}')")).await
}

async fn add_halaqah(app: &TestApp, name: &str, ustadz: i64) -> i64 {
    let sql = format!("INSERT INTO halaqahs(name, ustadz_user_id) VALUES ('{name}', {ustadz})");
    insert(app, &sql).await
}

async fn add_santri(app: &TestApp, nis: &str, name: &str) -> i64 {
    sqlx::query(
        "INSERT INTO santri(nis, full_name, gender, created_at, updated_at) \
         VALUES (?, ?, 'L', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .bind(nis)
    .bind(name)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn set(app: &TestApp, id: i64, column: &str, value: &str) {
    let sql = format!("UPDATE santri SET {column} = '{value}' WHERE id = {id}");
    insert(app, &sql).await;
}

fn fields<'a>(nis: &'a str, name: &'a str, gender: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![("nis", nis), ("full_name", name), ("gender", gender)]
}

async fn search(app: &TestApp, user: &CurrentUser, filter: SantriFilter) -> (Vec<String>, u64) {
    let (rows, total) = santri::search(&app.state.pool, user, &filter)
        .await
        .unwrap();
    (rows.into_iter().map(|row| row.full_name).collect(), total)
}

fn query(q: &str) -> SantriFilter {
    SantriFilter {
        q: Some(q.into()),
        ..SantriFilter::default()
    }
}

#[tokio::test]
async fn create_santri_valid() {
    let (app, admin) = app_with_admin().await;
    let class = add_class(&app, "1A").await.to_string();
    let mut form = fields(" 00123 ", "  Muhammad Faqih ", "L");
    form.push(("class_id", &class));
    form.push(("room_id", ""));
    form.push(("birth_date", "2012-03-04"));
    let res = app.post_form("/santri/baru", &form).await;
    let id = scalar(&app, "SELECT id FROM santri").await;
    assert_redirects(&res, &format!("/santri/{id}"));

    let row: (String, String, String, Option<i64>, Option<String>) =
        sqlx::query_as("SELECT nis, full_name, status, room_id, birth_date FROM santri")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(
        row,
        (
            "00123".into(),
            "Muhammad Faqih".into(),
            "aktif".into(),
            None,
            Some("2012-03-04".into())
        )
    );
    let page = app.get(&format!("/santri/{id}")).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in ["00123", "Muhammad Faqih", "1A", "2012-03-04", "Wali"] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let logged = format!(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'create' AND entity = 'santri' \
         AND entity_id = {id} AND user_id = {admin}"
    );
    assert_eq!(scalar(&app, &logged).await, 1);
}

#[tokio::test]
async fn edit_santri() {
    let (app, _) = app_with_admin().await;
    let id = add_santri(&app, "00123", "Lama").await;
    let path = format!("/santri/{id}/ubah");
    assert!(app.get(&path).await.body.contains("value=\"00123\""));
    let mut form = fields("00124", "Baru", "P");
    form.push(("status", "lulus"));
    let res = app.post_form(&path, &form).await;
    assert_redirects(&res, &format!("/santri/{id}"));
    let sql = "SELECT COUNT(*) FROM santri WHERE nis = '00124' AND full_name = 'Baru' \
               AND gender = 'P' AND status = 'lulus'";
    assert_eq!(scalar(&app, sql).await, 1);
    let logged = "SELECT COUNT(*) FROM audit_log WHERE action = 'update' AND entity = 'santri'";
    assert_eq!(scalar(&app, logged).await, 1);

    for page in ["/santri/999", "/santri/999/ubah"] {
        assert_eq!(app.get(page).await.status, StatusCode::NOT_FOUND, "{page}");
    }
    let res = app.post_form("/santri/999/ubah", &form).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn nis_unique() {
    let (app, _) = app_with_admin().await;
    add_santri(&app, "00123", "Satu").await;
    let other = add_santri(&app, "5", "Dua").await;
    let res = app
        .post_form("/santri/baru", &fields(" 00123", "Tiga", "L"))
        .await;
    assert_refused(&res, "NIS sudah dipakai");
    assert!(res.body.contains("value=\"Tiga\""));
    let res = app
        .post_form(
            &format!("/santri/{other}/ubah"),
            &fields("00123", "Dua", "L"),
        )
        .await;
    assert_refused(&res, "NIS sudah dipakai");
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 2);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM audit_log").await, 0);
}

#[tokio::test]
async fn required_fields() {
    let (app, _) = app_with_admin().await;
    for (nis, name, gender, message) in [
        ("  ", "Ali", "L", "NIS wajib diisi"),
        ("1", "  ", "L", "Nama wajib diisi"),
        ("1", "Ali", "", "Jenis kelamin wajib dipilih"),
        ("1", "Ali", "X", "Jenis kelamin wajib dipilih"),
    ] {
        let res = app
            .post_form("/santri/baru", &fields(nis, name, gender))
            .await;
        assert_refused(&res, message);
    }
    for (key, value, message) in [
        ("birth_date", "04/03/2012", "Tanggal lahir tidak valid"),
        ("entry_date", "2026-02-30", "Tanggal masuk tidak valid"),
        ("class_id", "999", "Kelas tidak ditemukan"),
        ("room_id", "abc", "Kamar tidak ditemukan"),
        ("halaqah_id", "999", "Halaqah tidak ditemukan"),
        ("status", "hilang", "Status tidak valid"),
    ] {
        let mut form = fields("1", "Ali", "L");
        form.push((key, value));
        assert_refused(&app.post_form("/santri/baru", &form).await, message);
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 0);
}

#[tokio::test]
async fn search_by_name_or_nis_case_insensitive() {
    let (app, admin) = app_with_admin().await;
    add_santri(&app, "00123", "Muhammad Faqih").await;
    add_santri(&app, "900", "Ahmad 100% _Zaki\\").await;
    let admin = actor(admin, &[Role::Admin]);
    for q in ["muhammad", "FAQIH", " 0012 "] {
        let (names, total) = search(&app, &admin, query(q)).await;
        assert_eq!((names, total), (vec!["Muhammad Faqih".into()], 1), "{q}");
    }
    // Wildcards are searched for literally.
    for q in ["%", "_", "\\"] {
        let (names, _) = search(&app, &admin, query(q)).await;
        assert_eq!(names, ["Ahmad 100% _Zaki\\"], "{q}");
    }
    assert_eq!(search(&app, &admin, query("")).await.1, 2);
    let page = app.get("/santri?q=muhammad").await.body;
    assert!(page.contains("Muhammad Faqih") && !page.contains("Zaki"));
}

#[tokio::test]
async fn filter_by_class_and_status() {
    let (app, admin) = app_with_admin().await;
    let class = add_class(&app, "1A").await;
    let a = add_santri(&app, "1", "Anton").await;
    let b = add_santri(&app, "2", "Budi").await;
    add_santri(&app, "3", "Cecep").await;
    set(&app, a, "class_id", &class.to_string()).await;
    set(&app, b, "class_id", &class.to_string()).await;
    set(&app, b, "status", "lulus").await;
    let admin = actor(admin, &[Role::Admin]);
    let filter = SantriFilter {
        class_id: Some(class),
        ..SantriFilter::default()
    };
    assert_eq!(search(&app, &admin, filter).await.0, ["Anton", "Budi"]);
    let filter = SantriFilter {
        class_id: Some(class),
        status: Some("lulus".into()),
        ..SantriFilter::default()
    };
    assert_eq!(search(&app, &admin, filter).await.0, ["Budi"]);

    let url = format!("/santri?q=&class_id={class}&room_id=&halaqah_id=&status=aktif");
    let page = app.get(&url).await.body;
    assert!(page.contains("Anton") && !page.contains("Budi") && !page.contains("Cecep"));
}

#[tokio::test]
async fn pagination_50_per_page() {
    let (app, admin) = app_with_admin().await;
    for n in 0..120 {
        add_santri(&app, &format!("{n:05}"), &format!("Santri {n:03}")).await;
    }
    let admin = actor(admin, &[Role::Admin]);
    for (page, len, first) in [
        (0, 50, "Santri 000"),
        (1, 50, "Santri 000"),
        (3, 20, "Santri 100"),
    ] {
        let filter = SantriFilter {
            page,
            ..SantriFilter::default()
        };
        let (names, total) = search(&app, &admin, filter).await;
        assert_eq!(
            (names.len(), total, names[0].as_str()),
            (len, 120, first),
            "{page}"
        );
    }
    // The links keep the filter.
    let page = app.get("/santri?q=Santri+&page=2").await.body;
    assert!(page.contains("120 santri"));
    assert!(
        page.contains("q=Santri&#38;page=1") || page.contains("q=Santri&amp;page=1"),
        "{page}"
    );
    assert!(page.contains("page=3"));
}

#[tokio::test]
async fn htmx_gets_only_the_results() {
    let (app, _) = app_with_admin().await;
    add_santri(&app, "1", "Anton").await;
    let full = app.get("/santri").await.body;
    assert!(full.contains("<html") && full.contains("hx-get=\"/santri\""));
    assert!(full.contains("keyup changed delay:300ms"));
    let req = Request::get("/santri?q=ant")
        .header("HX-Request", "true")
        .body(Body::empty())
        .unwrap();
    let part = app.send(req).await;
    assert_eq!(part.status, StatusCode::OK);
    assert!(part.body.contains("Anton") && !part.body.contains("<html"));
    assert_eq!(part.headers[header::VARY], "HX-Request");
    let req = Request::get("/santri")
        .header("HX-Request", "true")
        .header("HX-History-Restore-Request", "true")
        .body(Body::empty())
        .unwrap();
    assert!(app.send(req).await.body.contains("<html"));
}

#[tokio::test]
async fn ustadz_sees_only_own_halaqah() {
    let (app, _) = app_with_admin().await;
    let a = app.create_user("lain", PASSWORD, &["ustadz"]).await;
    let other = add_halaqah(&app, "Halaqah B", a).await;
    let me = login_as(&app, "guru", &["ustadz"]).await;
    let own = add_halaqah(&app, "Halaqah A", me).await;
    let mine = add_santri(&app, "1", "Anton").await;
    let theirs = add_santri(&app, "2", "Budi").await;
    let none = add_santri(&app, "3", "Cecep").await;
    set(&app, mine, "halaqah_id", &own.to_string()).await;
    set(&app, theirs, "halaqah_id", &other.to_string()).await;

    let list = app.get("/santri").await.body;
    assert!(list.contains("Anton") && !list.contains("Budi") && !list.contains("Cecep"));
    assert!(!list.contains("Pindah kelas") && !list.contains("/santri/baru"));
    let list = app.get(&format!("/santri?halaqah_id={other}")).await.body;
    assert!(!list.contains("Budi"));
    assert_eq!(
        app.get(&format!("/santri/{mine}")).await.status,
        StatusCode::OK
    );
    for id in [theirs, none] {
        let res = app.get(&format!("/santri/{id}")).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(app.get("/santri/999").await.status, StatusCode::NOT_FOUND);
    for path in [
        "/santri/baru".to_owned(),
        format!("/santri/{mine}/ubah"),
        "/santri/pindah-kelas".to_owned(),
    ] {
        let res = app.post_form(&path, &fields("9", "X", "L")).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }

    let ustadz = actor(me, &[Role::Ustadz]);
    assert_eq!(
        search(&app, &ustadz, query("")).await,
        (vec!["Anton".into()], 1)
    );
    assert_eq!(search(&app, &ustadz, query("Budi")).await.1, 0);
    let pool = &app.state.pool;
    assert!(santri::visible_to(pool, &ustadz, mine).await.unwrap());
    assert!(!santri::visible_to(pool, &ustadz, theirs).await.unwrap());
    assert!(!santri::visible_to(pool, &ustadz, none).await.unwrap());
    // Several roles give the union of what they allow.
    for role in [Role::Admin, Role::Bendahara] {
        let both = actor(me, &[Role::Ustadz, role]);
        assert_eq!(search(&app, &both, query("")).await.1, 3);
        assert!(santri::visible_to(pool, &both, theirs).await.unwrap());
        assert!(!santri::visible_to(pool, &both, 999).await.unwrap());
    }
    let nobody = actor(me, &[]);
    assert_eq!(search(&app, &nobody, query("")).await.1, 0);
    assert!(!santri::visible_to(pool, &nobody, mine).await.unwrap());
}

#[tokio::test]
async fn bendahara_cannot_edit() {
    let app = TestApp::new().await;
    login_as(&app, "kas", &["bendahara"]).await;
    let id = add_santri(&app, "1", "Anton").await;
    let list = app.get("/santri").await.body;
    assert!(list.contains("Anton") && !list.contains("Pindah kelas"));
    let detail = app.get(&format!("/santri/{id}")).await;
    assert_eq!(detail.status, StatusCode::OK);
    assert!(!detail.body.contains("/ubah"));
    for path in ["/santri/baru".to_owned(), format!("/santri/{id}/ubah")] {
        assert_eq!(app.get(&path).await.status, StatusCode::FORBIDDEN, "{path}");
        let res = app.post_form(&path, &fields("2", "X", "L")).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    let class = add_class(&app, "1A").await.to_string();
    let id = id.to_string();
    let res = app
        .post_form(
            "/santri/pindah-kelas",
            &[("ids[]", &id), ("class_id", &class)],
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let sql = "SELECT COUNT(*) FROM santri WHERE full_name = 'Anton' AND class_id IS NULL";
    assert_eq!(scalar(&app, sql).await, 1);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 1);
}

#[tokio::test]
async fn bulk_move_class() {
    let (app, admin) = app_with_admin().await;
    let class = add_class(&app, "2B").await;
    let mut ids = Vec::new();
    for nis in ["1", "2", "3", "4"] {
        ids.push(add_santri(&app, nis, nis).await.to_string());
    }
    assert!(app.get("/santri").await.body.contains("Pindah kelas"));
    let target = class.to_string();

    // Refused without changing anything.
    for (first, class_id, message) in [
        (ids[0].as_str(), "999", "Kelas tidak ditemukan"),
        (ids[0].as_str(), "", "Pilih kelas tujuan"),
        ("999", target.as_str(), "Santri tidak ditemukan"),
    ] {
        let form = [
            ("ids[]", ids[1].as_str()),
            ("ids[]", first),
            ("class_id", class_id),
        ];
        let res = app.post_form("/santri/pindah-kelas", &form).await;
        assert_refused(&res, message);
    }
    let res = app
        .post_form("/santri/pindah-kelas", &[("class_id", &target)])
        .await;
    assert_refused(&res, "Pilih minimal satu santri");
    let moved = "SELECT COUNT(*) FROM santri WHERE class_id IS NOT NULL";
    assert_eq!(scalar(&app, moved).await, 0);

    let form = [
        ("ids[]", ids[0].as_str()),
        ("ids[]", ids[1].as_str()),
        ("ids[]", ids[2].as_str()),
        ("class_id", target.as_str()),
    ];
    // No class was searched for, so everybody is shown again.
    let res = app.post_form("/santri/pindah-kelas", &form).await;
    assert_redirects(
        &res,
        &format!("/santri?page=1&dipindah=3&ke={class}#results"),
    );
    assert_eq!(scalar(&app, moved).await, 3);
    let logged = format!(
        "SELECT COUNT(DISTINCT entity_id) FROM audit_log \
         WHERE action = 'update' AND entity = 'santri' AND user_id = {admin}"
    );
    assert_eq!(scalar(&app, &logged).await, 3);
    // Sending it again moves nobody, so nothing more is logged.
    app.post_form("/santri/pindah-kelas", &form).await;
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM audit_log").await, 3);
}

#[tokio::test]
async fn refused_move_keeps_filter_and_ticks() {
    let (app, _) = app_with_admin().await;
    let class = add_class(&app, "1A").await;
    let mut ids = Vec::new();
    for n in 0..60 {
        let id = add_santri(&app, &format!("{n:05}"), &format!("Santri {n:03}")).await;
        set(&app, id, "class_id", &class.to_string()).await;
        ids.push(id.to_string());
    }
    // The bulk form sends the search it was shown with.
    let query = format!("q=Santri&class_id={class}&page=2");
    let list = app.get(&format!("/santri?{query}")).await.body;
    let action = list
        .split("action=\"/santri/pindah-kelas?")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("bulk form action")
        .replace("&#38;", "&")
        .replace("&amp;", "&");
    assert_eq!(action, query);

    let form = [("ids[]", ids[55].as_str()), ("class_id", "")];
    let res = app
        .post_form(&format!("/santri/pindah-kelas?{action}"), &form)
        .await;
    assert_refused(&res, "Pilih kelas tujuan");
    assert!(res.body.contains("value=\"Santri\""), "{}", res.body);
    assert!(res.body.contains(&format!("value=\"{class}\" selected")));
    assert!(res.body.contains("60 santri, halaman 2 dari 2"));
    assert!(res.body.contains(&format!("value=\"{}\" checked", ids[55])));
    assert!(!res.body.contains(&format!("value=\"{}\" checked", ids[56])));
}
