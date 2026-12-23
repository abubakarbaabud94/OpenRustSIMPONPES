mod common;

use std::collections::BTreeMap;

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::wali::{self, Guardian, phone, phone::PhoneError};

const PASSWORD: &str = "rahasia123";
const WA: &str = "6281234567890";

async fn app_with_admin() -> (TestApp, i64) {
    let app = TestApp::new().await;
    let id = app.create_user("admin", PASSWORD, &["admin"]).await;
    app.login("admin", PASSWORD).await;
    (app, id)
}

async fn login_as(app: &TestApp, username: &str, roles: &[&str]) -> i64 {
    let id = app.create_user(username, PASSWORD, roles).await;
    app.swap_cookies(BTreeMap::new());
    app.login(username, PASSWORD).await;
    id
}

async fn scalar(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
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

async fn post_new(
    app: &TestApp,
    santri: i64,
    name: &str,
    wa: &str,
    relation: &str,
) -> TestResponse {
    let form = [
        ("full_name", name),
        ("wa_number", wa),
        ("relation", relation),
    ];
    app.post_form(&format!("/santri/{santri}/wali/baru"), &form)
        .await
}

fn location(res: &TestResponse) -> String {
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    res.headers[header::LOCATION].to_str().unwrap().to_owned()
}

async fn guardian_id(app: &TestApp, name: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM guardians WHERE full_name = ?")
        .bind(name)
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

/// The guardians of a santri who are its primary contact.
async fn primaries(app: &TestApp, santri: i64) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT guardian_id FROM santri_guardians WHERE santri_id = ? AND is_primary = 1",
    )
    .bind(santri)
    .fetch_all(&app.state.pool)
    .await
    .unwrap()
}

async fn logged(app: &TestApp, action: &str) -> i64 {
    let sql = format!(
        "SELECT COUNT(*) FROM audit_log WHERE entity = 'guardian' AND action = '{action}' \
         AND user_id IS NOT NULL"
    );
    scalar(app, &sql).await
}

#[test]
fn normalize_variants() {
    for input in [
        "0812-3456-7890",
        "+62 812 3456 7890",
        "62812.3456.7890",
        "(0812) 34567890",
        "81234567890",
        "(+62) 812-3456-7890",
    ] {
        assert_eq!(phone::normalize(input), Ok(WA.to_owned()), "{input}");
    }
}

#[test]
fn normalize_rejects() {
    for (input, error) in [
        ("12345", PhoneError::TooShort),
        ("", PhoneError::TooShort),
        ("081234", PhoneError::TooShort),
        ("0812abc", PhoneError::InvalidChars),
        ("62+812345678", PhoneError::InvalidChars),
        ("++6281234567890", PhoneError::InvalidChars),
        ("+1 555 0100 222", PhoneError::NotIndonesian),
        ("62812345678901234", PhoneError::TooLong),
    ] {
        assert_eq!(phone::normalize(input), Err(error), "{input}");
    }
    // The limits: 10 to 15 digits, counted after adding the country code.
    assert!(phone::normalize("6281234567").is_ok());
    assert!(phone::normalize("628123456789012").is_ok());
    assert_eq!(phone::normalize("628123456"), Err(PhoneError::TooShort));
    assert_eq!(
        phone::normalize("6281234567890123"),
        Err(PhoneError::TooLong)
    );
}

#[tokio::test]
async fn invalid_number_shown_on_form() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    for wa in ["12345", "0812abc", "+1 555 0100 222", "62812345678901234"] {
        let res = post_new(&app, santri, "Pak Budi", wa, "Ayah").await;
        assert_eq!(res.status, StatusCode::OK, "{wa}: {}", res.body);
        assert!(res.body.contains("Nomor WA tidak valid"), "{wa}");
        assert!(res.body.contains("value=\"Pak Budi\""));
    }
    let res = post_new(&app, santri, " ", "", "Ayah").await;
    assert!(res.body.contains("Nama wajib diisi"), "{}", res.body);
    let res = post_new(&app, santri, "Pak Budi", "", "Paman").await;
    assert!(res.body.contains("Hubungan wajib dipilih"), "{}", res.body);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 0);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM audit_log").await, 0);
}

#[tokio::test]
async fn first_guardian_becomes_primary() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    let res = post_new(&app, santri, " Pak Budi ", "0812-3456-7890", "Ayah").await;
    assert_eq!(location(&res), format!("/santri/{santri}"));
    post_new(&app, santri, "Bu Ani", "", "Ibu").await;
    let budi = guardian_id(&app, "Pak Budi").await;
    assert_eq!(primaries(&app, santri).await, [budi]);
    // No number is stored as NULL, so several guardians can be without one.
    post_new(&app, santri, "Pak Cik", "  ", "Wali lain").await;
    let without = "SELECT COUNT(*) FROM guardians WHERE wa_number IS NULL";
    assert_eq!(scalar(&app, without).await, 2);
    let found = wali::find_by_wa(&app.state.pool, WA)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.full_name, "Pak Budi");
    assert_eq!(found.wa_status, "belum");
    assert_eq!(logged(&app, "create").await, 3);
    assert_eq!(logged(&app, "attach").await, 3);
    // The log tells what was stored, not only what was ticked.
    let sql = "SELECT COUNT(*) FROM audit_log WHERE action = 'attach' \
               AND json_extract(detail, '$.is_primary')";
    assert_eq!(scalar(&app, sql).await, 1);

    let page = app.get(&format!("/santri/{santri}")).await.body;
    for text in ["Pak Budi", "Bu Ani", "Ayah", "Ibu", WA, "Kontak utama"] {
        assert!(page.contains(text), "{text}: {page}");
    }
}

#[tokio::test]
async fn switch_primary() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    post_new(&app, santri, "Pak Budi", "", "Ayah").await;
    post_new(&app, santri, "Bu Ani", "", "Ibu").await;
    let ani = guardian_id(&app, "Bu Ani").await;
    let path = format!("/santri/{santri}/wali/{ani}/utama");
    let res = app.post_form(&path, &[]).await;
    assert_eq!(location(&res), format!("/santri/{santri}"));
    assert_eq!(primaries(&app, santri).await, [ani]);
    app.post_form(&path, &[]).await;
    assert_eq!(logged(&app, "set_primary").await, 1);

    // A new guardian ticked as primary takes over.
    let form = [
        ("full_name", "Kakek"),
        ("relation", "Wali lain"),
        ("is_primary", "1"),
    ];
    app.post_form(&format!("/santri/{santri}/wali/baru"), &form)
        .await;
    let kakek = guardian_id(&app, "Kakek").await;
    assert_eq!(primaries(&app, santri).await, [kakek]);

    // Not a guardian of this santri: nothing changes.
    let other = add_santri(&app, "2", "Budi").await;
    let res = app
        .post_form(&format!("/santri/{other}/wali/{ani}/utama"), &[])
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(primaries(&app, santri).await, [kakek]);
}

#[tokio::test]
async fn sibling_shares_guardian() {
    let (app, _) = app_with_admin().await;
    let a = add_santri(&app, "1", "Anton").await;
    let b = add_santri(&app, "2", "Budi").await;
    post_new(&app, a, "Pak Hasan", "081234567890", "Ayah").await;
    let hasan = guardian_id(&app, "Pak Hasan").await;

    // Found by part of the number as typed locally, or of the name.
    // "890" is in the middle of the number, though it looks like a local start.
    for q in ["0812-3456", "%2B62%20812", "890", "hasan"] {
        let page = app.get(&format!("/santri/{b}/wali/baru?cari={q}")).await;
        assert!(page.body.contains("Pak Hasan"), "{q}: {}", page.body);
    }
    for q in ["zzz", "%25"] {
        let page = app.get(&format!("/santri/{b}/wali/baru?cari={q}")).await;
        assert!(!page.body.contains("Pak Hasan"), "{q}");
    }

    let id = hasan.to_string();
    let form = [("guardian_id", id.as_str()), ("relation", "Ayah")];
    let res = app
        .post_form(&format!("/santri/{b}/wali/baru"), &form)
        .await;
    assert_eq!(location(&res), format!("/santri/{b}"));
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 1);
    assert_eq!(
        scalar(&app, "SELECT COUNT(*) FROM santri_guardians").await,
        2
    );
    assert_eq!(primaries(&app, a).await, [hasan]);
    assert_eq!(primaries(&app, b).await, [hasan]);

    // Linking again only says so.
    let res = app
        .post_form(&format!("/santri/{b}/wali/baru"), &form)
        .await;
    let page = app.get(&location(&res)).await.body;
    assert!(
        page.contains("Wali Pak Hasan sudah terhubung dengan santri ini"),
        "{page}"
    );
    assert_eq!(logged(&app, "attach").await, 2);

    let form = [("guardian_id", "999"), ("relation", "Ayah")];
    let res = app
        .post_form(&format!("/santri/{b}/wali/baru"), &form)
        .await;
    assert!(res.body.contains("Wali tidak ditemukan"), "{}", res.body);
}

#[tokio::test]
async fn duplicate_wa_offers_existing() {
    let (app, _) = app_with_admin().await;
    let a = add_santri(&app, "1", "Anton").await;
    let b = add_santri(&app, "2", "Budi").await;
    post_new(&app, a, "Pak Hasan", "081234567890", "Ayah").await;
    let res = post_new(&app, b, "Hasan lain", "+62 812 3456 7890", "Ayah").await;
    let page = app.get(&location(&res)).await.body;
    let notice = "Nomor ini sudah terdaftar atas nama Pak Hasan, wali dihubungkan";
    assert!(page.contains(notice), "{page}");
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 1);
    let hasan = guardian_id(&app, "Pak Hasan").await;
    assert_eq!(primaries(&app, b).await, [hasan]);

    let res = post_new(&app, b, "Hasan", "081234567890", "Ayah").await;
    let page = app.get(&location(&res)).await.body;
    assert!(
        page.contains(
            "Nomor ini sudah terdaftar atas nama Pak Hasan, wali sudah terhubung dengan santri ini"
        ),
        "{page}"
    );
    assert_eq!(
        scalar(&app, "SELECT COUNT(*) FROM santri_guardians").await,
        2
    );
}

#[tokio::test]
async fn detaching_primary_promotes_next() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    // "Ibu" exists before "Ayah" but is linked to Anton after him.
    let other = add_santri(&app, "2", "Budi").await;
    post_new(&app, other, "Bu Ani", "", "Ibu").await;
    post_new(&app, santri, "Pak Budi", "", "Ayah").await;
    post_new(&app, santri, "Kakek", "", "Wali lain").await;
    let ani = guardian_id(&app, "Bu Ani").await.to_string();
    let form = [("guardian_id", ani.as_str()), ("relation", "Ibu")];
    app.post_form(&format!("/santri/{santri}/wali/baru"), &form)
        .await;
    let budi = guardian_id(&app, "Pak Budi").await;
    let kakek = guardian_id(&app, "Kakek").await;
    let ani: i64 = ani.parse().unwrap();

    let detach = |gid: i64| format!("/santri/{santri}/wali/{gid}/lepas");
    let res = app.post_form(&detach(budi), &[]).await;
    assert_eq!(location(&res), format!("/santri/{santri}"));
    assert_eq!(primaries(&app, santri).await, [kakek]);
    // Detaching someone else leaves the primary contact alone.
    app.post_form(&detach(ani), &[]).await;
    assert_eq!(primaries(&app, santri).await, [kakek]);
    app.post_form(&detach(kakek), &[]).await;
    assert!(primaries(&app, santri).await.is_empty());
    assert_eq!(
        app.post_form(&detach(kakek), &[]).await.status,
        StatusCode::NOT_FOUND
    );
    // The guardians themselves are kept.
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 3);
    assert_eq!(logged(&app, "detach").await, 3);
    assert_eq!(logged(&app, "set_primary").await, 1);
}

#[tokio::test]
async fn edit_guardian() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    post_new(&app, santri, "Pak Budi", "081234567890", "Ayah").await;
    post_new(&app, santri, "Bu Ani", "", "Ibu").await;
    let ani = guardian_id(&app, "Bu Ani").await;
    let path = format!("/wali/{ani}/ubah?santri={santri}");
    assert!(app.get(&path).await.body.contains("value=\"Bu Ani\""));

    for (wa, message) in [
        ("0812 3456 7890", "Nomor WA sudah dipakai wali lain"),
        ("12", "Nomor WA tidak valid"),
    ] {
        let res = app
            .post_form(&path, &[("full_name", "Bu Ani"), ("wa_number", wa)])
            .await;
        assert_eq!(res.status, StatusCode::OK);
        assert!(res.body.contains(message), "{}", res.body);
    }
    let form = [("full_name", "Ibu Ani"), ("wa_number", "0857 1111 2222")];
    let res = app.post_form(&path, &form).await;
    assert_eq!(location(&res), format!("/santri/{santri}"));
    let saved: Guardian = wali::find_by_wa(&app.state.pool, "6285711112222")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((saved.id, saved.full_name.as_str()), (ani, "Ibu Ani"));
    // Saving the own number again is fine.
    let res = app.post_form(&path, &form).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(logged(&app, "update").await, 2);

    assert_eq!(
        app.get("/wali/999/ubah").await.status,
        StatusCode::NOT_FOUND
    );
    let res = app.post_form("/wali/999/ubah", &form).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(
        app.get("/santri/999/wali/baru").await.status,
        StatusCode::NOT_FOUND
    );
    let res = post_new(&app, 999, "X", "", "Ayah").await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn attach_joins_the_callers_transaction() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    let pool = &app.state.pool;

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let id = wali::create_in(&mut tx, "Pak Budi", Some(WA))
        .await
        .unwrap();
    assert!(
        wali::attach_in(&mut tx, santri, id, "Ayah", false)
            .await
            .unwrap()
    );
    let found = wali::find_by_wa_in(&mut tx, WA).await.unwrap();
    assert_eq!(found.map(|g| g.id), Some(id));
    tx.rollback().await.unwrap();
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 0);

    let a = wali::create(pool, "A", None).await.unwrap();
    let b = wali::create(pool, "B", None).await.unwrap();
    assert!(wali::attach(pool, santri, a, "Ayah", false).await.unwrap());
    assert!(wali::attach(pool, santri, b, "Ibu", true).await.unwrap());
    assert!(!wali::attach(pool, santri, b, "Ibu", true).await.unwrap());
    assert_eq!(primaries(&app, santri).await, [b]);
    assert!(wali::attach(pool, santri, a, "Paman", false).await.is_err());
}

#[tokio::test]
async fn only_admin_manages_guardians() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    post_new(&app, santri, "Pak Budi", "081234567890", "Ayah").await;
    let gid = guardian_id(&app, "Pak Budi").await;
    let guru = app.create_user("guru", PASSWORD, &["ustadz"]).await;
    sqlx::query("INSERT INTO halaqahs(name, ustadz_user_id) VALUES ('A', ?)")
        .bind(guru)
        .execute(&app.state.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE santri SET halaqah_id = (SELECT id FROM halaqahs)")
        .execute(&app.state.pool)
        .await
        .unwrap();

    for (user, role) in [("guru", None), ("kas", Some("bendahara"))] {
        match role {
            Some(role) => {
                login_as(&app, user, &[role]).await;
            }
            None => {
                app.swap_cookies(BTreeMap::new());
                app.login(user, PASSWORD).await;
            }
        }
        let page = app.get(&format!("/santri/{santri}")).await;
        assert_eq!(page.status, StatusCode::OK);
        for text in ["Pak Budi", "Ayah", WA, "Kontak utama"] {
            assert!(page.body.contains(text), "{user} {text}");
        }
        for text in ["/wali/", "/lepas", "/utama", "Tambah wali"] {
            assert!(!page.body.contains(text), "{user} {text}");
        }
        for path in [
            format!("/santri/{santri}/wali/baru"),
            format!("/wali/{gid}/ubah"),
        ] {
            assert_eq!(app.get(&path).await.status, StatusCode::FORBIDDEN, "{path}");
        }
        for path in [
            format!("/santri/{santri}/wali/baru"),
            format!("/wali/{gid}/ubah"),
            format!("/santri/{santri}/wali/{gid}/utama"),
            format!("/santri/{santri}/wali/{gid}/lepas"),
        ] {
            let form = [("full_name", "X"), ("relation", "Ayah")];
            let res = app.post_form(&path, &form).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
        }
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 1);
    assert_eq!(primaries(&app, santri).await, [gid]);
}

#[test]
fn normalize_drops_the_trunk_zero_after_the_country_code() {
    for input in [
        "+62 0812-3456-7890",
        "+62 (0)812 3456 7890",
        "620812 3456 7890",
        "0062 812 3456 7890",
        "0062 0812 3456 7890",
    ] {
        assert_eq!(phone::normalize(input), Ok(WA.to_owned()), "{input}");
    }
}

#[test]
fn normalize_rejects_foreign_numbers_starting_with_8() {
    for input in [
        "+852 9123 4567",
        "+886 912 345 678",
        "+81 90 1234 5678",
        "00852 9123 4567",
    ] {
        assert_eq!(
            phone::normalize(input),
            Err(PhoneError::NotIndonesian),
            "{input}"
        );
    }
}

#[test]
fn normalize_ignores_what_pasting_adds() {
    for input in [
        "\u{202A}+62 812\u{2013}3456\u{2013}7890\u{202C}",
        "\u{FEFF}\u{200E}0812\u{00A0}3456\u{2212}7890\u{200F}",
        "\u{2066}0812\u{2010}3456\u{2015}7890\u{2069}",
    ] {
        assert_eq!(phone::normalize(input), Ok(WA.to_owned()), "{input:?}");
    }
}

#[tokio::test]
async fn changing_the_number_resets_the_opt_in() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    post_new(&app, santri, "Pak Budi", "081234567890", "Ayah").await;
    let id = guardian_id(&app, "Pak Budi").await;
    let path = format!("/wali/{id}/ubah");
    sqlx::query(
        "UPDATE guardians SET wa_status = 'terdaftar', opt_in_method = 'pesan', \
         opt_in_at = '2026-01-01T00:00:00Z'",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    let opt_in = async || {
        let g = wali::find_by_wa(&app.state.pool, WA).await.unwrap();
        g.map(|g| (g.wa_status, g.opt_in_method, g.opt_in_at))
    };

    // The same number written differently is not a change.
    let form = [("full_name", "Budi"), ("wa_number", "+62 812-3456-7890")];
    location(&app.post_form(&path, &form).await);
    assert_eq!(
        opt_in().await,
        Some((
            "terdaftar".into(),
            Some("pesan".into()),
            Some("2026-01-01T00:00:00Z".into())
        ))
    );

    for wa in ["085711112222", ""] {
        sqlx::query(
            "UPDATE guardians SET wa_status = 'terdaftar', opt_in_method = 'pesan', \
             opt_in_at = '2026-01-01T00:00:00Z'",
        )
        .execute(&app.state.pool)
        .await
        .unwrap();
        location(
            &app.post_form(&path, &[("full_name", "Budi"), ("wa_number", wa)])
                .await,
        );
        let reset = "SELECT COUNT(*) FROM guardians WHERE wa_status = 'belum' \
                     AND opt_in_method IS NULL AND opt_in_at IS NULL";
        assert_eq!(scalar(&app, reset).await, 1, "{wa:?}");
    }
}

#[tokio::test]
async fn detaching_a_shared_guardian_leaves_the_sibling_alone() {
    let (app, _) = app_with_admin().await;
    let a = add_santri(&app, "1", "Anton").await;
    let b = add_santri(&app, "2", "Budi").await;
    post_new(&app, a, "Pak Hasan", "081234567890", "Ayah").await;
    post_new(&app, b, "Pak Hasan", "081234567890", "Ayah").await;
    let hasan = guardian_id(&app, "Pak Hasan").await;
    let res = app
        .post_form(&format!("/santri/{a}/wali/{hasan}/lepas"), &[])
        .await;
    location(&res);
    assert!(primaries(&app, a).await.is_empty());
    assert_eq!(primaries(&app, b).await, [hasan]);
    assert_eq!(
        scalar(&app, "SELECT COUNT(*) FROM santri_guardians").await,
        1
    );
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 1);
}

#[tokio::test]
async fn linking_again_as_primary_switches_the_primary_contact() {
    let (app, _) = app_with_admin().await;
    let santri = add_santri(&app, "1", "Anton").await;
    post_new(&app, santri, "Pak Budi", "", "Ayah").await;
    post_new(&app, santri, "Bu Ani", "081234567890", "Ibu").await;
    let ani = guardian_id(&app, "Bu Ani").await;
    let path = format!("/santri/{santri}/wali/baru");
    let id = ani.to_string();
    let form = [
        ("guardian_id", id.as_str()),
        ("relation", "Ayah"),
        ("is_primary", "1"),
    ];
    for _ in 0..2 {
        let res = app.post_form(&path, &form).await;
        let page = app.get(&location(&res)).await.body;
        assert!(page.contains("Wali Bu Ani sudah terhubung dengan santri ini"));
        assert_eq!(primaries(&app, santri).await, [ani]);
    }
    assert_eq!(logged(&app, "set_primary").await, 1);
    assert_eq!(logged(&app, "attach").await, 2);
    // The stored relation stays.
    let sql = "SELECT COUNT(*) FROM santri_guardians WHERE relation = 'Ibu'";
    assert_eq!(scalar(&app, sql).await, 1);
}
