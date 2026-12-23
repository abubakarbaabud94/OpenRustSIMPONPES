mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::hafalan::settings::{self, Preset, SettingsError};
use openrustsimponpes::quran::Order;

const PASSWORD: &str = "rahasia123";
const SETTINGS: &str = "/hafalan/pengaturan";
const NAV_LINK: &str = r#"<a href="/hafalan">Hafalan</a>"#;
const PICK_PRESET: &str = "Pilih susunan jenis setoran";
const CHOSEN: &str = "Susunan jenis sudah dipilih";
const NAME_REQUIRED: &str = "Nama wajib diisi";
const NAME_TOO_LONG: &str = "Nama paling banyak 40 karakter";
const NAME_TAKEN: &str = "Nama ini sudah dipakai";
const LAST_TYPE: &str = "Minimal satu jenis setoran harus aktif";
const LAST_GRADE: &str = "Minimal satu nilai harus aktif";

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

async fn logged_in(role: &str) -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.create_user(role, PASSWORD, &[role]).await;
    assert_redirects(&app.login(role, PASSWORD).await, "/");
    (app, id)
}

fn message(error: SettingsError) -> &'static str {
    error.message().expect("a message for the user")
}

/// (name, adds, active) of every type.
async fn types(app: &TestApp) -> Vec<(String, bool, bool)> {
    settings::types(&app.state.pool, true)
        .await
        .unwrap()
        .into_iter()
        .map(|t| (t.name, t.adds, t.active))
        .collect()
}

/// (name, counts, active) of every grade.
async fn grades(app: &TestApp) -> Vec<(String, bool, bool)> {
    settings::grades(&app.state.pool, true)
        .await
        .unwrap()
        .into_iter()
        .map(|g| (g.name, g.counts, g.active))
        .collect()
}

fn row(name: &str, flag: bool, active: bool) -> (String, bool, bool) {
    (name.to_owned(), flag, active)
}

#[tokio::test]
async fn migration_seeds_grades() {
    let app = TestApp::new().await;
    let found = settings::grades(&app.state.pool, false).await.unwrap();
    let names: Vec<&str> = found.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Mumtaz", "Jayyid", "Maqbul", "Ulang"]);
    let counts: Vec<bool> = found.iter().map(|g| g.counts).collect();
    assert_eq!(counts, [true, true, true, false]);
    let positions: Vec<i64> = found.iter().map(|g| g.position).collect();
    assert_eq!(positions, [1, 2, 3, 4]);
    assert!(types(&app).await.is_empty());
}

#[tokio::test]
async fn preset_two_and_three() {
    let (app, admin) = logged_in("admin").await;
    let pool = &app.state.pool;
    settings::apply_preset(pool, admin, Preset::Dua)
        .await
        .unwrap();
    let two = vec![row("Ziyadah", true, true), row("Murajaah", false, true)];
    assert_eq!(types(&app).await, two);
    let error = settings::apply_preset(pool, admin, Preset::Tiga)
        .await
        .unwrap_err();
    assert_eq!(message(error), CHOSEN);
    assert_eq!(types(&app).await, two);

    let (app, admin) = logged_in("admin").await;
    settings::apply_preset(&app.state.pool, admin, Preset::Tiga)
        .await
        .unwrap();
    assert_eq!(
        types(&app).await,
        [
            row("Sabaq", true, true),
            row("Sabqi", false, true),
            row("Manzil", false, true),
        ]
    );
}

#[tokio::test]
async fn preset_through_the_page() {
    let (app, _) = logged_in("admin").await;
    let pick = format!("{SETTINGS}/preset");
    assert_refused(
        &app.post_form(&pick, &[("preset", "empat")]).await,
        "Pilih susunan jenis dari daftar",
    );
    assert!(types(&app).await.is_empty());
    assert_redirects(&app.post_form(&pick, &[("preset", "tiga")]).await, SETTINGS);
    let page = app.get(SETTINGS).await;
    assert!(page.body.contains("Manzil"), "{}", page.body);
    assert!(!page.body.contains(PICK_PRESET), "{}", page.body);
    assert_refused(&app.post_form(&pick, &[("preset", "dua")]).await, CHOSEN);
    assert_eq!(types(&app).await.len(), 3);
}

#[tokio::test]
async fn names_are_checked() {
    let (app, admin) = logged_in("admin").await;
    let pool = &app.state.pool;
    settings::apply_preset(pool, admin, Preset::Dua)
        .await
        .unwrap();
    let long = "a".repeat(41);
    for (name, expected) in [
        ("   ", NAME_REQUIRED),
        (long.as_str(), NAME_TOO_LONG),
        ("ziyadah", NAME_TAKEN),
        (" ZIYADAH ", NAME_TAKEN),
    ] {
        let error = settings::save_type(pool, admin, None, name, false, true)
            .await
            .unwrap_err();
        assert_eq!(message(error), expected, "{name}");
    }
    let error = settings::save_grade(pool, admin, None, "mumtaz", true, true)
        .await
        .unwrap_err();
    assert_eq!(message(error), NAME_TAKEN);

    // Trimmed, and 40 characters are allowed.
    let forty = "é".repeat(40);
    settings::save_type(pool, admin, None, &format!("  {forty} "), false, true)
        .await
        .unwrap();
    assert_eq!(types(&app).await[2], row(&forty, false, true));
    assert_eq!(
        settings::types(pool, true).await.unwrap()[2].position,
        3,
        "a new type goes last"
    );
}

#[tokio::test]
async fn last_active_kept() {
    let (app, admin) = logged_in("admin").await;
    let pool = &app.state.pool;

    // With no types at all, an inactive one would leave none to use.
    let error = settings::save_type(pool, admin, None, "Ziyadah", true, false)
        .await
        .unwrap_err();
    assert_eq!(message(error), LAST_TYPE);
    assert!(types(&app).await.is_empty());

    settings::apply_preset(pool, admin, Preset::Dua)
        .await
        .unwrap();
    let ids: Vec<i64> = settings::types(pool, true)
        .await
        .unwrap()
        .iter()
        .map(|t| t.id)
        .collect();
    settings::save_type(pool, admin, Some(ids[1]), "Murajaah", false, false)
        .await
        .unwrap();
    assert_eq!(settings::types(pool, false).await.unwrap().len(), 1);
    let error = settings::save_type(pool, admin, Some(ids[0]), "Ziyadah", true, false)
        .await
        .unwrap_err();
    assert_eq!(message(error), LAST_TYPE);
    assert_eq!(types(&app).await[0], row("Ziyadah", true, true));

    let all = settings::grades(pool, true).await.unwrap();
    for grade in &all[..3] {
        settings::save_grade(
            pool,
            admin,
            Some(grade.id),
            &grade.name,
            grade.counts,
            false,
        )
        .await
        .unwrap();
    }
    let error = settings::save_grade(pool, admin, Some(all[3].id), "Ulang", false, false)
        .await
        .unwrap_err();
    assert_eq!(message(error), LAST_GRADE);
    assert_eq!(grades(&app).await[3], row("Ulang", false, true));
}

#[tokio::test]
async fn forms_add_and_change() {
    let (app, _) = logged_in("admin").await;
    let pool = &app.state.pool;
    assert_redirects(
        &app.post_form(&format!("{SETTINGS}/preset"), &[("preset", "dua")])
            .await,
        SETTINGS,
    );

    for (new, flag_label) in [
        ("/hafalan/jenis/baru", "Menambah hafalan"),
        ("/hafalan/nilai/baru", "Dihitung ke total hafalan"),
    ] {
        let form = app.get(new).await;
        assert_eq!(form.status, StatusCode::OK, "{new}");
        assert!(form.body.contains(flag_label), "{new}: {}", form.body);
    }

    let res = app
        .post_form("/hafalan/jenis/baru", &[("name", "Tasmi'"), ("adds", "on")])
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(types(&app).await[2], row("Tasmi'", true, true));
    let id = settings::types(pool, true).await.unwrap()[2].id;
    let edit = format!("/hafalan/jenis/{id}");
    assert_eq!(app.get(&edit).await.status, StatusCode::OK);
    // Unticked boxes are not sent.
    assert_redirects(&app.post_form(&edit, &[("name", "Tasmi")]).await, SETTINGS);
    assert_eq!(types(&app).await[2], row("Tasmi", false, false));

    let res = app
        .post_form("/hafalan/jenis/baru", &[("name", "murajaah")])
        .await;
    assert_refused(&res, NAME_TAKEN);
    assert!(res.body.contains(r#"value="murajaah""#), "{}", res.body);

    let res = app
        .post_form("/hafalan/nilai/baru", &[("name", "Dhaif")])
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(grades(&app).await[4], row("Dhaif", false, true));
    let id = settings::grades(pool, true).await.unwrap()[4].id;
    let edit = format!("/hafalan/nilai/{id}");
    assert_eq!(app.get(&edit).await.status, StatusCode::OK);
    let res = app
        .post_form(
            &edit,
            &[("name", "Rasib"), ("counts", "on"), ("active", "on")],
        )
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(grades(&app).await[4], row("Rasib", true, true));
    assert_refused(&app.post_form(&edit, &[("name", " ")]).await, NAME_REQUIRED);

    for path in ["/hafalan/jenis/999", "/hafalan/nilai/999"] {
        assert_eq!(app.get(path).await.status, StatusCode::NOT_FOUND, "{path}");
        let res = app
            .post_form(path, &[("name", "X"), ("active", "on")])
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn order_setting() {
    let (app, admin) = logged_in("admin").await;
    let pool = &app.state.pool;
    assert_eq!(settings::order(pool).await.unwrap(), Order::Maju);
    settings::set_order(pool, admin, Order::Juz30)
        .await
        .unwrap();
    assert_eq!(settings::order(pool).await.unwrap(), Order::Juz30);

    let save = format!("{SETTINGS}/urutan");
    assert_redirects(&app.post_form(&save, &[("order", "maju")]).await, SETTINGS);
    assert_eq!(settings::order(pool).await.unwrap(), Order::Maju);
    assert_redirects(&app.post_form(&save, &[("order", "juz30")]).await, SETTINGS);
    assert_refused(
        &app.post_form(&save, &[("order", "acak")]).await,
        "Pilih urutan hafalan dari daftar",
    );
    assert_eq!(settings::order(pool).await.unwrap(), Order::Juz30);

    sqlx::query("UPDATE app_settings SET value = 'rusak' WHERE key = 'hafalan_order'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(settings::order(pool).await.unwrap(), Order::Maju);
}

#[tokio::test]
async fn access() {
    let pages = [
        "/hafalan/pengaturan",
        "/hafalan/jenis/baru",
        "/hafalan/jenis/1",
        "/hafalan/nilai/baru",
        "/hafalan/nilai/1",
    ];
    let posts = [
        "/hafalan/pengaturan/preset",
        "/hafalan/pengaturan/urutan",
        "/hafalan/jenis/baru",
        "/hafalan/jenis/1",
        "/hafalan/nilai/baru",
        "/hafalan/nilai/1",
    ];
    let form = [("name", "X"), ("preset", "dua"), ("order", "maju")];
    for role in ["ustadz", "bendahara"] {
        let (app, _) = logged_in(role).await;
        for path in pages {
            let status = app.get(path).await.status;
            assert_eq!(status, StatusCode::FORBIDDEN, "{role} {path}");
        }
        for path in posts {
            let status = app.post_form(path, &form).await.status;
            assert_eq!(status, StatusCode::FORBIDDEN, "{role} {path}");
        }
        assert!(types(&app).await.is_empty(), "{role}");
        assert_eq!(grades(&app).await.len(), 4, "{role}");
    }

    let (app, _) = logged_in("admin").await;
    assert!(app.get("/").await.body.contains(NAV_LINK));
    let home = app.get("/hafalan").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains(r#"href="/hafalan/pengaturan""#));
    let page = app.get(SETTINGS).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(PICK_PRESET), "{}", page.body);
    assert!(page.body.contains("Mumtaz"), "{}", page.body);

    let (app, _) = logged_in("ustadz").await;
    assert!(app.get("/").await.body.contains(NAV_LINK));
    let page = app.get("/hafalan").await;
    assert_eq!(page.status, StatusCode::OK);
    let empty = "Belum ada santri aktif di halaqah Anda. Minta admin mengatur halaqah.";
    assert!(page.body.contains(empty), "{}", page.body);

    let (app, _) = logged_in("bendahara").await;
    assert!(!app.get("/").await.body.contains("/hafalan"));
    assert_eq!(app.get("/hafalan").await.status, StatusCode::FORBIDDEN);
}

/// (user_id, action, entity) of every audit row about hafalan settings.
async fn audit(app: &TestApp) -> Vec<(Option<i64>, String, String)> {
    sqlx::query_as(
        "SELECT user_id, action, entity FROM audit_log \
         WHERE entity IN ('setoran_type', 'setoran_grade', 'setting') ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn audited() {
    let (app, admin) = logged_in("admin").await;
    let pool = &app.state.pool;
    settings::apply_preset(pool, admin, Preset::Dua)
        .await
        .unwrap();
    let id = settings::save_type(pool, admin, None, "Tasmi", false, true)
        .await
        .unwrap();
    settings::save_type(pool, admin, Some(id), "Tasmi'", false, false)
        .await
        .unwrap();
    settings::save_grade(pool, admin, None, "Dhaif", false, true)
        .await
        .unwrap();
    settings::set_order(pool, admin, Order::Juz30)
        .await
        .unwrap();
    // A refused change leaves no entry.
    settings::save_type(pool, admin, None, "tasmi'", false, true)
        .await
        .unwrap_err();

    let entry = |action: &str, entity: &str| (Some(admin), action.to_owned(), entity.to_owned());
    assert_eq!(
        audit(&app).await,
        [
            entry("create", "setoran_type"),
            entry("create", "setoran_type"),
            entry("create", "setoran_type"),
            entry("update", "setoran_type"),
            entry("create", "setoran_grade"),
            entry("update", "setting"),
        ]
    );
}

#[tokio::test]
async fn preset_promises_no_reordering() {
    let (app, _) = logged_in("admin").await;
    let page = app.get(SETTINGS).await;
    assert!(page.body.contains(PICK_PRESET), "{}", page.body);
    assert!(!page.body.contains("susunannya"), "{}", page.body);
    let promise = "Nama jenis bisa diubah, dan jenis bisa ditambah atau dinonaktifkan sesudahnya.";
    assert!(page.body.contains(promise), "{}", page.body);
}

#[tokio::test]
async fn edit_forms_warn_about_past_setoran() {
    const WARNING: &str = "Mengubah tanda ini juga mengubah total hafalan dari setoran lama.";
    let (app, admin) = logged_in("admin").await;
    settings::apply_preset(&app.state.pool, admin, Preset::Dua)
        .await
        .unwrap();
    let kind = settings::types(&app.state.pool, true).await.unwrap()[0].id;
    let grade = settings::grades(&app.state.pool, true).await.unwrap()[0].id;
    for path in [
        format!("/hafalan/jenis/{kind}"),
        format!("/hafalan/nilai/{grade}"),
    ] {
        let page = app.get(&path).await;
        assert!(page.body.contains(WARNING), "{path}: {}", page.body);
    }
    // There is no past to change for a new one.
    for path in ["/hafalan/jenis/baru", "/hafalan/nilai/baru"] {
        let page = app.get(path).await;
        assert!(!page.body.contains(WARNING), "{path}: {}", page.body);
    }
}
