# Rencana 1: Fondasi dan Data Induk — Rencana Implementasi

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Program tunggal yang bisa dipasang di PC pondok. Isinya wizard awal, login dengan tiga peran, pengelolaan pengguna, data induk (tahun ajaran, kelas, kamar, halaqah, santri, wali), dan impor data santri dan wali dari CSV atau Excel lewat pencocokan kolom.

**Architecture:**
- Satu crate Rust: Axum melayani HTML yang dibuat dengan Askama, dan htmx menangani interaksi.
- Data disimpan di SQLite (SQLx, mode WAL) di dalam folder data. Migrasi dan aset statis (CSS, htmx) dimasukkan ke dalam program.
- Sesi memakai cookie dengan token acak yang hash-nya disimpan di tabel `sessions`.

**Tech Stack:**
- Rust stable (edition 2024), tokio, axum, askama, sqlx (sqlite, runtime-tokio, migrate)
- argon2, rand, clap, csv, calamine (xlsx), qrcode, local-ip-address, webbrowser, rust-embed, time, serde
- Untuk pengujian: tower (ServiceExt), tempfile

**Spec:** `docs/superpowers/specs/2026-12-14-openrustsimponpes-mvp-design.md`. Rencana ini mencakup bagian 3, 5, 6, 7, 12, dan sebagian 13.

## Peta rencana (berurutan)

1. **Fondasi dan data induk** (dokumen ini)
2. **Keuangan:** jenis tagihan, potongan, pembuatan tagihan, kode unik, pembayaran tunai dan transfer, verifikasi, koreksi, laporan, kuitansi (spec bagian 8)
3. **Hafalan:** data Al-Qur'an, jenis setoran dan nilai yang bisa diatur, urutan, input dari HP, rekap (spec bagian 9)
4. **WhatsApp:** antrean keluar, mode manual, mode API, webhook, pendaftaran wali, perintah, kotak masuk, template, batas kirim (spec bagian 10)
5. **Operasional:** backup dan pemulihan, `install-service`, backup sebelum migrasi, rilis multi-platform lewat GitHub Actions, panduan tunnel di dalam program (spec bagian 5 dan 11)
6. **Tutorial dan simulasi:** mode `--demo` dengan data contoh, simulator WA, dan situs panduan mdBook (spec bagian 15)

## Global Constraints

- Nama proyek tampilan: **OpenRustSIMPONPES**. Nama crate dan nama program: `openrustsimponpes`.
- Kode, identifier, dan komentar dalam bahasa Inggris. **Semua teks yang dilihat pengguna dalam Bahasa Indonesia.**
- Hasil build berupa satu file program. Tidak ada CDN: CSS, JS, dan ikon dimasukkan ke dalam program dengan `rust-embed`.
- JS di sisi browser hanya htmx (disalin ke `static/htmx.min.js`). Tidak ada framework JS lain.
- Semua halaman harus nyaman dipakai di layar lebar 360 px.
- SQLite: `journal_mode=WAL`, `foreign_keys=ON`, `busy_timeout=5000`.
- Port bawaan `8080`. Folder data bawaan: `data/` di samping file program. Bisa diganti dengan `--data-dir` dan `--port`.
- Isi folder data: `data.db`, `uploads/`, `backups/`, `config.toml` (hanya `port`).
- Peran: `admin`, `bendahara`, `ustadz`. Satu pengguna boleh punya lebih dari satu peran.
- Password di-hash dengan argon2 (parameter bawaan crate). Panjang minimal 8 karakter.
- Sesi berakhir setelah 7 hari tidak aktif, dan paling lama 30 hari sejak login. Cookie `sid` memakai `HttpOnly; SameSite=Lax; Path=/`, tanpa `Secure` karena akses LAN memakai HTTP.
- Batas login: 5 kali gagal per username, atau 20 kali gagal per IP, dalam 15 menit. Setelah itu login ditolak selama 15 menit.
- Nomor WA disimpan dalam format `62xxxxxxxxx`: hanya digit, diawali 62, total 10–15 digit.
- Kueri SQLx memakai fungsi runtime (`query`, `query_as` + `FromRow`), bukan makro, supaya build tidak butuh `DATABASE_URL`.

## Review Focus

1. **Beberapa HP menyimpan data bersamaan.** SQLite bisa mengembalikan `database is locked`, dan pengguna seharusnya tidak melihat error. Ditangani `busy_timeout` dan diuji di Task 1.
2. **Nomor WA ditulis dalam banyak format** (`0812-3456-7890`, `+62 812 3456 7890`, `62812...`, `812...`). Semuanya harus jadi satu format, dan nomor yang tidak valid ditolak dengan pesan yang jelas. Diuji di Task 8.
3. **File impor dari Excel versi Indonesia:**
   - CSV berpemisah `;` dan diawali BOM.
   - NIS `00123` yang tidak boleh kehilangan nol di depan.
   - Sel angka di xlsx yang terbaca `12345.0`.
   - Tanggal dalam format `dd/mm/yyyy` atau nomor seri Excel.

   Semuanya harus terbaca dengan benar. Diuji di Task 10.
4. **Menghapus kelas, kamar, atau halaqah yang masih dipakai santri** harus ditolak dengan pesan jelas, tidak boleh error 500 atau menghapus diam-diam. Diuji di Task 6.
5. **Pondok kehilangan semua admin** karena admin terakhir dinonaktifkan atau perannya dicabut. Ini harus ditolak. Diuji di Task 5.

---

## Struktur file

```
Cargo.toml
migrations/0001_init.sql
static/htmx.min.js, static/app.css
templates/
  layout.html            — kerangka halaman + navigasi sesuai peran
  login.html, setup.html, home.html
  users/{list,form}.html
  master/{list,form}.html  — dipakai bersama untuk kelas/kamar/halaqah/tahun ajaran
  santri/{list,form,detail}.html
  wali/{form}.html
  import/{upload,mapping,preview,done}.html
src/
  main.rs        — CLI (clap): perintah `serve` (bawaan) dengan --data-dir, --port, --no-browser
  config.rs      — DataDir (path-path), Config (port), load/buat config.toml
  db.rs          — connect(), menjalankan migrasi yang dimasukkan ke program
  app.rs         — AppState, build_router(state) -> Router
  error.rs       — AppError + IntoResponse (halaman error berbahasa Indonesia)
  assets.rs      — rute /static/* dari rust-embed
  audit.rs       — log aktivitas
  auth/{mod.rs, password.rs, session.rs, rate_limit.rs, routes.rs}
  setup/routes.rs
  users/{mod.rs, routes.rs}
  master/{mod.rs, routes.rs}
  santri/{mod.rs, routes.rs}
  wali/{mod.rs, phone.rs, routes.rs}
  import/{mod.rs, parse.rs, validate.rs, routes.rs}
tests/
  common/mod.rs  — TestApp
  *.rs           — satu file per task
```

## Skema database (migrations/0001_init.sql)

Nama tabel dan kolom ini **mengikat** untuk rencana-rencana berikutnya:

- `pondok_profile(id INTEGER PRIMARY KEY CHECK(id=1), name TEXT NOT NULL, address TEXT, logo_path TEXT, created_at TEXT NOT NULL)`
- `users(id INTEGER PK, username TEXT UNIQUE NOT NULL COLLATE NOCASE, full_name TEXT NOT NULL, password_hash TEXT NOT NULL, active INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL)`
- `user_roles(user_id INTEGER REFERENCES users(id) ON DELETE CASCADE, role TEXT NOT NULL CHECK(role IN ('admin','bendahara','ustadz')), PRIMARY KEY(user_id, role))`
- `sessions(token_hash TEXT PK, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, created_at TEXT NOT NULL, last_seen_at TEXT NOT NULL)`
- `login_attempts(id INTEGER PK, username TEXT NOT NULL, ip TEXT NOT NULL, success INTEGER NOT NULL, attempted_at TEXT NOT NULL)`
- `audit_log(id INTEGER PK, user_id INTEGER REFERENCES users(id), action TEXT NOT NULL, entity TEXT NOT NULL, entity_id INTEGER, detail TEXT, created_at TEXT NOT NULL)`
- `academic_years(id INTEGER PK, name TEXT UNIQUE NOT NULL, start_date TEXT NOT NULL, end_date TEXT NOT NULL, active INTEGER NOT NULL DEFAULT 0)`
- `classes(id INTEGER PK, name TEXT UNIQUE NOT NULL COLLATE NOCASE)`
- `rooms(id INTEGER PK, name TEXT UNIQUE NOT NULL COLLATE NOCASE)`
- `halaqahs(id INTEGER PK, name TEXT UNIQUE NOT NULL COLLATE NOCASE, ustadz_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL)`
- `santri(id INTEGER PK, nis TEXT UNIQUE NOT NULL, full_name TEXT NOT NULL, gender TEXT NOT NULL CHECK(gender IN ('L','P')), birth_date TEXT, address TEXT, class_id INTEGER REFERENCES classes(id) ON DELETE RESTRICT, room_id INTEGER REFERENCES rooms(id) ON DELETE RESTRICT, halaqah_id INTEGER REFERENCES halaqahs(id) ON DELETE RESTRICT, status TEXT NOT NULL DEFAULT 'aktif' CHECK(status IN ('aktif','lulus','keluar')), entry_date TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)`
- `guardians(id INTEGER PK, full_name TEXT NOT NULL, wa_number TEXT UNIQUE, wa_status TEXT NOT NULL DEFAULT 'belum' CHECK(wa_status IN ('belum','menunggu','terdaftar','berhenti')), opt_in_method TEXT, opt_in_at TEXT, created_at TEXT NOT NULL)`
- `santri_guardians(santri_id INTEGER REFERENCES santri(id) ON DELETE CASCADE, guardian_id INTEGER REFERENCES guardians(id) ON DELETE CASCADE, relation TEXT NOT NULL, is_primary INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(santri_id, guardian_id))`, ditambah `CREATE UNIQUE INDEX one_primary_guardian ON santri_guardians(santri_id) WHERE is_primary = 1`
- `import_mappings(signature TEXT PK, mapping TEXT NOT NULL, updated_at TEXT NOT NULL)`

Waktu disimpan sebagai teks RFC 3339 UTC. Tanggal disimpan sebagai `YYYY-MM-DD`.

---

### Task 1: Kerangka program, folder data, database, dan aset

**Files:**
- Create: `Cargo.toml`, `src/main.rs`, `src/config.rs`, `src/db.rs`, `src/app.rs`, `src/error.rs`, `src/assets.rs`, `migrations/0001_init.sql`, `static/htmx.min.js`, `static/app.css`, `templates/layout.html`, `.gitignore`, `README.md`
- Test: `tests/common/mod.rs`, `tests/t01_skeleton.rs`

**Interfaces:**
- Produces:
  - `config::DataDir::new(root: PathBuf) -> DataDir` dengan field `root, db_path, uploads, backups, config_file`; `DataDir::ensure() -> anyhow::Result<()>` membuat folder.
  - `config::Config { port: u16 }` dan `config::load_or_create(&DataDir) -> anyhow::Result<Config>`.
  - `db::connect(path: &Path) -> anyhow::Result<SqlitePool>`: membuat file kalau belum ada, mengatur pragma sesuai Global Constraints, lalu menjalankan `sqlx::migrate!()`.
  - `app::AppState { pool: SqlitePool, data_dir: Arc<DataDir> }` (Clone) dan `app::build_router(state: AppState) -> Router`.
  - `error::AppError`, dengan varian `NotFound`, `Forbidden`, `BadRequest(String)`, `Internal(anyhow::Error)`, plus `From<sqlx::Error>` dan `From<anyhow::Error>`. Semua varian menghasilkan halaman HTML berbahasa Indonesia.
  - `tests/common/mod.rs` menyediakan `TestApp::new().await` (folder sementara dan database file), `TestApp::get(path)`, `TestApp::post_form(path, &[(k,v)])` yang mengembalikan `TestResponse { status, headers, body: String }`, dan menyimpan cookie antar-request.

- [ ] **Step 1: Write the failing tests** di `tests/t01_skeleton.rs`
  - `health_returns_ok`: `GET /health` → 200, body `"ok"`.
  - `data_dir_created_with_db_and_folders`: setelah `TestApp::new()`, ada `data.db`, `uploads/`, `backups/`, `config.toml` dengan `port = 8080`.
  - `migrations_applied`: kueri `SELECT count(*) FROM sqlite_master WHERE name='santri'` → 1.
  - `pragmas_set`: `PRAGMA journal_mode` → `wal`; `PRAGMA foreign_keys` → 1.
  - `static_htmx_served`: `GET /static/htmx.min.js` → 200, `content-type` diawali `text/javascript` atau `application/javascript`.
  - `concurrent_writes_do_not_fail` (Review Focus 1): 20 task tokio, masing-masing `INSERT INTO classes(name)` dengan nama berbeda lewat pool yang sama → semuanya `Ok`, jumlah baris 20.
- [ ] **Step 2:** Jalankan `cargo test --test t01_skeleton`. Expected: gagal compile atau FAIL.
- [ ] **Step 3: Implementasi.**
  - `main.rs`:
    - parse CLI;
    - `DataDir` bawaan = folder program (`std::env::current_exe()?.parent()`) + `data`;
    - jalankan server di `0.0.0.0:<port>`;
    - kecuali ada `--no-browser`, buka `http://127.0.0.1:<port>/` dengan `webbrowser`;
    - cetak alamat LAN ke konsol.
  - `layout.html`: `<meta name="viewport" content="width=device-width, initial-scale=1">`, memuat `/static/app.css` dan `/static/htmx.min.js`.
  - htmx: unduh rilis 2.x terbaru dari unpkg ke `static/htmx.min.js` saat membuat file ini, lalu catat versinya di README.
- [ ] **Step 4:** `cargo test --test t01_skeleton` → PASS. `cargo clippy -- -D warnings` → bersih.
- [ ] **Step 5: Commit** — `git add -A && git commit -m "feat: kerangka program, folder data, database SQLite, aset statis"`

### Task 2: Password, sesi, dan penjaga peran

**Files:**
- Create: `src/auth/mod.rs`, `src/auth/password.rs`, `src/auth/session.rs`, `src/auth/routes.rs`, `templates/login.html`, `templates/home.html`
- Modify: `src/app.rs` (rute `/login`, `/logout`, `/`)
- Test: `tests/t02_auth.rs`

**Interfaces:**
- Consumes: `AppState`, `AppError`, `TestApp`.
- Produces:
  - `auth::Role` (enum `Admin, Bendahara, Ustadz`, dengan `as_str()` dan `FromStr` memakai nilai di tabel).
  - `auth::password::{hash(&str) -> anyhow::Result<String>, verify(&str, &str) -> bool}`.
  - `auth::session::{create(pool, user_id) -> anyhow::Result<String /*token*/>, lookup(pool, token) -> anyhow::Result<Option<CurrentUser>>, destroy(pool, token)}`. Token berupa 32 byte acak dalam base64url. Yang disimpan di database hanya hash SHA-256-nya.
  - Extractor `auth::CurrentUser { id: i64, username: String, full_name: String, roles: Vec<Role> }` dengan `has(Role) -> bool`. Tanpa sesi yang valid: request halaman di-redirect `303` ke `/login`, request htmx (header `HX-Request`) mendapat `401`.
  - `auth::require(user: &CurrentUser, any_of: &[Role]) -> Result<(), AppError>`, mengembalikan `Forbidden` kalau tidak punya peran yang diminta.
  - Helper uji `TestApp::create_user(username, password, roles: &[&str]) -> i64` dan `TestApp::login(username, password)`.

- [ ] **Step 1: Write the failing tests**
  - `password_roundtrip`: `verify("rahasia123", &hash("rahasia123"))` true; `verify("salah", ..)` false.
  - `login_success_sets_cookie`: POST `/login` dengan kredensial benar → 303 ke `/`. Header `set-cookie` berisi `sid=`, `HttpOnly`, `SameSite=Lax`, dan **tidak** berisi `Secure`.
  - `login_wrong_password_shows_message`: → 200, body berisi `Username atau password salah`.
  - `inactive_user_cannot_login`: pengguna dengan `active=0` mendapat pesan yang sama.
  - `protected_page_redirects_to_login`: `GET /` tanpa cookie → 303 `location: /login`.
  - `session_expires_after_7_days_idle`: set `last_seen_at` ke 8 hari lalu → `GET /` di-redirect ke `/login`.
  - `session_expires_after_30_days_absolute`: `created_at` 31 hari lalu, `last_seen_at` sekarang → di-redirect.
  - `logout_destroys_session`: POST `/logout` → cookie lama tidak berlaku lagi.
  - `home_shows_menu_by_role`: login sebagai `ustadz` → body tidak berisi `Pengguna`. Login sebagai `admin` → body berisi `Pengguna`.
- [ ] **Step 2:** `cargo test --test t02_auth` → FAIL.
- [ ] **Step 3: Implementasi** sesuai Interfaces dan Global Constraints. Setiap request yang lolos `lookup` memperbarui `last_seen_at`, paling sering sekali per menit.
- [ ] **Step 4:** `cargo test --test t02_auth` → PASS.
- [ ] **Step 5: Commit** — `feat: login, sesi, dan penjaga peran`

### Task 3: Pembatasan percobaan login

**Files:**
- Create: `src/auth/rate_limit.rs`
- Modify: `src/auth/routes.rs`
- Test: `tests/t03_rate_limit.rs`

**Interfaces:**
- Produces: `rate_limit::check(pool, username, ip) -> anyhow::Result<bool /*diizinkan*/>` dan `rate_limit::record(pool, username, ip, success: bool)`.
- IP diambil dari header `CF-Connecting-IP` kalau request datang lewat tunnel, kalau tidak dari `ConnectInfo<SocketAddr>`. Router dijalankan dengan `into_make_service_with_connect_info`. TestApp bisa mengisi IP tiruan.

- [ ] **Step 1: Write the failing tests**
  - `five_failures_lock_username`: 5 login gagal untuk `admin` → percobaan ke-6, **walau passwordnya benar**, mendapat body `Terlalu banyak percobaan. Coba lagi dalam 15 menit.`
  - `lock_expires_after_15_minutes`: geser `attempted_at` semua percobaan menjadi 16 menit lalu → login benar berhasil.
  - `twenty_failures_lock_ip`: 20 kali gagal dari satu IP dengan username yang berbeda-beda → percobaan berikutnya dari IP itu ditolak, sedangkan IP lain tetap bisa.
  - `success_does_not_count`: 4 gagal, 1 berhasil, 1 gagal → tidak terkunci, karena yang dihitung hanya kegagalan dalam 15 menit.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.**
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: batasi percobaan login`

### Task 4: Wizard pertama kali dan halaman awal dengan kode QR

**Files:**
- Create: `src/setup/routes.rs`, `templates/setup.html`
- Modify: `src/app.rs` (middleware pengalih ke setup), `templates/home.html`
- Test: `tests/t04_setup.rs`

**Interfaces:**
- Consumes: `password::hash`, `session::create`.
- Produces: `setup::is_done(pool) -> anyhow::Result<bool>`, bernilai true kalau baris `pondok_profile` id=1 sudah ada.
- Halaman awal menampilkan `lan_url: String` (dari `local_ip_address::local_ip()`, atau `http://localhost:<port>` kalau gagal) dan QR berupa SVG inline dari crate `qrcode`.

Wizard di Rencana 1 hanya mengisi nama pondok, alamat, logo (opsional, disimpan di `uploads/logo.<ext>`, maksimal 1 MB, png/jpg), dan akun admin pertama. Rekening bank ditambahkan di Rencana 2, dan mode WA di Rencana 4.

- [ ] **Step 1: Write the failing tests**
  - `fresh_install_redirects_everything_to_setup`: `GET /` dan `GET /login` → 303 ke `/setup`. Pengecualiannya `/static/*` dan `/health`.
  - `setup_creates_profile_and_admin_and_logs_in`: POST `/setup` dengan `pondok_name=Pondok Al-Hikmah, address=..., username=admin, full_name=Ustadz Ahmad, password=rahasia123, password_confirm=rahasia123` → 303 ke `/`. Baris `pondok_profile` ada, pengguna `admin` punya peran `admin`, dan cookie sesi terpasang.
  - `setup_validates`: password kurang dari 8 karakter → body `Password minimal 8 karakter`. Konfirmasi tidak sama → `Konfirmasi password tidak sama`. Nama pondok kosong → `Nama pondok wajib diisi`.
  - `setup_closed_after_done`: setelah setup, `GET /setup` → 303 ke `/`, dan POST `/setup` → 403.
  - `home_shows_lan_address_and_qr`: body berisi `http://` dan `<svg`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.**
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: wizard pertama kali dan halaman awal dengan QR`

### Task 5: Pengelolaan pengguna dan log aktivitas

**Files:**
- Create: `src/audit.rs`, `src/users/mod.rs`, `src/users/routes.rs`, `templates/users/list.html`, `templates/users/form.html`
- Test: `tests/t05_users.rs`

**Interfaces:**
- Produces:
  - `audit::log(pool, actor: Option<i64>, action: &str, entity: &str, entity_id: Option<i64>, detail: serde_json::Value) -> anyhow::Result<()>`. Nilai `action` berupa `create | update | delete | deactivate | reset_password | import`.
  - Rute admin: `GET /pengguna`, `GET|POST /pengguna/baru`, `GET|POST /pengguna/{id}`, `POST /pengguna/{id}/reset-password`, `POST /pengguna/{id}/nonaktifkan`.
  - `users::list_ustadz(pool) -> Vec<(i64, String)>` untuk pilihan ustadz di halaqah (Task 6).

- [ ] **Step 1: Write the failing tests**
  - `non_admin_forbidden`: login sebagai `bendahara` → `GET /pengguna` 403.
  - `create_user_with_multiple_roles`: buat `ust_budi` dengan peran ustadz + bendahara → keduanya tersimpan, dan `audit_log` mendapat baris `create`/`user`.
  - `duplicate_username_rejected`: `Ust_Budi` (beda huruf besar-kecil) → body `Username sudah dipakai`.
  - `reset_password_invalidates_sessions`: semua sesi pengguna itu dihapus.
  - `deactivate_logs_out_user`: pengguna yang dinonaktifkan tidak bisa membuka `/` dengan cookie lamanya.
  - `cannot_remove_last_admin` (Review Focus 5): menonaktifkan admin aktif terakhir, atau mencabut peran admin dari admin aktif terakhir → body `Minimal harus ada satu admin aktif`, dan data tidak berubah.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.**
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: pengelolaan pengguna dan log aktivitas`

### Task 6: Tahun ajaran, kelas, kamar, halaqah

**Files:**
- Create: `src/master/mod.rs`, `src/master/routes.rs`, `templates/master/list.html`, `templates/master/form.html`
- Test: `tests/t06_master.rs`

**Interfaces:**
- Consumes: `audit::log`, `users::list_ustadz`.
- Produces:
  - Rute (hanya admin): `/kelas`, `/kamar`, `/halaqah`, `/tahun-ajaran`, masing-masing punya daftar, `baru`, `{id}` (ubah), dan `{id}/hapus`.
  - `master::{list_classes, list_rooms, list_halaqahs}(pool) -> Vec<(i64, String)>`.
  - `master::find_or_create(pool, kind: MasterKind, name: &str) -> anyhow::Result<i64>`, dengan `MasterKind { Class, Room, Halaqah }`. Dipakai oleh fitur impor.

- [ ] **Step 1: Write the failing tests**
  - `crud_class`: buat `1 Wustha`, ubah jadi `1A Wustha`, hapus (belum dipakai) → berhasil, dan tercatat di audit.
  - `duplicate_name_case_insensitive`: `1a wustha` ditolak dengan `Nama sudah ada`.
  - `delete_in_use_rejected` (Review Focus 4): kelas yang masih dipakai satu santri → hapus ditolak dengan `Tidak bisa dihapus: masih dipakai 1 santri`, status 200, dan baris tetap ada. Lakukan uji yang sama untuk kamar dan halaqah.
  - `halaqah_with_ustadz`: halaqah disimpan bersama `ustadz_user_id`. Pengguna tanpa peran ustadz tidak muncul di pilihan.
  - `only_one_active_academic_year`: mengaktifkan tahun `2026/2027` membuat tahun lain nonaktif.
  - `academic_year_dates_valid`: tanggal selesai sebelum tanggal mulai → `Tanggal selesai harus setelah tanggal mulai`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.** Pengecekan "masih dipakai" dilakukan dengan `COUNT` sebelum `DELETE`. Constraint RESTRICT tetap dipasang sebagai pengaman kedua.
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: data kelas, kamar, halaqah, dan tahun ajaran`

### Task 7: Data santri dan batas akses ustadz

**Files:**
- Create: `src/santri/mod.rs`, `src/santri/routes.rs`, `templates/santri/{list,form,detail}.html`
- Test: `tests/t07_santri.rs`

**Interfaces:**
- Consumes: `master::list_*`, `audit::log`, `CurrentUser`.
- Produces:
  - `santri::Santri` (FromRow, berisi semua kolom tabel `santri` ditambah `class_name`, `room_name`, `halaqah_name` hasil join).
  - `santri::SantriFilter { q: Option<String>, class_id, room_id, halaqah_id: Option<i64>, status: Option<String>, page: u32 }`.
  - `santri::search(pool, &CurrentUser, &SantriFilter) -> anyhow::Result<(Vec<Santri>, u64 /*total*/)>`, 50 baris per halaman.
  - `santri::visible_to(pool, &CurrentUser, santri_id) -> anyhow::Result<bool>`. Fungsi ini **wajib dipakai** di Rencana 2–4 setiap kali membuka satu santri.
  - Rute: `/santri` (daftar dan filter; htmx memperbarui tabel saat mengetik), `/santri/baru`, `/santri/{id}`, `/santri/{id}/ubah`, `POST /santri/pindah-kelas` (`ids[]`, `class_id`).
  - Hak akses: admin bisa semuanya. Bendahara bisa melihat semua santri tapi tidak bisa mengubah. Ustadz hanya bisa melihat santri di halaqah dengan `ustadz_user_id` = dirinya.

- [ ] **Step 1: Write the failing tests**
  - `create_santri_valid`: NIS `00123` tersimpan persis `00123`, status bawaan `aktif`.
  - `nis_unique`: NIS ganda → `NIS sudah dipakai`.
  - `required_fields`: nama atau jenis kelamin kosong → pesan `Nama wajib diisi` atau `Jenis kelamin wajib dipilih`.
  - `search_by_name_or_nis_case_insensitive`: `muhammad` menemukan `Muhammad Faqih`, dan `0012` menemukan NIS `00123`.
  - `filter_by_class_and_status` dan `pagination_50_per_page` (dengan 120 santri: halaman 3 berisi 20).
  - `ustadz_sees_only_own_halaqah`: ustadz A tidak melihat santri halaqah B di daftar, dan `GET /santri/{id_B}` → 403.
  - `bendahara_cannot_edit`: `POST /santri/{id}/ubah` → 403.
  - `bulk_move_class`: 3 santri dipindah ke kelas baru, dan setiap perubahan tercatat di audit.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.**
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: data santri dengan pencarian, filter, dan batas akses ustadz`

### Task 8: Data wali, nomor WA, dan kontak utama

**Files:**
- Create: `src/wali/mod.rs`, `src/wali/phone.rs`, `src/wali/routes.rs`, `templates/wali/form.html`
- Modify: `templates/santri/detail.html` (bagian daftar wali)
- Test: `tests/t08_wali.rs`

**Interfaces:**
- Produces:
  - `wali::phone::normalize(input: &str) -> Result<String, PhoneError>`.
    - Buang spasi, `-`, `.`, `(`, `)`, dan `+` di depan.
    - Awalan `0` diganti `62`. Awalan `8` diberi `62` di depan.
    - Hasil harus hanya digit, diawali `62`, dengan panjang 10–15 digit.
  - `wali::attach(pool, santri_id, guardian_id, relation: &str, is_primary: bool)`. Kalau `is_primary`, kontak utama yang lama di santri itu dilepas dalam satu transaksi.
  - `wali::Guardian` (FromRow, berisi semua kolom tabel `guardians`).
  - `wali::find_by_wa(pool, wa: &str) -> anyhow::Result<Option<Guardian>>`, dipakai di Rencana 4.
  - Rute (hanya admin): `/santri/{id}/wali/baru` (boleh memilih wali yang sudah ada lewat pencarian nomor WA atau nama, untuk kakak-adik), `/wali/{id}/ubah`, `POST /santri/{id}/wali/{gid}/utama`, `POST /santri/{id}/wali/{gid}/lepas`.
  - Pilihan `relation`: `Ayah`, `Ibu`, `Wali lain`.

- [ ] **Step 1: Write the failing tests** (Review Focus 2)
  - `normalize_variants`: `0812-3456-7890`, `+62 812 3456 7890`, `62812.3456.7890`, `(0812) 34567890`, dan `81234567890` semuanya → `6281234567890`.
  - `normalize_rejects`: `12345` → `TooShort`, `0812abc` → `InvalidChars`, `+1 555 0100 222` → `NotIndonesian`, dan 17 digit → `TooLong`. Di form, error ini tampil sebagai `Nomor WA tidak valid`.
  - `first_guardian_becomes_primary`: wali pertama yang ditambahkan otomatis menjadi kontak utama.
  - `switch_primary`: mengganti kontak utama → tetap tepat satu baris `is_primary=1` untuk santri itu.
  - `sibling_shares_guardian`: dua santri dengan nomor WA wali yang sama → hanya ada satu baris `guardians`, terhubung ke keduanya.
  - `duplicate_wa_offers_existing`: membuat wali baru dengan nomor yang sudah ada → tidak membuat baris baru, melainkan menghubungkan wali yang sudah ada dan menampilkan pemberitahuan `Nomor ini sudah terdaftar atas nama <nama>, wali dihubungkan`.
  - `detaching_primary_promotes_next`: melepas kontak utama → wali tersisa yang paling lama menjadi kontak utama. Kalau tidak ada wali tersisa, tidak terjadi apa-apa.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.**
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: data wali, normalisasi nomor WA, dan kontak utama`

### Task 9: Membaca file impor (CSV dan XLSX)

**Files:**
- Create: `src/import/mod.rs`, `src/import/parse.rs`
- Test: `tests/t09_import_parse.rs`, `tests/fixtures/{santri_koma.csv, santri_titikkoma_bom.csv, santri.xlsx}`

**Interfaces:**
- Produces:
  - `import::parse::RawTable { headers: Vec<String>, rows: Vec<Vec<String>> }`.
  - `import::parse::read(bytes: &[u8], filename: &str) -> Result<RawTable, ImportError>`, dipilih berdasarkan ekstensi `.csv`, `.xlsx`, atau `.xls`.
  - `RawTable::signature() -> String`: SHA-256 dari header yang sudah di-trim, diubah ke huruf kecil, dan digabung dengan `|`.

- [ ] **Step 1: Write the failing tests** (Review Focus 3)
  - `csv_comma`: header dan 3 baris terbaca.
  - `csv_semicolon_with_bom`: pemisah `;` terdeteksi otomatis (dari baris header: `;` dipakai kalau jumlahnya lebih banyak daripada `,`), dan BOM dibuang dari header pertama.
  - `nis_leading_zero_kept`: sel `00123` tetap `00123`.
  - `xlsx_numeric_cells_as_text`: NIS angka `12345` di xlsx → `"12345"`, bukan `"12345.0"`. Angka desimal sungguhan tetap apa adanya.
  - `xlsx_date_cell_to_iso`: sel tanggal Excel → `YYYY-MM-DD`.
  - `empty_rows_skipped`, `file_too_large` (> 5 MB → `ImportError::TooLarge`, pesan `File terlalu besar (maksimal 5 MB)`), dan `unsupported_extension` (`.pdf` → `Format file tidak didukung. Gunakan CSV atau Excel (.xlsx)`).
  - `signature_stable`: header `NIS ;Nama` dan `nis;nama` menghasilkan signature yang sama.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.** Fixture `.xlsx` dibuat sekali dengan crate `rust_xlsxwriter`, dijalankan dari test helper yang di-`#[ignore]`, lalu file hasilnya di-commit.
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat: membaca file impor CSV dan Excel`

### Task 10: Pencocokan kolom, pratinjau, dan menyimpan impor

**Files:**
- Create: `src/import/validate.rs`, `src/import/routes.rs`, `templates/import/{upload,mapping,preview,done}.html`, `static/templat-impor-santri.csv`
- Test: `tests/t10_import_flow.rs`

**Interfaces:**
- Consumes: `RawTable`, `wali::phone::normalize`, `wali::attach`, `master::find_or_create`, `audit::log`.
- Produces:
  - Kolom sistem yang bisa dicocokkan, sebagai `import::Field` dengan label Indonesia: `nis*`, `nama*`, `jenis_kelamin*`, `tanggal_lahir`, `alamat`, `kelas`, `kamar`, `halaqah`, `tanggal_masuk`, `nama_wali`, `hubungan_wali`, `wa_wali`. Tanda `*` berarti wajib.
  - `import::validate::validate(table: &RawTable, mapping: &HashMap<Field, usize>, pool) -> Vec<RowResult>`, dengan `RowResult { row_no: usize, values: ..., errors: Vec<String> }`.
  - Rute (hanya admin):
    - `GET|POST /impor` untuk unggah. File sementara disimpan di `uploads/import-<uuid>`.
    - `GET|POST /impor/{id}/kolom` untuk pencocokan kolom. Kalau signature-nya cocok dengan `import_mappings`, isian terisi otomatis. Kalau tidak, ditebak dari nama header (`nis`/`no induk` → nis, `nama`/`nama santri` → nama, `jk`/`l/p`/`jenis kelamin` → jenis_kelamin, `no hp`/`wa`/`whatsapp`/`hp wali` → wa_wali, dan seterusnya).
    - `GET /impor/{id}/pratinjau`.
    - `POST /impor/{id}/simpan`.
  - `GET /static/templat-impor-santri.csv`.

Aturan nilai:
- `jenis_kelamin`: `L`, `P`, `Laki-laki`, `Perempuan`, `Putra`, `Putri`, tanpa membedakan huruf besar-kecil.
- Tanggal: `YYYY-MM-DD`, `DD/MM/YYYY`, `DD-MM-YYYY`, atau nomor seri Excel.
- `kelas`, `kamar`, `halaqah`: dibuat kalau belum ada.
- `wa_wali`: dinormalisasi. Kalau `nama_wali` ada tapi WA kosong, wali tetap dibuat tanpa nomor.
- NIS yang **sudah ada di database: baris dilewati** dan dilaporkan. Impor di Rencana 1 tidak memperbarui data lama.

- [ ] **Step 1: Write the failing tests**
  - `mapping_guessed_from_headers`: header `No Induk;Nama Santri;L/P;HP Wali` → tebakan terisi untuk keempat kolom.
  - `mapping_remembered`: setelah impor pertama disimpan, file kedua dengan header yang sama langsung terisi dari `import_mappings`.
  - `preview_flags_errors`: baris dengan NIS ganda di dalam file, NIS yang sudah ada di database, jenis kelamin `X`, WA `12345`, dan tanggal `31/02/2010` masing-masing mendapat pesan error di nomor barisnya. Baris yang valid ditandai `Siap`.
  - `required_mapping_missing`: tanpa memetakan `nis` → `Kolom NIS wajib dipilih`.
  - `commit_imports_valid_rows_only`: dari 5 baris dengan 2 error, tersimpan 3 santri, kelas yang belum ada dibuat, wali dihubungkan sebagai kontak utama, halaman selesai berisi `3 santri diimpor, 2 baris dilewati`, dan audit mencatat satu baris `import`.
  - `commit_is_atomic`: kalau terjadi error database di tengah penyimpanan, tidak ada satu baris pun yang tersimpan (pakai satu transaksi).
  - `temp_file_deleted_after_commit`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implementasi.**
- [ ] **Step 4:** PASS. Lalu jalankan semua: `cargo test`, `cargo clippy -- -D warnings`, dan `cargo fmt --check`.
- [ ] **Step 5: Commit** — `feat: impor santri dan wali dengan pencocokan kolom dan pratinjau`

### Task 11: Uji manual menyeluruh di browser

**Files:**
- Create: `tests/e2e/smoke.mjs` (Playwright, dijalankan manual dan di CI)

- [ ] **Step 1:** `cargo build --release`, lalu jalankan `target/release/openrustsimponpes --data-dir <temp> --no-browser`.
- [ ] **Step 2:** Skrip Playwright di viewport 360×740:
  1. Selesaikan wizard.
  2. Buat pengguna ustadz.
  3. Buat kelas, kamar, dan halaqah.
  4. Impor `tests/fixtures/santri_titikkoma_bom.csv`.
  5. Buka detail santri dan tambah wali.
  6. Login sebagai ustadz dan pastikan hanya santri halaqahnya yang terlihat.

  Ambil tangkapan layar setiap halaman ke `target/screenshots/`.
- [ ] **Step 3:** Pastikan tidak ada scroll horizontal di semua halaman (`document.documentElement.scrollWidth <= 360`).
- [ ] **Step 4:** Ukuran file program release dicatat di README, dengan target ≤ 25 MB.
- [ ] **Step 5: Commit** — `test: uji menyeluruh di browser untuk fondasi dan data induk`
