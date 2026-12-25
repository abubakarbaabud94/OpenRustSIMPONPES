# Mulai cepat

Bab ini menuntun Anda dari memasang program sampai tagihan pertama terkirim. Belum yakin? Coba dulu
[mode demo](demo.md).

## 1. Siapkan bahannya

- Satu PC yang akan menjadi [server](operasional.md#1-sebelum-mulai).
- Daftar santri dalam file Excel (.xlsx) atau CSV. Yang wajib hanya NIS, nama, dan jenis kelamin.
  Sebaiknya ada juga kelas, kamar, halaqah, nama wali, dan nomor WA wali.
- Nomor rekening pondok.
- Jenis tagihan dan nominalnya, misalnya SPP.
- Nama bendahara dan ustadz yang akan memakai program.

## 2. Pasang program

1. Ambil programnya. Setelah versi pertama terbit, unduh dari halaman
   [Releases](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases). Sebelum itu,
   [bangun dari kode sumber](kontributor.md#membangun-program).
2. Pasang menurut sistem PC server: [Windows](operasional.md#2-memasang-di-windows) atau
   [Linux dan Raspberry Pi](operasional.md#3-memasang-di-linux-dan-raspberry-pi).

## 3. Isi pengaturan awal

1. Buka [Pengaturan awal](operasional.md#pengaturan-awal) di PC server.
2. Isi data pondok dan akun admin. Arti setiap isian ada di
   [bab Admin](admin.md#pengaturan-awal).
3. Tekan **Simpan**. Halaman **Mulai** terbuka.

## 4. Ikuti halaman "Mulai"

Halaman ini berisi enam langkah wajib dan tiga langkah opsional. Kerjakan berurutan. Tekan judul
langkahnya, lalu kembali lewat menu **Mulai**. Tandanya berubah sendiri dari **Belum** menjadi
**Selesai**.

![Halaman Mulai: setiap langkah punya judul, penjelasan, dan tanda Selesai](gambar/mulai.png)

*Gambar dari mode demo. Di sana langkah wajibnya sudah selesai semua.*

### Impor santri dan wali

Unggah daftar santri, cocokkan kolomnya, periksa, lalu simpan. Ikuti
[Mengimpor santri dan wali](admin.md#mengimpor-santri-dan-wali).

### Periksa kelas dan kamar

1. Buka menu **Kelas**. Kelas yang tertulis di file impor sudah ada di sana.
2. Kalau ada yang kurang, tekan **Tambah kelas**, isi **Nama**, lalu tekan **Simpan**.
3. Lakukan yang sama di menu **Kamar**.

Pondok yang tidak memakai kamar bisa melewati bagian kamar. Langkah ini lalu tetap bertanda
**Belum**. Pengingatnya di **Beranda** bisa dihilangkan dengan tombol **Sembunyikan**.

### Tambah bendahara dan ustadz

Buat satu akun untuk setiap orang. Ikuti [Menambah pengguna](admin.md#menambah-pengguna).

### Buat halaqah dan pilih ustadznya

Ikuti [Persiapan halaqah](hafalan.md#persiapan-halaqah).

### Isi rekening tujuan

Ikuti [Rekening tujuan](keuangan.md#rekening-tujuan). Kalau rekening sudah diisi di pengaturan awal,
langkah ini sudah **Selesai**.

**Berhenti sebentar sebelum membuat jenis tagihan.** Setelah jenis tagihan **Bulanan** yang pertama
disimpan, program bisa membuat tagihan bulan ini sendiri, paling lama satu jam kemudian. Pesan
tagihan hanya dibuat untuk wali yang sudah terdaftar pada saat itu. Jadi kerjakan dulu:

1. **Persetujuan WhatsApp wali**: langkah [Pilih cara kirim WhatsApp](#pilih-cara-kirim-whatsapp).
2. **Teks pesan tagihan**: di mode Manual,
   [hapus kalimat "Balas SPP"](whatsapp.md#kalimat-balas-spp-di-pesan-tagihan).
3. **Tanggal tagihan**: kalau belum siap menagih, atau ada santri yang mendapat keringanan, ikuti
   [Menunda tagihan pertama](keuangan.md#menunda-tagihan-pertama). Mulai tanggal 28, caranya berbeda.

### Buat jenis tagihan

1. Ikuti [Jenis tagihan](keuangan.md#jenis-tagihan).
2. Kalau ada santri yang mendapat keringanan, isi [potongannya](keuangan.md#potongan-beasiswa-keringanan)
   sebelum tagihan dibuat.
3. Kalau tadi tanggal tagihan diundur, kembalikan ke tanggal yang Anda inginkan setelah semuanya siap.

### Pilih jenis setoran hafalan

Langkah ini opsional, tetapi ustadz baru bisa mencatat setoran sesudahnya. Ikuti
[Memilih susunan jenis setoran](hafalan.md#memilih-susunan-jenis-setoran-sekali-di-awal).

### Pilih cara kirim WhatsApp

Mode awalnya **Manual**: Anda mengirim pesan satu per satu dari WhatsApp sendiri. Untuk mulai, itu
cukup, dan tidak ada yang perlu diubah.

1. Bagikan [lembar untuk wali](wali-manual.md), dan kumpulkan persetujuannya.
2. Catat persetujuan **setiap wali** di program. Ikuti
   [Mencatat persetujuan wali](whatsapp.md#mencatat-persetujuan-wali).

Mode **API resmi** mengirim otomatis, tetapi persiapannya panjang. Lihat
[Memilih mode](whatsapp.md#1-memilih-mode).

### Atur folder backup kedua

Langkah ini opsional, tetapi penting: kalau PC server rusak, backup di dalamnya ikut hilang. Ikuti
[Folder kedua](operasional.md#folder-kedua).

## 5. Buat tagihan pertama

1. Buka **Keuangan** → **Tagihan**.
2. Tekan **Buat tagihan bulan ini**. Muncul jumlahnya, misalnya **2 tagihan dibuat**. Kalau jumlahnya
   0, tagihannya mungkin sudah dibuat program. Lihat daftarnya di bawah.
3. Periksa beberapa tagihan di daftar itu. Angka kecil di belakang nominal transfer adalah
   [kode unik](keuangan.md#apa-itu-kode-unik-dan-kenapa-nominal-transfernya-ganjil).
4. Buka **Keuangan** → **Kirim pesan**, lalu kirim pesannya kepada wali. Ikuti
   [Mengirim pesan](whatsapp.md#mengirim-pesan).

Kalau **Kirim pesan** kosong, walinya belum terdaftar saat tagihan dibuat. Setelah persetujuannya
dicatat, buat pesannya dari halaman santri: lihat [Pesan tagihan](whatsapp.md#pesan-tagihan).

![Halaman Tagihan dengan tombol Buat tagihan bulan ini dan daftar tagihan](gambar/tagihan.png)

## 6. Ajak yang lain

1. Buka **Beranda**. Di bawah **Buka dari HP** ada alamat program dan kode QR.
2. Minta bendahara dan ustadz menyambungkan HP ke Wi-Fi pondok, lalu memindai kode itu.
3. Beri tahu masing-masing username dan passwordnya.
4. Tunjukkan babnya: [Bendahara](keuangan.md) atau [Ustadz](hafalan.md#untuk-ustadz).

HP tidak bisa membuka halamannya? Lihat
[Masalah umum](operasional.md#hp-tidak-bisa-membuka-halaman-program).
