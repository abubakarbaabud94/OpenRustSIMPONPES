mod common;

use std::fs;
use std::io::{Cursor, Read};
use std::time::Duration as StdDuration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use common::{TestApp, TestResponse};
use openrustsimponpes::backup::{self, Kind};
use time::{Duration, OffsetDateTime, UtcOffset};

const PASSWORD: &str = "rahasia123";
const NAV_LINK: &str = r#"<a href="/backup">Backup</a>"#;
const SECRET_WARNING: &str =
    "File backup berisi data santri dan token WhatsApp. Simpan di tempat yang aman.";
const NO_PHOTOS: &str = "Tanpa foto bukti transfer. Foto ada di folder backups/uploads.";
const OVERDUE: &str = "Backup belum berhasil sejak";
const SECOND_FAILED: &str = "Folder backup kedua tidak bisa ditulis";
const CLOCK_WRONG: &str = "Jam PC sepertinya salah. Backup harian bisa terlewat. \
                           Periksa tanggal dan jam PC.";

async fn logged_in(role: &str) -> TestApp {
    let app = TestApp::new().await;
    app.create_user(role, PASSWORD, &[role]).await;
    let res = app.login(role, PASSWORD).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "login");
    app
}

fn assert_shows(res: &TestResponse, text: &str) {
    assert_eq!(res.status, StatusCode::OK, "body: {}", res.body);
    assert!(res.body.contains(text), "{text}: {}", res.body);
}

/// The name of a daily backup made `ago` before now, by the clock of the
/// pondok, which is WIB here.
fn daily_name(ago: Duration) -> String {
    let wib = UtcOffset::from_hms(7, 0, 0).unwrap();
    let at = (OffsetDateTime::now_utc() - ago).to_offset(wib);
    format!(
        "openrustsimponpes-{:04}{:02}{:02}-{:02}{:02}{:02}-harian.zip",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    )
}

/// Puts a file in `backups/` that only has to be listed.
fn put_daily(app: &TestApp, ago: Duration) -> String {
    let name = daily_name(ago);
    fs::write(app.state.data_dir.backups.join(&name), "isi").unwrap();
    name
}

async fn installed(app: &TestApp, ago: Duration) {
    let at = openrustsimponpes::db::timestamp(OffsetDateTime::now_utc() - ago).unwrap();
    sqlx::query("UPDATE pondok_profile SET created_at = ?")
        .bind(at)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

async fn set_setting(app: &TestApp, key: &str, value: &str) {
    sqlx::query("INSERT OR REPLACE INTO app_settings(key, value) VALUES (?, ?)")
        .bind(key)
        .bind(value)
        .execute(&app.state.pool)
        .await
        .unwrap();
}

async fn audited(app: &TestApp) -> Vec<(String, String)> {
    sqlx::query_as("SELECT action, detail FROM audit_log WHERE entity = 'backup' ORDER BY id")
        .fetch_all(&app.state.pool)
        .await
        .unwrap()
}

fn get(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).unwrap()
}

fn tmp_files(app: &TestApp) -> usize {
    fs::read_dir(&app.state.data_dir.tmp).unwrap().count()
}

/// The temporary file is removed by whoever drops it last, which may be a
/// moment after the request is over.
async fn assert_tmp_empties(app: &TestApp) {
    for _ in 0..1000 {
        if tmp_files(app) == 0 {
            return;
        }
        tokio::time::sleep(StdDuration::from_millis(10)).await;
    }
    panic!("data/tmp is not emptied: {} file(s)", tmp_files(app));
}

#[tokio::test]
async fn only_admin() {
    for role in ["bendahara", "ustadz"] {
        let app = logged_in(role).await;
        let name = put_daily(&app, Duration::HOUR);
        for path in [
            "/backup",
            "/backup/lengkap",
            &format!("/backup/file/{name}"),
        ] {
            let res = app.get(path).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{role} {path}");
        }
        for path in ["/backup/sekarang", "/backup/folder"] {
            let res = app.post_form(path, &[("folder", "")]).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{role} {path}");
        }
        assert_eq!(backup::list(&app.state.data_dir).unwrap().len(), 1);
        assert_eq!(audited(&app).await, []);
        let home = app.get("/").await;
        assert!(!home.body.contains(NAV_LINK), "{role}");
        assert!(!home.body.contains(OVERDUE), "{role}");
    }
}

#[tokio::test]
async fn page_lists_the_backups() {
    let app = logged_in("admin").await;
    let res = app.get("/backup").await;
    assert_shows(&res, NAV_LINK);
    assert_shows(&res, SECRET_WARNING);
    assert_shows(&res, "Belum ada backup harian.");
    assert_shows(&res, "Unduh backup lengkap");
    assert_shows(&res, "tunggu");

    let res = app.post_form("/backup/sekarang", &[]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let location = res.headers[header::LOCATION].to_str().unwrap().to_owned();
    // More than once a day.
    let again = app.post_form("/backup/sekarang", &[]).await;
    assert_eq!(again.status, StatusCode::SEE_OTHER, "{}", again.body);

    let entries = backup::list(&app.state.data_dir).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.kind == Kind::Harian));
    let res = app.get(&location).await;
    assert_shows(&res, "Backup dibuat.");
    assert_shows(&res, "Backup harian terakhir:");
    assert_shows(&res, NO_PHOTOS);
    assert_shows(&res, "Harian");
    for entry in entries {
        assert_shows(&res, &format!(r#"href="/backup/file/{}""#, entry.name));
    }
}

#[tokio::test]
async fn download_is_a_valid_zip() {
    let app = logged_in("admin").await;
    let photo = app.state.data_dir.uploads.join("bukti/a.jpg");
    fs::create_dir_all(photo.parent().unwrap()).unwrap();
    fs::write(&photo, b"foto").unwrap();

    let res = app.respond(get("/backup/lengkap")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/zip");
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let disposition = res.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        disposition.starts_with(r#"attachment; filename="openrustsimponpes-"#),
        "{disposition}"
    );
    assert!(disposition.ends_with(r#"-lengkap.zip""#), "{disposition}");
    let length: usize = res.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(bytes.len(), length);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut content = Vec::new();
    zip.by_name("uploads/bukti/a.jpg")
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, b"foto");
    assert!(zip.by_name("data.db").is_ok());
    assert_tmp_empties(&app).await;

    let audit = audited(&app).await;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].0, "download");
    assert!(audit[0].1.contains("-lengkap.zip"), "{}", audit[0].1);
    // It is not kept with the backups.
    assert_eq!(backup::list(&app.state.data_dir).unwrap().len(), 0);
}

#[tokio::test]
async fn a_download_that_is_cut_off_leaves_nothing() {
    let app = logged_in("admin").await;
    let res = app.respond(get("/backup/lengkap")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(tmp_files(&app), 1, "streamed from a file");
    drop(res);
    assert_tmp_empties(&app).await;
}

/// The browser gives up while the backup is still being made.
#[tokio::test]
async fn a_download_abandoned_before_it_starts_leaves_nothing() {
    let app = logged_in("admin").await;
    // Big enough that making the zip takes a while.
    let big = vec![7u8; 40 * 1024 * 1024];
    fs::write(app.state.data_dir.uploads.join("besar.jpg"), big).unwrap();
    {
        let request = app.respond(get("/backup/lengkap"));
        let started = async {
            while tmp_files(&app) == 0 {
                tokio::time::sleep(StdDuration::from_millis(1)).await;
            }
        };
        tokio::select! {
            biased;
            () = started => {}
            _ = request => panic!("answered before it could be abandoned"),
        }
    }
    // The work goes on, and its result is thrown away.
    app.state.lifecycle.finish_tasks().await;
    assert_eq!(tmp_files(&app), 0);
}

#[tokio::test]
async fn other_sites_cannot_start_a_full_backup() {
    let app = logged_in("admin").await;
    for (name, value) in [
        ("Sec-Fetch-Site", "cross-site"),
        ("Referer", "http://jahat.example/"),
    ] {
        let req = Request::get("/backup/lengkap")
            .header(header::HOST, "192.168.1.10:8080")
            .header(name, value)
            .body(Body::empty())
            .unwrap();
        let res = app.send(req).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{name}: {}", res.body);
    }
    assert_eq!(audited(&app).await, []);
}

#[tokio::test]
async fn a_stored_backup_can_be_downloaded() {
    let app = logged_in("admin").await;
    let name = put_daily(&app, Duration::HOUR);
    let res = app.get(&format!("/backup/file/{name}")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body, "isi");
    assert_eq!(
        res.headers[header::CONTENT_DISPOSITION].to_str().unwrap(),
        format!(r#"attachment; filename="{name}""#)
    );
    let audit = audited(&app).await;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].0, "download");
    assert!(audit[0].1.contains(&name), "{}", audit[0].1);
}

#[tokio::test]
async fn file_name_must_match() {
    let app = logged_in("admin").await;
    let backups = &app.state.data_dir.backups;
    fs::write(backups.join("catatan.zip"), "x").unwrap();
    fs::write(backups.join("data.db"), "x").unwrap();
    let absent = daily_name(Duration::DAY);
    for name in [
        "..%2Fdata.db",
        "data.db",
        "catatan.zip",
        "tidak-ada.zip",
        &absent,
    ] {
        let res = app.get(&format!("/backup/file/{name}")).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{name}");
    }
    assert_eq!(audited(&app).await, []);
}

#[tokio::test]
async fn a_backup_that_fails_is_told_on_the_page() {
    let app = logged_in("admin").await;
    let data_dir = app.state.data_dir.clone();
    // A file where the folder should be.
    fs::remove_dir_all(&data_dir.backups).unwrap();
    fs::write(&data_dir.backups, "x").unwrap();
    let res = app.post_form("/backup/sekarang", &[]).await;
    assert_shows(&res, "Backup gagal dibuat");
    assert_shows(&res, SECRET_WARNING);
    // And it is still told afterwards, on both pages.
    for path in ["/backup", "/"] {
        assert_shows(&app.get(path).await, "Backup otomatis terakhir gagal");
    }

    fs::remove_dir_all(&data_dir.tmp).unwrap();
    fs::write(&data_dir.tmp, "x").unwrap();
    let res = app.get("/backup/lengkap").await;
    assert_shows(&res, "Backup gagal dibuat");
    assert!(!res.headers.contains_key(header::CONTENT_DISPOSITION));
    assert_eq!(audited(&app).await, []);
}

#[tokio::test]
async fn folder_errors_are_shown() {
    let app = logged_in("admin").await;
    let inside = app.state.data_dir.backups.to_str().unwrap().to_owned();
    let outside = tempfile::tempdir().unwrap();
    let missing = outside.path().join("tidak-ada");
    for (folder, message) in [
        ("backup", "Tulis jalur lengkap foldernya"),
        (
            inside.as_str(),
            "Folder kedua tidak boleh berada di dalam folder data.",
        ),
        (missing.to_str().unwrap(), "Folder itu tidak ada."),
    ] {
        let res = app.post_form("/backup/folder", &[("folder", folder)]).await;
        assert_shows(&res, message);
        // What was typed is still there.
        assert_shows(&res, &format!(r#"value="{folder}""#));
    }
    assert_eq!(audited(&app).await, []);

    let folder = outside.path().to_str().unwrap();
    let res = app.post_form("/backup/folder", &[("folder", folder)]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    let location = res.headers[header::LOCATION].to_str().unwrap().to_owned();
    let res = app.get(&location).await;
    assert_shows(&res, "Folder disimpan.");
    assert_shows(&res, &format!(r#"value="{folder}""#));
    let audit = audited(&app).await;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].0, "update");
}

#[tokio::test]
async fn home_warns_when_old() {
    for (hours, warned) in [(49, true), (47, false)] {
        let app = logged_in("admin").await;
        // Installed long ago: only the age of the backup matters.
        installed(&app, Duration::days(30)).await;
        put_daily(&app, Duration::hours(hours));
        let home = app.get("/").await;
        assert_eq!(
            home.body.contains(OVERDUE),
            warned,
            "{hours}: {}",
            home.body
        );
    }
}

#[tokio::test]
async fn home_warns_when_there_never_was_one() {
    for (hours, warned) in [(49, true), (47, false)] {
        let app = logged_in("admin").await;
        installed(&app, Duration::hours(hours)).await;
        let home = app.get("/").await;
        assert_eq!(
            home.body.contains(OVERDUE),
            warned,
            "{hours}: {}",
            home.body
        );
    }
}

#[tokio::test]
async fn stored_errors_are_shown_in_plain_words() {
    let app = logged_in("admin").await;
    let home = app.get("/").await;
    for absent in [SECOND_FAILED, CLOCK_WRONG, "gagal", "foto"] {
        assert!(!home.body.contains(absent), "{absent}: {}", home.body);
    }
    set_setting(&app, "backup_last_error", "disk penuh").await;
    set_setting(&app, "backup_second_error", "flashdisk dicabut").await;
    set_setting(&app, "backup_photo_error", "2 foto tidak bisa dibackup").await;
    for path in ["/", "/backup"] {
        let res = app.get(path).await;
        assert_shows(&res, "Backup otomatis terakhir gagal: disk penuh");
        assert_shows(&res, SECOND_FAILED);
        assert_shows(&res, "2 foto tidak bisa dibackup");
    }
    assert_shows(&app.get("/backup").await, "flashdisk dicabut");
}

#[tokio::test]
async fn a_clock_that_is_behind_is_told() {
    for (ahead, warned) in [(Duration::hours(12), false), (Duration::days(2), true)] {
        let app = logged_in("admin").await;
        put_daily(&app, -ahead);
        for path in ["/", "/backup"] {
            let res = app.get(path).await;
            assert_eq!(res.body.contains(CLOCK_WRONG), warned, "{ahead} {path}");
        }
    }
}
