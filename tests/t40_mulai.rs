//! The "Mulai" page: what a new pondok still has to set up.

mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::backup;
use openrustsimponpes::demo::{ACCOUNTS, PASSWORD as DEMO_PASSWORD};
use openrustsimponpes::hafalan::settings::{self as hafalan_settings, Preset};
use openrustsimponpes::mulai::{self, Step};

const PASSWORD: &str = "rahasia123";
const NAV_LINK: &str = r#"<a href="/mulai">Mulai</a>"#;
const PROGRESS: &str = "Persiapan:";

const IMPORT: &str = "Impor santri dan wali";
const CLASSES: &str = "Periksa kelas dan kamar";
const USERS: &str = "Tambah bendahara dan ustadz";
const HALAQAHS: &str = "Buat halaqah dan pilih ustadznya";
const ACCOUNT: &str = "Isi rekening tujuan";
const FEES: &str = "Buat jenis tagihan";
const TYPES: &str = "Pilih jenis setoran hafalan";
const WHATSAPP: &str = "Pilih cara kirim WhatsApp";
const BACKUP: &str = "Atur folder backup kedua";

const ADD_ACCOUNT: &str = "INSERT INTO bank_accounts(bank_name, account_number, account_holder, \
     created_at) VALUES ('BSI', '7001234567', 'Pondok Uji', '2026-01-01T00:00:00Z')";
const ADD_FEE: &str = "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
     VALUES ('SPP', 300000, 'bulanan', '2026-01-01T00:00:00Z')";

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

async fn as_admin() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    assert_redirects(&app.login("admin", PASSWORD).await, "/");
    app
}

async fn run(app: &TestApp, sql: &'static str) {
    sqlx::query(sql)
        .execute(&app.state.pool)
        .await
        .unwrap_or_else(|error| panic!("{sql}: {error}"));
}

async fn steps(app: &TestApp) -> Vec<Step> {
    mulai::steps(&app.state.pool).await.unwrap()
}

/// Checks what one step says of itself.
async fn assert_step(app: &TestApp, title: &str, done: bool, detail: &str) {
    let steps = steps(app).await;
    let step = steps.iter().find(|step| step.title == title);
    let step = step.unwrap_or_else(|| panic!("no step {title:?}"));
    assert_eq!((step.done, step.detail.as_str()), (done, detail), "{title}");
}

/// The titles of the steps that are done.
async fn done(app: &TestApp) -> Vec<&'static str> {
    let steps = steps(app).await;
    let done = steps.iter().filter(|step| step.done);
    done.map(|step| step.title).collect()
}

/// Does all that is required, in the simplest way.
async fn finish(app: &TestApp) {
    app.create_santri("1", "Ahmad", "L", Some("7A")).await;
    run(app, "INSERT INTO rooms(name) VALUES ('Al-Fatih')").await;
    app.create_user("bendahara", PASSWORD, &["bendahara"]).await;
    app.create_user("ustadz", PASSWORD, &["ustadz"]).await;
    run(
        app,
        "INSERT INTO halaqahs(name, ustadz_user_id) \
         SELECT 'Abu Bakar', id FROM users WHERE username = 'ustadz'",
    )
    .await;
    run(app, ADD_ACCOUNT).await;
    run(app, ADD_FEE).await;
}

#[tokio::test]
async fn setup_leads_to_mulai() {
    let mut app = TestApp::new_fresh().await;
    app.ip = "127.0.0.1".parse().unwrap();
    let fields = [
        ("pondok_name", "Pondok Uji"),
        ("full_name", "Ustadz Ahmad"),
        ("username", "admin"),
        ("password", PASSWORD),
        ("password_confirm", PASSWORD),
        ("bank_name", "BSI"),
        ("account_number", "7001234567"),
        ("account_holder", "Pondok Uji"),
    ];
    assert_redirects(&app.post_multipart("/setup", &fields, None).await, "/mulai");

    let page = app.get("/mulai").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains(IMPORT), "{}", page.body);
    // The wizard asks for the account already.
    assert_eq!(done(&app).await, [ACCOUNT]);

    // Who opens the home page instead is told there.
    let home = app.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(
        home.body
            .contains("Persiapan: 1 dari 6 langkah wajib selesai."),
        "{}",
        home.body
    );
    // Later logins lead home as ever.
    assert_redirects(&app.login("admin", PASSWORD).await, "/");
}

#[tokio::test]
async fn the_steps_are_in_order_and_each_opens() {
    let app = as_admin().await;
    let steps = steps(&app).await;
    let listed: Vec<_> = steps
        .iter()
        .map(|step| (step.title, step.href, step.optional))
        .collect();
    let expected = [
        (IMPORT, "/impor", false),
        (CLASSES, "/kelas", false),
        (USERS, "/pengguna/baru", false),
        (HALAQAHS, "/halaqah", false),
        (ACCOUNT, "/keuangan/pengaturan", false),
        (WHATSAPP, "/wa/pengaturan", true),
        (FEES, "/keuangan/jenis", false),
        (TYPES, "/hafalan/pengaturan", true),
        (BACKUP, "/backup", true),
    ];
    assert_eq!(listed, expected);

    let page = app.get("/mulai").await.body;
    assert!(app.get("/pengaturan").await.body.contains(NAV_LINK));
    for step in &steps {
        assert!(!step.done, "{}", step.title);
        assert!(page.contains(&format!(r#"href="{}""#, step.href)));
        assert!(page.contains(step.title) && page.contains(&step.detail));
        assert_eq!(app.get(step.href).await.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn each_step_is_done_by_its_condition() {
    let app = as_admin().await;
    let pool = &app.state.pool;
    let mut finished = Vec::new();

    assert_step(&app, IMPORT, false, "Belum ada santri").await;
    app.create_santri("1", "Ahmad", "L", None).await;
    assert_step(&app, IMPORT, true, "1 santri aktif").await;
    finished.push(IMPORT);
    assert_eq!(done(&app).await, finished);

    assert_step(&app, CLASSES, false, "Belum ada kelas, belum ada kamar").await;
    run(&app, "INSERT INTO classes(name) VALUES ('7A'), ('7B')").await;
    assert_step(&app, CLASSES, false, "2 kelas, belum ada kamar").await;
    run(&app, "INSERT INTO rooms(name) VALUES ('Al-Fatih')").await;
    assert_step(&app, CLASSES, true, "2 kelas, 1 kamar").await;
    finished.push(CLASSES);
    assert_eq!(done(&app).await, finished);

    assert_step(&app, USERS, false, "Belum ada bendahara, belum ada ustadz").await;
    let ustadz = app.create_user("ustadz", PASSWORD, &["ustadz"]).await;
    assert_step(&app, USERS, false, "Belum ada bendahara, 1 ustadz").await;
    app.create_user("bendahara", PASSWORD, &["bendahara"]).await;
    assert_step(&app, USERS, true, "1 bendahara, 1 ustadz").await;
    finished.push(USERS);
    assert_eq!(done(&app).await, finished);

    assert_step(&app, HALAQAHS, false, "Belum ada halaqah").await;
    // As an import leaves them.
    run(
        &app,
        "INSERT INTO halaqahs(name) VALUES ('Abu Bakar'), ('Umar')",
    )
    .await;
    assert_step(&app, HALAQAHS, false, "0 dari 2 halaqah punya ustadz").await;
    sqlx::query("UPDATE halaqahs SET ustadz_user_id = ? WHERE name = 'Umar'")
        .bind(ustadz)
        .execute(pool)
        .await
        .unwrap();
    assert_step(&app, HALAQAHS, true, "1 dari 2 halaqah punya ustadz").await;
    finished.push(HALAQAHS);
    assert_eq!(done(&app).await, finished);

    assert_step(&app, ACCOUNT, false, "Belum ada rekening aktif").await;
    run(&app, ADD_ACCOUNT).await;
    assert_step(&app, ACCOUNT, true, "1 rekening aktif").await;
    finished.push(ACCOUNT);
    assert_eq!(done(&app).await, finished);

    assert_step(&app, FEES, false, "Belum ada jenis tagihan aktif").await;
    run(&app, ADD_FEE).await;
    assert_step(&app, FEES, true, "1 jenis tagihan aktif").await;
    finished.push(FEES);
    assert_eq!(done(&app).await, finished);

    assert_step(&app, TYPES, false, "Belum dipilih").await;
    hafalan_settings::apply_preset(pool, 1, Preset::Dua)
        .await
        .unwrap();
    assert_step(&app, TYPES, true, "Ziyadah, Murajaah").await;
    finished.push(TYPES);
    assert_eq!(done(&app).await, finished);

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_str().unwrap();
    assert_step(&app, BACKUP, false, "Belum diisi").await;
    backup::set_second_folder(pool, 1, path).await.unwrap();
    assert_step(&app, BACKUP, true, &format!("Folder: {path}")).await;
    // Emptied again on its page.
    backup::set_second_folder(pool, 1, "").await.unwrap();
    assert_step(&app, BACKUP, false, "Belum diisi").await;
}

#[tokio::test]
async fn whatsapp_is_done_by_the_api_or_a_registered_guardian() {
    let app = as_admin().await;
    let none = "Mode Manual, belum ada wali terdaftar";
    assert_step(&app, WHATSAPP, false, none).await;
    // Neither of these gets messages.
    run(
        &app,
        "INSERT INTO guardians(full_name, wa_number, wa_status, created_at) VALUES \
         ('Slamet', '6280011112222', 'menunggu', '2026-01-01T00:00:00Z'), \
         ('Bambang', '6280011113333', 'berhenti', '2026-01-01T00:00:00Z')",
    )
    .await;
    assert_step(&app, WHATSAPP, false, none).await;
    run(
        &app,
        "UPDATE guardians SET wa_status = 'terdaftar' WHERE full_name = 'Slamet'",
    )
    .await;
    assert_step(&app, WHATSAPP, true, "Mode Manual, 1 wali terdaftar").await;

    run(&app, "UPDATE guardians SET wa_status = 'belum'").await;
    run(&app, "INSERT INTO app_settings VALUES ('wa_mode', 'api')").await;
    let api = "Mode API resmi, belum ada wali terdaftar";
    assert_step(&app, WHATSAPP, true, api).await;
}

/// The help names what to press; those words are on the pages that it is about.
#[tokio::test]
async fn the_help_uses_the_words_of_the_pages() {
    let app = as_admin().await;
    let santri = app.create_santri("00123", "Ahmad Fauzi", "L", None).await;
    let guardian = [("full_name", "Bapak Slamet"), ("relation", "Ayah")];
    let path = format!("/santri/{santri}/wali/baru");
    assert_redirects(
        &app.post_form(&path, &guardian).await,
        &format!("/santri/{santri}"),
    );

    let santri_page = format!("/santri/{santri}");
    let santri_form = format!("/santri/{santri}/ubah");
    for (title, words) in [
        (
            HALAQAHS,
            [
                ("/halaqah", "Tambah halaqah"),
                (santri_page.as_str(), "Ubah data santri"),
                (santri_form.as_str(), "Halaqah"),
            ],
        ),
        (
            WHATSAPP,
            [
                (santri_page.as_str(), "Ubah wali"),
                ("/wali/1/ubah", "Wali sudah setuju menerima pesan WhatsApp"),
                ("/wali/1/ubah", "Cara persetujuan"),
            ],
        ),
    ] {
        let steps = steps(&app).await;
        let help = steps.iter().find(|step| step.title == title).unwrap().help;
        for (page, word) in words {
            assert!(help.contains(word), "{title}: no {word:?} in {help}");
            let res = app.get(page).await;
            assert!(res.body.contains(word), "no {word:?} on {page}");
        }
    }
}

#[tokio::test]
async fn inactive_things_do_not_count() {
    let app = as_admin().await;
    finish(&app).await;
    assert_eq!(done(&app).await.len(), 6);

    // What was done can be undone again.
    run(&app, "UPDATE santri SET status = 'keluar'").await;
    assert_step(&app, IMPORT, false, "Tidak ada santri aktif").await;
    run(&app, "UPDATE santri SET status = 'lulus'").await;
    assert_step(&app, IMPORT, false, "Tidak ada santri aktif").await;
    run(&app, "UPDATE bank_accounts SET active = 0").await;
    assert_step(&app, ACCOUNT, false, "Belum ada rekening aktif").await;
    run(&app, "UPDATE fee_types SET active = 0").await;
    assert_step(&app, FEES, false, "Belum ada jenis tagihan aktif").await;
    run(
        &app,
        "UPDATE users SET active = 0 WHERE username = 'bendahara'",
    )
    .await;
    assert_step(&app, USERS, false, "Belum ada bendahara, 1 ustadz").await;
    // Nobody can record for the halaqah of somebody who cannot log in.
    run(
        &app,
        "UPDATE users SET active = 0 WHERE username = 'ustadz'",
    )
    .await;
    assert_step(&app, HALAQAHS, false, "0 dari 1 halaqah punya ustadz").await;
    assert_eq!(done(&app).await, [CLASSES]);
}

#[tokio::test]
async fn home_shows_progress_until_hidden() {
    let app = as_admin().await;
    app.create_santri("1", "Ahmad", "L", None).await;
    let home = app.get("/").await.body;
    assert!(
        home.contains("Persiapan: 1 dari 6 langkah wajib selesai."),
        "{home}"
    );
    assert!(home.contains(r#"<a href="/mulai">Lanjutkan</a>"#));
    assert!(home.contains(r#"action="/mulai/selesai""#) && home.contains("Sembunyikan"));

    // Pressing it twice does no harm.
    for _ in 0..2 {
        assert_redirects(&app.post_form("/mulai/selesai", &[]).await, "/");
    }
    let stored: String =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = 'mulai_selesai'")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert_eq!(stored, "1");
    let home = app.get("/").await.body;
    assert!(!home.contains(PROGRESS), "{home}");
    // The page itself stays.
    assert!(app.get("/pengaturan").await.body.contains(NAV_LINK));
    assert_eq!(app.get("/mulai").await.status, StatusCode::OK);
}

#[tokio::test]
async fn home_shows_no_progress_once_all_required_steps_are_done() {
    let app = as_admin().await;
    finish(&app).await;
    let home = app.get("/").await.body;
    assert!(!home.contains(PROGRESS), "{home}");
    let page = app.get("/mulai").await.body;
    assert!(
        page.contains("Semua langkah wajib sudah selesai."),
        "{page}"
    );
}

#[tokio::test]
async fn home_opens_when_the_progress_cannot_be_read() {
    let app = as_admin().await;
    run(&app, "ALTER TABLE fee_types RENAME TO rusak").await;
    assert!(mulai::steps(&app.state.pool).await.is_err());
    let home = app.get("/").await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("Buka dari HP"));
    assert!(!home.body.contains(PROGRESS), "{}", home.body);
}

#[tokio::test]
async fn only_admin() {
    let app = TestApp::new().await;
    assert_redirects(&app.get("/mulai").await, "/login?tujuan=%2Fmulai");
    assert_redirects(&app.post_form("/mulai/selesai", &[]).await, "/login");
    for role in ["bendahara", "ustadz"] {
        app.create_user(role, PASSWORD, &[role]).await;
        assert_redirects(&app.login(role, PASSWORD).await, "/");
        let home = app.get("/").await.body;
        assert!(
            !home.contains(PROGRESS) && !home.contains("/mulai"),
            "{role}"
        );
        assert_eq!(app.get("/mulai").await.status, StatusCode::FORBIDDEN);
        let res = app.post_form("/mulai/selesai", &[]).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
    }
    let hidden: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM app_settings WHERE key = 'mulai_selesai')")
            .fetch_one(&app.state.pool)
            .await
            .unwrap();
    assert!(!hidden);
}

#[tokio::test]
async fn the_demo_is_prepared_and_its_reset_forgets_the_choice() {
    let app = TestApp::new_demo().await;
    let admin = ACCOUNTS[0].username;
    assert_redirects(&app.login(admin, DEMO_PASSWORD).await, "/");
    let steps = steps(&app).await;
    assert!(steps.iter().all(|step| step.done || step.optional));
    assert!(!app.get("/").await.body.contains(PROGRESS));
    let page = app.get("/mulai").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("MODE DEMO"));

    // With something undone the demo shows the line too, until it is hidden.
    run(&app, "UPDATE bank_accounts SET active = 0").await;
    let line = "Persiapan: 5 dari 6 langkah wajib selesai.";
    assert!(app.get("/").await.body.contains(line));
    assert_redirects(&app.post_form("/mulai/selesai", &[]).await, "/");
    assert!(!app.get("/").await.body.contains(PROGRESS));

    assert_redirects(&app.post_form("/demo/reset", &[]).await, "/login");
    assert_redirects(&app.login(admin, DEMO_PASSWORD).await, "/");
    run(&app, "UPDATE bank_accounts SET active = 0").await;
    assert!(app.get("/").await.body.contains(line));
}
