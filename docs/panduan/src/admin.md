# Panduan Admin

Admin menyiapkan data pondok, membuat akun, dan memeriksa pendaftaran wali. Akun admin juga bisa
membuka semua yang bisa dibuka bendahara dan ustadz.

Pekerjaan admin yang lain ada di bab [WhatsApp](whatsapp.md) dan
[Pemasangan, backup, pembaruan, tunnel](operasional.md).

## Pengaturan awal

Halaman ini hanya muncul sekali, saat program baru dipasang. Cara membukanya ada di
[Pengaturan awal](operasional.md#pengaturan-awal).

| Isian | Keterangan |
|---|---|
| **Nama pondok** | Wajib. Tampil di kuitansi dan di halaman **Masuk** |
| **Alamat** | Tercetak di kuitansi |
| **Nama lengkap** | Nama admin pertama |
| **Username** | Untuk login. Huruf kecil, angka, titik, garis bawah, atau tanda hubung, 3 sampai 32 huruf |
| **Password (minimal 8 karakter)** dan **Ulangi password** | Pilih yang sulit ditebak |
| **Rekening tujuan transfer (boleh dikosongkan)** | Isi ketiganya (**Nama bank**, **Nomor rekening**, **Atas nama**), atau kosongkan semua dan isi nanti |
| **Logo pondok** | Boleh dikosongkan. File PNG atau JPG, paling besar 1 MB. Tampil di kuitansi dan di halaman **Masuk** |

Nama, alamat, dan logo bisa diubah lagi di [Data pondok](#data-pondok).

Setelah **Simpan**, halaman **Mulai** terbuka. Lanjutkan dengan
[Mulai cepat](mulai-cepat.md#4-ikuti-halaman-mulai).

## Beranda dan Pengaturan

**Beranda** berisi pekerjaan yang menunggu, lalu satu tombol besar untuk setiap pekerjaan. Setiap orang
hanya melihat tombol yang boleh dibukanya.

![Beranda admin: pekerjaan yang menunggu di garis kuning, lalu tombol-tombol besar](gambar/beranda.png)

Yang jarang diubah dikumpulkan di **Pengaturan**, yang hanya terlihat oleh admin.

![Halaman Pengaturan: Pondok, Data induk, dan Keamanan data](gambar/pengaturan.png)

## Data pondok

Buka **Pengaturan** → **Data pondok** untuk mengubah **Nama pondok**, **Alamat**, atau **Logo**, lalu tekan
**Simpan**.

- **Mengganti logo**: pilih file PNG atau JPG, paling besar 1 MB. Logo yang lama terganti.
- **Menghapus logo**: centang **Hapus logo**. Kuitansi dan halaman **Masuk** lalu tampil tanpa logo.
- Kuitansi lama ikut berubah: kalau dibuka lagi, yang tercetak nama, alamat, dan logo yang sekarang.

## Data induk

**Tahun ajaran**, **Kelas**, **Kamar**, dan **Halaqah** ada di **Pengaturan**, bagian **Data induk**.
Caranya sama di keempatnya:

- **Menambah**: tekan **Tambah kelas** (atau kamar, halaqah, tahun ajaran), isi, lalu **Simpan**.
- **Mengubah**: tekan namanya, ganti, lalu **Simpan**. Semua santri di dalamnya ikut memakai nama
  baru.
- **Menghapus**: tekan namanya, lalu **Hapus kelas ini** → **Ya, hapus**. Kelas, kamar, atau halaqah
  yang masih dipakai santri tidak bisa dihapus. Pindahkan dulu santrinya.

**Tahun ajaran** baru berupa catatan. Tagihan dan kelas santri tidak berubah karenanya, jadi boleh
diisi belakangan.

Halaqah perlu ustadz. Lihat [Persiapan halaqah](hafalan.md#persiapan-halaqah).

## Mengimpor santri dan wali

### Menyiapkan file

Pakai file Excel (.xlsx) atau CSV yang sudah ada, atau tekan **Unduh templat CSV** di halaman **Impor
data** dan isi templat itu.

- Baris pertama berisi judul kolom. Setiap baris di bawahnya satu santri.
- Ukuran file paling besar 5 MB.
- File Excel lama (.xls) tidak didukung. Simpan ulang sebagai .xlsx.
- Kalau NIS diawali angka 0, atur kolom NIS sebagai **teks** di Excel, supaya angka 0 tidak hilang.

| Isian | Wajib | Cara menulis |
|---|---|---|
| **NIS** | Ya | Berbeda untuk setiap santri |
| **Nama** | Ya | Nama lengkap |
| **Jenis kelamin** | Ya | `L` atau `P`. `Laki-laki`, `Perempuan`, `Putra`, dan `Putri` juga dikenali |
| **Tanggal lahir**, **Tanggal masuk** | | `14/03/2013`, `14-03-2013`, atau `2013-03-14`. Tanggal dulu, baru bulan |
| **Alamat** | | Bebas |
| **Kelas**, **Kamar**, **Halaqah** | | Namanya. Yang belum ada dibuat otomatis |
| **Nama wali** | | Satu wali per santri |
| **Hubungan wali** | | `Ayah`, `Ibu`, atau `Wali lain` |
| **WA wali** | | Nomor Indonesia, misalnya `0800-1234-5678` |

Tulis nama kelas dengan ejaan yang sama di semua baris. `7A` dan `7 A` menjadi dua kelas.

**Kakak dan adik**: tulis nomor WA wali yang sama di kedua baris. Program memakai satu data wali untuk
keduanya.

### Mengunggah dan mencocokkan kolom

1. Buka **Pengaturan** → **Impor data**.
2. Pilih filenya di **File**, lalu tekan **Unggah**.
3. Program menebak isi setiap kolom dari judulnya. Periksa satu per satu: di sebelah kiri isian
   program, di pilihannya judul kolom file Anda beserta contoh isinya.
4. Kalau tebakannya salah atau tertulis **(tidak dipakai)**, pilih kolom yang benar. Isian bertanda
   `*` wajib dipilih.
5. Tekan **Lihat pratinjau**.

![Mencocokkan kolom: setiap isian program dipasangkan dengan judul kolom di file](gambar/impor-kolom.png)

Di gambar, kolom NIS di file bernama "Nomor Induk", dan nomor WA wali bernama "Telepon Ayah".

### Memeriksa dan menyimpan

Pratinjau belum menyimpan apa pun.

1. Baca **Baris bermasalah**. Nomor barisnya sama dengan nomor baris di Excel.
2. Kalau ada yang perlu dibetulkan, betulkan di file, lalu tekan **Unggah file lain**. Kalau
   kolomnya yang tertukar, tekan **Ubah pencocokan kolom**.
3. Periksa beberapa nama di **Baris siap**.
4. Tekan **Simpan … santri**. Baris bermasalah dilewati.

![Pratinjau: dua baris siap dan satu baris dengan tanggal lahir yang salah](gambar/impor-pratinjau.png)

| Tulisan | Artinya |
|---|---|
| NIS sudah dipakai | Santri dengan NIS itu sudah ada di program |
| NIS ganda di dalam file | Dua baris memakai NIS yang sama |
| Jenis kelamin tidak dikenal (isi L atau P) | Isinya bukan L atau P |
| Tanggal lahir tidak valid | Tanggalnya tidak ada, misalnya 31 Februari, atau cara menulisnya lain |
| Nomor WA tidak valid | Terlalu pendek, terlalu panjang, atau bukan nomor Indonesia |

Baris yang sudah dibetulkan boleh diunggah dalam file yang sama. Santri yang sudah masuk ditolak
dengan "NIS sudah dipakai", jadi tidak dobel. Impor **tidak mengubah** santri yang sudah ada.

Wali dari impor menjadi **Kontak utama**, tetapi berstatus **Belum terdaftar**. Pesan WhatsApp baru
dibuat setelah [persetujuannya dicatat](whatsapp.md#mencatat-persetujuan-wali).

## Santri

### Menambah atau mengubah satu santri

1. Buka **Santri**, lalu tekan **Tambah santri**. Untuk mengubah, tekan nama santri, lalu **Ubah data
   santri**.
2. Isi, lalu tekan **Simpan**.
3. Untuk menambah wali, tekan **Tambah wali** di halaman santri. Kalau walinya sudah tercatat untuk
   kakak atau adiknya, cari dulu di **Pilih wali yang sudah ada**.
4. Centang **Jadikan kontak utama** untuk wali yang menerima tagihan.

### Memindah kelas

Biasanya dilakukan saat kenaikan kelas.

1. Buka **Santri**. Tekan **Saring**, pilih **Kelas** yang akan dipindah. Daftarnya menampilkan
   50 santri per halaman.
2. Centang santri yang naik.
3. Di bawah daftar, pilih **Kelas tujuan**.
4. Tekan **Pindahkan yang dicentang**.
5. Selama kelas asal masih berisi santri, layar menampilkan sisanya, misalnya "50 santri dipindah ke
   VIII A. Masih ada 12 santri di pencarian ini." Ulangi langkah 2 sampai 4 untuk yang juga naik.
   Kalau semuanya sudah pindah, layar menampilkan kelas tujuan.

Kalau santri dicari dengan nama, tanpa memilih kelas, hasil pencarian yang sama ditampilkan lagi
setelah dipindah.

Muncul "… santri tidak dipindah, karena kelasnya sudah berubah …"? Anda memakai daftar yang lama,
misalnya setelah menekan tombol kembali di browser. Periksa kelas santri itu di daftar yang baru.

Mulailah dari kelas **paling tinggi**, supaya santri yang baru naik tidak tercampur dengan yang belum
dipindah.

![Empat santri kelas VII A dicentang, dengan kelas tujuan VIII A](gambar/pindah-kelas.png)

### Santri lulus atau keluar

1. Buka **Santri** → nama santri → **Ubah data santri**.
2. Ganti **Status** menjadi `lulus` atau `keluar`, lalu tekan **Simpan**.

Santri itu tidak ditagih lagi dan tidak muncul di menu **Hafalan**. Tagihan lamanya yang belum lunas
tetap ada. Kerjakan satu per satu, dan sebelum tagihan bulan berikutnya dibuat.

## Pengguna

### Menambah pengguna

1. Buka **Pengaturan** → **Pengguna**, lalu tekan **Tambah pengguna**.
2. Isi **Username**, **Nama lengkap**, dan **Password (minimal 8 karakter)**.
3. Centang **Peran**-nya. Satu orang boleh punya lebih dari satu peran.
4. Tekan **Simpan**.
5. Beri tahu orangnya username dan passwordnya. Hanya admin yang bisa mengganti password.

![Formulir Tambah pengguna dengan peran Bendahara dicentang](gambar/pengguna-baru.png)

| Peran | Bisa membuka |
|---|---|
| **Admin** | Semuanya |
| **Bendahara** | **Terima bayaran**, **Santri**, **Keuangan**, dan **Kirim WhatsApp** untuk pesan tagihan dan pembayaran |
| **Ustadz** | **Santri** dan **Hafalan**, hanya santri di halaqahnya sendiri. Yang [ditunjuk sebagai petugas](absensi.md#menunjuk-petugas) juga **Absensi** |

Jangan memakai satu akun bersama-sama. Program mencatat siapa yang menerima uang dan siapa yang
mencatat setoran.

### Lupa password, atau orangnya berhenti

Buka **Pengaturan** → **Pengguna**, lalu tekan username-nya.

- **Lupa password**: isi **Password baru (minimal 8 karakter)**, lalu tekan **Atur ulang password**.
- **Berhenti bekerja**: tekan **Nonaktifkan pengguna ini** → **Ya, nonaktifkan**. Catatannya tetap
  ada. Akun bisa diaktifkan lagi dengan **Aktifkan kembali**.

Keduanya mengeluarkan orang itu dari semua perangkat.

Buat **dua akun admin** untuk dua orang. Kalau satu orang lupa password, yang lain bisa menolong. Kalau
hanya ada satu admin, akun itu tidak bisa dinonaktifkan.

## Memeriksa pendaftaran wali

Bagian ini hanya untuk WhatsApp mode **API resmi**. Setelah wali mengirim `DAFTAR`, **Beranda**
menampilkan permintaannya. Menyetujui berarti membuka tagihan dan hafalan anak kepada pemegang nomor
itu, jadi baca dulu:

- [Menyetujui](whatsapp.md#menyetujui): arti setiap tombol;
- [Hati-hati: menyetujui berarti membuka data](whatsapp.md#hati-hati-menyetujui-berarti-membuka-data):
  kapan harus ditolak.

Di mode **Manual** tidak ada pendaftaran. Admin
[mencatat persetujuan setiap wali](whatsapp.md#mencatat-persetujuan-wali).

## Pekerjaan rutin

- **Setiap hari**: buka **Beranda**. Kerjakan
  [peringatannya](operasional.md#peringatan-di-beranda) kalau ada. Di mode API, periksa juga
  **Kotak masuk**.
- **Setiap bulan**: unduh [backup lengkap](operasional.md#backup-lengkap).
- **Saat ada versi baru**: [perbarui program](operasional.md#8-memperbarui-program).
