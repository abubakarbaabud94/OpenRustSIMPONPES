mod common;

use std::collections::BTreeMap;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::wa::registration::{self, ApproveChoice, RegError};
use openrustsimponpes::wa::settings::{self, SettingsForm};
use openrustsimponpes::wa::webhook;
use serde_json::json;
use time::OffsetDateTime;

const PASSWORD: &str = "rahasia123";
const ANI: &str = "6281234567890";
const CICI: &str = "6281234567892";
const STRANGER: &str = "6281111111111";
const PAGE: &str = "/wa/pendaftaran";

/// API mode, the admin logged in. Ahmad (001) is Ani's, who has not opted in;
/// Citra (002) is Cici's.
struct Fixture {
    app: TestApp,
    admin: i64,
    ahmad: i64,
    ani: i64,
    cici: i64,
}

async fn guardian(app: &TestApp, name: &str, number: Option<&str>) -> i64 {
    sqlx::query(
        "INSERT INTO guardians(full_name, wa_number, created_at) \
         VALUES (?, ?, '2026-01-01T00:00:00Z')",
    )
    .bind(name)
    .bind(number)
    .execute(&app.state.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn link(app: &TestApp, santri: i64, guardian: i64, primary: bool) {
    sqlx::query(
        "INSERT INTO santri_guardians(santri_id, guardian_id, relation, is_primary) \
         VALUES (?, ?, 'Ibu', ?)",
    )
    .bind(santri)
    .bind(guardian)
    .bind(primary)
    .execute(&app.state.pool)
    .await
    .unwrap();
}

async fn fixture() -> Fixture {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", PASSWORD, &["admin"]).await;
    let mut form: SettingsForm = settings::current(&app.state.pool).await.unwrap();
    form.mode = "api".to_owned();
    form.token = "EAAGtokenrahasia1234".to_owned();
    form.app_secret = "rahasiaaplikasi".to_owned();
    form.verify_token = "tokenverifikasi".to_owned();
    form.phone_number_id = "1234567890".to_owned();
    settings::save(&app.state.pool, admin, form).await.unwrap();
    let ahmad = app.create_santri("001", "Ahmad", "L", None).await;
    let citra = app.create_santri("002", "Citra", "P", None).await;
    let ani = guardian(&app, "Ani", Some(ANI)).await;
    let cici = guardian(&app, "Cici", Some(CICI)).await;
    link(&app, ahmad, ani, true).await;
    link(&app, citra, cici, true).await;
    app.login("admin", PASSWORD).await;
    Fixture {
        app,
        admin,
        ahmad,
        ani,
        cici,
    }
}

/// One text message through the webhook's handler.
async fn say(app: &TestApp, id: &str, from: &str, body: &str) {
    let payload = json!({ "entry": [{ "changes": [{ "value": { "messages": [
        { "from": from, "id": id, "type": "text", "text": { "body": body } }
    ] } }] }] });
    webhook::handle_payload(&app.state, &payload, OffsetDateTime::now_utc())
        .await
        .unwrap();
}

/// `DAFTAR` from `from`; the id of the request.
async fn register(f: &Fixture, from: &str, nis: &str) -> i64 {
    say(
        &f.app,
        &format!("d{from}{nis}"),
        from,
        &format!("DAFTAR {nis}"),
    )
    .await;
    sqlx::query_scalar("SELECT id FROM wa_registrations WHERE from_number = ? AND nis = ?")
        .bind(from)
        .bind(nis)
        .fetch_one(&f.app.state.pool)
        .await
        .unwrap()
}

async fn replies(f: &Fixture, to: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT body FROM wa_outbox WHERE to_number = ? AND kind = 'balasan' ORDER BY id",
    )
    .bind(to)
    .fetch_all(&f.app.state.pool)
    .await
    .unwrap()
}

async fn welcomes(f: &Fixture) -> usize {
    let bodies: Vec<String> = sqlx::query_scalar("SELECT body FROM wa_outbox")
        .fetch_all(&f.app.state.pool)
        .await
        .unwrap();
    bodies
        .iter()
        .filter(|body| **body == registration::welcome())
        .count()
}

type OptIn = (String, Option<String>, Option<String>, Option<String>);

/// Status, number, method and time of a guardian.
async fn opt_in(f: &Fixture, id: i64) -> OptIn {
    sqlx::query_as(
        "SELECT wa_status, wa_number, opt_in_method, opt_in_at FROM guardians WHERE id = ?",
    )
    .bind(id)
    .fetch_one(&f.app.state.pool)
    .await
    .unwrap()
}

async fn status_of(f: &Fixture, id: i64) -> String {
    sqlx::query_scalar("SELECT status FROM wa_registrations WHERE id = ?")
        .bind(id)
        .fetch_one(&f.app.state.pool)
        .await
        .unwrap()
}

/// Guardian, relation and primary flag of each guardian of a santri.
async fn links(f: &Fixture, santri: i64) -> Vec<(i64, String, bool)> {
    sqlx::query_as(
        "SELECT guardian_id, relation, is_primary FROM santri_guardians \
         WHERE santri_id = ? ORDER BY guardian_id",
    )
    .bind(santri)
    .fetch_all(&f.app.state.pool)
    .await
    .unwrap()
}

async fn count(f: &Fixture, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(&f.app.state.pool)
        .await
        .unwrap()
}

fn existing(guardian_id: i64) -> ApproveChoice {
    ApproveChoice::Existing {
        guardian_id,
        relation: None,
        primary: false,
    }
}

async fn approve(f: &Fixture, id: i64, form: &[(&str, &str)]) -> TestResponse {
    f.app.post_form(&format!("{PAGE}/{id}/setujui"), form).await
}

async fn reject(f: &Fixture, id: i64) -> TestResponse {
    f.app.post_form(&format!("{PAGE}/{id}/tolak"), &[]).await
}

fn location(res: &TestResponse) -> String {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    res.headers[header::LOCATION].to_str().unwrap().to_owned()
}

#[tokio::test]
async fn pending_shows_context() {
    let f = fixture().await;
    register(&f, STRANGER, "001").await;
    register(&f, ANI, "001").await;
    let rows = registration::pending(&f.app.state.pool).await.unwrap();
    assert_eq!(rows.len(), 2);
    let santri = rows[0].santri.as_ref().unwrap();
    assert_eq!(
        (santri.full_name.as_str(), santri.nis.as_str()),
        ("Ahmad", "001")
    );
    assert!(!rows[0].cocok);
    assert!(rows[1].cocok);
    assert!(rows[1].guardians[0].cocok && rows[1].guardians[0].guardian.is_primary);
    assert_eq!(rows[1].guardians[0].guardian.full_name, "Ani");

    let page = f.app.get(PAGE).await;
    assert_eq!(page.status, StatusCode::OK);
    for part in [
        "Ahmad",
        "001",
        "Ani",
        ANI,
        STRANGER,
        "cocok",
        "Belum terdaftar",
        "Kontak utama",
    ] {
        assert!(page.body.contains(part), "{part}: {}", page.body);
    }
    // Both numbers are shown before the admin replaces one with the other.
    assert!(page.body.contains(&format!(
        "Nomor Ani akan diganti dari {ANI} menjadi {STRANGER}"
    )));
}

#[tokio::test]
async fn approve_existing() {
    let f = fixture().await;
    let id = register(&f, ANI, "001").await;
    let res = approve(&f, id, &[("guardian_id", &f.ani.to_string())]).await;
    assert_eq!(location(&res), format!("{PAGE}?hasil=disetujui"));
    let (status, number, method, at) = opt_in(&f, f.ani).await;
    assert_eq!(status, "terdaftar");
    assert_eq!(number.as_deref(), Some(ANI));
    assert_eq!(method.as_deref(), Some("WhatsApp: DAFTAR"));
    assert!(at.is_some());
    assert_eq!(status_of(&f, id).await, "disetujui");
    assert_eq!(welcomes(&f).await, 1);
    let sql = "SELECT COUNT(*) FROM wa_registrations WHERE decided_by IS NOT NULL \
               AND decided_at IS NOT NULL";
    assert_eq!(count(&f, sql).await, 1);
    say(&f.app, "s1", ANI, "SPP").await;
    assert_eq!(
        replies(&f, ANI).await.pop().unwrap(),
        "Tidak ada tagihan yang belum lunas."
    );
}

#[tokio::test]
async fn approving_replaces_the_number_and_the_log_keeps_both() {
    let f = fixture().await;
    let id = register(&f, STRANGER, "001").await;
    registration::approve(&f.app.state.pool, f.admin, id, existing(f.ani))
        .await
        .unwrap();
    assert_eq!(opt_in(&f, f.ani).await.1.as_deref(), Some(STRANGER));
    let detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit_log WHERE action = 'approve' AND entity = 'wa_registration' \
         AND entity_id = ?",
    )
    .bind(id)
    .fetch_one(&f.app.state.pool)
    .await
    .unwrap();
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["old_wa_number"], ANI);
    assert_eq!(detail["wa_number"], STRANGER);
}

#[tokio::test]
async fn approve_new() {
    let f = fixture().await;
    let id = register(&f, STRANGER, "001").await;
    let form = [
        ("baru", "1"),
        ("full_name", " Pak Umar "),
        ("relation", "Ayah"),
        ("is_primary", "1"),
    ];
    location(&approve(&f, id, &form).await);
    let umar: i64 = count(&f, "SELECT id FROM guardians WHERE full_name = 'Pak Umar'").await;
    assert_eq!(
        links(&f, f.ahmad).await,
        [
            (f.ani, "Ibu".to_owned(), false),
            (umar, "Ayah".to_owned(), true),
        ]
    );
    let (status, number, ..) = opt_in(&f, umar).await;
    assert_eq!(
        (status.as_str(), number.as_deref()),
        ("terdaftar", Some(STRANGER))
    );
    assert_eq!(welcomes(&f).await, 1);
}

#[tokio::test]
async fn a_wali_with_a_second_child_is_linked_by_the_number() {
    let f = fixture().await;
    let id = register(&f, CICI, "001").await;
    let page = f.app.get(PAGE).await;
    assert!(page.body.contains("Hubungkan Cici"), "{}", page.body);
    assert!(!page.body.contains("name=\"baru\""));
    // The relation is needed for a new link.
    let res = approve(&f, id, &[("guardian_id", &f.cici.to_string())]).await;
    assert!(res.body.contains("Hubungan wajib dipilih"), "{}", res.body);
    assert_eq!(status_of(&f, id).await, "menunggu");
    let form = [
        ("guardian_id", f.cici.to_string()),
        ("relation", "Wali lain".to_owned()),
    ];
    let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    location(&approve(&f, id, &form).await);
    assert_eq!(
        links(&f, f.ahmad).await,
        [
            (f.ani, "Ibu".to_owned(), true),
            (f.cici, "Wali lain".to_owned(), false),
        ]
    );
    assert_eq!(opt_in(&f, f.cici).await.0, "terdaftar");
}

#[tokio::test]
async fn number_conflict() {
    let f = fixture().await;
    let id = register(&f, CICI, "001").await;
    let before = opt_in(&f, f.ani).await;
    let taken = "Nomor ini sudah dipakai wali Cici";
    let res = approve(&f, id, &[("guardian_id", &f.ani.to_string())]).await;
    assert!(res.body.contains(taken), "{}", res.body);
    let form = [("baru", "1"), ("full_name", "Umar"), ("relation", "Ayah")];
    let res = approve(&f, id, &form).await;
    assert!(res.body.contains(taken), "{}", res.body);
    assert_eq!(opt_in(&f, f.ani).await, before);
    assert_eq!(count(&f, "SELECT COUNT(*) FROM guardians").await, 2);
    assert_eq!(status_of(&f, id).await, "menunggu");
    assert_eq!(welcomes(&f).await, 0);
}

#[tokio::test]
async fn only_a_linked_guardian_or_the_owner_of_the_number_can_be_chosen() {
    let f = fixture().await;
    let id = register(&f, STRANGER, "001").await;
    for guardian in [f.cici, 999] {
        let error = registration::approve(&f.app.state.pool, f.admin, id, existing(guardian))
            .await
            .unwrap_err();
        assert!(matches!(error, RegError::UnknownGuardian), "{error:?}");
    }
    assert_eq!(status_of(&f, id).await, "menunggu");
    assert_eq!(links(&f, f.ahmad).await.len(), 1);
}

#[tokio::test]
async fn a_santri_that_is_gone_or_left() {
    let f = fixture().await;
    register(&f, ANI, "001").await;
    sqlx::query("UPDATE santri SET status = 'keluar' WHERE id = ?")
        .bind(f.ahmad)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    let page = f.app.get(PAGE).await;
    assert!(page.body.contains("keluar"), "{}", page.body);
    let gone = register(&f, STRANGER, "002").await;
    sqlx::query("UPDATE wa_registrations SET santri_id = NULL WHERE id = ?")
        .bind(gone)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    let message = "Santri untuk permintaan ini sudah tidak ada";
    assert!(f.app.get(PAGE).await.body.contains(message));
    let form = [("baru", "1"), ("full_name", "Umar"), ("relation", "Ayah")];
    let res = approve(&f, gone, &form).await;
    assert!(res.body.contains(message), "{}", res.body);
    assert_eq!(count(&f, "SELECT COUNT(*) FROM guardians").await, 2);
    assert_eq!(status_of(&f, gone).await, "menunggu");
    // It can still be refused.
    location(&reject(&f, gone).await);
    assert_eq!(status_of(&f, gone).await, "ditolak");
}

#[tokio::test]
async fn reject_sends_nothing() {
    let f = fixture().await;
    let id = register(&f, STRANGER, "001").await;
    let before = replies(&f, STRANGER).await.len();
    assert_eq!(
        location(&reject(&f, id).await),
        format!("{PAGE}?hasil=ditolak")
    );
    assert_eq!(status_of(&f, id).await, "ditolak");
    assert_eq!(replies(&f, STRANGER).await.len(), before);
    let sql =
        "SELECT COUNT(*) FROM audit_log WHERE action = 'reject' AND entity = 'wa_registration'";
    assert_eq!(count(&f, sql).await, 1);
    say(&f.app, "s1", STRANGER, "SPP").await;
    assert!(
        replies(&f, STRANGER)
            .await
            .pop()
            .unwrap()
            .starts_with("Nomor ini belum terdaftar.")
    );
}

#[tokio::test]
async fn deciding_twice_changes_nothing() {
    let f = fixture().await;
    let approved = register(&f, ANI, "001").await;
    let form = [("guardian_id", f.ani.to_string())];
    let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    location(&approve(&f, approved, &form).await);
    let before = opt_in(&f, f.ani).await;
    for res in [
        approve(&f, approved, &form).await,
        reject(&f, approved).await,
    ] {
        assert_eq!(res.status, StatusCode::OK);
        assert!(
            res.body.contains("Permintaan ini sudah diproses"),
            "{}",
            res.body
        );
    }
    assert_eq!(status_of(&f, approved).await, "disetujui");
    assert_eq!(opt_in(&f, f.ani).await, before);
    assert_eq!(welcomes(&f).await, 1);

    let rejected = register(&f, STRANGER, "002").await;
    location(&reject(&f, rejected).await);
    let error = registration::approve(&f.app.state.pool, f.admin, rejected, existing(f.cici))
        .await
        .unwrap_err();
    assert!(matches!(error, RegError::Decided), "{error:?}");
    assert_eq!(welcomes(&f).await, 1);
    let res = approve(&f, 999, &form).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn names_are_escaped() {
    let f = fixture().await;
    sqlx::query("UPDATE guardians SET full_name = '<b>Ani</b>' WHERE id = ?")
        .bind(f.ani)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    register(&f, STRANGER, "001").await;
    let page = f.app.get(PAGE).await;
    assert!(!page.body.contains("<b>Ani"), "{}", page.body);
}

#[tokio::test]
async fn home_counts_the_waiting_requests() {
    let f = fixture().await;
    let message = "permintaan pendaftaran WhatsApp menunggu";
    assert!(!f.app.get("/").await.body.contains(message));
    register(&f, STRANGER, "001").await;
    let home = f.app.get("/").await;
    assert!(home.body.contains(&format!("1 {message}")), "{}", home.body);
    assert!(home.body.contains("href=\"/wa/pendaftaran\""));
    f.app.create_user("uang", PASSWORD, &["bendahara"]).await;
    f.app.swap_cookies(BTreeMap::new());
    f.app.login("uang", PASSWORD).await;
    assert!(!f.app.get("/").await.body.contains(message));
}

#[tokio::test]
async fn access() {
    let f = fixture().await;
    let id = register(&f, ANI, "001").await;
    for (username, role) in [("uang", "bendahara"), ("guru", "ustadz")] {
        f.app.create_user(username, PASSWORD, &[role]).await;
        f.app.swap_cookies(BTreeMap::new());
        f.app.login(username, PASSWORD).await;
        assert_eq!(f.app.get(PAGE).await.status, StatusCode::FORBIDDEN);
        let res = approve(&f, id, &[("guardian_id", &f.ani.to_string())]).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert_eq!(reject(&f, id).await.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(status_of(&f, id).await, "menunggu");
}

/// The edit form as the browser sends it.
async fn save(
    f: &Fixture,
    id: i64,
    number: &str,
    method: Option<&str>,
    typed: &str,
) -> TestResponse {
    let mut form = vec![
        ("full_name", "Ani"),
        ("wa_number", number),
        ("consent_shown", "1"),
        ("opt_in_method", typed),
    ];
    if let Some(ticked) = method {
        form.push(("opt_in", ticked));
    }
    f.app.post_form(&format!("/wali/{id}/ubah"), &form).await
}

async fn tick(f: &Fixture, number: &str, typed: &str) -> TestResponse {
    save(f, f.ani, number, Some("1"), typed).await
}

async fn untick(f: &Fixture, number: &str) -> TestResponse {
    save(f, f.ani, number, None, "").await
}

async fn set_status(f: &Fixture, status: &str, method: Option<&str>) {
    sqlx::query(
        "UPDATE guardians SET wa_status = ?, opt_in_method = ?, \
         opt_in_at = '2026-01-01T00:00:00Z' WHERE id = ?",
    )
    .bind(status)
    .bind(method)
    .bind(f.ani)
    .execute(&f.app.state.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn manual_opt_in() {
    let f = fixture().await;
    let form = f.app.get(&format!("/wali/{}/ubah", f.ani)).await;
    for part in [
        "Wali sudah setuju menerima pesan WhatsApp",
        "Cara persetujuan",
        "Belum terdaftar",
    ] {
        assert!(form.body.contains(part), "{part}: {}", form.body);
    }
    let before = opt_in(&f, f.ani).await;
    let res = tick(&f, ANI, "  ").await;
    assert!(res.body.contains("Tulis cara persetujuan"), "{}", res.body);
    let res = tick(&f, ANI, &"a".repeat(101)).await;
    assert!(
        res.body.contains("paling banyak 100 karakter"),
        "{}",
        res.body
    );
    let res = tick(&f, "", "formulir kertas").await;
    assert!(res.body.contains("Isi nomor WA dulu"), "{}", res.body);
    assert_eq!(opt_in(&f, f.ani).await, before);

    location(&tick(&f, ANI, " formulir kertas 2026-12-01 ").await);
    let (status, _, method, at) = opt_in(&f, f.ani).await;
    assert_eq!(status, "terdaftar");
    assert_eq!(method.as_deref(), Some("formulir kertas 2026-12-01"));
    assert!(at.is_some());

    location(&untick(&f, ANI).await);
    assert_eq!(
        opt_in(&f, f.ani).await,
        ("belum".into(), Some(ANI.into()), None, None)
    );
}

#[tokio::test]
async fn saving_keeps_an_opt_in_that_was_not_touched() {
    let f = fixture().await;
    set_status(&f, "terdaftar", Some("WhatsApp: DAFTAR")).await;
    let form = f.app.get(&format!("/wali/{}/ubah", f.ani)).await;
    assert!(
        form.body.contains("value=\"WhatsApp: DAFTAR\""),
        "{}",
        form.body
    );
    assert!(form.body.contains("checked"));
    let before = opt_in(&f, f.ani).await;
    location(&tick(&f, "0812-3456-7890", "WhatsApp: DAFTAR").await);
    assert_eq!(opt_in(&f, f.ani).await, before);
    // Another method is a new consent.
    location(&tick(&f, ANI, "lisan").await);
    let after = opt_in(&f, f.ani).await;
    assert_eq!(after.2.as_deref(), Some("lisan"));
    assert_ne!(after.3, before.3);
}

#[tokio::test]
async fn unticking_leaves_stopped_and_waiting_alone() {
    let f = fixture().await;
    for status in ["berhenti", "menunggu"] {
        set_status(&f, status, Some("lama")).await;
        let before = opt_in(&f, f.ani).await;
        location(&untick(&f, ANI).await);
        assert_eq!(opt_in(&f, f.ani).await, before);
    }
}

#[tokio::test]
async fn a_stopped_wali_needs_a_new_method() {
    let f = fixture().await;
    set_status(&f, "berhenti", Some("formulir lama")).await;
    let form = f.app.get(&format!("/wali/{}/ubah", f.ani)).await;
    assert!(form.body.contains("Berhenti") && !form.body.contains("formulir lama"));
    // The old one, as a form opened before the wali stopped would send it.
    let res = tick(&f, ANI, "formulir lama").await;
    assert!(
        res.body.contains("Tulis cara persetujuan yang baru"),
        "{}",
        res.body
    );
    assert_eq!(opt_in(&f, f.ani).await.0, "berhenti");
    location(&tick(&f, ANI, "formulir baru").await);
    assert_eq!(opt_in(&f, f.ani).await.0, "terdaftar");
}

#[tokio::test]
async fn a_new_number_needs_a_new_consent() {
    let f = fixture().await;
    set_status(&f, "terdaftar", Some("formulir lama")).await;
    // The form still carries the consent of the old number.
    location(&tick(&f, "085711112222", "formulir lama").await);
    assert_eq!(
        opt_in(&f, f.ani).await,
        ("belum".into(), Some("6285711112222".into()), None, None)
    );
    set_status(&f, "terdaftar", Some("formulir lama")).await;
    location(&tick(&f, ANI, "formulir baru").await);
    let (status, _, method, _) = opt_in(&f, f.ani).await;
    assert_eq!(
        (status.as_str(), method.as_deref()),
        ("terdaftar", Some("formulir baru"))
    );
}

#[tokio::test]
async fn the_santri_page_names_the_wa_status() {
    let f = fixture().await;
    for (status, label) in [
        ("belum", "Belum terdaftar"),
        ("menunggu", "Menunggu"),
        ("terdaftar", "Terdaftar"),
        ("berhenti", "Berhenti"),
    ] {
        set_status(&f, status, None).await;
        let page = f.app.get(&format!("/santri/{}", f.ahmad)).await;
        assert!(
            page.body.contains(&format!("WA {ANI} · {label}")),
            "{}",
            page.body
        );
    }
}
