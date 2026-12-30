# Panduan Keuangan untuk Bendahara

Panduan ini untuk bendahara pondok. Tulisan **tebal** adalah nama menu, tombol, atau isian yang
ada di layar.

Menu **Keuangan** hanya terlihat oleh akun **Admin** dan **Bendahara**. Akun bendahara
[dibuat oleh admin](admin.md#menambah-pengguna).

Di **Beranda**, yang perlu dikerjakan tampil paling atas. Di bawahnya ada satu tombol besar untuk setiap
pekerjaan.

<img src="gambar/beranda-hp.png" width="300" alt="Beranda bendahara di HP: bukti transfer yang menunggu, lalu tombol Terima bayaran, Santri, Kirim WhatsApp, dan Keuangan">

Halaman depan **Keuangan** menampilkan **Uang masuk hari ini**, **Uang masuk bulan ini**,
**Tunggakan**, **Transfer menunggu verifikasi**, dan **Kelebihan belum dikembalikan**.

![Halaman depan Keuangan: ringkasan di atas dan menu di bawahnya](gambar/keuangan.png)

## 1. Persiapan (sekali di awal)

### Tanggal tagihan dan zona waktu

Buka **Keuangan** → **Pengaturan**.

1. **Tanggal pembuatan tagihan bulanan (1 sampai 28)**: tanggal tagihan bulanan dibuat otomatis.
2. **Zona waktu pondok**: **WIB (UTC+7)**, **WITA (UTC+8)**, atau **WIT (UTC+9)**.
3. Tekan **Simpan**.

Nama, alamat, dan logo yang tercetak di kuitansi diatur admin di
[Data pondok](admin.md#data-pondok).

Tagihan bulan ini dibuat kalau tanggal itu **hari ini atau sudah lewat**. Jadi kalau tagihan bulan ini
belum ada dan Anda mengisi tanggal seperti itu, tagihannya dibuat paling lama satu jam kemudian.

### Rekening tujuan

Buka **Keuangan** → **Pengaturan**. Tekan **Tambah rekening**, isi **Nama bank**, **Nomor rekening**,
dan **Atas nama**, lalu **Simpan**. Rekening yang tidak dipakai lagi dibuka lalu ditekan
**Nonaktifkan**. Selama belum ada rekening, **Beranda** menampilkan pengingat.

### Jenis tagihan

Buka **Keuangan** → **Jenis tagihan** → **Tambah jenis tagihan**.

| Isian | Keterangan |
|---|---|
| **Nama** | Misalnya `SPP` atau `Uang Gedung` |
| **Nominal (Rp)** | Misalnya `300.000` |
| **Pengulangan** | **Bulanan** (dibuat tiap bulan) atau **Sekali** (dibuat manual) |
| **Berlaku untuk** | **Semua**, **Putra (L)**, atau **Putri (P)** |
| **Kelas** | Kosongkan untuk semua kelas |
| **Mulai menagih** | Hanya untuk tagihan bulanan yang pertama. Lihat [di bawah](#mulai-menagih) |

![Formulir Tambah jenis tagihan](gambar/jenis-tagihan.png)

Mengubah nominal hanya berlaku untuk tagihan **baru**. Tagihan yang sudah dibuat tidak berubah.
Jenis yang tidak dipakai lagi: hilangkan centang **Aktif (dipakai untuk tagihan baru)**.

### Mulai menagih

Saat jenis tagihan **Bulanan** yang pertama dibuat, atau diaktifkan lagi, sebelum ada tagihan bulanan,
program bertanya kapan mulai menagih:

- **Bulan ini**: tagihan bulan ini dibuat otomatis kalau **Tanggal pembuatan tagihan bulanan** hari ini
  atau sudah lewat, paling lama satu jam kemudian. Kalau belum, dibuat pada tanggal itu. Kalau program
  tidak berjalan saat itu, tagihannya dibuat saat program dijalankan lagi, juga setelah bulan berganti.
- **Bulan depan**: tagihan otomatis dimulai bulan depan. Tagihan bulan ini hanya dibuat kalau Anda
  menekan [Buat tagihan bulan ini](#tombol-buat-tagihan-bulan-ini).

Pilih **Bulan depan** kalau persetujuan wali atau [potongan](#potongan-beasiswa-keringanan) belum selesai
dicatat. Di bawah pilihannya tertulis berapa santri aktif yang belum punya wali terdaftar di WhatsApp.
Tagihan yang dibuat sebelum wali terdaftar tidak dikirimi pesan.

Sesudah itu program tidak bertanya lagi. Jenis tagihan bulanan berikutnya ikut jadwal yang sama.

### Potongan (beasiswa, keringanan)

Buka halaman santri (**Santri** → nama santri), di bagian **Keuangan** → **Potongan** tekan
**Tambah potongan**. Pilih **Jenis tagihan**, **Bentuk potongan** (**Nominal (Rp)** atau
**Persen (%)**), isi **Besar potongan** dan **Alasan**, lalu **Simpan**.

Potongan dipakai saat tagihan **dibuat**, jadi atur potongan sebelum tagihan bulan itu dibuat.
Kalau terlambat, batalkan tagihannya lalu buat lagi untuk santri itu (lihat bagian 4). Santri
yang potongannya menutup seluruh tagihan tidak ditagih.

## 2. Pekerjaan harian

### Menerima uang tunai

1. Di **Beranda**, tekan **Terima bayaran**.
2. Ketik nama atau NIS di **Cari nama atau NIS**, lalu tekan nama santri.
3. Di **Tagihan belum lunas**, tekan **Bayar** pada tagihan yang dibayar.
4. Isi **Nominal** (sudah terisi sisa tagihan), pastikan **Metode** **Tunai**, cek
   **Tanggal bayar**, isi **Catatan** bila perlu.
5. Tekan **Simpan**.

![Formulir Bayar dengan metode Tunai](gambar/bayar.png)

Satu pembayaran untuk satu tagihan. Kalau wali membayar dua tagihan, ulangi untuk tagihan kedua.

### Cicilan

Isi **Nominal** lebih kecil dari sisa tagihan. Tagihan berstatus **Sebagian** sampai lunas.
Setiap cicilan punya kuitansi sendiri yang mencantumkan sisa tagihan.

### Mencetak kuitansi

Setelah menyimpan, tekan **Cetak kuitansi**, lalu **Cetak**. Di jendela cetak pilih kertas **A5**.
Menu dan tombol tidak ikut tercetak. Kuitansi lama bisa dibuka lagi dari **Riwayat pembayaran**
di halaman **Bayar** santri.

![Kuitansi dengan tombol Cetak](gambar/kuitansi.png)

### Memverifikasi transfer

**Memasukkan bukti** (foto dari wali):

1. **Keuangan** → **Verifikasi transfer** → **Unggah bukti transfer**.
2. Kalau sudah tahu santrinya, cari di **Cari santri (boleh kosong)**.
3. Pilih **Foto bukti transfer** (JPG, PNG, atau WebP, maksimal 5 MB), lalu **Unggah**.

**Memeriksa bukti** (tab **Menunggu verifikasi**):

1. Buka buktinya. **Cocokkan dengan mutasi rekening**, jangan hanya percaya foto.
2. Isi **Nominal diterima** sesuai mutasi, sampai rupiah terakhir.
3. Kalau nominalnya pas dengan sisa tagihan ditambah kode unik, muncul
   **Cocok dengan kode unik** dan **Alokasi** terisi sendiri.
4. Kalau tidak ada yang cocok (cicilan, atau membayar beberapa tagihan sekaligus), cari di
   **Cari santri lain (boleh kosong)**, tekan namanya, lalu isi nominal pada tiap tagihan yang
   dibayar.
5. Cek **Tanggal transfer**, lalu tekan **Terima dan catat pembayaran**.

**Satu transfer untuk dua santri (kakak-adik)**: satu bukti hanya untuk satu santri. Unggah
foto yang sama **dua kali**, lalu terima masing-masing bukti untuk satu santri, dengan
**Nominal diterima** sebesar bagiannya saja. Misalnya transfer Rp 600.000: terima Rp 300.000
pada bukti kakak dan Rp 300.000 pada bukti adik. Jangan catat bagian adik sebagai kelebihan di
bukti kakak.

**Uang yang bukan untuk tagihan mana pun** (misalnya tagihannya sudah lunas): pilih santrinya,
kosongkan semua **Alokasi**, pilih **Kelebihan, harus dikembalikan**, lalu
**Terima dan catat pembayaran**. Seluruh nominal dicatat di **Kelebihan bayar**. Di rekap,
kelebihan seperti ini tercatat pada tanggal diterima di aplikasi, bukan **Tanggal transfer**.

Kalau buktinya salah atau uangnya tidak masuk, isi **Alasan penolakan** lalu **Tolak bukti**.
Bukti yang sudah diterima atau ditolak tidak bisa diproses lagi.

Transfer yang sudah dipastikan masuk tetapi tidak ada fotonya dicatat lewat **Terima bayaran**, dengan
**Metode** **Transfer (tanpa bukti)**. Kelebihan angka kode unik diisi di
**Selisih kode unik** (paling banyak Rp 9.999). Kalau uang lebihnya di atas Rp 9.999, foto atau
tangkap layar mutasi rekeningnya, lalu catat lewat **Unggah bukti transfer**.

### Pembulatan atau kelebihan bayar?

Kalau uang diterima lebih besar dari jumlah alokasi, pilih salah satu:

- **Pembulatan (paling banyak Rp 9.999)**: untuk angka kode unik (atau selisih kecil yang
  diikhlaskan). Dihitung sebagai uang masuk, tidak mengurangi tagihan lain.
- **Kelebihan, harus dikembalikan**: uang ini bukan pemasukan dan dicatat di
  **Keuangan** → **Kelebihan bayar**. Setelah uangnya dikembalikan, isi
  **Tanggal dikembalikan** lalu tekan **Tandai sudah dikembalikan**.

## 3. Pekerjaan bulanan

### Tagihan otomatis

Pada tanggal yang diatur di **Pengaturan**, program membuat tagihan untuk semua jenis
**Bulanan** yang aktif, bagi semua santri aktif yang sesuai. Program memeriksanya saat
dijalankan dan setiap satu jam, jadi komputer server harus menyala. Kalau program lama tidak
dijalankan, bulan yang terlewat disusulkan (paling banyak 12 bulan).

### Tombol "Buat tagihan bulan ini"

**Keuangan** → **Tagihan** → **Buat tagihan bulan ini**. Tekan tombol ini kalau:

- ada santri baru atau jenis tagihan baru setelah tagihan bulan ini dibuat, atau
- tagihan bulan ini ingin dibuat sebelum tanggalnya.

Aman ditekan berkali-kali: tagihan yang sudah ada tidak dibuat dua kali.

### Tagihan manual

**Keuangan** → **Tagihan** → **Buat tagihan**, untuk tagihan **Sekali**, bulan tertentu, atau
nominal khusus.

1. Pilih **Jenis tagihan** dan **Ditagihkan kepada** (**Satu santri**, **Kelas**, **Putra**,
   **Putri**, atau **Semua santri aktif**).
2. Untuk satu santri, isi **NIS atau nama santri (untuk satu santri)**. Untuk satu kelas, pilih
   **Kelas (untuk tagihan per kelas)**.
3. Isi **Bulan tagihan**. Kalau nominalnya khusus, isi
   **Nominal (Rp), kosongkan untuk nominal bawaan**.
4. Tekan **Buat tagihan**.

### Tunggakan

**Keuangan** → **Laporan tunggakan**. Saring menurut **Kelas**, **Kamar**, **Jenis tagihan**,
atau **Jatuh tempo sampai bulan** (bawaan: bulan ini), lalu tekan **Tampilkan**. Santri dengan
tunggakan terbesar ada di atas.

![Laporan tunggakan: saringan, total, dan rincian per santri](gambar/tunggakan.png)

### Rekap pemasukan

**Keuangan** → **Rekap pemasukan**.

- **Rekap harian**: isi **Dari tanggal** dan **Sampai tanggal**.
- **Rekap bulanan**: isi **Tahun**.

Pembayaran yang dibatalkan tidak dihitung; pada rekap harian ditampilkan terpisah di
**Pembayaran dibatalkan**. **Kelebihan bayar** juga ditampilkan terpisah.

### Membuka CSV di Excel

Tekan **Unduh CSV** di laporan tunggakan, rekap, atau bagian **Keuangan** halaman santri.
Pemisah kolomnya titik koma (`;`).

Supaya NIS yang diawali nol (misalnya `00123`) tidak berubah menjadi `123`, jangan klik dua kali
file-nya. Buka Excel, pilih **Data** → **From Text/CSV** (Dari Teks/CSV), pilih file-nya,
pastikan pemisahnya **titik koma**, lalu jadikan kolom NIS bertipe **Text**.

## 4. Memperbaiki kesalahan

Data keuangan tidak pernah dihapus. Yang salah **dibatalkan** dengan alasan, dan tetap tercatat.

### Membatalkan pembayaran

Buka pembayarannya, tekan **Batalkan pembayaran**, isi **Alasan pembatalan**, lalu
**Ya, batalkan**. Akibatnya:

- tagihannya terbuka lagi;
- nomor kuitansinya tidak dipakai ulang, dan kuitansinya bertanda **DIBATALKAN**;
- kode unik tagihan tetap, kecuali sudah dipakai tagihan lain; kalau begitu tagihan mendapat
  kode baru. Cek **Nominal transfer** di halaman tagihan sebelum memberi tahu wali.

### Kalau pembayaran yang dibatalkan berasal dari bukti transfer

Halaman pembayarannya menampilkan **Pembayaran ini dari bukti transfer** beserta tautan ke
buktinya. Buktinya tetap **Diterima** dan tidak bisa diproses lagi, padahal uangnya sudah masuk.
Catat ulang uang itu dengan salah satu cara:

- **Untuk tagihan yang benar**: **Terima bayaran** → pilih tagihan, **Metode**
  **Transfer (tanpa bukti)**, isi **Tanggal bayar** sama dengan tanggal transfer aslinya, dan
  angka kode uniknya di **Selisih kode unik**.
- **Kalau uangnya bukan untuk tagihan mana pun, atau lebih besar dari sisa tagihan**, urutannya:
  **unggah bukti baru, batalkan pembayaran lama, lalu terima bukti baru**.
  1. Unggah foto yang sama sebagai bukti baru (**Unggah bukti transfer**). Jangan diterima dulu.
  2. Batalkan pembayaran lama. Tulis di **Alasan pembatalan** bahwa uangnya dicatat ulang lewat
     bukti baru (sebutkan tanggal unggahnya).
  3. Terima bukti baru dengan **Kelebihan, harus dikembalikan**. Alokasi boleh diisi sebagian
     atau dikosongkan semua.

Catatan **Kelebihan bayar** dari bukti lama **tidak** ikut batal. Jadi yang dicatat ulang hanya
uang yang belum ada di **Kelebihan bayar**. Contoh: transfer Rp 350.000 dicatat sebagai
pembayaran Rp 300.000 dan kelebihan Rp 50.000. Setelah pembayarannya dibatalkan, catat ulang
Rp 300.000 saja.

### Catatan kelebihan bayar yang salah

Catatan **Kelebihan bayar** belum bisa dibatalkan. Kalau salah, **jangan** bayarkan uangnya dan
**jangan** tekan **Tandai sudah dikembalikan**. Tulis keterangannya di **Catatan (boleh kosong)**
saat mencatat ulang pembayaran yang benar (atau di buku catatan bendahara), lalu beri tahu
admin. Fitur pembatalan kelebihan akan ditambahkan nanti.

### Membatalkan tagihan

Buka tagihannya (**Keuangan** → **Tagihan**), tekan **Batalkan tagihan**, isi alasan, lalu
**Ya, batalkan**. Tagihan yang sudah ada pembayarannya harus dibatalkan pembayarannya dulu.

Kode unik tagihan yang dibatalkan bisa dipakai tagihan lain. Tagihan yang dibatalkan **tidak**
dibuat lagi oleh tagihan otomatis, tombol, atau pembuatan per kelompok. Kalau santri itu tetap
harus ditagih, buat lewat **Buat tagihan** dengan **Ditagihkan kepada** **Satu santri**.

## 5. Tanya jawab

### Apa itu kode unik, dan kenapa nominal transfernya ganjil?

Setiap tagihan yang belum lunas punya angka kecil yang berbeda, mulai dari `001`. **Nominal
transfer** adalah sisa tagihan ditambah kode itu. Contoh: sisa Rp 300.000 dengan kode `027`
menjadi Rp 300.027. Dengan begitu, mutasi rekening membantu mengenali siapa yang mentransfer
walaupun wali tidak menulis keterangan.

Nominal ini tidak selalu menunjuk ke satu tagihan. Setelah ada cicilan atau potongan, dua
tagihan bisa punya nominal transfer yang sama. Di halaman bukti, semua tagihan yang cocok
ditampilkan di **Cocok dengan kode unik**: pilih santri yang benar.

Kode hanya untuk transfer. Pembayaran tunai tidak memakainya. Kalau wali mentransfer tanpa kode,
terima buktinya dengan mencari nama santri.

### Jam komputer server salah. Bagaimana?

Tanggal pembayaran dan bulan tagihan mengikuti jam komputer server. Betulkan dulu jam dan
tanggalnya.

- Kalau tahunnya sangat tidak wajar (sebelum 2000 atau sesudah 2100), tagihan tidak dibuat.
  Pesan **Tanggal di komputer server tidak wajar. Periksa jam komputer.** hanya muncul saat
  menekan **Buat tagihan bulan ini**. Tagihan otomatis diam saja, tidak membuat apa pun.
- Kalau jam server **terlambat**, tanggal hari ini yang sebenarnya dianggap tanggal masa depan
  dan ditolak, misalnya **Tanggal bayar tidak boleh setelah hari ini**.

Kalau jam sempat maju dan tagihan bulan yang belum waktunya sudah terbuat:

1. betulkan jam;
2. batalkan tagihan yang salah;
3. sampai bulan yang salah itu terlewati, tagihan otomatis tidak berjalan, jadi tekan
   **Buat tagihan bulan ini** setiap bulan;
4. saat bulan yang tagihannya dibatalkan tiba, buat tagihannya per santri (**Satu santri**).

Tanggal bayar yang salah pada pembayaran diperbaiki dengan membatalkannya lalu mencatat ulang.

### Muncul "Kode unik habis"

Ada lebih dari 9.999 tagihan yang belum lunas sekaligus, sehingga tidak ada kode tersisa.
Lunasi atau batalkan sebagian tagihan lama, lalu buat tagihan lagi.
