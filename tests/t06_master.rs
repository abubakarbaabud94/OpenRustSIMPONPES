mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::master::{self, MasterKind};

const PASSWORD: &str = "rahasia123";
const NAME_REQUIRED: &str = "Nama wajib diisi";
const NAME_TAKEN: &str = "Nama sudah ada";
const BAD_DATES: &str = "Tanggal selesai harus setelah tanggal mulai";
const DATES_REQUIRED: &str = "Tanggal mulai dan tanggal selesai wajib diisi";
const BAD_USTADZ: &str = "Pilih ustadz dari daftar";
const PATHS: [&str; 4] = ["/kelas", "/kamar", "/halaqah", "/tahun-ajaran"];

async fn app_with_admin() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.create_user("admin", PASSWORD, &["admin"]).await;
    app.login("admin", PASSWORD).await;
    (app, id)
}

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

/// The page came back with a message instead of saving.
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

/// (user_id, action, entity, entity_id, detail) of every audit row.
async fn audit(app: &TestApp) -> Vec<(Option<i64>, String, String, Option<i64>, String)> {
    sqlx::query_as(
        "SELECT user_id, action, entity, entity_id, COALESCE(detail, '') \
         FROM audit_log ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

async fn create(app: &TestApp, path: &str, fields: &[(&str, &str)]) {
    let res = app.post_form(&format!("{path}/baru"), fields).await;
    assert_redirects(&res, path);
}

/// `column` is the santri column pointing at the row.
async fn add_santri(app: &TestApp, nis: &str, column: &str, id: i64) {
    let sql = format!(
        "INSERT INTO santri(nis, full_name, gender, {column}, created_at, updated_at) \
         VALUES (?, 'Santri', 'L', ?, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(nis)
        .bind(id)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

fn year<'a>(name: &'a str, start: &'a str, end: &'a str) -> [(&'a str, &'a str); 3] {
    [("name", name), ("start_date", start), ("end_date", end)]
}

#[tokio::test]
async fn non_admin_forbidden() {
    let app = TestApp::new().await;
    app.create_user("guru", PASSWORD, &["ustadz", "bendahara"])
        .await;
    app.login("guru", PASSWORD).await;
    for path in PATHS {
        for page in [path.to_owned(), format!("{path}/baru"), format!("{path}/1")] {
            assert_eq!(app.get(&page).await.status, StatusCode::FORBIDDEN, "{page}");
        }
        for page in [
            format!("{path}/baru"),
            format!("{path}/1"),
            format!("{path}/1/hapus"),
        ] {
            let res = app.post_form(&page, &[("name", "X")]).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{page}");
        }
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM classes").await, 0);
    assert!(!app.get("/").await.body.contains("href=\"/pengaturan\""));
}

#[tokio::test]
async fn admin_navigation_links_the_four_pages() {
    let (app, _) = app_with_admin().await;
    let menu = app.get("/pengaturan").await.body;
    assert!(menu.contains("Data induk"));
    for path in PATHS {
        assert!(menu.contains(&format!("href=\"{path}\"")), "{path}");
        assert_eq!(app.get(path).await.status, StatusCode::OK, "{path}");
        let new = app.get(&format!("{path}/baru")).await;
        assert_eq!(new.status, StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn crud_class() {
    let (app, admin) = app_with_admin().await;
    create(&app, "/kelas", &[("name", "  1 Wustha  ")]).await;
    let id = scalar(&app, "SELECT id FROM classes WHERE name = '1 Wustha'").await;
    assert!(app.get("/kelas").await.body.contains("1 Wustha"));
    assert!(
        app.get(&format!("/kelas/{id}"))
            .await
            .body
            .contains("1 Wustha")
    );

    let res = app
        .post_form(&format!("/kelas/{id}"), &[("name", "1A Wustha")])
        .await;
    assert_redirects(&res, "/kelas");
    assert!(app.get("/kelas").await.body.contains("1A Wustha"));

    let res = app.post_form(&format!("/kelas/{id}/hapus"), &[]).await;
    assert_redirects(&res, "/kelas");
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM classes").await, 0);

    let rows = audit(&app).await;
    let actions: Vec<&str> = rows.iter().map(|row| row.1.as_str()).collect();
    assert_eq!(actions, ["create", "update", "delete"]);
    for row in &rows {
        assert_eq!(
            (row.0, row.2.as_str(), row.3),
            (Some(admin), "class", Some(id))
        );
    }
    assert!(rows[2].4.contains("1A Wustha"));
}

#[tokio::test]
async fn duplicate_name_case_insensitive() {
    let (app, _) = app_with_admin().await;
    for (path, table) in [
        ("/kelas", "classes"),
        ("/kamar", "rooms"),
        ("/halaqah", "halaqahs"),
    ] {
        create(&app, path, &[("name", "1A Wustha")]).await;
        create(&app, path, &[("name", "Lain")]).await;
        let res = app
            .post_form(&format!("{path}/baru"), &[("name", " 1a wustha ")])
            .await;
        assert_refused(&res, NAME_TAKEN);
        let other = scalar(&app, &format!("SELECT id FROM {table} WHERE name = 'Lain'")).await;
        let res = app
            .post_form(&format!("{path}/{other}"), &[("name", "1a wustha")])
            .await;
        assert_refused(&res, NAME_TAKEN);
        assert_eq!(
            scalar(&app, &format!("SELECT COUNT(*) FROM {table}")).await,
            2
        );

        // Changing only the case of a row's own name is fine.
        let res = app
            .post_form(&format!("{path}/{other}"), &[("name", "LAIN")])
            .await;
        assert_redirects(&res, path);
    }
    let dates = year("2026/2027", "2026-07-01", "2027-06-30");
    create(&app, "/tahun-ajaran", &dates).await;
    let res = app.post_form("/tahun-ajaran/baru", &dates).await;
    assert_refused(&res, NAME_TAKEN);
}

#[tokio::test]
async fn name_is_required() {
    let (app, _) = app_with_admin().await;
    for path in PATHS {
        let res = app
            .post_form(
                &format!("{path}/baru"),
                &year("   ", "2026-07-01", "2027-06-30"),
            )
            .await;
        assert_refused(&res, NAME_REQUIRED);
    }
    assert!(audit(&app).await.is_empty());
}

#[tokio::test]
async fn delete_in_use_rejected() {
    let (app, _) = app_with_admin().await;
    for (path, table, column) in [
        ("/kelas", "classes", "class_id"),
        ("/kamar", "rooms", "room_id"),
        ("/halaqah", "halaqahs", "halaqah_id"),
    ] {
        create(&app, path, &[("name", "Dipakai")]).await;
        let id = scalar(&app, &format!("SELECT id FROM {table}")).await;
        add_santri(&app, path, column, id).await;

        let res = app.post_form(&format!("{path}/{id}/hapus"), &[]).await;

        assert_refused(&res, "Tidak bisa dihapus: masih dipakai 1 santri");
        assert_eq!(
            scalar(&app, &format!("SELECT COUNT(*) FROM {table}")).await,
            1
        );
    }
    assert!(audit(&app).await.iter().all(|row| row.1 == "create"));
}

#[tokio::test]
async fn unknown_row_is_not_found() {
    let (app, _) = app_with_admin().await;
    for path in PATHS {
        let page = format!("{path}/999");
        assert_eq!(app.get(&page).await.status, StatusCode::NOT_FOUND, "{page}");
        for target in [page.clone(), format!("{page}/hapus")] {
            let res = app
                .post_form(&target, &year("X", "2026-07-01", "2027-06-30"))
                .await;
            assert_eq!(res.status, StatusCode::NOT_FOUND, "{target}");
        }
    }
    assert!(audit(&app).await.is_empty());
}

#[tokio::test]
async fn halaqah_with_ustadz() {
    let (app, _) = app_with_admin().await;
    let ustadz = app.create_user("ali", PASSWORD, &["ustadz"]).await;
    let other = app.create_user("caca", PASSWORD, &["bendahara"]).await;
    let gone = app.create_user("dodi", PASSWORD, &["ustadz"]).await;
    sqlx::query("UPDATE users SET active = 0 WHERE id = ?")
        .bind(gone)
        .execute(&app.state.pool)
        .await
        .unwrap();

    let page = app.get("/halaqah/baru").await.body;
    assert!(page.contains("Nama ali"));
    assert!(!page.contains("Nama caca") && !page.contains("Nama dodi"));

    // Anything that is not an active ustadz is refused.
    for bad in [
        other.to_string(),
        gone.to_string(),
        "999".into(),
        "abc".into(),
    ] {
        let res = app
            .post_form(
                "/halaqah/baru",
                &[("name", "Al-Fatih"), ("ustadz_user_id", &bad)],
            )
            .await;
        assert_refused(&res, BAD_USTADZ);
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM halaqahs").await, 0);

    let chosen = ustadz.to_string();
    create(
        &app,
        "/halaqah",
        &[("name", "Al-Fatih"), ("ustadz_user_id", &chosen)],
    )
    .await;
    let id = scalar(&app, "SELECT id FROM halaqahs").await;
    assert_eq!(
        scalar(&app, "SELECT ustadz_user_id FROM halaqahs").await,
        ustadz
    );
    assert!(app.get("/halaqah").await.body.contains("Nama ali"));
    let edit = app.get(&format!("/halaqah/{id}")).await.body;
    assert!(edit.contains(&format!("value=\"{ustadz}\" selected")));

    // No ustadz is a valid choice.
    let res = app
        .post_form(
            &format!("/halaqah/{id}"),
            &[("name", "Al-Fatih"), ("ustadz_user_id", "")],
        )
        .await;
    assert_redirects(&res, "/halaqah");
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM halaqahs WHERE ustadz_user_id IS NULL"
        )
        .await,
        1
    );
}

/// Renaming a halaqah must not drop its ustadz without the admin noticing.
#[tokio::test]
async fn deactivated_ustadz_can_be_kept() {
    let (app, _) = app_with_admin().await;
    let ustadz = app.create_user("ali", PASSWORD, &["ustadz"]).await;
    let gone = app.create_user("dodi", PASSWORD, &["ustadz"]).await;
    let chosen = ustadz.to_string();
    let fields = [("name", "Al-Fatih"), ("ustadz_user_id", chosen.as_str())];
    create(&app, "/halaqah", &fields).await;
    let id = scalar(&app, "SELECT id FROM halaqahs").await;
    sqlx::query("UPDATE users SET active = 0 WHERE id IN (?, ?)")
        .bind(ustadz)
        .bind(gone)
        .execute(&app.state.pool)
        .await
        .unwrap();

    let path = format!("/halaqah/{id}");
    let edit = app.get(&path).await.body;
    assert!(edit.contains(&format!("value=\"{ustadz}\" selected")));
    assert!(edit.contains("Nama ali (nonaktif)"), "{edit}");
    let renamed = [("name", "Al-Falah"), ("ustadz_user_id", chosen.as_str())];
    assert_redirects(&app.post_form(&path, &renamed).await, "/halaqah");
    assert_eq!(
        scalar(&app, "SELECT ustadz_user_id FROM halaqahs").await,
        ustadz
    );

    // Another inactive ustadz, or the same one on a new halaqah, is refused.
    let other = gone.to_string();
    let res = app
        .post_form(&path, &[("name", "Al-Falah"), ("ustadz_user_id", &other)])
        .await;
    assert_refused(&res, BAD_USTADZ);
    let res = app.post_form("/halaqah/baru", &fields).await;
    assert_refused(&res, BAD_USTADZ);
    assert_eq!(
        scalar(&app, "SELECT ustadz_user_id FROM halaqahs").await,
        ustadz
    );
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM halaqahs").await, 1);
}

#[tokio::test]
async fn only_one_active_academic_year() {
    let (app, _) = app_with_admin().await;
    let mut first = year("2025/2026", "2025-07-01", "2026-06-30").to_vec();
    first.push(("active", "on"));
    create(&app, "/tahun-ajaran", &first).await;
    let second = year("2026/2027", "2026-07-01", "2027-06-30");
    create(&app, "/tahun-ajaran", &second).await;
    let active = "SELECT id FROM academic_years WHERE active = 1";
    let count = "SELECT COUNT(*) FROM academic_years WHERE active = 1";
    let id = scalar(
        &app,
        "SELECT id FROM academic_years WHERE name = '2026/2027'",
    )
    .await;
    assert_ne!(scalar(&app, active).await, id);

    let mut fields = second.to_vec();
    fields.push(("active", "on"));
    let res = app.post_form(&format!("/tahun-ajaran/{id}"), &fields).await;
    assert_redirects(&res, "/tahun-ajaran");

    assert_eq!(scalar(&app, count).await, 1);
    assert_eq!(scalar(&app, active).await, id);

    // A new year created as active takes over too.
    let mut third = year("2027/2028", "2027-07-01", "2028-06-30").to_vec();
    third.push(("active", "on"));
    create(&app, "/tahun-ajaran", &third).await;
    assert_eq!(scalar(&app, count).await, 1);
    assert_ne!(scalar(&app, active).await, id);
}

#[tokio::test]
async fn concurrent_activation_keeps_one_active_year() {
    let (app, _) = app_with_admin().await;
    for name in ["a", "b"] {
        create(
            &app,
            "/tahun-ajaran",
            &year(name, "2026-07-01", "2027-06-30"),
        )
        .await;
    }
    let a = scalar(&app, "SELECT id FROM academic_years WHERE name = 'a'").await;
    let b = scalar(&app, "SELECT id FROM academic_years WHERE name = 'b'").await;
    let mut fields_a = year("a", "2026-07-01", "2027-06-30").to_vec();
    fields_a.push(("active", "on"));
    let mut fields_b = year("b", "2026-07-01", "2027-06-30").to_vec();
    fields_b.push(("active", "on"));
    let (path_a, path_b) = (format!("/tahun-ajaran/{a}"), format!("/tahun-ajaran/{b}"));
    for _ in 0..10 {
        let (first, second) = tokio::join!(
            app.post_form(&path_a, &fields_a),
            app.post_form(&path_b, &fields_b)
        );
        assert_redirects(&first, "/tahun-ajaran");
        assert_redirects(&second, "/tahun-ajaran");
        assert_eq!(
            scalar(&app, "SELECT COUNT(*) FROM academic_years WHERE active = 1").await,
            1
        );
    }
}

#[tokio::test]
async fn academic_year_dates_valid() {
    let (app, _) = app_with_admin().await;
    for (start, end, message) in [
        ("2026-07-01", "2026-06-30", BAD_DATES),
        ("2026-07-01", "2026-07-01", BAD_DATES),
        ("", "2027-06-30", DATES_REQUIRED),
        ("2026-07-01", "2027-02-30", DATES_REQUIRED),
        ("01/07/2026", "2027-06-30", DATES_REQUIRED),
        ("2026-W27-3", "2027-06-30", DATES_REQUIRED),
    ] {
        let res = app
            .post_form("/tahun-ajaran/baru", &year("2026/2027", start, end))
            .await;
        assert_refused(&res, message);
        // What was typed stays in the form.
        assert!(res.body.contains("value=\"2026/2027\""));
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM academic_years").await, 0);
}

#[tokio::test]
async fn find_or_create_reuses_names() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    for (kind, table) in [
        (MasterKind::Class, "classes"),
        (MasterKind::Room, "rooms"),
        (MasterKind::Halaqah, "halaqahs"),
    ] {
        let id = master::find_or_create(pool, kind, " 1A Wustha ")
            .await
            .unwrap();
        let again = master::find_or_create(pool, kind, "1a wustha")
            .await
            .unwrap();
        assert_eq!(id, again);
        assert!(master::find_or_create(pool, kind, "  ").await.is_err());
        assert_eq!(
            scalar(&app, &format!("SELECT COUNT(*) FROM {table}")).await,
            1
        );
    }
    // Both find the row that the other one is about to add.
    let (a, b) = tokio::join!(
        master::find_or_create(pool, MasterKind::Class, "2B"),
        master::find_or_create(pool, MasterKind::Class, "2b")
    );
    assert_eq!(a.unwrap(), b.unwrap());

    // Lowercased: either of the two concurrent spellings may be the stored one.
    let names = |list: Vec<(i64, String)>| {
        list.into_iter()
            .map(|row| row.1.to_lowercase())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(master::list_classes(pool).await.unwrap()),
        ["1a wustha", "2b"]
    );
    assert_eq!(
        names(master::list_rooms(pool).await.unwrap()),
        ["1a wustha"]
    );
    assert_eq!(
        names(master::list_halaqahs(pool).await.unwrap()),
        ["1a wustha"]
    );
}

#[tokio::test]
async fn find_or_create_in_joins_the_callers_transaction() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    for (kind, table) in [
        (MasterKind::Class, "classes"),
        (MasterKind::Room, "rooms"),
        (MasterKind::Halaqah, "halaqahs"),
    ] {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let (id, created) = master::find_or_create_in(&mut tx, kind, " 1A Wustha ")
            .await
            .unwrap();
        assert!(created);
        let again = master::find_or_create_in(&mut tx, kind, "1a wustha")
            .await
            .unwrap();
        assert_eq!(again, (id, false));
        assert!(
            master::find_or_create_in(&mut tx, kind, "  ")
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        assert_eq!(
            scalar(&app, &format!("SELECT COUNT(*) FROM {table}")).await,
            0
        );
    }
}

#[tokio::test]
async fn delete_academic_year_even_when_active() {
    let (app, admin) = app_with_admin().await;
    let mut active = year("2025/2026", "2025-07-01", "2026-06-30").to_vec();
    active.push(("active", "on"));
    create(&app, "/tahun-ajaran", &active).await;
    let other = year("2026/2027", "2026-07-01", "2027-06-30");
    create(&app, "/tahun-ajaran", &other).await;

    for name in ["2026/2027", "2025/2026"] {
        let id = scalar(
            &app,
            &format!("SELECT id FROM academic_years WHERE name = '{name}'"),
        )
        .await;
        let res = app
            .post_form(&format!("/tahun-ajaran/{id}/hapus"), &[])
            .await;
        assert_redirects(&res, "/tahun-ajaran");

        let rows = audit(&app).await;
        let row = rows.last().unwrap();
        assert_eq!(
            (row.0, row.1.as_str(), row.2.as_str(), row.3),
            (Some(admin), "delete", "academic_year", Some(id))
        );
        assert!(row.4.contains(name));
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM academic_years").await, 0);
}

#[tokio::test]
async fn academic_year_name_is_unique_whatever_the_case() {
    let (app, _) = app_with_admin().await;
    let year = |name| {
        [
            ("name", name),
            ("start_date", "2025-07-01"),
            ("end_date", "2026-06-30"),
        ]
    };
    create(&app, "/tahun-ajaran", &year("TA 2025/2026")).await;
    let res = app
        .post_form("/tahun-ajaran/baru", &year("ta 2025/2026"))
        .await;
    assert_refused(&res, NAME_TAKEN);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM academic_years").await, 1);
}
