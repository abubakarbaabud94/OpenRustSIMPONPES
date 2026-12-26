# Kontributor

Bab ini untuk orang yang mengembangkan program, atau membangunnya sendiri. Anda perlu terbiasa dengan
terminal. Kode dan komentarnya berbahasa Inggris. Semua yang dibaca pengguna berbahasa Indonesia.

## Membangun program

Yang diperlukan:

- [Rust](https://www.rust-lang.org/tools/install). CI memakai versi 1.97.0.
- Kompiler C, karena SQLite ikut dibangun. Di Ubuntu dan Debian: `sudo apt install build-essential`.
  Di Windows, pemasang Rust menawarkan alat dari Visual Studio
  ([penjelasan rustup](https://rust-lang.github.io/rustup/installation/windows-msvc.html)).
- Git.
- Internet, untuk mengunduh pustaka saat pertama kali membangun.

Langkahnya:

```sh
git clone https://github.com/abubakarbaabud94/OpenRustSIMPONPES.git
cd OpenRustSIMPONPES
cargo build --locked --release
```

Hasilnya satu file di `target/release/`: `openrustsimponpes`, atau `openrustsimponpes.exe` di Windows.
File itu menggantikan isi unduhan dari halaman Releases. Salin ke foldernya:

- Windows: buat folder `C:\OpenRustSIMPONPES`, lalu salin `openrustsimponpes.exe` ke sana.
- Linux:

  ```sh
  mkdir -p ~/openrustsimponpes
  cp target/release/openrustsimponpes ~/openrustsimponpes/
  ```

Lanjutkan dengan memasang layanan di [Windows](operasional.md#memasang-layanan) atau
[Linux](operasional.md#memasang-layanan-1). Bagian yang memeriksa unduhan boleh dilewati.

Bangun program di sistem yang sama dengan PC server. Program Linux bisa gagal berjalan di Linux yang lebih
lama daripada tempatnya dibangun, dan program untuk PC biasa tidak berjalan di Raspberry Pi.

## Menjalankan saat mengembangkan

```sh
cargo run -- --demo
cargo run -- serve
```

Perintah pertama membuka [mode demo](demo.md) di port 8081, dan itu yang paling mudah untuk melihat
hasil perubahan. Perintah kedua menjalankan program biasa di port 8080 dengan data kosong. Datanya
ada di `target/debug/data-demo` dan `target/debug/data`.

| Pilihan | Artinya |
|---|---|
| `--data-dir <folder>` | Folder data yang lain |
| `--port <nomor>` | Port yang lain |
| `--no-browser` | Tidak membuka browser |

## Struktur kode

Program memakai Axum, Askama, htmx, dan SQLite. Halaman dibuat di server. Template, migrasi, dan berkas
statis masuk ke dalam program.

| Tempat | Isinya |
|---|---|
| `src/main.rs`, `src/server.rs`, `src/app.rs` | Perintah, hidup dan matinya server, dan semua rute |
| `src/auth`, `src/users`, `src/setup` | Login dan peran, akun, dan pengaturan awal |
| `src/mulai.rs` | Halaman **Mulai**. Kemajuannya dihitung dari isi database |
| `src/master`, `src/santri`, `src/wali`, `src/import` | Data induk, santri, wali, dan impor |
| `src/finance` | Tagihan, pembayaran, bukti transfer, dan laporan |
| `src/hafalan`, `src/quran` | Setoran dan rekap, serta data surah, juz, dan halaman |
| `src/wa`, `src/tunnel` | Antrean pesan, webhook, pendaftaran, dan alamat publik |
| `src/backup`, `src/service` | Backup dan pemulihan, serta layanan Windows dan Linux |
| `src/demo` | Data contoh, reset, dan simulator WhatsApp |
| `templates/`, `static/` | Halaman HTML, CSS, dan htmx |
| `migrations/` | Susunan database |
| `tests/` | Uji Rust, uji browser (`e2e/`), dan uji layanan (`service/`) |
| `docs/panduan/` | Buku ini |

Yang perlu dijaga:

- **Migrasi yang sudah ada tidak diubah.** Perubahan susunan database memakai berkas baru.
- Mode demo tidak menghubungi internet dan tidak membuka data asli.
- Program release paling besar 25.000.000 byte. Panduan dan gambarnya tidak dimasukkan ke program.
- Semua nama, nomor, dan rekening di contoh dan uji harus rekaan.

## Menguji

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

### Uji browser

Uji ini perlu Node.js, paket `playwright`, dan Chromium-nya. Pasang di luar repositori. CI memakai:

```sh
npm install --global playwright@1.63.0
playwright install --with-deps chromium
```

Lalu jalankan:

```sh
tests/e2e/run.sh
```

Skrip itu membangun program, lalu menjalankan dua uji di layar selebar 360 px. Masing-masing memakai
server, folder data, dan port sendiri:

- `smoke.mjs`: seluruh program, mulai dari folder data kosong;
- `demo.mjs`: skenario di bab [mode demo](demo.md) sampai reset.

Tiruan server Meta menangkap semua permintaan keluar, jadi tidak ada yang dikirim ke Meta. Tangkapan
layarnya ada di `target/screenshots/`.

### Uji layanan

`tests/service/linux.sh`, `tests/service/windows.ps1`, dan `tests/service/windows-klik.ps1` memasang
layanan sungguhan. Biarkan CI yang menjalankannya.

## Mengubah panduan ini

### Membangun buku

Buku ini dibuat dengan [mdBook](https://github.com/rust-lang/mdBook/releases/tag/v0.5.4) versi 0.5.4.
Isinya berkas Markdown di `docs/panduan/src/`. Unduh mdBook untuk sistem Anda, lalu jalankan perintah
di bawah. CI dan rilis memasangnya dengan `.github/install-mdbook.sh`, yang mematok versi dan
SHA-256-nya.

```sh
mdbook build docs/panduan
```

Buku yang sudah jadi ada di `docs/panduan/book/`. Buka `index.html` di folder itu dengan browser.

### Memeriksa perubahan

`mdbook serve docs/panduan --open` menampilkan buku dan memperbaruinya setiap kali berkas disimpan.
Sebelum menyimpan perubahan ke Git, bangun bukunya, lalu periksa tautan, jangkar, dan gambarnya.
Pemeriksaan ini tidak memakai internet:

```sh
node docs/panduan/periksa.mjs
```

Aturannya:

- Coba setiap langkah di program yang berjalan, dan salin nama tombolnya dari layar.
- Tulis satu petunjuk di satu tempat. Dari bab lain, beri tautan.
- Jangan mengubah judul bagian tanpa memeriksa tautannya. Program juga menautkan ke satu bagian di
  `operasional.md`.
- Setelah mengubah [lembar untuk wali](wali.md), cetak lagi dan pastikan tetap satu halaman A4.
- Buku tidak memuat skrip, huruf, atau analitik dari situs lain.

### Membuat ulang gambar

Lakukan setelah mengubah halaman yang ada di gambar. Alatnya sama dengan [uji browser](#uji-browser).

```sh
cargo build --release
NODE_PATH="$(npm root -g)" node tests/e2e/panduan.mjs
```

Skrip itu menjalankan demo dengan data baru, lalu memotret ulang semua gambar. Skrip gagal kalau satu
gambar lebih dari 150 KB, atau semuanya lebih dari 2,5 MB. Tanggal di gambar mengikuti hari itu.

Lihat setiap gambar sebelum menyimpannya, dan cocokkan dengan teks di sekitarnya. Setiap gambar perlu
teks alternatif, dan setiap langkah harus tetap jelas tanpa gambar.

### Menerbitkan panduan sebagai situs

Panduan selalu bisa dibaca di GitHub, jadi situs ini tidak wajib. Workflow **Panduan**
menerbitkannya ke GitHub Pages, dan dilewati selama belum dinyalakan. Pemilik repositori
menyalakannya di GitHub:

1. Buka **Settings** → **Pages**. Di bagian **Build and deployment**, **Source**, pilih **GitHub Actions**.
2. Buka **Settings** → **Secrets and variables** → **Actions**, tab **Variables**. Tekan **New
   repository variable**. Isi nama `PANDUAN_SITUS` dan nilai `ya`.
3. Buka **Actions** → **Panduan** → **Run workflow**, dan pilih branch `main`.

Alamatnya `https://abubakarbaabud94.github.io/OpenRustSIMPONPES/`. Setelah itu, situs diperbarui
sendiri setiap kali isi `docs/panduan/` di `main` berubah.

Untuk mematikannya, hapus variabel `PANDUAN_SITUS`. Situs lalu tidak diperbarui lagi, tetapi yang
sudah terbit masih bisa dibuka. Untuk menurunkannya juga, buka **Settings** → **Pages**, tekan tombol
titik tiga di samping alamat situs, lalu pilih **Unpublish site**.

Langkah di bagian ini disusun dari dokumentasi GitHub dan belum dicoba di repositori ini.

## Membuat rilis

1. Ubah `version` di `Cargo.toml`, lalu jalankan `cargo build` supaya `Cargo.lock` ikut berubah.
2. Masukkan ke `main`, lalu tunggu sampai CI hijau.
3. Di GitHub, buka **Actions** → **Release** → **Run workflow**, biarkan branch `main`, lalu tekan
   tombol hijau **Run workflow**. Workflow berhenti kalau CI commit itu belum hijau, atau kalau tag
   versi itu sudah ada di commit lain.
4. Workflow **Release** membangun program untuk Windows, Linux, dan Linux ARM64, membuat tag (misalnya
   `v0.1.0`), lalu membuat **draf** di halaman Releases, lengkap dengan `SHA256SUMS`. Setiap arsip
   berisi program, `README.md`, `LICENSE`, dan buku ini di folder `panduan`.
5. Periksa drafnya. Pemilik repositori yang menerbitkannya.

Tag juga bisa dibuat dari komputer sendiri sebagai pengganti langkah 3. Kalau tag tidak sama dengan
versinya, workflow berhenti.

```sh
git tag v0.1.0
git push origin v0.1.0
```

## Lisensi

Program ini berlisensi AGPL-3.0-or-later. Kalau Anda menjalankan versi yang sudah diubah untuk orang
lain, kode sumbernya wajib dibuka. Arahkan tautan **Kode sumber** di program ke kode versi Anda.
