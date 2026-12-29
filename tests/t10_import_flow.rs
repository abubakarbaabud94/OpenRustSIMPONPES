mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use axum::http::{StatusCode, header};
use common::{TestApp, TestResponse};

const PASSWORD: &str = "rahasia123";
const HEADERS: &str = "NIS;Nama;Jenis Kelamin;Tanggal Lahir;Kelas;Nama Wali;WA Wali";
const ALL_FIELDS: [&str; 12] = [
    "nis",
    "nama",
    "jenis_kelamin",
    "tanggal_lahir",
    "alamat",
    "kelas",
    "kamar",
    "halaqah",
    "tanggal_masuk",
    "nama_wali",
    "hubungan_wali",
    "wa_wali",
];
/// The mapping of the columns of [`HEADERS`].
const MAPPING: &[(&str, &str)] = &[
    ("nis", "0"),
    ("nama", "1"),
    ("jenis_kelamin", "2"),
    ("tanggal_lahir", "3"),
    ("kelas", "4"),
    ("nama_wali", "5"),
    ("wa_wali", "6"),
];

async fn app_with_admin() -> TestApp {
    let app = TestApp::new().await;
    app.create_user("admin", PASSWORD, &["admin"]).await;
    app.login("admin", PASSWORD).await;
    app
}

async fn upload_file(app: &TestApp, filename: &str, content: &[u8]) -> TestResponse {
    app.post_multipart("/impor", &[], Some(("file", filename, content)))
        .await
}

/// Uploads a CSV file and returns the path of the import, `/impor/{id}`.
async fn upload(app: &TestApp, csv: &str) -> String {
    let res = upload_file(app, "santri.csv", csv.as_bytes()).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    let location = res.headers[header::LOCATION].to_str().unwrap();
    location.strip_suffix("/kolom").expect(location).to_owned()
}

/// Uploads the file and chooses the columns.
async fn upload_mapped(app: &TestApp, csv: &str, mapping: &[(&str, &str)]) -> String {
    let import = upload(app, csv).await;
    let res = app.post_form(&format!("{import}/kolom"), mapping).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "body: {}", res.body);
    assert_eq!(res.headers[header::LOCATION], format!("{import}/pratinjau"));
    import
}

async fn commit(app: &TestApp, import: &str) -> TestResponse {
    app.post_form(&format!("{import}/simpan"), &[]).await
}

fn csv(rows: &[&str]) -> String {
    format!("{HEADERS}\n{}\n", rows.join("\n"))
}

/// The value chosen in the select of a field; "" if the column is not used.
fn chosen(body: &str, field: &str) -> String {
    let start = body
        .find(&format!("<select name=\"{field}\""))
        .unwrap_or_else(|| panic!("no select for {field}: {body}"));
    let select = &body[start..start + body[start..].find("</select>").unwrap()];
    let Some(selected) = select.find(" selected") else {
        return String::new();
    };
    let option = &select[..selected];
    let value = &option[option.rfind("value=\"").unwrap() + 7..];
    value[..value.find('"').unwrap()].to_owned()
}

/// The list entry of a row in the preview.
fn item(res: &TestResponse, row: u32) -> &str {
    let start = res
        .body
        .find(&format!("Baris {row}:"))
        .unwrap_or_else(|| panic!("row {row}: {}", res.body));
    &res.body[start..start + res.body[start..].find("</li>").unwrap()]
}

async fn scalar(app: &TestApp, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn text(app: &TestApp, sql: &str) -> String {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&app.state.pool)
        .await
        .unwrap()
}

async fn execute(app: &TestApp, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&app.state.pool)
        .await
        .unwrap();
}

async fn add_santri(app: &TestApp, nis: &str) {
    execute(
        app,
        &format!(
            "INSERT INTO santri(nis, full_name, gender, created_at, updated_at) \
             VALUES ('{nis}', 'Lama', 'L', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')"
        ),
    )
    .await;
}

fn temp_files(app: &TestApp) -> Vec<PathBuf> {
    fs::read_dir(&app.state.data_dir.uploads)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("import-")
        })
        .collect()
}

#[tokio::test]
async fn mapping_guessed_from_headers() {
    let app = app_with_admin().await;
    let import = upload(&app, "No Induk;Nama Santri;L/P;HP Wali\n1;Ahmad;L;0812\n").await;
    let res = app.get(&format!("{import}/kolom")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert_eq!(chosen(&res.body, "nis"), "0");
    assert_eq!(chosen(&res.body, "nama"), "1");
    assert_eq!(chosen(&res.body, "jenis_kelamin"), "2");
    assert_eq!(chosen(&res.body, "wa_wali"), "3");
    assert_eq!(chosen(&res.body, "kelas"), "");
}

#[tokio::test]
async fn template_file_is_served_and_maps_every_field() {
    let app = app_with_admin().await;
    let template = app.get("/static/templat-impor-santri.csv").await;
    assert_eq!(template.status, StatusCode::OK);
    assert_eq!(
        template.headers[header::CONTENT_TYPE],
        "text/csv; charset=utf-8"
    );
    let import = upload(&app, &template.body).await;
    let res = app.get(&format!("{import}/kolom")).await;
    for (column, field) in ALL_FIELDS.iter().enumerate() {
        assert_eq!(chosen(&res.body, field), column.to_string(), "{field}");
    }
}

#[tokio::test]
async fn mapping_remembered() {
    let app = app_with_admin().await;
    // Headers that cannot be guessed, except the last, which is left unused.
    let headers = "Kode;Sebutan;Tipe;Kelas";
    let mapping = [("nis", "0"), ("nama", "1"), ("jenis_kelamin", "2")];
    let import = upload_mapped(&app, &format!("{headers}\n1;Ahmad;L;7A\n"), &mapping).await;
    assert_eq!(commit(&app, &import).await.status, StatusCode::OK);

    let import = upload(&app, &format!("{headers}\n2;Budi;L;7A\n")).await;
    let res = app.get(&format!("{import}/kolom")).await;
    assert_eq!(chosen(&res.body, "nis"), "0");
    assert_eq!(chosen(&res.body, "nama"), "1");
    assert_eq!(chosen(&res.body, "jenis_kelamin"), "2");
    // What was saved wins over the guess.
    assert_eq!(chosen(&res.body, "kelas"), "");
}

#[tokio::test]
async fn required_mapping_missing() {
    let app = app_with_admin().await;
    let import = upload(&app, &csv(&["1;Ahmad;L;;;;"])).await;
    let path = format!("{import}/kolom");
    let res = app
        .post_form(&path, &[("nis", ""), ("nama", "1"), ("jenis_kelamin", "2")])
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains("Kolom NIS wajib dipilih"), "{}", res.body);
    // The choices stay.
    assert_eq!(chosen(&res.body, "nama"), "1");

    let res = app.post_form(&path, &[]).await;
    for message in [
        "Kolom NIS wajib dipilih",
        "Kolom Nama wajib dipilih",
        "Kolom Jenis kelamin wajib dipilih",
    ] {
        assert!(res.body.contains(message), "{}", res.body);
    }
}

#[tokio::test]
async fn one_column_for_one_field() {
    let app = app_with_admin().await;
    let import = upload(&app, &csv(&["1;Ahmad;L;;;;"])).await;
    let res = app
        .post_form(
            &format!("{import}/kolom"),
            &[("nis", "0"), ("nama", "0"), ("jenis_kelamin", "2")],
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(res.body.contains("Satu kolom hanya boleh dipilih sekali"));
    // Without a stored mapping there is nothing to preview or save.
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    let res = commit(&app, &import).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 0);
}

#[tokio::test]
async fn preview_flags_errors() {
    let app = app_with_admin().await;
    add_santri(&app, "900").await;
    let file = csv(&[
        "100;Sah;L;2010-01-31;7A;;0812-3456-7890", // row 2
        "200;Ganda Satu;L;;;;",                    // row 3
        "200;Ganda Dua;L;;;;",                     // row 4
        "900;Sudah Ada;L;;;;",                     // row 5
        "300;Kelamin;X;;;;",                       // row 6
        "400;Nomor;P;;;;12345",                    // row 7
        "500;Tanggal;P;31/02/2010;;;",             // row 8
        ";;;;7B;;",                                // row 9
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    for summary in ["8 baris dibaca", "1 baris siap", "7 baris bermasalah"] {
        assert!(res.body.contains(summary), "{summary}: {}", res.body);
    }
    assert!(item(&res, 2).contains("Siap"));
    assert!(item(&res, 3).contains("NIS ganda di dalam file"));
    assert!(item(&res, 4).contains("NIS ganda di dalam file"));
    assert!(item(&res, 5).contains("NIS sudah dipakai"));
    assert!(item(&res, 6).contains("Jenis kelamin tidak dikenal"));
    assert!(item(&res, 7).contains("Nomor WA tidak valid"));
    assert!(item(&res, 8).contains("Tanggal lahir tidak valid"));
    assert!(item(&res, 9).contains("NIS wajib diisi"));
    assert!(item(&res, 9).contains("Nama wajib diisi"));
    assert!(item(&res, 9).contains("Jenis kelamin wajib diisi"));
    // A preview stores nothing.
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 1);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM classes").await, 0);
}

#[tokio::test]
async fn preview_caps_the_error_list() {
    let app = app_with_admin().await;
    let rows: Vec<String> = (0..205).map(|i| format!("{i};A;X;;;;")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let import = upload_mapped(&app, &csv(&rows), MAPPING).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert!(res.body.contains("Baris 201:"), "{}", res.body);
    assert!(!res.body.contains("Baris 202:"));
    assert!(res.body.contains("dan 5 baris lain"));
}

#[tokio::test]
async fn accepted_values() {
    let app = app_with_admin().await;
    let file = csv(&[
        "00123;A;laki-laki;05/03/2010;;;",
        "2;B;PEREMPUAN;05-03-2010;;;",
        "3;C;Putra;40242;;;",
        "4;D;putri;2010-03-05;;;",
        "5;E;p;5/3/2010;;;",
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = commit(&app, &import).await;
    assert!(
        res.body.contains("5 santri diimpor, 0 baris dilewati"),
        "{}",
        res.body
    );
    let stored = text(
        &app,
        "SELECT group_concat(nis || ' ' || gender || ' ' || birth_date, ', ') \
         FROM (SELECT * FROM santri ORDER BY id)",
    )
    .await;
    assert_eq!(
        stored,
        "00123 L 2010-03-05, 2 P 2010-03-05, 3 L 2010-03-05, 4 P 2010-03-05, 5 P 2010-03-05"
    );
}

#[tokio::test]
async fn impossible_dates_and_serials_are_refused() {
    let app = app_with_admin().await;
    let file = csv(&[
        "1;A;L;0;;;",
        "2;B;L;80001;;;",
        "3;C;L;40242.5;;;",
        "4;D;L;2010-02-30;;;",
        "5;E;L;03/05/10;;;",
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert!(res.body.contains("5 baris bermasalah"), "{}", res.body);
}

#[tokio::test]
async fn commit_imports_valid_rows_only() {
    let app = app_with_admin().await;
    execute(&app, "INSERT INTO classes(name) VALUES ('7A')").await;
    let file = csv(&[
        "1;Ahmad;L;2010-01-31;7a;Pak Budi;0812-3456-7890",
        "2;Aisyah;P;;7B;Bu Budi;+62 812 3456 7890",
        "3;Cici;P;;7B;Pak Cici;",
        "4;Salah;X;;7C;Pak Salah;0813 0000 0000",
        "5;Salah Juga;L;31/02/2010;7C;;",
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = commit(&app, &import).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    assert!(
        res.body.contains("3 santri diimpor, 2 baris dilewati"),
        "{}",
        res.body
    );

    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 3);
    assert_eq!(
        text(
            &app,
            "SELECT group_concat(name, ',') FROM (SELECT name FROM classes ORDER BY name)"
        )
        .await,
        "7A,7B"
    );
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM santri s JOIN classes c ON c.id = s.class_id"
        )
        .await,
        3
    );
    // The siblings share one guardian.
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 2);
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM santri_guardians sg JOIN guardians g ON g.id = sg.guardian_id \
             WHERE g.wa_number = '6281234567890' AND g.full_name = 'Pak Budi' \
             AND sg.is_primary = 1 AND sg.relation = 'Wali lain'"
        )
        .await,
        2
    );
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM santri_guardians WHERE is_primary = 1"
        )
        .await,
        3
    );
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM guardians WHERE wa_number IS NULL"
        )
        .await,
        1
    );

    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM audit_log WHERE entity <> 'session'"
        )
        .await,
        1
    );
    let detail = text(&app, "SELECT detail FROM audit_log WHERE action = 'import'").await;
    let detail: serde_json::Value = serde_json::from_str(&detail).unwrap();
    assert_eq!(detail["file"], "santri.csv");
    assert_eq!(detail["imported"], 3);
    assert_eq!(detail["skipped"], 2);
    assert_eq!(detail["classes"], serde_json::json!(["7B"]));
    assert_eq!(detail["rooms"], serde_json::json!([]));
    assert_eq!(detail["halaqahs"], serde_json::json!([]));
}

#[tokio::test]
async fn places_guardians_and_relations_are_stored() {
    let app = app_with_admin().await;
    execute(
        &app,
        "INSERT INTO guardians(full_name, wa_number, created_at) \
         VALUES ('Sudah Ada', '628111111111', '2026-01-01T00:00:00Z')",
    )
    .await;
    let header = "NIS,Nama,JK,Alamat,Kamar,Halaqah,Tanggal Masuk,Nama Wali,Hubungan Wali,No HP";
    let file = format!(
        "{header}\n1,Ahmad,L,Jalan A,Kamar 1,Halaqah Ali,01/07/2026,Nama Lain,ibu,08111111111\n\
         2,Budi,L,,Kamar 1,Halaqah Ali,,,,08122222222\n\
         3,Cici,P,,,,,Pak C,Paman,\n"
    );
    let import = upload(&app, &file).await;
    let mapping = [
        ("nis", "0"),
        ("nama", "1"),
        ("jenis_kelamin", "2"),
        ("alamat", "3"),
        ("kamar", "4"),
        ("halaqah", "5"),
        ("tanggal_masuk", "6"),
        ("nama_wali", "7"),
        ("hubungan_wali", "8"),
        ("wa_wali", "9"),
    ];
    app.post_form(&format!("{import}/kolom"), &mapping).await;
    let preview = app.get(&format!("{import}/pratinjau")).await;
    assert!(
        item(&preview, 2).contains(
            "Nomor WA sudah milik wali Sudah Ada; santri akan dihubungkan ke wali tersebut."
        ),
        "{}",
        preview.body
    );
    assert!(!item(&preview, 3).contains("Nomor WA"));
    let res = commit(&app, &import).await;
    assert!(
        res.body.contains("2 santri diimpor, 1 baris dilewati"),
        "{}",
        res.body
    );
    assert!(
        res.body.contains("1 baris punya catatan nomor WA"),
        "{}",
        res.body
    );
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM rooms").await, 1);
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM halaqahs").await, 1);
    assert_eq!(
        text(
            &app,
            "SELECT address || ' ' || entry_date || ' ' || status FROM santri WHERE nis = '1'"
        )
        .await,
        "Jalan A 2026-07-01 aktif"
    );
    let linked = text(
        &app,
        "SELECT group_concat(g.full_name || '/' || sg.relation, ', ') FROM santri_guardians sg \
         JOIN guardians g ON g.id = sg.guardian_id JOIN santri s ON s.id = sg.santri_id \
         ORDER BY s.nis",
    )
    .await;
    // A number without a name still gets a guardian.
    assert_eq!(linked, "Sudah Ada/Ibu, Wali Budi/Wali lain");
}

#[tokio::test]
async fn nis_added_after_the_preview_is_skipped() {
    let app = app_with_admin().await;
    let file = csv(&["1;A;L;;;;", "2;B;L;;7A;;"]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    add_santri(&app, "2").await;
    let res = commit(&app, &import).await;
    assert!(
        res.body.contains("1 santri diimpor, 1 baris dilewati"),
        "{}",
        res.body
    );
    // Nothing is made for a skipped row.
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM classes").await, 0);
}

#[tokio::test]
async fn commit_is_atomic() {
    let app = app_with_admin().await;
    execute(
        &app,
        "CREATE TRIGGER boom BEFORE INSERT ON santri WHEN NEW.nis = '3' \
         BEGIN SELECT RAISE(ABORT, 'boom'); END",
    )
    .await;
    let file = csv(&[
        "1;A;L;;7A;Pak A;081234567890",
        "2;B;L;;7B;Pak B;081234567891",
        "3;C;L;;7C;Pak C;081234567892",
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = commit(&app, &import).await;
    assert_eq!(res.status, StatusCode::INTERNAL_SERVER_ERROR);
    for table in [
        "santri",
        "classes",
        "guardians",
        "santri_guardians",
        "import_mappings",
    ] {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        assert_eq!(scalar(&app, &sql).await, 0, "{table}");
    }
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM audit_log WHERE action = 'import'"
        )
        .await,
        0
    );
    // The file is kept, so it can be saved again.
    execute(&app, "DROP TRIGGER boom").await;
    let res = commit(&app, &import).await;
    assert!(res.body.contains("3 santri diimpor"), "{}", res.body);
}

#[tokio::test]
async fn temp_file_deleted_after_commit() {
    let app = app_with_admin().await;
    let file = csv(&["1;A;L;;;;"]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    assert!(
        temp_files(&app)
            .iter()
            .any(|path| fs::read(path).unwrap() == file.as_bytes())
    );
    assert_eq!(commit(&app, &import).await.status, StatusCode::OK);
    // Only an empty marker stays, until it is a day old.
    let left = temp_files(&app);
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].to_string_lossy().ends_with(".done"));
    assert_eq!(fs::read(&left[0]).unwrap(), b"");

    // Sending the form again imports nothing.
    let res = commit(&app, &import).await;
    assert!(res.body.contains("Impor sudah disimpan."), "{}", res.body);
    assert_eq!(
        scalar(
            &app,
            "SELECT COUNT(*) FROM audit_log WHERE action = 'import'"
        )
        .await,
        1
    );
}

/// Opens a folder such that its time can be changed.
fn open_folder(path: &Path) -> fs::File {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Without this flag Windows opens files only.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    options.open(path).unwrap()
}

#[tokio::test]
async fn old_temp_files_are_deleted_when_the_page_is_opened() {
    let app = app_with_admin().await;
    let uploads = &app.state.data_dir.uploads;
    let old = uploads.join("import-0123456789abcdef0123456789abcdef");
    let logo = uploads.join("logo.png");
    let yesterday = SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    for path in [&old, &logo] {
        let file = fs::File::create(path).unwrap();
        file.set_modified(yesterday).unwrap();
    }
    // Entries that cannot be deleted as files do not stop the others.
    for i in 0..20 {
        let stuck = uploads.join(format!("import-stuck{i}"));
        fs::create_dir(&stuck).unwrap();
        open_folder(&stuck).set_modified(yesterday).unwrap();
    }
    upload(&app, &csv(&["1;A;L;;;;"])).await;
    let fresh: Vec<PathBuf> = temp_files(&app).into_iter().filter(|p| *p != old).collect();
    let res = app.get("/impor").await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.body.contains("templat-impor-santri.csv"));
    assert!(!old.exists());
    assert!(logo.exists());
    assert!(fresh.iter().all(|path| path.exists()));
}

#[tokio::test]
async fn bad_uploads_get_a_message() {
    let app = app_with_admin().await;
    let big = vec![b'a'; 5 * 1024 * 1024 + 1];
    let huge = vec![b'a'; 7 * 1024 * 1024];
    for (filename, content, message) in [
        ("santri.csv", &big[..], "File terlalu besar (maksimal 5 MB)"),
        (
            "santri.csv",
            &huge[..],
            "File terlalu besar (maksimal 5 MB)",
        ),
        ("santri.txt", &b"a"[..], "Format file tidak didukung"),
        ("santri.xls", &b"a"[..], "File Excel lama (.xls)"),
        ("santri.csv", &b""[..], "tidak punya baris judul"),
        ("", &b""[..], "Pilih file yang akan diimpor"),
    ] {
        let res = upload_file(&app, filename, content).await;
        assert_eq!(res.status, StatusCode::OK, "{filename}: {}", res.body);
        assert!(res.body.contains(message), "{message}: {}", res.body);
    }
    assert_eq!(temp_files(&app), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn client_file_name_never_becomes_a_path() {
    let app = app_with_admin().await;
    let res = upload_file(&app, "../../jahat.csv", csv(&["1;A;L;;;;"]).as_bytes()).await;
    assert_eq!(res.status, StatusCode::SEE_OTHER, "{}", res.body);
    assert!(!app.state.data_dir.root.join("jahat.csv").exists());
    assert!(!app.state.data_dir.uploads.join("jahat.csv").exists());
    for id in [
        "..%2F..%2Fdata.db",
        "abc",
        "0123456789abcdef0123456789abcdef",
    ] {
        let res = app.get(&format!("/impor/{id}/kolom")).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        assert!(res.body.contains("Unggah lagi"), "{}", res.body);
    }
}

#[tokio::test]
async fn only_admins_may_import() {
    let app = app_with_admin().await;
    let import = upload_mapped(&app, &csv(&["1;A;L;;;;"]), MAPPING).await;
    assert!(app.get("/pengaturan").await.body.contains("Impor data"));
    for role in ["bendahara", "ustadz"] {
        app.create_user(role, PASSWORD, &[role]).await;
        app.swap_cookies(BTreeMap::new());
        app.login(role, PASSWORD).await;
        assert!(!app.get("/").await.body.contains("Impor data"));
        let paths = [
            "/impor".to_owned(),
            format!("{import}/kolom"),
            format!("{import}/pratinjau"),
        ];
        for path in paths {
            assert_eq!(app.get(&path).await.status, StatusCode::FORBIDDEN, "{path}");
        }
        let res = upload_file(&app, "santri.csv", b"NIS\n1\n").await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        let res = app.post_form(&format!("{import}/kolom"), MAPPING).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert_eq!(commit(&app, &import).await.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM santri").await, 0);
}

#[tokio::test]
async fn preview_shows_the_line_of_the_file() {
    let app = app_with_admin().await;
    let file = format!("\n\n{HEADERS}\n1;A;L;;;;\n\n;;\n2;B;X;;;;\n");
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert!(item(&res, 4).contains("Siap"), "{}", res.body);
    assert!(
        item(&res, 7).contains("Jenis kelamin tidak dikenal"),
        "{}",
        res.body
    );
}

#[tokio::test]
async fn years_and_small_numbers_are_not_dates() {
    let app = app_with_admin().await;
    let file = csv(&[
        "1;A;L;2010;;;",
        "2;B;L;7;;;",
        "3;C;L;0210-01-01;;;",
        "4;D;L;31/12/1929;;;",
        "5;E;L;01-01-2100;;;",
        "6;F;L;10958;;;",
        "7;G;L;73051;;;",
        "8;H;L;10959;;;",
        "9;I;L;73050;;;",
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = commit(&app, &import).await;
    assert!(
        res.body.contains("2 santri diimpor, 7 baris dilewati"),
        "{}",
        res.body
    );
    let stored = text(
        &app,
        "SELECT group_concat(birth_date, ' ') FROM (SELECT * FROM santri ORDER BY id)",
    )
    .await;
    assert_eq!(stored, "1930-01-01 2099-12-31");
}

#[tokio::test]
async fn one_number_under_two_names_is_noted() {
    let app = app_with_admin().await;
    let file = csv(&[
        "1;A;L;;;Pak Budi;081234567890",     // row 2
        "2;B;L;;; pak budi ;081234567890",   // row 3
        "3;C;L;;;Bu Sari;+62 812 3456 7890", // row 4
        "4;D;X;;;Pak Lain;081234567890",     // row 5, not imported
    ]);
    let import = upload_mapped(&app, &file, MAPPING).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert!(
        item(&res, 4).contains(
            "Nomor WA sama dengan baris 2 (Pak Budi); keduanya akan memakai satu data wali."
        ),
        "{}",
        res.body
    );
    for row in [2, 3, 5] {
        assert!(!item(&res, row).contains("Nomor WA sama"), "{}", res.body);
    }
    let res = commit(&app, &import).await;
    assert!(
        res.body.contains("1 baris punya catatan nomor WA"),
        "{}",
        res.body
    );
    assert_eq!(scalar(&app, "SELECT COUNT(*) FROM guardians").await, 1);
}

#[tokio::test]
async fn preview_lists_as_many_ready_rows_as_errors() {
    let app = app_with_admin().await;
    let rows: Vec<String> = (0..203).map(|i| format!("{i};A;L;;;;")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let import = upload_mapped(&app, &csv(&rows), MAPPING).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert!(res.body.contains("Baris 201:"), "{}", res.body);
    assert!(!res.body.contains("Baris 202:"));
    assert!(res.body.contains("dan 3 baris lain"));
}

#[tokio::test]
async fn gender_and_relation_synonyms() {
    let app = app_with_admin().await;
    let cases = [
        ("L", " Ayah ", "L", "Ayah"),
        ("laki-laki", "BAPAK", "L", "Ayah"),
        ("Laki Laki", "abi", "L", "Ayah"),
        ("LK", "Abah", "L", "Ayah"),
        ("Pria", "ibu", "L", "Ibu"),
        ("ikhwan", "Umi", "L", "Ibu"),
        ("P", "ummi", "P", "Ibu"),
        ("perempuan", "Mama", "P", "Ibu"),
        ("PR", "orang tua", "P", "Wali lain"),
        ("Wanita", "Ortu", "P", "Wali lain"),
        ("akhwat", "wali", "P", "Wali lain"),
        ("p", "Lainnya", "P", "Wali lain"),
        ("l", "Wali lain", "L", "Wali lain"),
    ];
    let mut file = "NIS;Nama;JK;Nama Wali;Hubungan\n".to_owned();
    for (number, (gender, relation, ..)) in cases.iter().enumerate() {
        file.push_str(&format!(
            "{number};Santri;{gender};Wali {number};{relation}\n"
        ));
    }
    let mapping = [
        ("nis", "0"),
        ("nama", "1"),
        ("jenis_kelamin", "2"),
        ("nama_wali", "3"),
        ("hubungan_wali", "4"),
    ];
    let import = upload_mapped(&app, &file, &mapping).await;
    let res = commit(&app, &import).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.body);
    for (number, (gender, relation, stored_gender, stored_relation)) in cases.iter().enumerate() {
        let stored: (String, String) = sqlx::query_as(
            "SELECT s.gender, sg.relation FROM santri s \
             JOIN santri_guardians sg ON sg.santri_id = s.id WHERE s.nis = ?",
        )
        .bind(number.to_string())
        .fetch_one(&app.state.pool)
        .await
        .unwrap_or_else(|error| panic!("{gender} {relation}: {error}"));
        assert_eq!(
            (stored.0.as_str(), stored.1.as_str()),
            (*stored_gender, *stored_relation),
            "{gender} {relation}"
        );
    }
}

#[tokio::test]
async fn unknown_gender_or_relation_is_still_a_row_error() {
    let app = app_with_admin().await;
    let file = "NIS;Nama;JK;Nama Wali;Hubungan\n1;A;cowok;W;Ayah\n2;B;L;W;Paman\n";
    let mapping = [
        ("nis", "0"),
        ("nama", "1"),
        ("jenis_kelamin", "2"),
        ("nama_wali", "3"),
        ("hubungan_wali", "4"),
    ];
    let import = upload_mapped(&app, file, &mapping).await;
    let res = app.get(&format!("{import}/pratinjau")).await;
    assert!(item(&res, 2).contains("Jenis kelamin tidak dikenal"));
    assert!(item(&res, 3).contains("Hubungan wali tidak dikenal"));
}
