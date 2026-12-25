# OpenRustSIMPONPES

Sistem informasi pesantren open source dalam satu file program (Axum, Askama, htmx, SQLite).
Masih dalam pengembangan.

## Memasang

Program siap pakai untuk Windows, Linux, dan Raspberry Pi 64-bit ada di halaman
[Releases](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases) setelah versi pertama
diterbitkan. Cara memasang, backup, pindah PC, memperbarui, dan membuka akses dari luar:
[Panduan Operasional untuk Admin](docs/panduan/src/operasional.md).

Supaya program menyala sendiri bersama PC, jalankan `openrustsimponpes install-service` (di Windows
dari Command Prompt sebagai administrator, di Linux dengan `sudo`).

## Menjalankan dari kode sumber

```sh
cargo run -- serve
```

Server berjalan di port `8080`. Pilihan yang tersedia:

- `--data-dir <folder>`: folder data (bawaan: `data/` di samping file program)
- `--port <nomor>`: port server (bawaan: isi `config.toml`)
- `--no-browser`: tidak membuka browser otomatis

## Keuangan

Jenis tagihan dan potongan, tagihan bulanan otomatis atau manual, pembayaran tunai dan cicilan,
kuitansi A5, verifikasi foto bukti transfer dengan kode unik, kelebihan bayar, pembatalan,
laporan tunggakan dan rekap pemasukan, serta ekspor CSV. Cara pakainya:
[Panduan Keuangan untuk Bendahara](docs/panduan/src/keuangan.md).

## Hafalan

Setoran hafalan per santri dengan isian otomatis, jenis dan nilai setoran yang bisa diatur,
pembatalan, rekap santri (total ayat, perkiraan halaman dan juz, grafik mingguan), dan daftar
santri yang belum setor. Cara pakainya:
[Panduan Hafalan untuk Ustadz dan Admin](docs/panduan/src/hafalan.md).

## WhatsApp

Pesan tagihan, konfirmasi pembayaran, bukti ditolak, dan rekap hafalan ke wali, dikirim manual
lewat tautan wa.me atau otomatis lewat WhatsApp Cloud API resmi. Di mode API, wali mendaftar
dengan `DAFTAR <NIS>`, bisa menanyakan `SPP` dan `HAFALAN`, mengirim foto bukti transfer, dan
berhenti dengan `BERHENTI`. Cara pakainya:
[Panduan WhatsApp untuk Admin dan Bendahara](docs/panduan/src/whatsapp.md).

## Ukuran program

Program hasil `cargo build --release` (Linux x86_64) berukuran 23,5 MB. Target: ≤ 25 MB.

## Uji browser

Uji menyeluruh di layar selebar 360 px, termasuk alur keuangan bendahara, hafalan, WhatsApp,
backup dan pemulihan, dan akses dari luar (memakai tiruan server Meta, jadi tidak ada yang dikirim ke Meta). Butuh Node.js serta paket `playwright` dan Chromium-nya
yang dipasang di luar repositori ini. Untuk pemasangan global, `run.sh` mengisi `NODE_PATH`
dengan `npm root -g` kalau belum diisi; kalau menjalankan `smoke.mjs` langsung, awali dengan
`NODE_PATH="$(npm root -g)"`.

```sh
tests/e2e/run.sh
```

Skrip membangun versi release, menjalankannya dengan folder data sementara, lalu menyimpan
tangkapan layar di `target/screenshots/`.

## Uji layanan dan rilis

`tests/service/linux.sh` dan `tests/service/windows.ps1` memasang layanan sungguhan, jadi hanya
jalan di CI. Untuk membuat rilis: samakan versi di `Cargo.toml`, tunggu CI di `main` hijau, lalu
buat tag `v<versi>`. Hasilnya berupa **draf** di halaman Releases, yang diterbitkan pemilik
repositori.

## Pustaka yang disertakan

- [htmx](https://htmx.org) 2.0.11 (`static/htmx.min.js`)

## Lisensi

OpenRustSIMPONPES adalah perangkat lunak bebas dengan lisensi
[GNU Affero General Public License v3.0 atau yang lebih baru](LICENSE) (AGPL-3.0-or-later).

Artinya, setiap pondok boleh memakai, menyalin, mengubah, dan membagikan program ini dengan bebas.
Kalau program yang **sudah diubah** dijalankan untuk orang lain (misalnya diakses lewat jaringan
atau internet), kode sumber versi ubahan itu wajib dibuka dengan lisensi yang sama. Setiap halaman
aplikasi menampilkan tautan "Kode sumber"; kalau mengubah program, arahkan tautan itu ke kode
versi Anda.

Data surah, juz, dan halaman: Tanzil Quran Metadata (tanzil.net), CC BY 3.0. Halaman mengikuti
Mushaf Madinah 604 halaman sebagai perkiraan.
