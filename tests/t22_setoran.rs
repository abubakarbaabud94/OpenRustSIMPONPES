mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::auth::{CurrentUser, Role};
use openrustsimponpes::finance::{clock, settings as app_settings};
use openrustsimponpes::hafalan::setoran::{self, NewSetoran, SetoranError};
use openrustsimponpes::hafalan::settings::{self, Preset};
use openrustsimponpes::quran::{self, Ayah, Order};
use openrustsimponpes::santri;

const PASSWORD: &str = "rahasia123";
const FINISHED: &str = "Urutan hafalan sudah selesai sampai surah terakhir";
const FUTURE: &str = "Tanggal setoran tidak boleh setelah hari ini";
const REPEATED: &str = "Setoran ini sudah tersimpan sebelumnya.";
const NO_REASON: &str = "Alasan pembatalan wajib diisi";
const CANCELLED: &str = "Setoran ini sudah dibatalkan";
const NO_TYPES: &str =
    "Jenis setoran belum diatur. Minta admin mengaturnya di Hafalan › Pengaturan.";

struct Pondok {
    app: TestApp,
    admin: i64,
    u1: i64,
    u2: i64,
    ahmad: i64,
    budi: i64,
    citra: i64,
    halaqah_b: i64,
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
        move_to(app, one, id).await;
    }
    id
}

async fn move_to(app: &TestApp, santri: i64, halaqah: i64) {
    sqlx::query("UPDATE santri SET halaqah_id = ? WHERE id = ?")
        .bind(halaqah)
        .bind(santri)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

/// Preset Dua, halaqah A (u1: Ahmad, Budi) and B (u2: Citra).
async fn pondok() -> Pondok {
    let app = TestApp::new().await;
    let admin = app.create_user("admin", PASSWORD, &["admin"]).await;
    let u1 = app.create_user("u1", PASSWORD, &["ustadz"]).await;
    let u2 = app.create_user("u2", PASSWORD, &["ustadz"]).await;
    let ahmad = app.create_santri("101", "Ahmad", "L", None).await;
    let budi = app.create_santri("102", "Budi", "L", None).await;
    let citra = app.create_santri("201", "Citra", "P", None).await;
    halaqah(&app, "Halaqah A", u1, &[ahmad, budi]).await;
    let halaqah_b = halaqah(&app, "Halaqah B", u2, &[citra]).await;
    settings::apply_preset(&app.state.pool, admin, Preset::Dua)
        .await
        .unwrap();
    Pondok {
        app,
        admin,
        u1,
        u2,
        ahmad,
        budi,
        citra,
        halaqah_b,
    }
}

async fn login(app: &TestApp, user: &str) {
    let res = app.login(user, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "login {user}");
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

async fn type_id(app: &TestApp, name: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM setoran_types WHERE name = ?")
        .bind(name)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn grade_id(app: &TestApp, name: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM setoran_grades WHERE name = ?")
        .bind(name)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn today(app: &TestApp) -> time::Date {
    clock::local_today(app_settings::zone(&app.state.pool).await.unwrap())
}

fn ayah(surah: u8, ayah: u16) -> Ayah {
    Ayah { surah, ayah }
}

async fn new_setoran(
    app: &TestApp,
    santri_id: i64,
    kind: &str,
    start: (u8, u16),
    end: (u8, u16),
    grade: &str,
) -> NewSetoran {
    NewSetoran {
        santri_id,
        recorded_on: today(app).await,
        type_id: type_id(app, kind).await,
        range: quran::range(ayah(start.0, start.1), ayah(end.0, end.1)).unwrap(),
        grade_id: grade_id(app, grade).await,
        note: None,
        form_token: None,
    }
}

/// Records as the ustadz `actor`.
async fn record(
    p: &Pondok,
    actor: i64,
    santri: i64,
    kind: &str,
    start: (u8, u16),
    end: (u8, u16),
    grade: &str,
) -> i64 {
    let new = new_setoran(&p.app, santri, kind, start, end, grade).await;
    setoran::record(&p.app.state.pool, &user(actor, &[Role::Ustadz]), new)
        .await
        .unwrap()
}

async fn suggestion(p: &Pondok) -> setoran::Suggestion {
    setoran::suggestion(&p.app.state.pool, p.ahmad)
        .await
        .unwrap()
}

async fn rows(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM setoran")
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

fn setor_path(santri: i64) -> String {
    format!("/hafalan/santri/{santri}/setor")
}

fn location(res: &TestResponse) -> String {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    res.headers[header::LOCATION].to_str().unwrap().to_owned()
}

fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(text), "{text}: {}", res.body);
}

/// The value of an attribute inside one tag.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
    rest.split_once('"').map(|(value, _)| value)
}

/// What a browser would send for the form in the page, unchanged.
fn form_defaults(html: &str) -> Vec<(String, String)> {
    // The layout's logout form comes first; the page's own has this class.
    let (_, form) = html.split_once("class=\"stack\">").expect("a form");
    let (form, _) = form.split_once("</form>").expect("end of form");
    let mut fields = Vec::new();
    for tag in form.split('<').filter(|tag| tag.starts_with("input ")) {
        let tag = tag.split_once('>').map_or(tag, |(tag, _)| tag);
        if tag.contains("type=\"radio\"") && !tag.contains(" checked") {
            continue;
        }
        fields.push((
            attr(tag, "name").expect("name").to_owned(),
            attr(tag, "value").unwrap_or_default().to_owned(),
        ));
    }
    for select in form.split("<select").skip(1) {
        let (select, _) = select.split_once("</select>").expect("end of select");
        let chosen = select
            .split("<option")
            .find(|option| option.split('>').next().unwrap().contains(" selected"))
            .and_then(|option| attr(option, "value"))
            .unwrap_or_default();
        fields.push((
            attr(select, "name").expect("name").to_owned(),
            chosen.to_owned(),
        ));
    }
    fields
}

fn set(fields: &mut Vec<(String, String)>, name: &str, value: &str) {
    fields.retain(|(n, _)| n != name);
    fields.push((name.to_owned(), value.to_owned()));
}

async fn post(app: &TestApp, path: &str, fields: &[(String, String)]) -> TestResponse {
    let fields: Vec<(&str, &str)> = fields
        .iter()
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    app.post_form(path, &fields).await
}

/// A complete, valid form for Ahmad's page.
async fn filled(app: &TestApp, santri: i64) -> Vec<(String, String)> {
    let page = app.get(&setor_path(santri)).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let mut fields = form_defaults(&page.body);
    set(&mut fields, "end_ayah", "5");
    let mumtaz = grade_id(app, "Mumtaz").await.to_string();
    set(&mut fields, "grade_id", &mumtaz);
    fields
}

#[tokio::test]
async fn first_setoran_suggests_al_fatihah() {
    let p = pondok().await;
    let found = suggestion(&p).await;
    assert_eq!(found.start, Some(ayah(1, 1)));
    assert_eq!(found.type_id, Some(type_id(&p.app, "Ziyadah").await));
    assert!(!found.finished);
}

#[tokio::test]
async fn next_continues_after_counted() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    assert_eq!(suggestion(&p).await.start, Some(ayah(78, 11)));
    record(&p, p.u1, p.ahmad, "Murajaah", (1, 1), (1, 7), "Mumtaz").await;
    let found = suggestion(&p).await;
    assert_eq!(found.start, Some(ayah(78, 11)));
    assert_eq!(found.type_id, Some(type_id(&p.app, "Murajaah").await));
}

#[tokio::test]
async fn inactive_type_is_not_suggested() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Murajaah", (1, 1), (1, 7), "Mumtaz").await;
    let murajaah = type_id(&p.app, "Murajaah").await;
    settings::save_type(
        &p.app.state.pool,
        p.admin,
        Some(murajaah),
        "Murajaah",
        false,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        suggestion(&p).await.type_id,
        Some(type_id(&p.app, "Ziyadah").await)
    );
}

#[tokio::test]
async fn ulang_repeats_start() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Ziyadah", (78, 11), (78, 20), "Ulang").await;
    assert_eq!(suggestion(&p).await.start, Some(ayah(78, 11)));
}

#[tokio::test]
async fn cancelled_is_ignored() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    let second = record(&p, p.u1, p.ahmad, "Ziyadah", (78, 11), (78, 20), "Mumtaz").await;
    assert_eq!(suggestion(&p).await.start, Some(ayah(78, 21)));
    let actor = user(p.u1, &[Role::Ustadz]);
    setoran::cancel(&p.app.state.pool, &actor, second, "salah santri")
        .await
        .unwrap();
    assert_eq!(suggestion(&p).await.start, Some(ayah(78, 11)));
}

#[tokio::test]
async fn juz30_order_used() {
    let p = pondok().await;
    settings::set_order(&p.app.state.pool, p.admin, Order::Juz30)
        .await
        .unwrap();
    record(&p, p.u1, p.ahmad, "Ziyadah", (114, 1), (114, 6), "Jayyid").await;
    assert_eq!(suggestion(&p).await.start, Some(ayah(113, 1)));
}

#[tokio::test]
async fn finished_order() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Ziyadah", (114, 1), (114, 6), "Mumtaz").await;
    let found = suggestion(&p).await;
    assert!(found.finished);
    assert_eq!(found.start, None);
    login(&p.app, "u1").await;
    let page = p.app.get(&setor_path(p.ahmad)).await;
    assert_shows(&page, FINISHED);
    let fields = form_defaults(&page.body);
    for name in ["start_surah", "start_ayah", "end_surah", "end_ayah"] {
        assert!(
            fields.contains(&(name.to_owned(), String::new())),
            "{name}: {fields:?}"
        );
    }
}

#[tokio::test]
async fn bad_ranges_refused_with_fields_kept() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let mut fields = filled(&p.app, p.ahmad).await;
    set(&mut fields, "start_surah", "36");
    set(&mut fields, "start_ayah", "80");
    set(&mut fields, "end_surah", "36");
    set(&mut fields, "end_ayah", "84");
    set(&mut fields, "note", "lancar sekali");
    let token = fields
        .iter()
        .find(|(n, _)| n == "form_token")
        .unwrap()
        .1
        .clone();
    assert_eq!(token.len(), 32);
    let res = post(&p.app, &setor_path(p.ahmad), &fields).await;
    assert_shows(&res, "Surah Yasin hanya 83 ayat");
    assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    let mut kept = form_defaults(&res.body);
    kept.sort();
    fields.sort();
    assert_eq!(kept, fields);

    for (end, message) in [
        ("0", "Ayat harus 1 atau lebih"),
        ("", "Ayat harus 1 atau lebih"),
        ("999999", "Surah Yasin hanya 83 ayat"),
        ("79", "Ayat akhir harus sama dengan atau setelah ayat awal"),
    ] {
        set(&mut fields, "end_ayah", end);
        assert_shows(&post(&p.app, &setor_path(p.ahmad), &fields).await, message);
    }
    set(&mut fields, "end_ayah", "83");
    for (name, value, message) in [
        ("type_id", "999", "Pilih jenis setoran"),
        ("type_id", "", "Pilih jenis setoran"),
        ("grade_id", "999", "Pilih nilai"),
        ("grade_id", "", "Pilih nilai"),
        ("start_surah", "115", "Surah tidak dikenal"),
        ("recorded_on", "kemarin", "Tanggal setoran tidak valid"),
        (
            "recorded_on",
            "1999-12-31",
            "Tanggal setoran tidak boleh sebelum 1 Januari 2000",
        ),
    ] {
        let mut bad = fields.clone();
        set(&mut bad, name, value);
        assert_shows(&post(&p.app, &setor_path(p.ahmad), &bad).await, message);
    }
    let mut bad = fields.clone();
    set(&mut bad, "note", &"a".repeat(201));
    assert_shows(
        &post(&p.app, &setor_path(p.ahmad), &bad).await,
        "Catatan maksimal 200 karakter",
    );
    assert_eq!(rows(&p.app).await, 0);
}

#[tokio::test]
async fn future_date_refused() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let mut fields = filled(&p.app, p.ahmad).await;
    let tomorrow = today(&p.app).await.next_day().unwrap();
    set(&mut fields, "recorded_on", &tomorrow.to_string());
    assert_shows(&post(&p.app, &setor_path(p.ahmad), &fields).await, FUTURE);
    assert_eq!(rows(&p.app).await, 0);

    let mut new = new_setoran(&p.app, p.ahmad, "Ziyadah", (1, 1), (1, 5), "Mumtaz").await;
    new.recorded_on = tomorrow;
    let error = setoran::record(&p.app.state.pool, &user(p.u1, &[Role::Ustadz]), new)
        .await
        .unwrap_err();
    assert_eq!(error.message(), Some(FUTURE));
}

#[tokio::test]
async fn access() {
    let p = pondok().await;
    let pool = &p.app.state.pool;
    login(&p.app, "u1").await;
    let form = filled(&p.app, p.ahmad).await;

    login(&p.app, "u2").await;
    let path = setor_path(p.ahmad);
    assert_eq!(p.app.get(&path).await.status, StatusCode::FORBIDDEN);
    let res = post(&p.app, &path, &form).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(rows(&p.app).await, 0);
    let home = p.app.get("/hafalan").await;
    assert_shows(&home, "Citra");
    assert!(!home.body.contains("Ahmad"), "{}", home.body);
    assert!(!home.body.contains("Budi"), "{}", home.body);
    assert_eq!(
        p.app.get(&setor_path(999)).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        post(&p.app, &setor_path(999), &form).await.status,
        StatusCode::NOT_FOUND
    );

    let new = new_setoran(&p.app, p.ahmad, "Ziyadah", (1, 1), (1, 5), "Mumtaz").await;
    let error = setoran::record(pool, &user(p.u2, &[Role::Ustadz]), new)
        .await
        .unwrap_err();
    assert!(matches!(error, SetoranError::Forbidden), "{error:?}");

    login(&p.app, "admin").await;
    let home = p.app.get("/hafalan").await;
    for name in ["Ahmad", "Budi", "Halaqah B", "/hafalan/pengaturan"] {
        assert_shows(&home, name);
    }
    for santri in [p.ahmad, p.citra] {
        let fields = filled(&p.app, santri).await;
        location(&post(&p.app, &setor_path(santri), &fields).await);
    }
    assert_eq!(rows(&p.app).await, 2);

    p.app
        .create_user("bendahara", PASSWORD, &["bendahara"])
        .await;
    login(&p.app, "bendahara").await;
    for path in [
        "/hafalan".to_owned(),
        path.clone(),
        "/hafalan/setoran/1".to_owned(),
        "/hafalan/surah/1".to_owned(),
    ] {
        assert_eq!(
            p.app.get(&path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    assert_eq!(
        post(&p.app, &path, &form).await.status,
        StatusCode::FORBIDDEN
    );
    let res = p
        .app
        .post_form("/hafalan/setoran/1/batal", &[("reason", "x")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    assert_eq!(rows(&p.app).await, 2);
}

/// The bendahara role adds nothing to what an ustadz sees here (unlike
/// `santri::visible_to`).
#[tokio::test]
async fn bendahara_ustadz_sees_own_halaqah_only() {
    let p = pondok().await;
    let pool = &p.app.state.pool;
    let id = p
        .app
        .create_user("rangkap", PASSWORD, &["bendahara", "ustadz"])
        .await;
    halaqah(&p.app, "Halaqah C", id, &[p.budi]).await;
    let both = user(id, &[Role::Bendahara, Role::Ustadz]);
    assert!(santri::visible_to(pool, &both, p.ahmad).await.unwrap());
    for (santri_id, expected) in [(p.budi, true), (p.ahmad, false), (p.citra, false)] {
        assert_eq!(
            santri::visible_for_hafalan(pool, &both, santri_id)
                .await
                .unwrap(),
            expected
        );
    }
    let only_bendahara = user(id, &[Role::Bendahara]);
    assert!(
        !santri::visible_for_hafalan(pool, &only_bendahara, p.budi)
            .await
            .unwrap()
    );
    assert!(
        santri::in_halaqahs_of(pool, &only_bendahara)
            .await
            .unwrap()
            .is_empty()
    );

    login(&p.app, "rangkap").await;
    let home = p.app.get("/hafalan").await;
    assert_shows(&home, "Budi");
    assert!(!home.body.contains("Ahmad"), "{}", home.body);
    assert!(!home.body.contains("Citra"), "{}", home.body);
    assert_eq!(
        p.app.get(&setor_path(p.ahmad)).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn list_shows_active_santri_and_searches() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Ziyadah", (1, 1), (1, 5), "Mumtaz").await;
    let today = today(&p.app).await.to_string();
    login(&p.app, "u1").await;
    let home = p.app.get("/hafalan").await;
    for text in ["Halaqah A", "NIS 101", "belum pernah", &setor_path(p.budi)] {
        assert_shows(&home, text);
    }
    let year = &today[..4];
    assert!(home.body.contains(year), "{}", home.body);

    let found = p.app.get("/hafalan?q=bud").await;
    assert_shows(&found, "Budi");
    assert!(!found.body.contains("Ahmad"), "{}", found.body);
    assert_shows(&p.app.get("/hafalan?q=101").await, "Ahmad");

    sqlx::query("UPDATE santri SET status = 'lulus' WHERE id = ?")
        .bind(p.budi)
        .execute(&p.app.state.pool)
        .await
        .unwrap();
    let home = p.app.get("/hafalan").await;
    assert!(!home.body.contains("Budi"), "{}", home.body);
    // Not listed, but it can still be recorded for.
    assert_eq!(p.app.get(&setor_path(p.budi)).await.status, StatusCode::OK);
}

const TOO_MANY: &str = "Terlalu banyak santri, ketik nama atau NIS untuk mencari";

/// How many santri the page lists.
fn listed(res: &TestResponse) -> usize {
    res.body.matches(">Setor</a>").count()
}

#[tokio::test]
async fn admin_picks_a_halaqah() {
    let p = pondok().await;
    let pool = &p.app.state.pool;
    p.app.create_santri("301", "Dodi", "L", None).await;
    login(&p.app, "admin").await;

    let home = p.app.get("/hafalan").await;
    assert_shows(&home, "Ahmad");
    assert!(!home.body.contains("Citra"), "{}", home.body);
    assert!(!home.body.contains("Dodi"), "{}", home.body);
    let b = p.halaqah_b;
    assert_shows(&home, &format!(r#"<option value="{b}">Halaqah B</option>"#));
    assert_shows(&home, r#"<option value="0">Tanpa halaqah</option>"#);

    let picked = p.app.get(&format!("/hafalan?halaqah={b}")).await;
    assert_shows(&picked, "Citra");
    assert!(!picked.body.contains("Ahmad"), "{}", picked.body);
    assert_shows(&p.app.get("/hafalan?halaqah=0").await, "Dodi");
    // A search looks everywhere, whatever is picked.
    for name in ["Citra", "Dodi", "Budi"] {
        assert_shows(
            &p.app.get(&format!("/hafalan?halaqah={b}&q={name}")).await,
            name,
        );
    }

    // Saving returns to the santri's halaqah.
    let fields = filled(&p.app, p.citra).await;
    let saved = location(&post(&p.app, &setor_path(p.citra), &fields).await);
    assert!(saved.ends_with(&format!("&halaqah={b}")), "{saved}");
    let home = p.app.get(&saved).await;
    assert_shows(&home, "Setoran Citra tersimpan");
    assert!(!home.body.contains("Ahmad"), "{}", home.body);

    // An admin who also teaches starts with their own halaqah.
    sqlx::query("INSERT INTO user_roles(user_id, role) VALUES (?, 'ustadz')")
        .bind(p.admin)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE halaqahs SET ustadz_user_id = ? WHERE id = ?")
        .bind(p.admin)
        .bind(b)
        .execute(pool)
        .await
        .unwrap();
    let home = p.app.get("/hafalan").await;
    assert_shows(&home, "Citra");
    assert!(!home.body.contains("Ahmad"), "{}", home.body);
}

#[tokio::test]
async fn long_lists_are_capped() {
    let p = pondok().await;
    let halaqah_a: i64 = sqlx::query_scalar("SELECT halaqah_id FROM santri WHERE id = ?")
        .bind(p.ahmad)
        .fetch_one(&p.app.state.pool)
        .await
        .unwrap();
    // With Ahmad and Budi: 100.
    for n in 0..98 {
        let id = p
            .app
            .create_santri(&format!("9{n:03}"), &format!("Santri {n:03}"), "L", None)
            .await;
        move_to(&p.app, id, halaqah_a).await;
    }
    for user in ["u1", "admin"] {
        login(&p.app, user).await;
        let home = p.app.get("/hafalan").await;
        assert_eq!(listed(&home), 100, "{user}");
        assert!(!home.body.contains(TOO_MANY), "{user}");
    }
    // Two more, so that "a" (not in "Budi") matches over 100 as well.
    for (nis, name) in [("998", "Zahra"), ("999", "Zaki")] {
        let extra = p.app.create_santri(nis, name, "L", None).await;
        move_to(&p.app, extra, halaqah_a).await;
    }
    for user in ["u1", "admin"] {
        login(&p.app, user).await;
        for path in ["/hafalan", "/hafalan?q=a"] {
            let home = p.app.get(path).await;
            assert_shows(&home, TOO_MANY);
            assert_eq!(listed(&home), 100, "{user} {path}");
        }
        assert_shows(&p.app.get("/hafalan?q=zaki").await, "Zaki");
    }
}

#[tokio::test]
async fn ustadz_without_santri() {
    let p = pondok().await;
    p.app.create_user("u3", PASSWORD, &["ustadz"]).await;
    login(&p.app, "u3").await;
    assert_shows(
        &p.app.get("/hafalan").await,
        "Belum ada santri aktif di halaqah Anda. Minta admin mengatur halaqah.",
    );
}

#[tokio::test]
async fn search_fragment() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let request = axum::http::Request::get("/hafalan?q=bud")
        .header("HX-Request", "true")
        .body(axum::body::Body::empty())
        .unwrap();
    let res = p.app.send(request).await;
    assert_shows(&res, "Budi");
    assert!(
        res.body.trim_start().starts_with(r#"<div id="results">"#),
        "{}",
        res.body
    );
    for absent in ["<html", "<form", "<h1", "Ahmad"] {
        assert!(!res.body.contains(absent), "{absent}: {}", res.body);
    }
    assert_eq!(res.headers[header::VARY], "HX-Request");
}

/// The opening tag of the element named `name`.
fn tag_named<'a>(html: &'a str, name: &str) -> &'a str {
    let (_, rest) = html
        .split_once(&format!(r#"name="{name}""#))
        .unwrap_or_else(|| panic!("no {name}: {html}"));
    rest.split_once('>').expect("end of tag").0
}

#[tokio::test]
async fn end_surah_follows_start_surah() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let page = p.app.get(&setor_path(p.ahmad)).await;
    let start = tag_named(&page.body, "start_surah");
    assert_eq!(attr(start, "hx-get"), Some("/hafalan/surah-akhir"));
    assert_eq!(attr(start, "hx-target"), Some("#end-surah"));
    assert_eq!(attr(start, "hx-swap"), Some("outerHTML"));
    assert!(
        page.body.contains(r#"<select id="end-surah""#),
        "{}",
        page.body
    );

    let res = p.app.get("/hafalan/surah-akhir?start_surah=36").await;
    assert_shows(&res, r#"<option value="36" selected>36. Yasin</option>"#);
    assert_eq!(res.body.matches(" selected").count(), 1, "{}", res.body);
    assert_shows(&res, r#"<select id="end-surah" name="end_surah""#);
    assert_shows(
        &res,
        r#"hx-swap-oob="innerHTML:#surah-hint">Surah Yasin: 83 ayat<"#,
    );
    // Still changeable afterwards, for ranges across surah.
    assert!(!res.body.contains("disabled"), "{}", res.body);
    assert_shows(&res, r#"hx-get="/hafalan/surah/""#);

    // Back to no surah: nothing is chosen and the count goes.
    let res = p.app.get("/hafalan/surah-akhir?start_surah=").await;
    assert_shows(&res, r#"<option value="" selected>Pilih surah</option>"#);
    assert_shows(&res, r#"hx-swap-oob="innerHTML:#surah-hint"><"#);
    let res = p.app.get("/hafalan/surah/").await;
    assert_eq!((res.status, res.body.as_str()), (StatusCode::OK, ""));

    p.app
        .create_user("bendahara", PASSWORD, &["bendahara"])
        .await;
    login(&p.app, "bendahara").await;
    for path in ["/hafalan/surah-akhir?start_surah=1", "/hafalan/surah/"] {
        assert_eq!(
            p.app.get(path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
}

#[tokio::test]
async fn no_autofocus_beside_an_error() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let page = p.app.get(&setor_path(p.ahmad)).await;
    assert!(page.body.contains("autofocus"), "{}", page.body);
    let mut fields = filled(&p.app, p.ahmad).await;
    set(&mut fields, "end_ayah", "8");
    let res = post(&p.app, &setor_path(p.ahmad), &fields).await;
    assert_shows(&res, "Surah Al-Fatihah hanya 7 ayat");
    assert!(!res.body.contains("autofocus"), "{}", res.body);
}

#[tokio::test]
async fn juz30_continues_after_several_surah() {
    let p = pondok().await;
    settings::set_order(&p.app.state.pool, p.admin, Order::Juz30)
        .await
        .unwrap();
    record(&p, p.u1, p.ahmad, "Ziyadah", (113, 1), (114, 6), "Mumtaz").await;
    assert_eq!(suggestion(&p).await.start, Some(ayah(112, 1)));
}

#[tokio::test]
async fn types_not_chosen_yet() {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    let u1 = app.create_user("u1", PASSWORD, &["ustadz"]).await;
    let ahmad = app.create_santri("101", "Ahmad", "L", None).await;
    halaqah(&app, "Halaqah A", u1, &[ahmad]).await;
    login(&app, "u1").await;
    assert_shows(&app.get("/hafalan").await, NO_TYPES);
    assert_shows(&app.get(&setor_path(ahmad)).await, NO_TYPES);
    login(&app, "admin").await;
    let home = app.get("/hafalan").await;
    assert_shows(&home, r#"href="/hafalan/pengaturan""#);
    assert!(!home.body.contains(NO_TYPES), "{}", home.body);
}

#[tokio::test]
async fn moved_santri_history() {
    let p = pondok().await;
    let pool = &p.app.state.pool;
    let id = record(&p, p.u1, p.ahmad, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    move_to(&p.app, p.ahmad, p.halaqah_b).await;

    let detail = format!("/hafalan/setoran/{id}");
    login(&p.app, "u2").await;
    assert_eq!(p.app.get(&setor_path(p.ahmad)).await.status, StatusCode::OK);
    let (found, total) = setoran::for_santri(pool, p.ahmad, 1).await.unwrap();
    assert_eq!(total, 1);
    assert_eq!(found[0].id, id);
    assert_eq!(found[0].ustadz_name, "Nama u1");
    assert_eq!(found[0].range.label(), "An-Naba' 1–10");
    assert_shows(&p.app.get(&detail).await, "Nama u1");

    login(&p.app, "u1").await;
    for path in [setor_path(p.ahmad), detail.clone()] {
        assert_eq!(
            p.app.get(&path).await.status,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    // The recorder has lost the santri, and with it the right to cancel.
    let res = p
        .app
        .post_form(&format!("{detail}/batal"), &[("reason", "x")])
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn history_is_paged_newest_first() {
    let p = pondok().await;
    let mut ids = Vec::new();
    for _ in 0..21 {
        ids.push(record(&p, p.u1, p.ahmad, "Ziyadah", (1, 1), (1, 2), "Mumtaz").await);
    }
    let pool = &p.app.state.pool;
    let (first, total) = setoran::for_santri(pool, p.ahmad, 1).await.unwrap();
    assert_eq!((first.len(), total), (20, 21));
    assert_eq!(first[0].id, ids[20]);
    let (second, _) = setoran::for_santri(pool, p.ahmad, 2).await.unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id, ids[0]);
}

#[tokio::test]
async fn cancel_rules() {
    let p = pondok().await;
    let id = record(&p, p.u1, p.ahmad, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    let detail = format!("/hafalan/setoran/{id}");
    let cancel = format!("{detail}/batal");
    let button = "Batalkan setoran";

    // Another ustadz of the santri may look but not cancel.
    halaqah(&p.app, "Halaqah C", p.u2, &[]).await;
    login(&p.app, "u2").await;
    let res = p.app.post_form(&cancel, &[("reason", "x")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    move_to(&p.app, p.ahmad, p.halaqah_b).await;
    let page = p.app.get(&detail).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains(button), "{}", page.body);
    let res = p.app.post_form(&cancel, &[("reason", "x")]).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    login(&p.app, "admin").await;
    assert_shows(&p.app.get(&detail).await, button);
    let res = p.app.post_form(&cancel, &[("reason", "  ")]).await;
    assert_shows(&res, NO_REASON);
    let res = p
        .app
        .post_form(&cancel, &[("reason", &"a".repeat(201))])
        .await;
    assert_shows(&res, "Alasan pembatalan maksimal 200 karakter");
    let res = p.app.post_form(&cancel, &[("reason", "salah surah")]).await;
    assert_eq!(location(&res), detail);
    let page = p.app.get(&detail).await;
    assert_shows(&page, "salah surah");
    assert!(!page.body.contains(button), "{}", page.body);
    let res = p.app.post_form(&cancel, &[("reason", "lagi")]).await;
    assert_shows(&res, CANCELLED);

    let audit: Vec<(Option<i64>, String)> = sqlx::query_as(
        "SELECT user_id, action FROM audit_log WHERE entity = 'setoran' AND entity_id = ? \
         ORDER BY id",
    )
    .bind(id)
    .fetch_all(&p.app.state.pool)
    .await
    .unwrap();
    assert_eq!(
        audit,
        [
            (Some(p.u1), "create".to_owned()),
            (Some(p.admin), "cancel".to_owned()),
        ]
    );
    assert_eq!(
        p.app.get("/hafalan/setoran/999").await.status,
        StatusCode::NOT_FOUND
    );
    let res = p
        .app
        .post_form("/hafalan/setoran/999/batal", &[("reason", "x")])
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn double_submit_same_token() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let fields = filled(&p.app, p.ahmad).await;
    let first = location(&post(&p.app, &setor_path(p.ahmad), &fields).await);
    let id: i64 = first
        .strip_prefix("/hafalan?disimpan=")
        .unwrap()
        .parse()
        .unwrap();
    let second = location(&post(&p.app, &setor_path(p.ahmad), &fields).await);
    assert_eq!(second, format!("/hafalan/setoran/{id}?ulang=1"));
    assert_eq!(rows(&p.app).await, 1);
    assert_shows(&p.app.get(&second).await, REPEATED);
}

#[tokio::test]
async fn three_request_flow() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let home = p.app.get("/hafalan").await;
    let link = setor_path(p.ahmad);
    assert_shows(&home, &format!(r#"href="{link}""#));
    let fields = filled(&p.app, p.ahmad).await;
    let saved = location(&post(&p.app, &link, &fields).await);
    let home = p.app.get(&saved).await;
    assert_shows(&home, "Setoran Ahmad tersimpan: Al-Fatihah 1–5");
    assert_shows(&home, ">Lihat</a>");

    // Not shown to someone who may not see that santri.
    login(&p.app, "u2").await;
    let home = p.app.get(&saved).await;
    assert!(!home.body.contains("Ahmad"), "{}", home.body);
}

#[tokio::test]
async fn form_not_cached() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let page = p.app.get(&setor_path(p.ahmad)).await;
    assert_eq!(page.headers[header::CACHE_CONTROL], "no-store");
    assert_shows(&page, "Surah Al-Fatihah: 7 ayat");
}

#[tokio::test]
async fn surah_hint() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let res = p.app.get("/hafalan/surah/36").await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, "Surah Yasin: 83 ayat");
    for path in ["/hafalan/surah/0", "/hafalan/surah/115", "/hafalan/surah/x"] {
        assert_eq!(
            p.app.get(path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
}

#[tokio::test]
async fn corrupt_row_is_skipped() {
    let p = pondok().await;
    record(&p, p.u1, p.ahmad, "Ziyadah", (78, 1), (78, 10), "Mumtaz").await;
    let bad = record(&p, p.u1, p.ahmad, "Ziyadah", (78, 11), (78, 20), "Mumtaz").await;
    let pool = &p.app.state.pool;
    // Al-Fatihah has 7 ayat; the table cannot know that.
    sqlx::query("UPDATE setoran SET start_surah = 1, end_surah = 1, end_ayah = 200 WHERE id = ?")
        .bind(bad)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(suggestion(&p).await.start, Some(ayah(78, 11)));
    assert!(setoran::find(pool, bad).await.unwrap().is_none());
    assert_eq!(
        setoran::for_santri(pool, p.ahmad, 1).await.unwrap().0.len(),
        1
    );
}

#[tokio::test]
async fn reversed_surah_names_the_mushaf_order() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let mut fields = filled(&p.app, p.ahmad).await;
    set(&mut fields, "start_surah", "114");
    set(&mut fields, "start_ayah", "1");
    set(&mut fields, "end_surah", "112");
    set(&mut fields, "end_ayah", "4");
    assert_shows(
        &post(&p.app, &setor_path(p.ahmad), &fields).await,
        "Tulis menurut urutan mushaf: Surah awal Al-Ikhlas, Surah akhir An-Nas",
    );
    assert_eq!(rows(&p.app).await, 0);
}

/// Without a usable last type, the form starts on a type that adds to the
/// hafalan, wherever it stands in the list.
#[tokio::test]
async fn fallback_type_adds_to_the_hafalan() {
    let p = pondok().await;
    let pool = &p.app.state.pool;
    record(&p, p.u1, p.ahmad, "Ziyadah", (1, 1), (1, 5), "Mumtaz").await;
    let new = settings::save_type(pool, p.admin, None, "Ziyadah Baru", true, true)
        .await
        .unwrap();
    let old = type_id(&p.app, "Ziyadah").await;
    settings::save_type(pool, p.admin, Some(old), "Ziyadah", true, false)
        .await
        .unwrap();
    // No previous setoran.
    let budi = setoran::suggestion(pool, p.budi).await.unwrap();
    assert_eq!(budi.type_id, Some(new));
    // The last type used is inactive.
    assert_eq!(suggestion(&p).await.type_id, Some(new));
    // None adds: the first active one.
    settings::save_type(pool, p.admin, Some(new), "Ziyadah Baru", false, true)
        .await
        .unwrap();
    let budi = setoran::suggestion(pool, p.budi).await.unwrap();
    assert_eq!(budi.type_id, Some(type_id(&p.app, "Murajaah").await));
}

#[tokio::test]
async fn list_names_link_to_the_recap() {
    let p = pondok().await;
    login(&p.app, "u1").await;
    let link = format!(r#"<a href="/hafalan/santri/{}">Ahmad</a>"#, p.ahmad);
    assert_shows(&p.app.get("/hafalan").await, &link);
}
