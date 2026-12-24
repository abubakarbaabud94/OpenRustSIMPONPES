# Rencana 6: Tutorial dan Simulasi — Rencana Implementasi

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Calon pengguna bisa mencoba seluruh program dengan data contoh, termasuk percakapan WhatsApp wali, tanpa akun Meta. Pondok yang baru memasang dituntun sampai siap pakai, dan ada tutorial lengkap bergambar.

**Architecture:**
- `src/demo/` memegang mode demo: folder data sendiri, data contoh, reset, spanduk, dan simulator WA. `AppState.demo` berisi `Some` hanya di mode demo; rute demo tidak terdaftar di mode biasa.
- Simulator tidak meniru logika WA. Pesan wali dibungkus menjadi payload Meta dan masuk lewat `wa::webhook::handle_payload`; pesan keluar lewat antrean dan pekerja yang sama. Hanya `Transport`-nya yang diganti `SimTransport`, yang tidak punya klien jaringan.
- Halaman `/mulai` menghitung kemajuan dari isi database, tanpa tabel baru.
- Tutorial adalah buku mdBook di `docs/panduan/`. Gambarnya dibuat skrip dari mode demo, jadi bisa dibuat ulang.

**Tech Stack:** Tidak ada crate baru. mdBook hanya alat pembuat panduan (CI dan pengembang), bukan bagian program.

**Spec:** `docs/superpowers/specs/2026-12-14-openrustsimponpes-mvp-design.md` bagian 15 (seluruhnya), 12 (langkah 2–4), 1 (target 30 menit), dan 10 (perilaku yang ditiru simulator).

## Global Constraints

Semua Global Constraints Plan 1–5 tetap berlaku. Tambahan:

- Migrasi `0001`–`0004` **tidak boleh diubah**, dan rencana ini tidak menambah migrasi.
- **Mode demo tidak bisa menyentuh database asli.** Folder demo ditandai berkas `demo`; dijaga di dua arah (Task 1).
- **Mode demo tidak pernah menghubungi internet**: tidak ke Meta, Cloudflare, atau `wa.me`, juga kalau `OPENRUSTSIMPONPES_GRAPH_URL` terisi.
- Semua nama, alamat, dan rekening di data contoh rekaan. Nomor WA contoh memakai awalan `62800`, yang bukan awalan nomor HP di Indonesia, supaya tidak mungkin milik orang.
- Ukuran program tetap ≤ 25.000.000 byte. Sekarang 23.819.360 byte (Linux x86_64), jadi sisa ruang sekitar 1,18 MB. Panduan dan gambarnya tidak dimasukkan ke program.
- Uji tidak pernah menghubungi alamat luar.
- Panduan menulis label tombol dan pesan persis seperti di program.

## Review Focus

1. **`--demo` dijalankan pada folder data asli, atau program biasa pada folder demo** → ditolak sebelum satu berkas pun berubah. (Task 1)
2. **Demo dan program asli berjalan di PC yang sama** → port dan cookie login berbeda; masuk ke demo tidak mengeluarkan pengguna dari program asli. (Task 1)
3. **Backup demo dipulihkan ke program asli, atau sebaliknya** → ditolak dengan penjelasan. (Task 1)
4. **Reset ditekan saat orang lain memakai demo, atau listrik padam di tengahnya** → isi demo selalu utuh, yang lama atau yang baru. (Task 2)
5. **Demo dibuka lagi berbulan-bulan kemudian** → program tetap jalan, dan reset membuat data contoh dengan tanggal di sekitar hari ini. (Task 2)

## File yang dibuat atau diubah

| File | Tanggung jawab |
|---|---|
| `src/demo/mod.rs` | Penanda folder, akun contoh, spanduk, `Demo` di `AppState` |
| `src/demo/seed.rs` | Membuat database contoh |
| `src/demo/reset.rs` | Mengganti isi demo dengan data contoh baru |
| `src/demo/sim.rs` | `SimTransport` dan payload pesan wali |
| `src/demo/routes.rs`, `templates/demo/*.html` | Simulator dan tombol reset |
| `src/mulai.rs`, `templates/mulai.html` | Halaman "Mulai" |
| `src/{main,server,app,config}.rs`, `src/auth/*`, `src/backup/restore*`, `src/wa/{routes,worker}.rs`, `src/tunnel/routes.rs` | Penyesuaian kecil |
| `docs/panduan/**`, `tests/e2e/{demo,panduan}.mjs` | Tutorial, uji browser demo, dan pembuat gambar |
| `.github/workflows/{ci,release,panduan}.yml` | Uji, paket rilis, dan situs panduan |

---

### Task 1: Dasar mode demo

**Files:** Create `src/demo/{mod,sim,routes}.rs`, `templates/demo/index.html`, `tests/t37_demo.rs`. Modify `src/main.rs`, `src/server.rs`, `src/app.rs`, `src/config.rs`, `src/auth/mod.rs`, `src/auth/routes.rs`, `src/backup/restore.rs` (dan submodulnya), `src/backup/routes.rs`, `src/wa/routes.rs`, `src/wa/worker.rs`, `src/tunnel/routes.rs`, `tests/common/mod.rs`.

**Interfaces — Produces:**
```rust
// demo/mod.rs
pub const DEFAULT_PORT: u16 = 8081;
pub struct Account { pub username: &'static str, pub role: &'static str }
pub const PASSWORD: &str = "demo12345";
pub const ACCOUNTS: [Account; 3]; // admin, bendahara, ustadz
pub struct Demo { pub sim: Arc<SimTransport> /* + yang ditambah Task 2 */ }
/// Menolak folder yang jenisnya tidak cocok, sebelum ada yang ditulis.
pub fn check_folder(root: &Path, demo: bool) -> anyhow::Result<()>;
// demo/sim.rs
pub struct SimTransport;   // impl Transport
impl SimTransport { pub fn put_photo(&self, bytes: Vec<u8>) -> String /* media id */; }
// server.rs: ServeOptions mendapat `pub demo: bool`
// app.rs: AppState mendapat `pub demo: Option<Arc<Demo>>`
// tests/common: TestApp::new_demo()
```

Keputusan:
- `openrustsimponpes --demo`. Folder bawaannya `data-demo` di samping program; `--data-dir` tetap bisa dipakai. `install-service --demo` ditolak: "Mode demo tidak bisa dipasang sebagai layanan."
- **Penanda:** berkas `demo` di folder data, ditulis sebelum berkas lain. `check_folder`:
  - demo + folder tidak ada, kosong, atau bertanda → boleh; selain itu: "Folder ini bukan folder demo. Mode demo tidak menyentuh data asli."
  - biasa + folder bertanda → "Folder ini berisi data demo. Jalankan dengan --demo, atau pilih folder lain."
  - Dipanggil sebelum `DataDir::ensure` dan kunci, juga oleh `install-service`.
- Port bawaan demo 8081 (ditulis ke `config.toml` folder demo); `--port` tetap berlaku.
- **Cookie:** cookie tidak dipisahkan per port, jadi demo memakai nama `sid_demo`. Nama cookie ditentukan dari `state.demo` di satu fungsi.
- **Spanduk** dipasang middleware, bukan di tiap template: pada jawaban `text/html` yang berisi `<body>`, sisipkan setelahnya `MODE DEMO: data contoh, tidak ada pesan yang benar-benar dikirim.` dengan tautan "Tentang demo" (`/demo`). Potongan htmx, unduhan, dan `/static` tidak berubah. Spanduk ikut tercetak di kuitansi supaya tidak disangka kuitansi asli.
- `GET /demo` (tanpa login) berisi ketiga akun beserta kata sandinya dan peringatan "Jangan isi data santri asli di mode demo." Akun yang sama tampil di halaman login demo. Task 2 menambah tombol reset, Task 3 tautan simulator.
- `SimTransport::send` selalu berhasil dengan id acak `wamid.demo-…`. `download_media` mengembalikan foto dari `put_photo` satu kali; paling banyak 20 foto disimpan, yang tertua dibuang. `register` dan `subscribe` menjawab `Fatal("Tidak tersedia di mode demo")`.
- Pekerja WA berputar tiap 2 detik di demo, 15 detik di mode biasa.
- Tautan `wa.me` di `/wa/kirim` menjadi `/simulator?nomor=<nomor>` di demo.
- Ditolak di demo dengan "Tidak tersedia di mode demo.": `POST /akses-luar`, `POST /akses-luar/periksa`, `POST /backup/folder`, dan kedua tombol Meta. Halamannya tetap bisa dibuka.
- **Backup:** `app_settings` `demo` = `1` ada di setiap database demo. Pemulihan di mode biasa menolak backup bertanda: "Backup ini berasal dari mode demo." Di demo sebaliknya: "Ini backup data asli. Mode demo hanya menerima backup demo."
- Task ini mengisi database demo dengan profil "Pondok Contoh Al-Hidayah" dan tiga akun saja. Sisanya Task 2.

- [ ] **Step 1: Tulis uji gagal** di `t37_demo.rs`:
  - `demo_refuses_a_real_folder`: folder data asli yang sudah dipakai → galat di atas; daftar berkas, isi, dan waktu ubahnya sama persis sebelum dan sesudah.
  - `a_real_start_refuses_a_demo_folder`, juga lewat `install-service` sebagai proses.
  - `demo_starts_beside_the_real_program`: dua `server::run_observed` dengan folder berbeda; keduanya menjawab `/health`.
  - `the_login_cookies_differ`: `Set-Cookie` demo berawalan `sid_demo=`; permintaan ke demo yang hanya membawa `sid` → `/login`.
  - `every_page_has_the_banner`: login, beranda, kuitansi, halaman galat 404 → tepat satu spanduk; potongan htmx, CSV, dan `/static/app.css` → tidak ada. Mode biasa → tidak ada di mana pun.
  - `nothing_leaves_the_demo`: `GRAPH_URL_VAR` diarahkan ke server tiruan; kirim pesan, daftarkan nomor, periksa tunnel → server tiruan tidak menerima satu permintaan pun; `/wa/kirim` tidak berisi `wa.me`.
  - `backups_do_not_cross`: kedua arah ditolak, data tidak berubah.
  - `photos_are_given_once_and_capped`.
- [ ] **Step 2:** `cargo test --test t37_demo` → GAGAL kompilasi (`demo` belum ada).
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** `cargo test` seluruhnya lolos.
- [ ] **Step 5: Commit** `feat: mode demo dengan folder data sendiri`.

---

### Task 2: Data contoh dan reset

**Files:** Create `src/demo/seed.rs`, `src/demo/reset.rs`, `tests/t38_demo_data.rs`. Modify `src/demo/{mod,routes}.rs`, `templates/demo/index.html`, `src/server.rs`, `src/app.rs`.

**Interfaces — Consumes:** Task 1. **Produces:**
```rust
/// Membuat folder berisi `data.db` dan `uploads/` contoh; `today` menentukan semua tanggal.
pub async fn build(target: &DataDir, today: Date) -> anyhow::Result<()>;      // seed.rs
/// Mengganti seluruh isi demo dalam satu transaksi.
pub async fn reset(state: &AppState, today: Date) -> anyhow::Result<()>;      // reset.rs
```
Rute: `POST /demo/reset` (admin demo). Tombolnya di `/demo` hanya tampil untuk admin.

Isi data contoh (tetap, tanpa acak, supaya gambar dan uji selalu sama):

| Isi | Jumlah |
|---|---|
| Santri aktif | 120 (60 L, 60 P), ditambah 3 `lulus` dan 2 `keluar` |
| NIS | `12001`–`12124` dan `12345` (contoh `DAFTAR 12345` di spec); wali santri `12345` belum terdaftar |
| Kelas / kamar / halaqah | 6 / 8 / 8; akun `ustadz` memegang 2 halaqah, sisanya 3 ustadz contoh lain |
| Wali | sekitar 110: sedikitnya 8 punya dua anak, 90 `terdaftar`, sisanya `belum`, 2 `berhenti` |
| Jenis tagihan | SPP 300.000 dan Uang makan 450.000 (bulanan), Daftar ulang 750.000 (sekali); 6 potongan |
| Tagihan | bulan ini dan 2 bulan sebelumnya; bulan tertua ±90% lunas, bulan ini ±40%; ada yang sebagian, transfer dengan kode unik, dan 1 pembayaran batal |
| Bukti transfer | 3 menunggu verifikasi, 1 ditolak |
| Hafalan | preset Ziyadah/Murajaah, setoran 8 minggu terakhir untuk 100 santri; 5 santri tanpa setoran lebih dari 14 hari |
| WhatsApp | mode `api` dengan token, ID, dan nama template rekaan; 2 pendaftaran menunggu; 2 pesan di kotak masuk; riwayat pesan `terkirim`, tidak ada yang `menunggu` |

Keputusan:
- Pakai fungsi domain yang ada (`billing::generate_for`, `payments::record_in`, `transfers::accept`, `setoran::record`, dan seterusnya), bukan `INSERT` langsung, supaya data contoh mematuhi aturan yang sama. Kolom waktu yang selalu "sekarang" boleh diperbaiki dengan `UPDATE` sesudahnya. `last_generated_period` diisi bulan ini supaya penjadwal tidak membuat tagihan ganda.
- Database dibuat di `data-demo/tmp/` dengan `synchronous = OFF`, diperiksa, lalu dipindah dengan `rename` saat start pertama. Database demo dibuat hanya kalau `data.db` belum ada.
- **Reset** membuat database baru di `tmp/`, menyalin fotonya, lalu dalam satu transaksi mengosongkan dan mengisi ulang semua tabel (kecuali `_sqlx_migrations`) lewat `ATTACH`. Setelah `foreign_key_check` kosong baru `COMMIT`; foto lama dihapus sesudahnya. Program tidak dimulai ulang. Semua orang keluar, dan penekan tombol diarahkan ke `/login`. Reset kedua yang datang saat reset berjalan dijawab "Reset sedang berjalan".
- Target waktu, dicatat di laporan dengan versi release: `build` ≤ 10 detik di mesin pengembang.

- [ ] **Step 1: Tulis uji gagal** di `t38_demo_data.rs`:
  - `the_sample_has_what_the_table_says`: jumlah di tabel, `foreign_key_check` kosong, `integrity_check` = `ok`.
  - `the_sums_are_right`: untuk setiap tagihan `paid_amount` = jumlah pembayaran `sah`; status cocok; tidak ada setoran bertanggal setelah `today`.
  - `works_on_any_day`: `today` = 1 Januari, 29 Februari 2028, 31 Maret, dan 31 Desember → berhasil, periode tagihan benar.
  - `all_numbers_are_fictional`: setiap `wa_number`, `from_number`, dan `to_number` berawalan `62800`.
  - `every_account_opens_its_pages`: admin, bendahara, dan ustadz masuk dan membuka semua menu perannya → 200.
  - `reset_restores_the_sample`: ubah nama santri, hapus wali, unggah foto → reset → isi sama dengan `build` hari itu; foto lama hilang; sesi lama tidak berlaku.
  - `a_failed_reset_changes_nothing`: galat disisipkan sebelum `COMMIT` → isi lama utuh.
  - `reset_during_use`: 50 permintaan baca dan 10 tulis bersamaan dengan reset → tidak ada jawaban 500.
  - `a_late_reset_moves_the_dates`: `build` dengan `today` 4 bulan lalu, lalu `reset` hari ini → bulan tagihan terbaru = bulan ini.
  - `only_the_demo_has_reset`: mode biasa → 404; bendahara demo → 403.
- [ ] **Step 2:** `cargo test --test t38_demo_data` → GAGAL kompilasi.
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** Uji lolos. Catat waktu `build` dan ukuran program.
- [ ] **Step 5: Commit** `feat: data contoh dan reset demo`.

---

### Task 3: Simulator WhatsApp

**Files:** Create `templates/demo/simulator.html`, `templates/demo/percakapan.html`, `tests/t39_simulator.rs`. Modify `src/demo/{sim,routes}.rs`, `static/app.css`.

**Interfaces — Consumes:** `SimTransport`, `webhook::handle_payload`. **Produces:**
```rust
pub fn text_payload(phone_number_id: &str, from: &str, body: &str, now: OffsetDateTime) -> Value;
pub fn image_payload(phone_number_id: &str, from: &str, media_id: &str, caption: &str, now: OffsetDateTime) -> Value;
```
Rute (hanya demo, tanpa login karena wali tidak punya akun): `GET /simulator?nomor=`, `GET /simulator/percakapan?nomor=`, `POST /simulator/teks`, `POST /simulator/foto`.

Keputusan:
- Pilihan HP: 6 wali contoh dengan keterangan singkat (satu anak, dua anak, menunggak, belum terdaftar, sudah berhenti, wali NIS `12345`) dan "Nomor lain". "Nomor lain" hanya menerima awalan `0800`/`62800`; selain itu: "Pakai nomor contoh yang diawali 0800. Jangan isi nomor WA sungguhan."
- Percakapan digabung dari `wa_inbox` (wali, kanan) dan `wa_outbox` berstatus `terkirim` atau `manual` (pondok, kiri) untuk nomor itu, 50 terakhir, urut waktu lalu id. Isi pesan selalu di-escape; baris baru dipertahankan. Diperbarui tiap 2 detik dengan htmx.
- Tombol cepat: `SPP`, `HAFALAN`, `DAFTAR 12345`, `BERHENTI`, dan "Kirim contoh foto bukti" (gambar bawaan ≤ 30 KB bertulisan CONTOH), selain unggah foto sendiri maksimal 5 MB.
- `phone_number_id` dibaca dari pengaturan, supaya pesan tetap masuk setelah pengaturan diubah.
- Di mode manual, kotak ketik diganti: "Mode WhatsApp sekarang Manual. Di mode ini pesan dari wali tidak masuk ke program." Pesan pondok yang sudah ditandai terkirim tetap tampil.
- Di atas percakapan ada petunjuk langkah berikutnya, misalnya setelah `DAFTAR`: "Buka Pendaftaran WhatsApp sebagai admin untuk menyetujui."

- [ ] **Step 1: Tulis uji gagal** di `t39_simulator.rs`. Setiap uji lewat rute simulator dan `worker::tick`, tidak memanggil fungsi WA langsung:
  - `register_approve_and_ask`: `DAFTAR 12345` → permintaan muncul di `/wa/pendaftaran` → disetujui admin → pesan sambutan tampil → `SPP` berisi nominal + kode unik dan rekening → `HAFALAN` berisi rekap.
  - `a_photo_becomes_a_proof`: foto → `/keuangan/transfer` menunggu verifikasi → diterima bendahara → konfirmasi tampil di simulator; jalur ditolak menampilkan alasannya.
  - `stop_is_respected`: `BERHENTI` → tagihan baru tidak sampai ke nomor itu.
  - `a_free_message_reaches_the_inbox_and_is_answered`.
  - `cash_payment_reaches_the_guardian`.
  - `manual_mode_takes_no_messages_but_shows_sent_ones`.
  - `message_text_is_escaped`: `<script>` tampil sebagai teks.
  - `real_numbers_are_refused`: `0812…` → pesan di atas, `wa_inbox` tidak bertambah.
  - `there_is_no_simulator_outside_the_demo`: keempat rute → 404.
- [ ] **Step 2:** `cargo test --test t39_simulator` → GAGAL.
- [ ] **Step 3: Implementasikan.**
- [ ] **Step 4:** Uji lolos.
- [ ] **Step 5: Commit** `feat: simulator WhatsApp di mode demo`.

---

### Task 4: Halaman "Mulai"

**Files:** Create `src/mulai.rs`, `templates/mulai.html`, `tests/t40_mulai.rs`. Modify `src/app.rs`, `src/setup/routes.rs`, `src/auth/routes.rs`, `templates/{home,layout}.html`.

**Interfaces — Produces:**
```rust
pub struct Step { pub title: &'static str, pub done: bool, pub detail: String, pub href: &'static str, pub optional: bool }
pub async fn steps(pool: &SqlitePool, data_dir: &DataDir) -> anyhow::Result<Vec<Step>>;
```
Rute (admin): `GET /mulai`, `POST /mulai/selesai`.

Keputusan:
- Setelah wizard, admin diarahkan ke `/mulai`, bukan Beranda.
- Urutan langkah dan syarat selesainya:

| Langkah | Selesai kalau | Tautan |
|---|---|---|
| Impor santri dan wali | ada santri aktif | `/impor` |
| Periksa kelas dan kamar | ada kelas dan kamar | `/kelas` |
| Tambah bendahara dan ustadz | ada pengguna aktif dengan masing-masing peran | `/pengguna/baru` |
| Buat halaqah dan pilih ustadznya | ada halaqah yang punya ustadz | `/halaqah` |
| Isi rekening tujuan | ada rekening aktif | `/keuangan/pengaturan` |
| Buat jenis tagihan | ada jenis tagihan aktif | `/keuangan/jenis` |
| Pilih jenis setoran hafalan (opsional) | preset sudah dipilih | `/hafalan/pengaturan` |
| Pilih cara kirim WhatsApp (opsional) | mode `api`, atau ada wali `terdaftar` | `/wa/pengaturan` |
| Atur folder backup kedua (opsional) | folder kedua terisi | `/backup` |

- Beranda admin menampilkan "Persiapan: n dari m langkah wajib selesai. Lanjutkan" sampai semua langkah wajib selesai atau admin menekan "Sembunyikan" (`app_settings` `mulai_selesai` = `1`). Halaman `/mulai` tetap bisa dibuka lewat menu admin "Mulai".
- Kegagalan membaca kemajuan tidak boleh menggagalkan Beranda.

- [ ] **Step 1: Tulis uji gagal:** `setup_leads_to_mulai`; `each_step_is_done_by_its_condition` (tabel: sebelum dan sesudah tiap syarat); `inactive_things_do_not_count` (rekening dan pengguna nonaktif, santri `keluar`); `home_shows_progress_until_hidden`; `only_admin`.
- [ ] **Step 2:** `cargo test --test t40_mulai` → GAGAL.
- [ ] **Step 3: Implementasikan.** Sesuaikan langkah wizard di `tests/e2e/smoke.mjs`.
- [ ] **Step 4:** `cargo test` dan `tests/e2e/run.sh` lolos.
- [ ] **Step 5: Commit** `feat: halaman Mulai setelah pengaturan awal`.

---

### Task 5: Buku panduan dan gambarnya

**Files:** Create `docs/panduan/book.toml`, `docs/panduan/src/{SUMMARY,index,mulai-cepat,demo,admin,wali,kontributor}.md`, `docs/panduan/src/gambar/*.png`, `docs/panduan/cetak.css`, `tests/e2e/demo.mjs`, `tests/e2e/panduan.mjs`. Move (`git mv`) `docs/{operasional,keuangan,hafalan,whatsapp}.md` ke `docs/panduan/src/`. Modify `tests/e2e/run.sh`, `templates/tunnel/index.html`, `README.md`, `.github/workflows/release.yml`, `.gitignore`.

Isi buku, mengikuti spec 15:

| Bab | Sumber |
|---|---|
| Mulai cepat: dari mengunduh sampai tagihan pertama, mengikuti halaman "Mulai" | baru |
| Mencoba dengan mode demo: skenario 10 menit (wali mendaftar → admin menyetujui → `SPP` → foto bukti → bendahara menerima → konfirmasi) | baru |
| Pemasangan, layanan, backup, pembaruan, tunnel | `operasional.md` |
| Admin: wizard, impor data dengan pencocokan kolom, pengguna, pindah kelas, verifikasi wali | baru |
| Bendahara | `keuangan.md` |
| Ustadz | `hafalan.md` |
| WhatsApp: manual dan API | `whatsapp.md` |
| Untuk wali: satu halaman A4 siap cetak, dengan isian nama pondok dan nomor WA | baru |
| Kontributor: struktur kode, menjalankan, menguji, membuat ulang gambar, membuat rilis | baru |

Keputusan:
- `tests/e2e/demo.mjs`: uji browser 360 px mode demo yang menjalankan skenario bab demo sampai selesai, lalu reset. Dijalankan `run.sh` setelah `smoke.mjs`, dengan server demo sendiri.
- `tests/e2e/panduan.mjs`: memotret 15–25 halaman dari mode demo. Halaman ustadz dan simulator 360 px, selain itu 1000 px. Satu gambar ≤ 150 KB, total ≤ 2,5 MB; lebih dari itu skrip gagal. Hanya memakai data contoh. Dijalankan dengan tangan, tidak di CI.
- Setiap gambar punya teks alternatif dan tidak menjadi satu-satunya tempat sebuah langkah dijelaskan.
- Tautan lama ke `docs/*.md` di program, README, dan workflow diperbarui. Rencana dan spec lama tidak diubah.
- Buku tidak memuat skrip, huruf, atau analitik dari situs lain. Pencarian bawaan mdBook memakai berkas lokal.
- Halaman wali hanya menyebut perintah yang ada: `DAFTAR <NIS>`, `SPP`/`TAGIHAN`, `HAFALAN`, foto bukti, `BERHENTI`. Ada versi untuk mode manual, karena di mode itu perintah tidak dijawab program.

- [ ] **Step 1:** Tulis `demo.mjs` dan jalankan → GAGAL di langkah yang belum cocok, lalu lolos. Kegagalan karena program salah diperbaiki di program dengan uji Rust-nya.
- [ ] **Step 2:** Pindahkan keempat panduan, pasang mdBook dengan versi dipatok, tulis `SUMMARY.md`; `mdbook build docs/panduan` tanpa peringatan.
- [ ] **Step 3:** Buat gambar, lalu tulis bab baru sambil mengikuti setiap langkah di program demo yang berjalan.
- [ ] **Step 4:** Periksa tautan dan jangkar di dalam buku dengan skrip `docs/panduan/periksa.mjs` (tanpa jaringan): setiap tautan relatif, jangkar, dan gambar ada; setiap gambar dipakai. Uji juga bahwa skrip gagal pada tautan rusak.
- [ ] **Step 5: Commit** `docs: buku panduan bergambar dan uji browser demo` (boleh beberapa commit).

---

### Task 6: CI, situs panduan, dan paket rilis

**Files:** Create `.github/workflows/panduan.yml`. Modify `.github/workflows/{ci,release}.yml`, `README.md`.

Keputusan:
- mdBook dipasang dari rilis resminya dengan versi dan SHA-256 yang dipatok, di satu skrip `.github/install-mdbook.sh` yang dipakai ketiga workflow.
- **CI:** job Linux juga membangun buku dan menjalankan `periksa.mjs`; `run.sh` sudah mencakup demo. Uji `t37`–`t40` ikut di ketiga sistem.
- **Situs:** `panduan.yml` menerbitkan buku ke GitHub Pages saat `main` berubah di `docs/panduan/`, atau dijalankan dengan tangan. Hak akses hanya `pages: write` dan `id-token: write` pada job penerbit. Job dilewati kecuali variabel repositori `PANDUAN_SITUS` = `ya`, supaya `main` tidak merah sebelum pemilik mengaktifkan Pages.
- **Rilis:** arsip mendapat folder `panduan/` berisi buku HTML, supaya bisa dibaca tanpa internet. Tautan di catatan rilis mengikuti lokasi baru panduan.
- README: bagian "Coba dulu" di paling atas (`openrustsimponpes --demo`) dan tautan ke panduan di GitHub, yang tetap bisa dibaca tanpa Pages.

- [ ] **Step 1:** Tulis dan ubah workflow; `actionlint` dan `shellcheck` bersih; semua action pihak ketiga dipatok ke commit SHA.
- [ ] **Step 2:** Jalankan langkah pembuatan paket secara lokal → folder `panduan/index.html` ada di arsip dan bisa dibuka lewat `file://`.
- [ ] **Step 3: Commit** `feat: panduan di CI, situs, dan paket rilis`.
- [ ] **Step 4 (pengendali, bukan implementer):** dorong branch `plan-6-tutorial-simulasi`, tunggu CI. Selesai hanya kalau ketiga job hijau. Rilis dan Pages tidak dipicu; keduanya menunggu pemilik.

---

## Keputusan yang menyimpang dari spec atau menambahnya

1. **Mode WA tidak ditanyakan di wizard** (spec 12.2), tetapi di halaman "Mulai". Mode API butuh token dan nomor yang belum dimiliki admin di menit pertama; bawaannya sudah Manual.
2. **Simulator dibuka tanpa login.** Wali memang tidak punya akun, dan kata sandi demo tertulis di layar. Akibatnya, siapa pun di Wi-Fi yang sama bisa membuka demo selama demo berjalan, jadi panduan menulis: "Jangan isi data santri asli di mode demo."
3. **Demo memakai mode API rekaan sejak awal**, supaya simulator langsung bisa dipakai. Mode Manual bisa dicoba lewat pengaturan.
4. **Panduan yang sudah ada dipindah** ke `docs/panduan/src/`. Belum ada rilis, jadi tidak ada tautan lama di program yang sudah beredar.
5. **Panduan disertakan di arsip rilis, tidak di dalam program**, karena batas ukuran program tinggal sekitar 1,18 MB.
6. **Tindakan pemilik setelah Plan 6:** mengaktifkan GitHub Pages (Settings → Pages → Source: GitHub Actions) dan membuat variabel `PANDUAN_SITUS`. Tanpa itu, panduan tetap bisa dibaca di GitHub dan di arsip rilis.
