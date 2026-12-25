mod common;

use std::collections::BTreeMap;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::wa::outbox::{self, MsgKind, NewMessage};
use openrustsimponpes::wa::registration::{self, ApproveChoice, RegError};
use openrustsimponpes::wa::settings::{self, Mode, SettingsForm};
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
        .filter(|body| **body == registration::welcome(Mode::Api))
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

/// The choice as the page sends it: with the number it shows for the guardian.
fn existing(guardian_id: i64, shown_number: &str) -> ApproveChoice {
    ApproveChoice::Existing {
        guardian_id,
        shown_number: Some(shown_number.to_owned()),
        relation: None,
        primary: false,
    }
}

/// The fields of the form for a recorded guardian.
fn chosen(id: i64, shown_number: &str) -> [(&'static str, String); 2] {
    [
        ("guardian_id", id.to_string()),
        ("nomor_tampil", shown_number.to_owned()),
    ]
}

async fn approve_chosen(f: &Fixture, id: i64, guardian: i64, shown: &str) -> TestResponse {
    let form = chosen(guardian, shown);
    let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    approve(f, id, &form).await
}

/// The part of the page about one request.
fn block(body: &str, id: i64) -> &str {
    let start = body
        .find(&format!("id=\"permintaan-{id}\""))
        .expect("the request");
    let rest = &body[start..];
    let end = rest[1..]
        .find("id=\"permintaan-")
        .map_or(rest.len(), |at| at + 1);
    &rest[..end]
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
    let res = approve_chosen(&f, id, f.ani, ANI).await;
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
    registration::approve(&f.app.state.pool, f.admin, id, existing(f.ani, ANI))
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
    let res = approve_chosen(&f, id, f.cici, CICI).await;
    assert!(res.body.contains("Hubungan wajib dipilih"), "{}", res.body);
    assert_eq!(status_of(&f, id).await, "menunggu");
    let form = [
        ("guardian_id", f.cici.to_string()),
        ("nomor_tampil", CICI.to_owned()),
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
    let res = approve_chosen(&f, id, f.ani, ANI).await;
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
        let choice = existing(guardian, CICI);
        let error = registration::approve(&f.app.state.pool, f.admin, id, choice)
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
    let form = chosen(f.ani, ANI);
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
    let error = registration::approve(&f.app.state.pool, f.admin, rejected, existing(f.cici, CICI))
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

/// The value of the hidden or text field `name` of a page.
fn field(body: &str, name: &str) -> String {
    let start = body.find(&format!("name=\"{name}\" value=\"")).expect(name);
    let rest = &body[start + name.len() + 15..];
    rest[..rest.find('"').unwrap()].to_owned()
}

/// An edit form as it was opened.
struct Opened {
    id: i64,
    number: String,
    ticked: &'static str,
    method: String,
}

async fn open_form(f: &Fixture, id: i64) -> Opened {
    let body = f.app.get(&format!("/wali/{id}/ubah")).await.body;
    Opened {
        id,
        number: field(&body, "wa_number_shown"),
        ticked: if field(&body, "opt_in_shown") == "1" {
            "1"
        } else {
            "0"
        },
        method: field(&body, "opt_in_method_shown"),
    }
}

/// Saves a form opened earlier, as the browser sends it.
async fn submit(
    f: &Fixture,
    form: &Opened,
    number: &str,
    ticked: bool,
    typed: &str,
) -> TestResponse {
    let mut fields = vec![
        ("full_name", "Ani"),
        ("wa_number", number),
        ("wa_number_shown", form.number.as_str()),
        ("opt_in_shown", form.ticked),
        ("opt_in_method_shown", form.method.as_str()),
        ("opt_in_method", typed),
    ];
    if ticked {
        fields.push(("opt_in", "1"));
    }
    f.app
        .post_form(&format!("/wali/{}/ubah", form.id), &fields)
        .await
}

async fn tick(f: &Fixture, number: &str, typed: &str) -> TestResponse {
    let form = open_form(f, f.ani).await;
    submit(f, &form, number, true, typed).await
}

async fn untick(f: &Fixture, number: &str) -> TestResponse {
    let form = open_form(f, f.ani).await;
    submit(f, &form, number, false, "").await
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
    let before = opt_in(&f, f.ani).await;
    // The box is ticked with the method of the old number.
    let res = tick(&f, "085711112222", "formulir lama").await;
    let message = "Nomor WA berubah. Tulis cara persetujuan untuk nomor baru.";
    assert!(res.body.contains(message), "{}", res.body);
    assert_eq!(opt_in(&f, f.ani).await, before);
    // Without the box the consent goes with the old number.
    let form = open_form(&f, f.ani).await;
    location(&submit(&f, &form, "085711112222", false, "formulir lama").await);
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
async fn a_form_opened_before_an_approval_does_not_undo_it() {
    let f = fixture().await;
    // Not registered yet, and then registered and stopped: both unticked.
    let stale = open_form(&f, f.ani).await;
    let id = register(&f, ANI, "001").await;
    location(&approve_chosen(&f, id, f.ani, ANI).await);
    let approved = opt_in(&f, f.ani).await;
    location(&submit(&f, &stale, ANI, false, "").await);
    assert_eq!(opt_in(&f, f.ani).await, approved);

    // Ticked with the old method, which is left as it was.
    set_status(&f, "terdaftar", Some("formulir lama")).await;
    let stale = open_form(&f, f.ani).await;
    let id = register(&f, STRANGER, "001").await;
    registration::approve(&f.app.state.pool, f.admin, id, existing(f.ani, ANI))
        .await
        .unwrap();
    let approved = opt_in(&f, f.ani).await;
    // The approval replaced the number, which the old form would put back.
    let res = submit(&f, &stale, ANI, true, "formulir lama").await;
    assert!(res.body.contains("Data wali sudah berubah"), "{}", res.body);
    assert!(
        res.body.contains(&format!("value=\"{STRANGER}\"")),
        "{}",
        res.body
    );
    assert_eq!(opt_in(&f, f.ani).await, approved);

    // With the same number, the method of the approval stays.
    set_status(&f, "terdaftar", Some("formulir lama")).await;
    let stale = open_form(&f, f.ani).await;
    set_status(&f, "terdaftar", Some("WhatsApp: DAFTAR")).await;
    let before = opt_in(&f, f.ani).await;
    location(&submit(&f, &stale, STRANGER, true, "formulir lama").await);
    assert_eq!(opt_in(&f, f.ani).await, before);
}

#[tokio::test]
async fn a_stale_approval_page_is_refused() {
    let f = fixture().await;
    let id = register(&f, STRANGER, "001").await;
    let page = f.app.get(PAGE).await;
    assert!(
        page.body
            .contains(&format!("name=\"nomor_tampil\" value=\"{ANI}\""))
    );
    sqlx::query("UPDATE guardians SET wa_number = '6285700000000' WHERE id = ?")
        .bind(f.ani)
        .execute(&f.app.state.pool)
        .await
        .unwrap();
    let res = approve_chosen(&f, id, f.ani, ANI).await;
    let message = "Data wali sudah berubah. Periksa lagi sebelum menyetujui.";
    assert!(block(&res.body, id).contains(message), "{}", res.body);
    assert!(res.body.contains("6285700000000"));
    assert_eq!(status_of(&f, id).await, "menunggu");
    assert_eq!(opt_in(&f, f.ani).await.0, "belum");
    // A form that does not say what it showed is stale too.
    let res = approve(&f, id, &[("guardian_id", &f.ani.to_string())]).await;
    assert!(res.body.contains(message), "{}", res.body);
}

#[tokio::test]
async fn the_page_tells_what_else_the_access_covers() {
    let f = fixture().await;
    let budi = f.app.create_santri("003", "Budi", "L", None).await;
    let dewi = f.app.create_santri("004", "Dewi", "P", None).await;
    link(&f.app, budi, f.ani, true).await;
    link(&f.app, dewi, f.cici, true).await;
    let id = register(&f, CICI, "001").await;
    let other = register(&f, STRANGER, "001").await;
    let sibling = register(&f, ANI, "003").await;
    let page = f.app.get(PAGE).await.body;
    // Cici has the number of the first; only she can be chosen.
    let first = block(&page, id);
    assert!(
        first.contains("Akses mencakup juga: Citra (002), Dewi (004)"),
        "{first}"
    );
    // Ani, linked to Ahmad.
    let second = block(&page, other);
    assert!(
        second.contains("Akses mencakup juga: Budi (003)"),
        "{second}"
    );
    assert!(!second.contains("Ahmad (001),"), "{second}");
    let third = block(&page, sibling);
    assert!(
        third.contains("Akses mencakup juga: Ahmad (001)"),
        "{third}"
    );
    assert!(!third.contains("Budi (003),"), "{third}");
}

#[tokio::test]
async fn an_error_stays_with_its_request_and_keeps_what_was_typed() {
    let f = fixture().await;
    let first = register(&f, STRANGER, "001").await;
    let second = register(&f, "6281111111112", "001").await;
    let form = [
        ("baru", "1"),
        ("full_name", "Pak Umar"),
        ("is_primary", "1"),
    ];
    let res = approve(&f, second, &form).await;
    let message = "Hubungan wajib dipilih";
    assert_eq!(res.body.matches(message).count(), 1, "{}", res.body);
    let shown = block(&res.body, second);
    assert!(shown.contains(message), "{shown}");
    assert!(shown.contains("value=\"Pak Umar\""), "{shown}");
    assert!(
        shown.contains("name=\"is_primary\" value=\"1\" checked"),
        "{shown}"
    );
    assert!(shown.contains("<details open"), "{shown}");
    assert!(!block(&res.body, first).contains("Pak Umar"));
    let form = [("baru", "1"), ("full_name", " "), ("relation", "Ibu")];
    let res = approve(&f, second, &form).await;
    let shown = block(&res.body, second);
    assert!(shown.contains("value=\"Ibu\" selected"), "{shown}");
}

#[tokio::test]
async fn a_replaced_number_gets_no_more_replies() {
    let f = fixture().await;
    say(&f.app, "s", ANI, "halo").await;
    let id = register(&f, STRANGER, "001").await;
    let waiting = "SELECT COUNT(*) FROM wa_outbox WHERE to_number = '6281234567890' \
                   AND status = 'menunggu'";
    assert_eq!(count(&f, waiting).await, 1);
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    let bill = NewMessage {
        kind: MsgKind::Tagihan,
        guardian_id: Some(f.ani),
        to_number: ANI.to_owned(),
        body: "tagihan".to_owned(),
        ..NewMessage::default()
    };
    let bill = outbox::enqueue_in(&mut conn, bill).await.unwrap().unwrap();
    drop(conn);
    location(&approve_chosen(&f, id, f.ani, ANI).await);
    let replaced = "SELECT COUNT(*) FROM wa_outbox WHERE to_number = '6281234567890' \
                    AND kind = 'balasan' AND status = 'gagal' \
                    AND last_error = 'Nomor wali sudah diganti'";
    assert_eq!(count(&f, replaced).await, 1);
    // The welcome goes to the new number.
    assert_eq!(welcomes(&f).await, 1);
    let mut conn = f.app.state.pool.acquire().await.unwrap();
    assert_eq!(
        outbox::blocked_reason_in(&mut conn, bill).await.unwrap(),
        Some("Nomor wali sudah diganti")
    );
    drop(conn);
    // Nor can the failed reply be put back.
    let pool = &f.app.state.pool;
    assert_eq!(
        outbox::retry_all(pool, f.admin, false).await.unwrap().again,
        0
    );

    // The edit form replaces a number too.
    say(&f.app, "t", STRANGER, "halo").await;
    let form = open_form(&f, f.ani).await;
    location(&submit(&f, &form, "085711112222", false, "").await);
    let sql = "SELECT COUNT(*) FROM wa_outbox WHERE to_number = '6281111111111' \
               AND status = 'menunggu'";
    assert_eq!(count(&f, sql).await, 0);
}

#[tokio::test]
async fn a_reply_that_failed_before_the_number_changed_stays_failed() {
    let f = fixture().await;
    say(&f.app, "s", ANI, "halo").await;
    let pool = &f.app.state.pool;
    sqlx::query("UPDATE wa_outbox SET status = 'gagal', last_error = 'Lain' WHERE to_number = ?")
        .bind(ANI)
        .execute(pool)
        .await
        .unwrap();
    let id = register(&f, STRANGER, "001").await;
    location(&approve_chosen(&f, id, f.ani, ANI).await);
    assert_eq!(
        outbox::retry_all(pool, f.admin, false).await.unwrap().again,
        0
    );
    let replaced = "SELECT COUNT(*) FROM wa_outbox WHERE to_number = '6281234567890' \
                    AND status = 'gagal' AND last_error = 'Nomor wali sudah diganti'";
    assert_eq!(count(&f, replaced).await, 1);
}

#[tokio::test]
async fn a_stopped_wali_registers_again() {
    let f = fixture().await;
    set_status(&f, "terdaftar", Some("lama")).await;
    say(&f.app, "b", ANI, "BERHENTI").await;
    assert_eq!(opt_in(&f, f.ani).await.0, "berhenti");
    let id = register(&f, ANI, "001").await;
    location(&approve_chosen(&f, id, f.ani, ANI).await);
    let (status, _, method, _) = opt_in(&f, f.ani).await;
    assert_eq!(
        (status.as_str(), method.as_deref()),
        ("terdaftar", Some("WhatsApp: DAFTAR"))
    );
}

#[tokio::test]
async fn two_numbers_for_one_santri() {
    let f = fixture().await;
    let ayah = register(&f, STRANGER, "001").await;
    let paman = register(&f, "6281111111112", "001").await;
    for (id, name, relation) in [(ayah, "Umar", "Ayah"), (paman, "Zaid", "Wali lain")] {
        let form = [("baru", "1"), ("full_name", name), ("relation", relation)];
        location(&approve(&f, id, &form).await);
    }
    assert_eq!(links(&f, f.ahmad).await.len(), 3);
    let primaries = "SELECT COUNT(*) FROM santri_guardians WHERE santri_id = 1 \
                     AND is_primary = 1";
    assert_eq!(count(&f, primaries).await, 1);
    let sql = "SELECT COUNT(*) FROM guardians WHERE wa_status = 'terdaftar'";
    assert_eq!(count(&f, sql).await, 2);
    assert_eq!(welcomes(&f).await, 2);
}

#[tokio::test]
async fn approving_can_make_a_linked_guardian_primary() {
    let f = fixture().await;
    link(&f.app, f.ahmad, f.cici, false).await;
    let id = register(&f, CICI, "001").await;
    let form = [
        ("guardian_id", f.cici.to_string()),
        ("nomor_tampil", CICI.to_owned()),
        ("is_primary", "1".to_owned()),
    ];
    let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    location(&approve(&f, id, &form).await);
    assert_eq!(
        links(&f, f.ahmad).await,
        [
            (f.ani, "Ibu".to_owned(), false),
            (f.cici, "Ibu".to_owned(), true),
        ]
    );
    let sql = "SELECT COUNT(*) FROM audit_log WHERE action = 'set_primary'";
    assert_eq!(count(&f, sql).await, 1);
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

/// Withdrawn consent may mean a lost phone, so what was queued for it stops.
#[tokio::test]
async fn unticking_stops_the_replies_to_the_number() {
    const NOT_REGISTERED: &str = "Wali belum terdaftar WhatsApp";
    let f = fixture().await;
    set_status(&f, "terdaftar", Some("kertas")).await;
    let pool = &f.app.state.pool;
    say(&f.app, "a", ANI, "SPP").await;
    sqlx::query("UPDATE wa_outbox SET status = 'gagal', last_error = 'Lain'")
        .execute(pool)
        .await
        .unwrap();
    say(&f.app, "b", ANI, "SPP").await;
    say(&f.app, "c", CICI, "SPP").await;
    location(&untick(&f, ANI).await);
    assert_eq!(opt_in(&f, f.ani).await.0, "belum");
    let rows: Vec<(i64, String, Option<String>)> =
        sqlx::query_as("SELECT id, status, last_error FROM wa_outbox ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    let failed = |id| (id, "gagal".to_owned(), Some(NOT_REGISTERED.to_owned()));
    assert_eq!(
        rows,
        [failed(1), failed(2), (3, "menunggu".to_owned(), None)]
    );
    assert!(!outbox::retry(pool, f.admin, 2).await.unwrap());
    assert_eq!(
        outbox::retry_all(pool, f.admin, false).await.unwrap().again,
        0
    );
    let page = f.app.get("/wa/kirim").await.body;
    assert!(page.contains(NOT_REGISTERED), "{page}");

    // What is said to the number from now on goes out.
    say(&f.app, "d", ANI, "halo").await;
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(outbox::blocked_reason_in(&mut conn, 4).await.unwrap(), None);
    drop(conn);

    // Registered again, the wali may have the old ones after all.
    location(&tick(&f, ANI, "kertas baru").await);
    assert!(outbox::retry(pool, f.admin, 2).await.unwrap());

    // A new number is another matter: the old phone never gets them.
    location(&untick(&f, ANI).await);
    location(&tick(&f, "085711112222", "kertas lagi").await);
    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(
        outbox::blocked_reason_in(&mut conn, 2).await.unwrap(),
        Some("Nomor wali sudah diganti")
    );
}

/// The replies are failed in the transaction of the form.
#[tokio::test]
async fn unticking_and_failing_the_replies_is_one_step() {
    let f = fixture().await;
    set_status(&f, "terdaftar", Some("kertas")).await;
    say(&f.app, "a", ANI, "SPP").await;
    sqlx::query(
        "CREATE TRIGGER rusak BEFORE UPDATE ON wa_outbox BEGIN SELECT RAISE(ABORT, 'x'); END",
    )
    .execute(&f.app.state.pool)
    .await
    .unwrap();
    let res = untick(&f, ANI).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(opt_in(&f, f.ani).await.0, "terdaftar");
}
