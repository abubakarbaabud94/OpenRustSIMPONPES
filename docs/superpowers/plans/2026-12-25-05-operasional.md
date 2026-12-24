# Rencana 5: Operasional — Rencana Implementasi

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Pondok bisa memasang program sebagai layanan di Windows atau Linux, punya backup harian yang bisa dipulihkan lewat halaman web, memperbarui program dengan aman, dan membuka webhook ke internet lewat tunnel.

**Architecture:**
- `src/server.rs` memegang seluruh siklus hidup server: kunci folder data → terapkan pemulihan yang tertunda → buka database → layani → berhenti dengan rapi. Pemulihan memakai "mulai ulang di dalam proses": siklus yang sama diulang tanpa mematikan program, jadi cara kerjanya sama di konsol, systemd, dan Windows Service.
- `src/backup/` membuat salinan konsisten dengan `VACUUM INTO`, membungkusnya jadi zip, dan memvalidasi serta menerapkan pemulihan.
- `src/service/` berisi perintah `install-service` per sistem operasi. `src/tunnel/` berisi halaman akses dari luar dan pemeriksanya.
- Tidak ada migrasi baru. Pengaturan disimpan di `app_settings`; daftar backup dibaca dari folder.

**Tech Stack:** crate baru `windows-service` (hanya target Windows) dan `tokio-util` (`CancellationToken`, `io`). Zip memakai crate `zip` yang sudah ada. GitHub Actions untuk uji dan rilis.

**Spec:** `docs/superpowers/specs/2026-12-14-openrustsimponpes-mvp-design.md` bagian 11 (seluruhnya), 5 (rilis, akses jaringan, folder data), 2 (anti-sasaran), dan 13.

**Di luar rencana ini (Plan 6):** halaman "Mulai", mode demo, simulator WA, tutorial lengkap.

## Global Constraints

Semua Global Constraints Plan 1–4 tetap berlaku. Tambahan:

- Migrasi `0001`–`0004` **tidak boleh diubah**, dan rencana ini tidak menambah migrasi.
- **Isi backup:**
  - Backup otomatis (`harian`, `migrasi`, `pemulihan`) berisi `data.db` dan `manifest.json`. Foto disalin sekali saja ke `backups/uploads/` (cermin; tidak pernah dihapus), karena foto tidak pernah berubah setelah disimpan.
  - Backup lengkap (tombol unduh) berisi `data.db`, `manifest.json`, dan seluruh `uploads/`.
  - File sementara impor (`uploads/import-*`) tidak pernah ikut.
- **Nama file:** `openrustsimponpes-YYYYMMDD-HHMMSS-<jenis>.zip`, waktu lokal pondok, jenis `harian`, `migrasi`, `pemulihan`, atau `lengkap`. File ditulis sebagai `*.tmp`, di-`sync_all`, lalu diganti namanya. Hanya nama yang persis cocok pola ini yang boleh didaftar, diunduh, atau dihapus program.
- **Penyimpanan:** 30 `harian`, 5 `migrasi`, dan 5 `pemulihan` terakhir. Yang lama dihapus hanya setelah yang baru berhasil.
- **manifest.json:** `{"app":"openrustsimponpes","app_version":…,"created_at":<RFC 3339 UTC>,"migration":<versi migrasi terakhir>,"kind":…}`.
- Semua halaman dan rute baru hanya untuk **admin**, kecuali jawaban pemeriksaan tunnel di `/wa/webhook` dan `/health`.
- Kerja file, zip, dan hash dijalankan di `spawn_blocking` dan dialirkan; tidak ada berkas backup yang dimuat utuh ke memori.
- Backup memuat data pribadi, token, dan App Secret. Halaman backup wajib menulis: "File backup berisi data santri dan token WhatsApp. Simpan di tempat yang aman."
- PIN dua langkah tidak pernah disimpan, dicatat di log, atau masuk audit.
- Uji tidak pernah menghubungi Meta, Cloudflare, atau alamat internet lain, dan tidak pernah memasang layanan di mesin pengembang. Pemasangan layanan sungguhan hanya diuji di runner GitHub Actions.
- Modul Windows wajib lolos `cargo check --target x86_64-pc-windows-msvc` atau dibuktikan di CI; laporan menyebut mana yang benar-benar dijalankan.

## Review Focus

1. **Listrik padam di tengah backup atau pemulihan** → saat menyala lagi, database lama atau hasil pemulihan utuh, tidak pernah campuran. (Task 2, 4)
2. **Flashdisk tercabut atau disk penuh** → backup utama tetap jalan, kegagalan terlihat di Beranda, backup lama tidak terhapus. (Task 2, 3)
3. **Pemulihan backup lama** → pesan WA yang sudah terkirim tidak terkirim lagi ke wali. (Task 4)
4. **File salah diunggah: bukan zip, zip rusak, atau dari versi program yang lebih baru** → ditolak dengan penjelasan, data sekarang tidak tersentuh. (Task 4)
5. **Program dibuka dua kali (klik ganda saat layanan sudah jalan)** → tidak ada dua proses di folder data yang sama; browser dibuka ke yang sudah jalan. (Task 1)

## File yang dibuat atau diubah

| File | Tanggung jawab |
|---|---|
| `src/server.rs` | Siklus hidup server, sinyal berhenti, mulai ulang |
| `src/lock.rs` | Kunci folder data |
| `src/backup/{mod,archive,restore,routes}.rs` | Buat dan pangkas; baca/tulis zip; validasi dan terapkan; halaman |
| `src/service/{mod,linux,windows}.rs` | `install-service`, `uninstall-service` |
| `src/tunnel/{mod,routes}.rs` | Alamat publik dan pemeriksaan |
| `src/wa/{transport,routes,settings}.rs` | Pendaftaran nomor dan webhook ke Meta |
| `templates/{backup,tunnel}/*.html`, `templates/{layout,home}.html` | Tampilan |
| `.github/workflows/{ci,release}.yml` | Uji dan rilis |
| `docs/operasional.md` | Panduan |

---

### Task 1: Siklus hidup server dan berhenti dengan rapi

**Files:** Create `src/server.rs`, `src/lock.rs`, `tests/t30_server.rs`. Modify `src/main.rs`, `src/lib.rs`, `src/app.rs`, `src/finance/scheduler.rs`, `src/wa/worker.rs`, `src/wa/webhook.rs`, `tests/common/mod.rs`.

**Interfaces — Produces:**
```rust
// server.rs
pub struct ServeOptions { pub data_dir: PathBuf, pub port: Option<u16>, pub open_browser: bool }
/// Berjalan sampai `stop` dibatalkan. Mengulang siklus saat mulai ulang diminta.
pub async fn run(options: ServeOptions, stop: CancellationToken) -> anyhow::Result<()>;
#[derive(Clone)] pub struct Lifecycle { /* stop siklus ini + penanda mulai ulang */ }
impl Lifecycle { pub fn stopping(&self) -> &CancellationToken; pub fn request_restart(&self); }
// lock.rs
pub fn acquire(data_dir: &DataDir) -> Result<DataLock, LockError>;   // LockError::Held | Io
// AppState mendapat: pub lifecycle: Lifecycle
// scheduler::spawn(pool, stop: CancellationToken) -> JoinHandle<()>
// worker::spawn(state) -> JoinHandle<()>
```

Keputusan:
- Urutan satu siklus: kunci (sekali per proses) → soket port (dibuka sekali, `try_clone` per siklus) → `db::connect` → tugas latar → layani. Saat berhenti: tidak menerima permintaan baru, tunggu permintaan berjalan maksimal 10 detik, tunggu tugas latar maksimal 45 detik, `pool.close()`.
- Pekerja WA menyelesaikan pesan yang **sedang** dikirim beserta pencatatan hasilnya, lalu berhenti sebelum pesan berikutnya. Unduhan foto di `webhook.rs` dilacak dengan `TaskTracker` dan ikut ditunggu.
- Kunci memakai `std::fs::File::try_lock` pada `kunci` di folder data. Kalau terkunci dan `http://127.0.0.1:<port>/health` menjawab `ok`: buka browser ke sana (bila `open_browser`), cetak "Program sudah berjalan.", keluar dengan kode 0. Selain itu galat "Folder data sedang dipakai program lain."
- Sinyal: Ctrl+C di semua sistem, SIGTERM di Unix. Sinyal kedua mematikan langsung.

- [ ] **Step 1: Tulis uji gagal** di `t30_server.rs`:
  - `stop_ends_the_server_and_releases_the_port`: `run` selesai `Ok` dalam 5 detik setelah `stop.cancel()`; port bisa dibuka lagi.
  - `restart_serves_again_on_the_same_port`: setelah `request_restart()`, `/health` menjawab `ok` lagi tanpa `run` selesai.
  - `second_instance_is_refused`: `acquire` kedua pada folder yang sama → `LockError::Held`; setelah `DataLock` di-drop → berhasil.
  - `a_message_being_sent_is_finished_before_stopping`: `Transport` uji yang menunggu 500 ms; batalkan di tengah; baris pertama `terkirim`, baris kedua tetap `menunggu` dengan `attempts = 0`.
- [ ] **Step 2:** `cargo test --test t30_server` → GAGAL kompilasi (`server` belum ada).
- [ ] **Step 3: Implementasikan.** `main.rs` hanya mengurai argumen, memasang sinyal, dan memanggil `server::run`.
- [ ] **Step 4:** `cargo test` seluruhnya lolos; `tests/e2e/run.sh` tetap hijau.
- [ ] **Step 5: Commit** `feat: siklus hidup server dan berhenti dengan rapi`.

---

### Task 2: Mesin backup

**Files:** Create `src/backup/mod.rs`, `src/backup/archive.rs`, `tests/t31_backup.rs`. Modify `src/db.rs`, `src/finance/scheduler.rs`, `src/config.rs`, `src/server.rs`.

**Interfaces — Produces:**
```rust
pub enum Kind { Harian, Migrasi, Pemulihan, Lengkap }
pub struct Entry { pub name: String, pub kind: Kind, pub created: PrimitiveDateTime, pub bytes: u64 }
pub async fn create(pool: &SqlitePool, data_dir: &DataDir, kind: Kind, now: OffsetDateTime) -> anyhow::Result<PathBuf>;
pub async fn run_daily(pool: &SqlitePool, data_dir: &DataDir, now: OffsetDateTime) -> anyhow::Result<()>;
pub async fn status(pool: &SqlitePool) -> anyhow::Result<Status>; // last_ok, last_error, second_error, second_folder
pub fn list(data_dir: &DataDir) -> anyhow::Result<Vec<Entry>>;     // terbaru dulu
pub async fn set_second_folder(pool: &SqlitePool, actor: i64, folder: &str) -> Result<(), FolderError>;
// db.rs
pub async fn connect(data_dir: &DataDir) -> anyhow::Result<SqlitePool>; // menggantikan connect(path)
// config.rs: DataDir gains `tmp` = root/tmp, dikosongkan saat start
```

Keputusan:
- `run_daily` dipanggil di tiap putaran penjadwal (saat start dan tiap 60 menit). Backup dibuat kalau hari ini (zona pondok) belum ada `harian` yang berhasil dan wizard sudah selesai. Dengan begitu PC yang mati malam hari tetap punya backup harian.
- **Folder kedua** (opsional, `backup_second_folder`): folder utama selalu `data/backups/`, lalu file yang sama dan cermin foto disalin ke folder kedua. Gagal menyalin tidak menggagalkan backup utama, tetapi tercatat di `backup_second_error`. Folder yang belum tersedia tidak dibuat ulang: kalau folder induknya hilang (flashdisk dicabut), itu galat, bukan `create_dir_all`. Jalur harus absolut, bukan di dalam folder data, dan diuji tulis saat disimpan.
- **Sebelum migrasi:** kalau database sudah berisi `_sqlx_migrations` dan ada migrasi yang belum dijalankan, buat backup `migrasi` dulu. Kalau backup itu gagal, program **tidak** melanjutkan migrasi dan berhenti dengan pesan jelas. Kalau versi database lebih baru dari program: "Database ini dibuat oleh versi program yang lebih baru. Pakai program versi terbaru."
- `VACUUM INTO` ke `data/tmp/`, lalu `PRAGMA quick_check` pada hasilnya sebelum dizip.

- [ ] **Step 1: Tulis uji gagal:**
  - `daily_backup_opens_and_has_the_data`: ekstrak `data.db` dari zip; jumlah santri sama; `manifest.migration == 4`.
  - `once_per_local_day`: dua panggilan di hari yang sama → 1 file; 23:30 dan 00:30 WIB → 2 file.
  - `keeps_the_last_30`: 31 hari → 30 file, yang tertua hilang; `migrasi` dan file asing di folder tidak tersentuh.
  - `photos_are_mirrored_once_and_never_removed`: hapus foto dari `uploads/` → tetap ada di cermin.
  - `full_backup_has_photos_but_no_import_files`.
  - `missing_second_folder_does_not_stop_the_main_backup`: file utama ada, `second_error` terisi, folder tidak dibuat.
  - `failed_backup_removes_nothing_and_leaves_no_tmp`: buat `backups/` tidak bisa ditulis (ganti dengan berkas) → galat, `last_error` terisi.
  - `backup_before_migration`: buat database dengan hanya migrasi 1–3 → `connect` membuat satu `migrasi` yang isinya versi 3, dan database menjadi versi 4. Database baru kosong → tidak ada backup.
  - `backup_while_writing`: 200 INSERT paralel selama `create` → tidak ada `SQLITE_BUSY`, `integrity_check` = `ok`.
  - `newer_database_is_refused_with_a_clear_message`.
- [ ] **Step 2:** `cargo test --test t31_backup` → GAGAL kompilasi.
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** Uji lolos. Catat di laporan waktu dan ukuran untuk 2.000 santri / 300.000 setoran (release).
- [ ] **Step 5: Commit** `feat: backup harian dan backup sebelum migrasi`.

---

### Task 3: Halaman backup

**Files:** Create `src/backup/routes.rs`, `templates/backup/index.html`, `tests/t32_backup_page.rs`. Modify `src/app.rs`, `src/auth/routes.rs`, `templates/{layout,home}.html`.

**Interfaces — Consumes:** Task 2. **Produces** rute: `GET /backup`, `GET /backup/lengkap` (unduh), `GET /backup/file/{name}`, `POST /backup/sekarang`, `POST /backup/folder`.

Keputusan:
- Menu admin "Backup". Halaman berisi: status terakhir, tombol **Unduh backup lengkap**, tombol **Buat backup sekarang** (jenis `harian`, boleh lebih dari satu sehari), folder kedua, dan daftar file (tanggal, jenis, ukuran, Unduh).
- Pada file otomatis tertulis: "Tanpa foto bukti transfer. Foto ada di folder backups/uploads."
- Backup lengkap ditulis ke `data/tmp/`, dialirkan, lalu dihapus walau unduhan putus.
- Beranda admin menampilkan peringatan: "Backup belum berhasil sejak <tanggal>" kalau `last_ok` lebih dari 48 jam atau belum pernah ada padahal program sudah dipasang lebih dari 48 jam; dan "Folder backup kedua tidak bisa ditulis" kalau `second_error` terisi.
- Unduhan dan perubahan folder masuk audit (`download`/`update`, entitas `backup`).

- [ ] **Step 1: Tulis uji gagal:** `only_admin` (bendahara dan ustadz → 403 di semua rute); `download_is_a_valid_zip` (header `Content-Disposition: attachment`, zip terbuka, `data/tmp/` kosong sesudahnya); `file_name_must_match` (`..%2Fdata.db`, `data.db`, nama tak dikenal → 404); `folder_errors_are_shown` (relatif, di dalam folder data, tidak ada); `home_warns_when_old` (49 jam → tampil; 47 jam → tidak).
- [ ] **Step 2:** `cargo test --test t32_backup_page` → GAGAL.
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** Uji lolos.
- [ ] **Step 5: Commit** `feat: halaman backup`.

---

### Task 4: Pemulihan

**Files:** Create `src/backup/restore.rs`, `templates/backup/pulihkan.html`, `tests/t33_restore.rs`. Modify `src/backup/routes.rs`, `src/server.rs`, `src/db.rs`, `templates/home.html`, `templates/wa/pengaturan.html`, `src/wa/routes.rs`.

**Interfaces — Produces:**
```rust
pub struct Summary { pub created: OffsetDateTime, pub app_version: String, pub pondok: String,
                     pub santri: i64, pub payments: i64, pub setoran: i64, pub photos: usize }
pub async fn stage(data_dir: &DataDir, zip: &Path) -> Result<Summary, RestoreError>;
pub fn confirm(data_dir: &DataDir) -> anyhow::Result<()>;                 // menulis penanda `siap`
pub async fn apply_pending(data_dir: &DataDir, now: OffsetDateTime) -> anyhow::Result<Option<Applied>>; // sebelum db::connect
```
Rute: `POST /backup/pulihkan` (unggah, dialirkan ke disk, maksimal 20 GB), `POST /backup/pulihkan/{name}` (dari daftar), `GET /backup/pulihkan` (ringkasan), `POST /backup/pulihkan/konfirmasi`, `POST /backup/pulihkan/batal`.

Keputusan:
- `stage` mengekstrak ke `data/restore/`. Entri yang diterima hanya `data.db`, `manifest.json`, dan `uploads/<jalur>` dengan komponen nama biasa (tanpa `..`, jalur absolut, `\`, `:` atau symlink). Total hasil ekstrak maksimal 40 GB, diperiksa saat menulis, bukan dari header.
- Validasi `data.db`: `integrity_check` = `ok`, `foreign_key_check` kosong, ada `pondok_profile` id 1, versi dan checksum `_sqlx_migrations` cocok dengan migrasi program. Versi lebih lama boleh (akan dimigrasi). Dibuka dengan `trusted_schema = OFF`; trigger atau view apa pun → ditolak, karena program tidak memakainya.
- Pada `data.db` yang disiapkan, dalam satu transaksi:
  - hapus semua `sessions`;
  - `wa_mode` = `manual`;
  - pesan `menunggu` → `gagal` dengan `last_error` "Dari backup yang dipulihkan. Mungkin sudah pernah terkirim.";
  - catat `backup_restored_at` dan `backup_restored_from`.
- Admin mengetik **PULIHKAN** untuk konfirmasi. Halaman menulis: "Semua data setelah <tanggal backup> akan hilang dari program."
- `confirm` diikuti `lifecycle.request_restart()`. Halaman jawaban memeriksa `/health` tiap 2 detik lalu menuju `/login`.
- `apply_pending`, urutan tahan listrik padam:
  1. kalau penanda `siap` tidak ada, hapus `restore/` dan selesai;
  2. buat backup `pemulihan` dari database sekarang (dilewati kalau sudah dibuat untuk penanda ini); gagal → batalkan pemulihan, data lama tetap dipakai, tampilkan sebabnya;
  3. salin foto dari `restore/uploads/` dan cermin `backups/uploads/` yang belum ada di `uploads/`; tidak ada foto yang dihapus atau ditimpa;
  4. checkpoint dan tutup database lama, hapus `-wal` dan `-shm`, lalu `rename` `restore/data.db` ke `data.db`;
  5. hapus `restore/`. Setiap langkah aman diulang; kalau `restore/data.db` sudah tidak ada, langkah 4 dianggap selesai.
- Beranda admin menampilkan sampai ditutup: "Data dipulihkan dari backup <tanggal>. WhatsApp dipindah ke mode Manual supaya pesan lama tidak terkirim ulang."
- Halaman pengaturan WA: menyimpan perpindahan manual → api saat ada pesan `menunggu` memerlukan centang "Kirim <n> pesan yang menunggu". Tanpa centang, penyimpanan ditolak dengan penjelasan dan tautan ke daftar pesan.

- [ ] **Step 1: Tulis uji gagal:**
  - `round_trip`: backup lengkap → ubah data dan hapus foto → pulihkan → data dan foto lama kembali; login dengan akun dari backup berhasil; sesi lama tidak berlaku.
  - `nothing_is_sent_after_restore`: backup mode api dengan 3 `menunggu` → setelah pulih, `tick` dan `generate_due` tidak mengirim apa pun; `FakeTransport::sent()` kosong.
  - `bad_files_are_refused`: teks, zip tanpa `data.db`, `data.db` terpotong, migrasi versi 99, checksum berbeda, entri `../x`, ada trigger → galat masing-masing, `data.db` sekarang tidak berubah satu byte pun.
  - `older_backup_is_migrated`: backup versi 3 → menjadi versi 4.
  - `crash_at_every_step`: untuk tiap batas langkah 2–5, hentikan di sana lewat parameter uji, lalu panggil `apply_pending` lagi → hasil akhir sama dan `integrity_check` = `ok`.
  - `unconfirmed_restore_is_forgotten_at_start`.
  - `restart_after_confirm`: lewat `server::run` sungguhan; `/health` kembali dan data berganti.
  - `switching_to_api_with_waiting_messages_needs_the_tick`.
- [ ] **Step 2:** `cargo test --test t33_restore` → GAGAL.
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** Uji lolos; seluruh `cargo test` lolos.
- [ ] **Step 5: Commit** `feat: pemulihan backup lewat halaman admin`.

---

### Task 5: Pasang sebagai layanan

**Files:** Create `src/service/{mod,linux,windows}.rs`, `tests/t34_service.rs`. Modify `src/main.rs`, `Cargo.toml`.

**Interfaces — Produces:** perintah `install-service`, `uninstall-service`, dan `run-service` (tersembunyi, hanya Windows). Fungsi murni yang diuji: `linux::unit(exe: &Path, data_dir: &Path, user: &str) -> anyhow::Result<String>`; `windows::{launch_arguments, firewall_arguments, grant_arguments}` → `Vec<OsString>` (dikompilasi di semua sistem supaya bisa diuji).

Keputusan:
- Nama layanan `openrustsimponpes`. Port dibaca dari `config.toml`; `--port` ditolak di `install-service` dengan petunjuk mengubah `config.toml`.
- Pemasangan ditolak kalau program ada di folder sementara atau Unduhan, atau port sedang dipakai ("Tutup program yang sedang berjalan dulu"). Setelah layanan mulai, perintah menunggu `/health` maksimal 30 detik lalu mencetak alamat lokal dan LAN.
- **Linux:** `/etc/systemd/system/openrustsimponpes.service`, `User=` dari `SUDO_USER` (ditolak kalau kosong atau `root`), `Restart=on-failure`, `RestartSec=5`, `TimeoutStopSec=60`, `NoNewPrivileges=yes`, `After=network-online.target`, lalu `daemon-reload` dan `enable --now`. Jalur dengan spasi, `%`, dan `"` di-escape sesuai aturan systemd.
- **Windows:** Windows Service, mulai otomatis (*delayed*), akun `NT AUTHORITY\LocalService`, mulai ulang saat gagal setelah 5 detik. `icacls` memberi akun itu hak ubah pada folder data dan hak baca pada folder program. Aturan firewall masuk untuk port TCP program dengan `remoteip=localsubnet`, tanpa itu HP tidak bisa terhubung. Galat saat start ditulis ke `data/log/layanan.log`, maksimal 1 MB.
- Butuh hak administrator/root; tanpa itu: "Jalankan sebagai Administrator" / "Jalankan dengan sudo".
- `uninstall-service` menghapus layanan dan aturan firewall, **tidak** menyentuh folder data.
- Perintah luar dijalankan dengan daftar argumen, tidak lewat shell.

- [ ] **Step 1: Tulis uji gagal:** `unit_has_the_expected_lines`; `unit_escapes_paths` (`/srv/pondok kita/50%`); `root_and_missing_user_are_refused`; `firewall_rule_is_local_subnet_only`; `grant_covers_data_and_program_folder`; `temp_and_download_folders_are_refused`; `without_root_the_command_explains` (jalankan program sebagai proses dengan pengguna biasa; dilewati kalau tidak bisa).
- [ ] **Step 2:** `cargo test --test t34_service` → GAGAL.
- [ ] **Step 3: Implementasikan.** Berhenti dari Service Control Manager membatalkan `CancellationToken` yang sama dengan Task 1.
- [ ] **Step 4:** Uji lolos; `cargo check` untuk target Windows kalau alatnya tersedia. Pembuktian sungguhan ada di Task 8.
- [ ] **Step 5: Commit** `feat: pasang program sebagai layanan`.

---

### Task 6: Halaman akses dari luar (tunnel)

**Files:** Create `src/tunnel/{mod,routes}.rs`, `templates/tunnel/index.html`, `tests/t35_tunnel.rs`. Modify `src/app.rs`, `src/wa/webhook.rs`, `templates/layout.html`, `templates/wa/pengaturan.html`.

**Interfaces — Produces:**
```rust
pub fn parse_public_url(value: &str) -> Result<String, UrlError>; // "https://sim.pondok.id", tanpa garis miring akhir
pub enum Reach { Unreachable(String), OtherSite, WebhookOnly, WholeProgram }
pub async fn check(client: &reqwest::Client, base: &str, nonce: &Nonce) -> Reach;
```
Rute: `GET /akses-luar`, `POST /akses-luar` (simpan), `POST /akses-luar/periksa`.

Keputusan:
- Alamat wajib `https`, nama domain (bukan IP, bukan `localhost`), tanpa jalur, kueri, port, atau nama pengguna. Alamat `*.trycloudflare.com` diterima dengan peringatan: "Alamat ini berubah setiap kali tunnel dijalankan. Tidak bisa dipakai untuk mode API."
- Pemeriksaan memakai nonce acak 128 bit di memori, berlaku 60 detik: `GET <alamat>/wa/webhook?cek=<nonce>`. Webhook menjawab `openrustsimponpes` hanya kalau nonce cocok, juga di mode manual; selain itu perilakunya tidak berubah (404 di mode manual). Dengan ini, jawaban terbukti berasal dari program ini.
- Lalu `GET <alamat>/health?cek=<nonce>` dengan cara yang sama. Menjawab → `WholeProgram`: "Seluruh program bisa dibuka dari internet." disertai saran di panduan. Tidak menjawab → `WebhookOnly`: "Tersambung. Hanya webhook yang terbuka."
- Klien: tanpa mengikuti pengalihan, batas 10 detik, jawaban dibaca maksimal 1 KB dan isinya tidak pernah ditampilkan.
- Halaman berisi langkah singkat Cloudflare Tunnel dan tautan ke panduan. Alamat webhook lengkap tampil di sini dan di pengaturan WA begitu alamat tersimpan.

- [ ] **Step 1: Tulis uji gagal:** `url_rules` (tabel diterima/ditolak); `webhook_answers_only_a_live_nonce` (cocok, salah, kedaluwarsa, kedua mode); `reach_is_told_apart` dengan server lokal tiruan untuk keempat hasil, termasuk pengalihan 302 ke halaman login → `WebhookOnly`; `only_admin`; `full_webhook_address_is_shown`.
- [ ] **Step 2:** `cargo test --test t35_tunnel` → GAGAL.
- [ ] **Step 3: Implementasikan.** `check` menerima alamat apa adanya supaya bisa diuji ke server lokal; aturan `https` ada di `parse_public_url`.
- [ ] **Step 4:** Uji lolos.
- [ ] **Step 5: Commit** `feat: halaman akses dari luar dan pemeriksaan tunnel`.

---

### Task 7: Daftarkan nomor ke Meta tanpa terminal

**Files:** Modify `src/wa/{transport,routes,settings}.rs`, `templates/wa/pengaturan.html`, `tests/e2e/stub.mjs`. Create `tests/t36_wa_meta.rs`.

**Interfaces — Produces:** pada `Transport`: `fn register<'a>(&'a self, pin: &'a str) -> TransportFuture<'a, ()>` (POST `{phone_number_id}/register`, badan `{"messaging_product":"whatsapp","pin":"…"}`) dan `fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()>` (POST `{waba_id}/subscribed_apps`). Rute: `POST /wa/pengaturan/daftarkan-nomor`, `POST /wa/pengaturan/sambungkan-webhook`.

Keputusan:
- Implementer memeriksa kedua permintaan dan kode galatnya di dokumentasi resmi Meta, dan mencatat tautan serta tanggalnya di laporan. Kode yang tidak ditemukan di sana ditampilkan dengan judul galat dari Meta, tidak diterjemahkan dengan tebakan.
- Kedua tombol tampil hanya di mode API saat token dan ID terisi; "Sambungkan webhook" juga butuh `wa_waba_id`.
- PIN harus tepat 6 angka. Petunjuk: "Kalau nomor ini pernah memakai verifikasi dua langkah, isi PIN lama. Kalau belum, buat PIN baru dan catat." Peringatan: "Meta membatasi 10 percobaan dalam 72 jam."
- PIN salah dan batas percobaan mendapat pesan sendiri. Kegagalan di sini tidak menjeda antrean kirim. Audit mencatat hasil tanpa PIN.

- [ ] **Step 1: Tulis uji gagal:** `register_sends_the_documented_request` (server tiruan); `pin_must_be_six_digits` (tidak ada permintaan keluar); `pin_is_never_stored_or_logged` (cari PIN di semua kolom teks `app_settings` dan `audit_log`, dan di badan halaman); `errors_are_explained`; `subscribe_uses_the_waba_id`; `only_admin_and_api_mode`.
- [ ] **Step 2:** `cargo test --test t36_wa_meta` → GAGAL.
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** Uji lolos.
- [ ] **Step 5: Commit** `feat: daftarkan nomor dan webhook ke Meta dari halaman pengaturan`.

---

### Task 8: CI, rilis, uji browser, dan panduan

**Files:** Create `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `docs/operasional.md`. Modify `tests/e2e/smoke.mjs`, `docs/whatsapp.md`, `README.md`.

Keputusan:
- **CI** (push ke `main` dan `plan-*`, serta pull request), `permissions: contents: read`:
  - Linux x86_64: fmt, clippy `-D warnings`, test, e2e, dan uji layanan systemd (pasang, `/health`, berhenti, mulai lagi, copot).
  - Windows x86_64: clippy, test, dan uji Windows Service dengan alur yang sama, ditambah pemeriksaan aturan firewall dan bahwa folder data tetap ada setelah dicopot.
  - Linux ARM64: test.
- **Rilis** (tag `v*`): gagal kalau tag tidak sama dengan versi di `Cargo.toml`. Membangun `x86_64-windows`, `x86_64-linux`, dan `aarch64-linux` pada Ubuntu 22.04 supaya jalan di glibc 2.35 ke atas; label runner dicek di dokumentasi GitHub. Hasil: `.zip` (Windows) dan `.tar.gz` (Linux) berisi program, `LICENSE`, dan `README.md`, serta `SHA256SUMS`. Rilis dibuat sebagai **draf**; pemilik yang menerbitkan. Ukuran program > 25 MB → gagal.
- Action pihak ketiga dipatok ke commit SHA.
- **`docs/operasional.md`** (Bahasa Indonesia): pasang di Windows (termasuk peringatan SmartScreen karena program belum ditandatangani), Linux, dan Raspberry Pi 64-bit; layanan; backup, folder kedua, dan batas akun layanan Windows terhadap drive jaringan; pemulihan, termasuk pindah ke PC baru (pasang, selesaikan wizard dengan akun sementara, pulihkan, masuk dengan akun lama); pembaruan (hentikan, ganti file, mulai) dan cara kembali ke versi lama; tunnel; masalah umum.
- `docs/whatsapp.md`: langkah `curl` diganti tombol dari Task 7; bagian tunnel merujuk halaman "Akses dari luar".

- [ ] **Step 1:** Tambah alur e2e 360 px: buat backup → unduh → ubah nama santri → pulihkan → masuk lagi → nama lama kembali dan pemberitahuan tampil; halaman akses dari luar dengan alamat salah; daftarkan nomor lewat tiruan Meta. Jalankan `tests/e2e/run.sh` → GAGAL di langkah baru sebelum disesuaikan, lalu lolos.
- [ ] **Step 2:** Tulis kedua workflow. Uji layanan ditulis sebagai skrip `tests/service/{linux.sh,windows.ps1}` yang menolak jalan kecuali `CI=true`.
- [ ] **Step 3:** Tulis panduan. Setiap label tombol dicocokkan dengan template.
- [ ] **Step 4: Commit** `feat: CI, rilis, dan panduan operasional`.
- [ ] **Step 5 (pengendali, bukan implementer):** dorong branch `plan-5-operasional` ke GitHub, tunggu CI. Merah → putaran perbaikan. Task ini selesai hanya kalau ketiga job hijau. Workflow rilis tidak dipicu tanpa persetujuan pemilik.

---

## Keputusan yang menyimpang dari spec atau menambahnya

1. **Foto tidak dimasukkan ke 30 zip harian.** Spec meminta `uploads/` di setiap zip. Contoh hitungan dengan asumsi 250 foto per bulan × 1 MB: 3 GB setelah setahun, dan 30 salinan menjadi 90 GB di PC bekas. Rencana ini menyimpan foto sekali di cermin; backup lengkap yang diunduh tetap berisi semuanya.
2. **Folder kedua menambah, bukan mengganti.** Spec menulis backup "bisa diarahkan ke flashdisk". Kalau diarahkan sepenuhnya, flashdisk yang dicabut berarti tidak ada backup.
3. **`VACUUM INTO` menggantikan SQLite online backup API.** Hasilnya sama-sama salinan konsisten, tanpa kode `unsafe`.
4. **Pemulihan mengubah WhatsApp ke mode Manual**, supaya pesan lama tidak terkirim ulang.
5. **Tambahan:** pendaftaran nomor ke Meta dari halaman pengaturan (keputusan W42 di Plan 4), dan centang sebelum pindah ke mode API saat ada pesan menunggu.
