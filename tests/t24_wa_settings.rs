mod common;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::wa::settings::{self, Mode, RekapFrequency};
use openrustsimponpes::wa::template::{self, Kind};

const PASSWORD: &str = "rahasia123";
const SETTINGS: &str = "/wa/pengaturan";
const NAV_LINK: &str = r#"<a href="/wa/pengaturan">WhatsApp</a>"#;
const NEEDS_CREDENTIALS: &str = "Isi token, Phone Number ID, dan App Secret untuk mode API";
const BAD_LIMIT: &str = "Batas harus 1 sampai 100.000";
const TOKEN: &str = "EAAB0123456789wxyz";
const SECRET: &str = "s3cr3tabcd";

fn assert_redirects(res: &TestResponse, to: &str) {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], to);
}

fn assert_refused(res: &TestResponse, message: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(message), "{message}: {}", res.body);
}

async fn logged_in(role: &str) -> TestApp {
    let app = TestApp::new().await;
    app.create_user(role, PASSWORD, &[role]).await;
    assert_redirects(&app.login(role, PASSWORD).await, "/");
    app
}

/// A complete, valid form; `changes` replaces or adds fields.
fn form<'a>(changes: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut fields = vec![
        ("mode", "manual"),
        ("token", ""),
        ("phone_number_id", ""),
        ("waba_id", ""),
        ("app_secret", ""),
        ("verify_token", ""),
        ("graph_version", "v26.0"),
        ("template_lang", "id"),
        ("daily_limit", "250"),
        ("rekap", "mati"),
    ];
    for &(name, value) in changes {
        match fields.iter_mut().find(|(n, _)| *n == name) {
            Some(field) => field.1 = value,
            None => fields.push((name, value)),
        }
    }
    fields
}

async fn stored(app: &TestApp, key: &str) -> String {
    sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(key)
        .fetch_optional(&app.state.pool)
        .await
        .unwrap()
        .unwrap_or_default()
}

async fn audit_details(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT detail FROM audit_log WHERE action = 'update' AND entity = 'setting' ORDER BY id",
    )
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn defaults() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    assert_eq!(settings::mode(pool).await.unwrap(), Mode::Manual);
    assert_eq!(settings::daily_limit(pool).await.unwrap(), 250);
    assert_eq!(
        settings::rekap_frequency(pool).await.unwrap(),
        RekapFrequency::Mati
    );
    assert!(settings::api_config(pool).await.unwrap().is_none());
    for (kind, text) in [
        (
            Kind::Tagihan,
            "Assalamu'alaikum {wali}. Tagihan pondok untuk {santri}: {daftar}. Transfer ke {rekening} dengan nominal persis (termasuk kode unik).",
        ),
        (
            Kind::Konfirmasi,
            "Assalamu'alaikum {wali}. Pembayaran {tagihan} untuk {santri} sebesar {nominal} sudah kami terima pada {tanggal}. No. kuitansi {kuitansi}. Jazakumullah khairan.",
        ),
        (
            Kind::Ditolak,
            "Assalamu'alaikum {wali}. Mohon maaf, bukti transfer yang dikirim pada {tanggal} belum bisa kami terima: {alasan}. Silakan kirim ulang atau hubungi bendahara.",
        ),
        (
            Kind::Hafalan,
            "Assalamu'alaikum {wali}. Rekap hafalan {santri} {periode}: {setoran} setoran, {ayat} ayat disetor. Total hafalan {total}. Jazakumullah khairan.",
        ),
    ] {
        assert_eq!(template::text(pool, kind).await.unwrap(), text);
        let mut conn = pool.acquire().await.unwrap();
        assert_eq!(template::text_in(&mut conn, kind).await.unwrap(), text);
        assert_eq!(template::meta_name(pool, kind).await.unwrap(), None);
        // The listed parameters are the placeholders in the order written.
        let found: Vec<&str> = text
            .split('{')
            .skip(1)
            .map(|part| part.split('}').next().unwrap())
            .collect();
        assert_eq!(kind.placeholders(), found);
    }
}

#[tokio::test]
async fn secrets_masked() {
    let app = logged_in("admin").await;
    let res = app
        .post_form(SETTINGS, &form(&[("token", TOKEN), ("app_secret", SECRET)]))
        .await;
    assert_redirects(&res, SETTINGS);
    let page = app.get(SETTINGS).await;
    assert_eq!(page.status, StatusCode::OK);
    for hidden in [TOKEN, SECRET] {
        assert!(!page.body.contains(hidden), "{}", page.body);
    }
    assert!(page.body.contains("••••wxyz"), "{}", page.body);
    assert!(page.body.contains("••••abcd"), "{}", page.body);

    assert_redirects(&app.post_form(SETTINGS, &form(&[])).await, SETTINGS);
    assert_eq!(stored(&app, "wa_token").await, TOKEN);
    assert_eq!(stored(&app, "wa_app_secret").await, SECRET);

    let details = audit_details(&app).await;
    assert_eq!(details.len(), 2);
    assert!(details[0].contains(r#""wa_token":"diubah""#), "{details:?}");
    assert!(!details[1].contains("wa_token"), "{details:?}");
    for detail in &details {
        assert!(
            !detail.contains(TOKEN) && !detail.contains(SECRET),
            "{detail}"
        );
    }
}

#[tokio::test]
async fn refused_form_echoes_no_secret() {
    let app = logged_in("admin").await;
    let res = app
        .post_form(
            SETTINGS,
            &form(&[
                ("token", TOKEN),
                ("app_secret", SECRET),
                ("daily_limit", "0"),
                ("waba_id", "998877"),
            ]),
        )
        .await;
    assert_refused(&res, BAD_LIMIT);
    assert!(!res.body.contains(TOKEN), "{}", res.body);
    assert!(!res.body.contains(SECRET), "{}", res.body);
    // The rest of what was typed is kept, and nothing is stored.
    assert!(res.body.contains(r#"value="998877""#), "{}", res.body);
    assert_eq!(stored(&app, "wa_token").await, "");
    assert_eq!(stored(&app, "wa_waba_id").await, "");
    assert!(audit_details(&app).await.is_empty());
}

#[tokio::test]
async fn api_requires_credentials() {
    let app = logged_in("admin").await;
    let full = [
        ("mode", "api"),
        ("token", TOKEN),
        ("phone_number_id", "12345"),
        ("app_secret", SECRET),
    ];
    for missing in ["token", "phone_number_id", "app_secret"] {
        let mut fields = form(&full);
        fields.iter_mut().find(|f| f.0 == missing).unwrap().1 = "  ";
        assert_refused(&app.post_form(SETTINGS, &fields).await, NEEDS_CREDENTIALS);
        let mode = settings::mode(&app.state.pool).await.unwrap();
        assert_eq!(mode, Mode::Manual, "{missing}");
    }
    // A secret stored earlier counts.
    assert_redirects(
        &app.post_form(SETTINGS, &form(&[("token", TOKEN), ("app_secret", SECRET)]))
            .await,
        SETTINGS,
    );
    let res = app
        .post_form(
            SETTINGS,
            &form(&[("mode", "api"), ("phone_number_id", "12345")]),
        )
        .await;
    assert_redirects(&res, SETTINGS);
    let config = settings::api_config(&app.state.pool)
        .await
        .unwrap()
        .expect("complete");
    assert_eq!(config.token, TOKEN);
    assert_eq!(config.app_secret, SECRET);
    assert_eq!(config.phone_number_id, "12345");
    assert_eq!(config.graph_version, "v26.0");
    assert_eq!(config.template_lang, "id");
    let debug = format!("{config:?}");
    assert!(!debug.contains(TOKEN) && !debug.contains(SECRET), "{debug}");
}

#[tokio::test]
async fn verify_token_generated() {
    let app = logged_in("admin").await;
    let fields = form(&[
        ("mode", "api"),
        ("token", TOKEN),
        ("phone_number_id", "12345"),
        ("app_secret", SECRET),
    ]);
    assert_redirects(&app.post_form(SETTINGS, &fields).await, SETTINGS);
    let token = stored(&app, "wa_verify_token").await;
    assert_eq!(token.len(), 32, "{token}");
    assert!(token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    assert!(app.get(SETTINGS).await.body.contains(&token));
    assert_eq!(settings::mode(&app.state.pool).await.unwrap(), Mode::Api);
}

#[tokio::test]
async fn limit_bounds() {
    let app = logged_in("admin").await;
    for bad in ["0", "abc", "100001", "-1", ""] {
        let res = app
            .post_form(SETTINGS, &form(&[("daily_limit", bad)]))
            .await;
        assert_refused(&res, BAD_LIMIT);
    }
    for good in ["1", "100000"] {
        let res = app
            .post_form(SETTINGS, &form(&[("daily_limit", good)]))
            .await;
        assert_redirects(&res, SETTINGS);
        let limit = settings::daily_limit(&app.state.pool).await.unwrap();
        assert_eq!(limit.to_string(), good);
    }
}

#[tokio::test]
async fn choices_and_texts_are_stored() {
    let app = logged_in("admin").await;
    let pool = &app.state.pool;
    for (field, bad, message) in [
        ("mode", "sms", "Pilih mode dari daftar"),
        ("rekap", "harian", "Pilih frekuensi rekap dari daftar"),
    ] {
        let res = app.post_form(SETTINGS, &form(&[(field, bad)])).await;
        assert_refused(&res, message);
    }
    let default = template::text(pool, Kind::Ditolak).await.unwrap();
    let res = app
        .post_form(
            SETTINGS,
            &form(&[
                ("rekap", "bulanan"),
                ("text_tagihan", "  Halo {wali}\r\n{daftar}  "),
                ("meta_tagihan", " tagihan_pondok "),
                // An emptied text goes back to the built-in one.
                ("text_ditolak", "   "),
            ]),
        )
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(
        settings::rekap_frequency(pool).await.unwrap(),
        RekapFrequency::Bulanan
    );
    assert_eq!(
        template::text(pool, Kind::Tagihan).await.unwrap(),
        "Halo {wali}\n{daftar}"
    );
    assert_eq!(
        template::meta_name(pool, Kind::Tagihan).await.unwrap(),
        Some("tagihan_pondok".to_owned())
    );
    assert_eq!(template::text(pool, Kind::Ditolak).await.unwrap(), default);
    let page = app.get(SETTINGS).await;
    assert!(page.body.contains("tagihan_pondok"), "{}", page.body);
}

#[tokio::test]
async fn page_shows_webhook_address() {
    let app = logged_in("admin").await;
    let page = app.get(SETTINGS).await;
    assert!(page.body.contains("/wa/webhook"), "{}", page.body);
    let note = "Butuh alamat tetap dari named tunnel. Lihat panduan.";
    assert!(page.body.contains(note), "{}", page.body);
}

#[test]
fn render_and_param() {
    let values = [("wali", "Ani".to_owned())];
    assert_eq!(
        template::render("Halo {wali}, {x}", &values),
        "Halo Ani, {x}"
    );
    // A value is not filled in again, and stray braces stay.
    let values = [("a", "{b}".to_owned()), ("b", "B".to_owned())];
    assert_eq!(template::render("{a} {b} { {a", &values), "{b} B { {a");

    assert_eq!(template::param("a\nb\tc     d"), "a; b c d");
    assert_eq!(template::param("a\r\n\r\n b \n"), "a; b");
    for blank in ["", "   ", "\n\t\n"] {
        assert_eq!(template::param(blank), "-", "{blank:?}");
    }

    assert_eq!(template::mask(TOKEN), "••••wxyz");
    assert_eq!(template::mask("abc"), "••••");
    assert_eq!(template::mask(""), "••••");
    // Shorter than 8 characters: showing four would give most of it away.
    assert_eq!(template::mask("abcd"), "••••");
    assert_eq!(template::mask("abcdefg"), "••••");
    assert_eq!(template::mask("abcdefgh"), "••••efgh");
}

#[tokio::test]
async fn access() {
    for role in ["bendahara", "ustadz"] {
        let app = logged_in(role).await;
        assert_eq!(app.get(SETTINGS).await.status, StatusCode::FORBIDDEN);
        let res = app.post_form(SETTINGS, &form(&[])).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{role}");
        assert!(audit_details(&app).await.is_empty(), "{role}");
        assert!(
            !app.get("/").await.body.contains("href=\"/pengaturan\""),
            "{role}"
        );
    }
    let app = logged_in("admin").await;
    assert!(app.get("/pengaturan").await.body.contains(NAV_LINK));
}

#[tokio::test]
async fn schema_holds_the_queue() {
    let app = TestApp::new().await;
    let pool = &app.state.pool;
    let insert = "INSERT INTO wa_outbox(kind, priority, to_number, body, next_attempt_at, \
                  queued_at, dedupe_key, created_at) VALUES (?, ?, '628', 'x', 't', 't', ?, 't')";
    sqlx::query(insert)
        .bind("balasan")
        .bind(1)
        .bind("k")
        .execute(pool)
        .await
        .unwrap();
    for (kind, priority, key) in [("lain", 1, "a"), ("balasan", 5, "b"), ("balasan", 1, "k")] {
        let res = sqlx::query(insert)
            .bind(kind)
            .bind(priority)
            .bind(key)
            .execute(pool)
            .await;
        assert!(res.is_err(), "{kind} {priority} {key}");
    }
    let register = "INSERT INTO wa_registrations(from_number, nis, status, created_at) \
                    VALUES ('628', '1', ?, 't')";
    for status in ["ditolak", "ditolak", "menunggu"] {
        sqlx::query(register)
            .bind(status)
            .execute(pool)
            .await
            .unwrap();
    }
    let again = sqlx::query(register).bind("menunggu").execute(pool).await;
    assert!(again.is_err());
    sqlx::query(
        "INSERT INTO wa_inbox(wa_message_id, from_number, kind, received_at) \
         VALUES ('m1', '628', 'teks', 't')",
    )
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn formats_are_checked() {
    let app = logged_in("admin").await;
    let pool = &app.state.pool;
    let version = "Versi Graph API ditulis seperti v26.0";
    let phone = "Phone Number ID hanya berisi angka";
    let waba = "WABA ID hanya berisi angka";
    for (field, bad, message) in [
        ("graph_version", "26.0", version),
        ("graph_version", "v26", version),
        ("graph_version", "v.0", version),
        ("graph_version", "v26.", version),
        ("graph_version", "v26.0/me", version),
        ("phone_number_id", "12a45", phone),
        ("phone_number_id", "12/45", phone),
        ("waba_id", "12 45", waba),
        ("waba_id", "١٢", waba),
    ] {
        let res = app.post_form(SETTINGS, &form(&[(field, bad)])).await;
        assert_refused(&res, message);
    }
    assert!(audit_details(&app).await.is_empty());
    let res = app
        .post_form(
            SETTINGS,
            &form(&[
                ("graph_version", " v27.1 "),
                ("phone_number_id", " 123 "),
                ("waba_id", "456"),
            ]),
        )
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(stored(&app, "wa_graph_version").await, "v27.1");
    assert_eq!(stored(&app, "wa_phone_number_id").await, "123");
    // Left empty, the version is the default.
    assert_redirects(
        &app.post_form(SETTINGS, &form(&[("graph_version", "")]))
            .await,
        SETTINGS,
    );
    let shown = settings::current(pool).await.unwrap();
    assert_eq!(shown.graph_version, "v26.0");
}

#[tokio::test]
async fn secrets_are_printable_ascii() {
    let app = logged_in("admin").await;
    let token = "Token akses berisi karakter yang tidak sah. Salin ulang dari Meta.";
    let secret = "App Secret berisi karakter yang tidak sah. Salin ulang dari Meta.";
    for (field, message) in [("token", token), ("app_secret", secret)] {
        for bad in ["abcd efgh", "abcd\nefgh", "abcdefgh\u{200b}", "abcdéfgh"] {
            let res = app.post_form(SETTINGS, &form(&[(field, bad)])).await;
            assert_refused(&res, message);
            assert!(!res.body.contains("abcd"), "{}", res.body);
        }
    }
    assert_eq!(stored(&app, "wa_token").await, "");
    assert_eq!(stored(&app, "wa_app_secret").await, "");
    // Surrounding space from pasting is dropped.
    let res = app
        .post_form(SETTINGS, &form(&[("token", " abc.DEF-_=123\n")]))
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(stored(&app, "wa_token").await, "abc.DEF-_=123");
}

#[tokio::test]
async fn refusal_asks_for_the_secrets_again() {
    let app = logged_in("admin").await;
    let again = "Isi ulang token dan App Secret sebelum menyimpan lagi.";
    for field in ["token", "app_secret"] {
        let res = app
            .post_form(SETTINGS, &form(&[(field, SECRET), ("daily_limit", "0")]))
            .await;
        assert_refused(&res, BAD_LIMIT);
        assert!(res.body.contains(again), "{}", res.body);
        assert!(!res.body.contains(SECRET), "{}", res.body);
    }
    let res = app
        .post_form(SETTINGS, &form(&[("token", "  "), ("daily_limit", "0")]))
        .await;
    assert!(!res.body.contains(again), "{}", res.body);
    assert!(!app.get(SETTINGS).await.body.contains(again));
}

#[tokio::test]
async fn lengths_are_limited() {
    let app = logged_in("admin").await;
    let pool = &app.state.pool;
    let long_text = "é".repeat(1001);
    let long_name = "a".repeat(101);
    for (field, bad, message) in [
        (
            "text_tagihan",
            &long_text,
            "Teks pesan maksimal 1.000 karakter",
        ),
        (
            "text_hafalan",
            &long_text,
            "Teks pesan maksimal 1.000 karakter",
        ),
        (
            "meta_ditolak",
            &long_name,
            "Nama template maksimal 100 karakter",
        ),
        (
            "template_lang",
            &long_name,
            "Bahasa template maksimal 100 karakter",
        ),
    ] {
        let res = app.post_form(SETTINGS, &form(&[(field, bad)])).await;
        assert_refused(&res, message);
    }
    assert!(audit_details(&app).await.is_empty());
    let text = "é".repeat(1000);
    let name = "a".repeat(100);
    let res = app
        .post_form(
            SETTINGS,
            &form(&[
                ("text_tagihan", &text),
                ("meta_ditolak", &name),
                ("template_lang", &name),
            ]),
        )
        .await;
    assert_redirects(&res, SETTINGS);
    assert_eq!(template::text(pool, Kind::Tagihan).await.unwrap(), text);
    assert_eq!(
        template::meta_name(pool, Kind::Ditolak).await.unwrap(),
        Some(name)
    );
}

#[tokio::test]
async fn manual_mode_keeps_credentials_and_log_hides_verify_token() {
    let app = logged_in("admin").await;
    let api = form(&[
        ("mode", "api"),
        ("token", TOKEN),
        ("phone_number_id", "12345"),
        ("app_secret", SECRET),
    ]);
    assert_redirects(&app.post_form(SETTINGS, &api).await, SETTINGS);
    let verify = stored(&app, "wa_verify_token").await;
    let details = audit_details(&app).await;
    assert!(
        details[0].contains(r#""wa_verify_token":"diubah""#),
        "{details:?}"
    );
    assert!(!details[0].contains(&verify), "{details:?}");

    // What the page sends when only the mode is changed.
    let manual = form(&[("phone_number_id", "12345"), ("verify_token", &verify)]);
    assert_redirects(&app.post_form(SETTINGS, &manual).await, SETTINGS);
    let pool = &app.state.pool;
    assert_eq!(settings::mode(pool).await.unwrap(), Mode::Manual);
    let config = settings::api_config(pool).await.unwrap().expect("kept");
    assert_eq!(config.token, TOKEN);
    assert_eq!(config.app_secret, SECRET);
    assert_eq!(config.phone_number_id, "12345");
    assert_eq!(config.verify_token, verify);
}

#[tokio::test]
async fn message_ids_are_indexed() {
    let app = TestApp::new().await;
    let indexed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pragma_index_list('wa_outbox') AS list, \
         pragma_index_info(list.name) AS info \
         WHERE info.seqno = 0 AND info.name = 'wa_message_id')",
    )
    .fetch_one(&app.state.pool)
    .await
    .unwrap();
    assert!(indexed);
}
