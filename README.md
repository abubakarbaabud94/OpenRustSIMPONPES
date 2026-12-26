# OpenRustSIMPONPES

Sistem informasi pesantren open source dalam satu file program (Axum, Askama, htmx, SQLite).
Masih dalam pengembangan.

<p align="center">
  <img src="docs/panduan/src/gambar/kuitansi.png" width="560" alt="Kuitansi pembayaran uang makan Rp 450.000 dengan nama dan alamat pondok, siap dicetak">
</p>
<p align="center">
  <img src="docs/panduan/src/gambar/rekap-santri.png" width="240" align="top" alt="Rekap hafalan seorang santri di layar HP: total juz, halaman, dan ayat, serta grafik setoran 12 minggu terakhir">
  <img src="docs/panduan/src/gambar/wali-spp.png" width="240" align="top" alt="Percakapan di simulator WhatsApp: wali mengirim SPP, pondok membalas dengan daftar tagihan dan nomor rekening">
</p>
<p align="center"><em>Kuitansi, rekap hafalan santri, dan wali yang menanyakan tagihan lewat WhatsApp. Semuanya data contoh dari mode demo.</em></p>

## Fitur

**Santri**

- Data santri, wali, kelas, kamar, halaqah, dan tahun ajaran
- Impor dari Excel atau CSV
- Pindah kelas banyak santri sekaligus

**Keuangan** ([panduan](docs/panduan/src/keuangan.md))

- Jenis tagihan dan potongan per santri
- Tagihan bulanan otomatis atau manual
- Pembayaran tunai, transfer, dan cicilan, termasuk kelebihan bayar dan pembatalan
- Pemeriksaan foto bukti transfer dengan kode unik
- Kuitansi A5 dengan logo pondok
- Laporan tunggakan, rekap pemasukan, dan ekspor CSV

**Hafalan** ([panduan](docs/panduan/src/hafalan.md))

- Setoran per surah dan ayat, dengan jenis dan nilai yang diatur pondok
- Rekap santri: total ayat, perkiraan halaman dan juz, dan grafik mingguan
- Daftar santri yang belum setor

**WhatsApp ke wali** ([panduan](docs/panduan/src/whatsapp.md))

- Pesan tagihan, konfirmasi pembayaran, bukti transfer yang ditolak, dan rekap hafalan
- Mode manual: petugas mengirim sendiri lewat tautan wa.me
- Mode API resmi (WhatsApp Cloud API): pesan terkirim otomatis. Wali mendaftar dengan
  `DAFTAR <NIS>`, menanyakan `SPP` dan `HAFALAN`, mengirim foto bukti transfer, dan berhenti dengan
  `BERHENTI`

**Pengelolaan** ([panduan](docs/panduan/src/operasional.md))

- Akun terpisah untuk admin, bendahara, dan ustadz
- Backup harian otomatis, salinan ke folder kedua, dan pemulihan
- Bisa dipasang sebagai layanan yang menyala bersama PC
- Akses dari luar pondok lewat Cloudflare Tunnel (opsional)
- Halaman "Mulai" untuk langkah pertama, mode demo, dan simulator WhatsApp

**Batasan sekarang**

- WhatsApp Cloud API, Cloudflare Tunnel, dan Raspberry Pi belum dicoba dengan layanan atau alat
  sungguhan, baru lewat uji otomatis.
- Wali tidak punya akun atau aplikasi. Semua kabar lewat WhatsApp.
- Belum ada absensi, nilai rapor, perizinan, tabungan santri, penggajian, dan pembayaran online
  otomatis.

## Coba dulu

```sh
openrustsimponpes --demo
```

Perintah ini membuka seluruh program dengan data contoh, termasuk simulator WhatsApp, tanpa akun
Meta. Data pondok yang asli tidak tersentuh. Selama belum ada
[rilis](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases), jalankan dari kode sumber:
`cargo run -- --demo`. Langkah lengkapnya: [Mencoba dengan mode demo](docs/panduan/src/demo.md).

## Panduan

Panduan lengkap bergambar ada di [docs/panduan/src](docs/panduan/src/index.md). Mulai dari:

- [Mulai cepat](docs/panduan/src/mulai-cepat.md): dari memasang sampai tagihan pertama
- [Mencoba dengan mode demo](docs/panduan/src/demo.md): skenario dari pendaftaran wali sampai
  konfirmasi pembayaran

Buku yang sama ikut di dalam arsip rilis, dan bisa dibaca tanpa internet: buka `index.html` di folder
`panduan`.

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

Mode demo berjalan dengan `cargo run -- --demo`, di port `8081` dan folder data sendiri (`data-demo/`).

## Ukuran program

Program hasil `cargo build --release` (Linux x86_64) berukuran 23,9 MB. Target: ≤ 25 MB.

## Mengembangkan

Struktur kode, uji Rust dan uji browser, gambar panduan, dan cara membuat rilis:
[Kontributor](docs/panduan/src/kontributor.md).

## Pustaka yang disertakan

- [htmx](https://htmx.org) 2.0.11 (`static/htmx.min.js`)
- Folder `panduan` di arsip rilis dibuat dengan [mdBook](https://github.com/rust-lang/mdBook) 0.5.4
  (MPL-2.0) dan memuat tema serta pustakanya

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
