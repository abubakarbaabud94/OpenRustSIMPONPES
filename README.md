# OpenRustSIMPONPES

Sistem informasi pesantren open source dalam satu file program (Axum, Askama, htmx, SQLite).
Masih versi awal.

<p align="center">
  <img src="docs/panduan/src/gambar/beranda-hp.png" width="240" align="top" alt="Beranda bendahara di HP: bukti transfer yang menunggu, lalu tombol besar Terima bayaran, Santri, Kirim WhatsApp, dan Keuangan">
  <img src="docs/panduan/src/gambar/rekap-santri.png" width="240" align="top" alt="Rekap hafalan seorang santri di layar HP: total juz, halaman, dan ayat, serta grafik setoran 12 minggu terakhir">
  <img src="docs/panduan/src/gambar/wali-spp.png" width="240" align="top" alt="Percakapan di simulator WhatsApp: wali mengirim SPP, pondok membalas dengan daftar tagihan dan nomor rekening">
</p>
<p align="center">
  <img src="docs/panduan/src/gambar/beranda.png" width="370" align="top" alt="Beranda admin di PC: pekerjaan yang menunggu di garis kuning, lalu tujuh tombol besar">
  <img src="docs/panduan/src/gambar/kuitansi.png" width="370" align="top" alt="Kuitansi pembayaran uang makan Rp 450.000 dengan nama dan alamat pondok, siap dicetak">
</p>
<p align="center"><em>Beranda bendahara, rekap hafalan, dan wali yang menanyakan tagihan lewat WhatsApp. Di bawahnya Beranda admin di PC dan kuitansi. Semuanya data contoh dari mode demo.</em></p>

## Fitur

**Mudah dipakai**

- Beranda dengan satu tombol besar per pekerjaan, sesuai peran masing-masing
- Pekerjaan yang menunggu tampil paling atas, misalnya bukti transfer yang belum diperiksa
- Tulisan dan tombol besar, sama di HP dan PC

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

**Absensi jamaah** ([panduan](docs/panduan/src/absensi.md))

- Petugas cukup menandai santri yang tidak hadir, per salat, putra dan putri terpisah
- Rekap per santri dengan alpa terbanyak di atas, dan ekspor CSV
- Alasan tidak hadir hanya terlihat oleh petugas dan admin; rekap menulisnya sebagai "uzur"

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
- Absensi baru untuk salat berjamaah, belum untuk pelajaran.
- Belum ada nilai rapor, perizinan, tabungan santri, penggajian, dan pembayaran online
  otomatis.

## Memasang di Windows untuk pemula

Langkah ini tidak memakai perintah, cukup klik. Yang diperlukan: satu PC Windows 10 atau 11 (64-bit),
dan Wi-Fi kalau program juga mau dibuka dari HP. Internet hanya diperlukan untuk mengunduh program
dan mengirim WhatsApp.

### 1. Unduh dan siapkan

1. Buka halaman [Releases](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases). Unduh
   file yang namanya berakhiran `windows.zip`.
2. Buka folder **Downloads**, klik kanan file itu, pilih **Extract All** (Ekstrak Semua), lalu
   **Extract**.
3. Buka **File Explorer** → **This PC** → **Local Disk (C:)**, lalu buat folder baru bernama
   `OpenRustSIMPONPES`.
4. Buka folder hasil ekstrak sampai terlihat `openrustsimponpes` (jenisnya Application). Salin
   **semua isinya** ke folder baru itu.

### 2. Jalankan

1. Klik dua kali `openrustsimponpes` di folder `OpenRustSIMPONPES`.
2. Kalau muncul "Windows protected your PC", klik **More info**, lalu **Run anyway**. Windows belum
   mengenal program ini karena belum ditandatangani secara digital. Lanjutkan hanya kalau filenya
   Anda unduh dari halaman Releases di atas
   ([cara memeriksa keasliannya](docs/panduan/src/operasional.md#peringatan-smartscreen)).
3. Kalau Windows bertanya soal jaringan, pilih jaringan pribadi (private) dan klik **Allow**
   (Izinkan). Jangan klik Cancel, karena HP jadi tidak bisa membukanya.
4. Jendela hitam muncul dan browser terbuka sendiri. **Biarkan jendela hitam itu terbuka**: selama
   terbuka, program berjalan. Kalau browser tidak terbuka, ketik `127.0.0.1:8080` di browser.

### 3. Isi data pondok

1. Isi nama pondok, lalu buat username dan password admin. **Catat password-nya.**
2. Klik **Simpan**. Halaman **Mulai** terbuka dan menuntun langkah berikutnya, dari memasukkan data
   santri sampai membuat tagihan.
3. Sesudah itu semua pekerjaan dibuka dari **Beranda**. Kelas, kamar, akun, dan backup ada di
   **Beranda** → **Pengaturan**.

### 4. Buka dari HP

1. Sambungkan HP ke Wi-Fi yang sama dengan PC.
2. Lihat jendela hitam di PC, cari tulisan **Dari HP/LAN**, lalu ketik alamat di belakangnya di
   browser HP.

### 5. Supaya menyala sendiri (disarankan)

1. Tutup dulu program: klik jendela hitamnya, lalu tekan **Ctrl** dan **C** bersamaan.
2. Di folder `OpenRustSIMPONPES`, klik dua kali **Pasang layanan**.
3. Windows meminta izin. Klik **Yes** (Ya).
4. Tunggu sampai muncul "Layanan terpasang", lalu catat alamat **Dari HP/LAN**.

Mulai sekarang program menyala sendiri bersama PC, tanpa jendela hitam. Buka lewat browser di
`127.0.0.1:8080`.

### Mau coba-coba dulu?

Klik dua kali **Coba demo** di folder yang sama. Program terbuka dengan data contoh, dan password-nya
tertulis di halaman masuk. Data asli tidak tersentuh. Jangan isi data santri asli di mode ini. Untuk
berhenti, tutup jendela hitamnya.

### Kalau PC-nya masih Windows XP, 7, atau 8

PC itu **tidak bisa** menjadi tempat memasang program, karena program memerlukan Windows 10 ke atas.
PC-nya masih bisa dipakai dengan cara lain:

| Keadaan | Yang bisa dilakukan |
|---|---|
| Ada satu PC lain dengan Windows 10 atau 11 | Pasang program di sana. PC lama cukup membukanya lewat browser, seperti HP di langkah 4 |
| PC lama 64-bit | Ganti sistemnya dengan Linux (Ubuntu 22.04 atau Debian 12 ke atas), lalu [pasang di sana](docs/panduan/src/operasional.md#3-memasang-di-linux-dan-raspberry-pi) |
| PC lama 32-bit | Hanya bisa membuka program lewat browser |

- Membuka program dari Windows XP, 7, atau 8 belum pernah dicoba. Pakai browser terbaru yang masih
  bisa dipasang. Di Windows XP tampilannya bisa berantakan.
- Mengganti Windows dengan Linux biasanya **menghapus isi PC**. Salin dulu semua data penting, dan
  minta bantuan orang yang paham, karena pemasangan di Linux memakai perintah.

### Yang perlu diingat

- **Jangan hapus folder `data`** di dalam folder `OpenRustSIMPONPES`. Semua data pondok ada di sana.
- **Backup** dibuat otomatis setiap hari, tetapi di PC yang sama. Sebulan sekali, buka
  **Pengaturan** → **Backup**, tekan **Unduh backup lengkap**, lalu simpan filenya di flashdisk
  ([selengkapnya](docs/panduan/src/operasional.md#5-backup)). File itu berisi data santri, jadi
  simpan di tempat aman.
- **Matikan mode tidur (sleep)** di PC itu supaya program tetap bisa dibuka dari HP.

Bingung atau gagal di satu langkah?
[Tulis di sini](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/issues) langkah nomor berapa dan
apa yang muncul di layar. Tutup dulu nama santri dan nomor HP di tangkapan layar.

## Coba dulu lewat perintah

```sh
openrustsimponpes --demo
```

Perintah ini membuka seluruh program dengan data contoh, termasuk simulator WhatsApp, tanpa akun
Meta. Data pondok yang asli tidak tersentuh. Dari kode sumber:
`cargo run -- --demo`. Langkah lengkapnya: [Mencoba dengan mode demo](docs/panduan/src/demo.md).

## Panduan

Panduan lengkap bergambar ada di [docs/panduan/src](docs/panduan/src/index.md). Mulai dari:

- [Mulai cepat](docs/panduan/src/mulai-cepat.md): dari memasang sampai tagihan pertama
- [Mencoba dengan mode demo](docs/panduan/src/demo.md): skenario dari pendaftaran wali sampai
  konfirmasi pembayaran

Buku yang sama ikut di dalam arsip rilis, dan bisa dibaca tanpa internet: buka `index.html` di folder
`panduan`.

## Memasang lewat perintah

Program siap pakai untuk Windows, Linux, dan Raspberry Pi 64-bit ada di halaman
[Releases](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases). Cara memasang, backup, pindah PC, memperbarui, dan membuka akses dari luar:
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

Program hasil `cargo build --release` (Linux x86_64) berukuran 24,3 MB. Target: ≤ 25 MB.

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
