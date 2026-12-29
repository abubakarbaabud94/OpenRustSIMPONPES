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
const SETTINGS_LINK: &str = r#"<a href="/pengaturan">"#;
const SECRET_WARNING: &str =
    "File backup berisi data santri dan token WhatsApp. Simpan di tempat yang aman.";
const NO_PHOTOS: &str = "Tanpa foto bukti transfer. Foto ada di folder backups/uploads.";
const OVERDUE: &str = "Backup belum berhasil sejak";
const SECOND_FAILED: &str = "Folder backup kedua tidak bisa ditulis";
const UNREADABLE: &str = "Status backup tidak bisa dibaca. Buka halaman Backup.";
const BUSY: &str = "Backup lengkap sedang dibuat. Tunggu sampai selesai.";
const HOME_LINK: &str = r#"<a href="/backup">Buka halaman Backup</a>"#;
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
    }
}

#[tokio::test]
async fn only_admins_are_warned_on_the_home_page() {
    let app = logged_in("admin").await;
    installed(&app, Duration::days(30)).await;
    put_daily(&app, Duration::days(5));
    put_daily(&app, -Duration::days(2));
    set_setting(&app, "backup_second_error", "flashdisk dicabut").await;
    set_setting(&app, "backup_photo_error", "2 foto tidak bisa dibackup").await;
    let warnings = [
        OVERDUE,
        CLOCK_WRONG,
        SECOND_FAILED,
        "2 foto tidak bisa dibackup",
        HOME_LINK,
    ];
    let home = app.get("/").await;
    for warning in warnings {
        assert_shows(&home, warning);
    }
    for role in ["bendahara", "ustadz"] {
        app.create_user(role, PASSWORD, &[role]).await;
        app.swap_cookies(Default::default());
        assert_eq!(
            app.login(role, PASSWORD).await.status,
            StatusCode::SEE_OTHER
        );
        let home = app.get("/").await;
        assert_eq!(home.status, StatusCode::OK);
        for warning in warnings
            .into_iter()
            .chain([SETTINGS_LINK, NAV_LINK, "flashdisk"])
        {
            assert!(!home.body.contains(warning), "{role} {warning}");
        }
    }
}

#[tokio::test]
async fn page_lists_the_backups() {
    let app = logged_in("admin").await;
    let res = app.get("/backup").await;
    assert_shows(&app.get("/pengaturan").await, NAV_LINK);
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
    // And the next one may be made.
    let next = app.respond(get("/backup/lengkap")).await;
    assert!(next.headers().contains_key(header::CONTENT_DISPOSITION));
}

#[tokio::test]
async fn a_download_that_is_cut_off_leaves_nothing() {
    let app = logged_in("admin").await;
    let res = app.respond(get("/backup/lengkap")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(tmp_files(&app), 1, "streamed from a file");
    drop(res);
    assert_tmp_empties(&app).await;
    let next = app.respond(get("/backup/lengkap")).await;
    assert!(next.headers().contains_key(header::CONTENT_DISPOSITION));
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
    let next = app.respond(get("/backup/lengkap")).await;
    assert!(next.headers().contains_key(header::CONTENT_DISPOSITION));
}

#[tokio::test]
async fn one_full_backup_at_a_time() {
    let app = logged_in("admin").await;
    let first = app.respond(get("/backup/lengkap")).await;
    assert_eq!(first.status(), StatusCode::OK);

    // While the first one is being downloaded.
    let second = app.get("/backup/lengkap").await;
    assert!(!second.headers.contains_key(header::CONTENT_DISPOSITION));
    assert_shows(&second, BUSY);
    assert_shows(&second, SECRET_WARNING);
    assert_eq!(tmp_files(&app), 1, "no second zip");
    assert_eq!(audited(&app).await.len(), 1);

    drop(first);
    assert_tmp_empties(&app).await;
}

/// Also while the first one is still being made.
#[tokio::test]
async fn a_second_request_during_the_making_is_turned_back() {
    let app = logged_in("admin").await;
    let big = vec![7u8; 40 * 1024 * 1024];
    fs::write(app.state.data_dir.uploads.join("besar.jpg"), big).unwrap();
    let first = app.respond(get("/backup/lengkap"));
    let second = async {
        while tmp_files(&app) == 0 {
            tokio::time::sleep(StdDuration::from_millis(1)).await;
        }
        app.get("/backup/lengkap").await
    };
    let (first, second) = tokio::join!(first, second);
    assert!(first.headers().contains_key(header::CONTENT_DISPOSITION));
    assert_shows(&second, BUSY);
}

#[tokio::test]
async fn head_makes_nothing() {
    let app = logged_in("admin").await;
    let req = Request::head("/backup/lengkap")
        .body(Body::empty())
        .unwrap();
    let res = app.send(req).await;
    assert_eq!(res.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(audited(&app).await, []);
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
    // Told once, and it was not an automatic one.
    assert!(!res.body.contains("terakhir gagal"), "{}", res.body);
    assert!(!res.body.contains("otomatis terakhir"), "{}", res.body);
    // And it is still told afterwards, on both pages.
    for path in ["/backup", "/"] {
        let res = app.get(path).await;
        assert_shows(&res, "Backup terakhir gagal:");
        assert!(!res.body.contains("otomatis terakhir"), "{path}");
    }

    fs::remove_dir_all(&data_dir.tmp).unwrap();
    fs::write(&data_dir.tmp, "x").unwrap();
    // Twice: a failed one does not keep the next one waiting.
    for _ in 0..2 {
        let res = app.get("/backup/lengkap").await;
        assert_shows(&res, "Backup gagal dibuat");
        assert!(!res.headers.contains_key(header::CONTENT_DISPOSITION));
    }
    assert_eq!(audited(&app).await, []);
}

#[tokio::test]
async fn a_list_that_cannot_be_read_is_told() {
    let app = logged_in("admin").await;
    fs::remove_dir_all(&app.state.data_dir.backups).unwrap();
    fs::write(&app.state.data_dir.backups, "x").unwrap();
    let res = app.get("/backup").await;
    assert_shows(&res, "Daftar backup tidak bisa dibaca.");
    assert!(!res.body.contains("Belum ada file backup."), "{}", res.body);
}

#[tokio::test]
async fn a_folder_that_fails_to_save_is_told() {
    let app = logged_in("admin").await;
    sqlx::query(
        "CREATE TRIGGER rusak BEFORE INSERT ON audit_log \
         BEGIN SELECT RAISE(ABORT, 'uji'); END",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    let outside = tempfile::tempdir().unwrap();
    let folder = outside.path().to_str().unwrap();
    let res = app.post_form("/backup/folder", &[("folder", folder)]).await;
    assert_shows(&res, "Folder gagal disimpan.");
    assert_shows(&res, &format!(r#"value="{folder}""#));
}

/// A damaged setting must not take the home page, or this one, with it.
#[tokio::test]
async fn a_status_that_cannot_be_read_breaks_no_page() {
    let app = logged_in("admin").await;
    installed(&app, Duration::days(30)).await;
    let name = put_daily(&app, Duration::days(5));
    sqlx::query(
        "INSERT INTO app_settings(key, value) \
         VALUES ('backup_second_folder', CAST(X'FF' AS TEXT))",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();

    let home = app.get("/").await;
    assert_shows(&home, UNREADABLE);
    assert_shows(&home, HOME_LINK);
    assert_shows(&home, "Buka dari HP");
    let page = app.get("/backup").await;
    assert_shows(&page, UNREADABLE);
    // What can be read still works.
    assert_shows(&page, OVERDUE);
    assert_shows(&page, "Backup harian terakhir:");
    assert_shows(&page, &name);
    assert_shows(&page, "Simpan folder");

    let outside = tempfile::tempdir().unwrap();
    let folder = outside.path().to_str().unwrap();
    let res = app.post_form("/backup/folder", &[("folder", folder)]).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    for path in ["/", "/backup"] {
        let res = app.get(path).await;
        assert!(!res.body.contains(UNREADABLE), "{path}: {}", res.body);
    }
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
        assert_shows(&res, "Backup terakhir gagal: disk penuh");
        assert_shows(&res, SECOND_FAILED);
        assert_shows(&res, "2 foto tidak bisa dibackup");
    }
    assert_shows(&app.get("/backup").await, "flashdisk dicabut");
}

#[tokio::test]
async fn a_clock_that_is_behind_is_told() {
    for (ahead, warned) in [(Duration::hours(12), false), (Duration::days(2), true)] {
        let app = logged_in("admin").await;
        // Long ago, yet there is no day to say the backups stopped.
        installed(&app, Duration::days(30)).await;
        put_daily(&app, -ahead);
        for path in ["/", "/backup"] {
            let res = app.get(path).await;
            assert_eq!(res.body.contains(CLOCK_WRONG), warned, "{ahead} {path}");
            assert!(!res.body.contains(OVERDUE), "{ahead} {path}: {}", res.body);
        }
    }
}

/// It stays after the clock is put right, until the file is moved away.
#[tokio::test]
async fn the_file_from_the_future_is_named() {
    let app = logged_in("admin").await;
    let near = put_daily(&app, -Duration::days(2));
    let far = put_daily(&app, -Duration::days(400));
    let today = put_daily(&app, Duration::ZERO);
    for path in ["/", "/backup"] {
        let res = app.get(path).await;
        assert_shows(&res, &format!("pindahkan file {far} dan 1 file lain"));
    }
    let backups = &app.state.data_dir.backups;
    std::fs::remove_file(backups.join(far)).unwrap();
    let home = app.get("/").await;
    assert_shows(
        &home,
        &format!("pindahkan file {near} keluar dari folder backups"),
    );
    assert!(!home.body.contains(&today));
    std::fs::remove_file(backups.join(near)).unwrap();
    assert!(!app.get("/").await.body.contains(CLOCK_WRONG));
}
