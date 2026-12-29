# Panduan Hafalan untuk Ustadz dan Admin

Tulisan **tebal** adalah nama menu, tombol, atau isian yang ada di layar.

Menu **Hafalan** hanya terlihat oleh akun **Admin** dan **Ustadz**. Ustadz hanya melihat santri
di halaqahnya sendiri. Admin melihat semua santri. Hanya santri aktif yang muncul di daftar.

## Untuk admin

### Persiapan halaqah

1. [Buat akun](admin.md#menambah-pengguna) untuk setiap ustadz, dengan peran **Ustadz**.
2. Buka **Pengaturan** → **Halaqah**. Kalau halaqahnya sudah dibuat oleh impor, tekan namanya. Kalau belum, tekan
   **Tambah halaqah** dan isi **Nama**.
3. Pilih **Ustadz**-nya, lalu tekan **Simpan**.
4. Masukkan santri yang belum punya halaqah: **Santri** → nama santri → **Ubah data santri** →
   **Halaqah** → **Simpan**.

### Memilih susunan jenis setoran (sekali di awal)

Buka **Hafalan** → **Pengaturan**. Pilih salah satu, lalu tekan **Pakai susunan ini**:

- **2 jenis: Ziyadah, Murajaah** (Ziyadah menambah hafalan);
- **3 jenis: Sabaq, Sabqi, Manzil** (Sabaq menambah hafalan).

Pilihan ini hanya muncul satu kali. Sesudahnya, jenisnya masih bisa diubah namanya,
ditambah, atau dinonaktifkan. Selama belum dipilih, setoran belum bisa dicatat.

### Menambah dan menonaktifkan jenis dan nilai

Nilai awalnya adalah `Mumtaz`, `Jayyid`, `Maqbul`, dan `Ulang`. Hanya `Ulang` yang tidak
dihitung.

- **Menambah**: **Tambah jenis setoran** atau **Tambah nilai**, isi **Nama**, lalu **Simpan**.
- **Menambah hafalan** (pada jenis): centang kalau jenis itu berisi hafalan baru.
- **Dihitung ke total hafalan** (pada nilai): centang kalau setoran dengan nilai itu dianggap
  lulus.
- **Menonaktifkan**: tekan namanya, hilangkan centang
  **Aktif (bisa dipilih saat mencatat setoran)**, lalu **Simpan**.

Jenis dan nilai tidak bisa dihapus, hanya dinonaktifkan, supaya riwayat lama tetap utuh.
Minimal satu jenis dan satu nilai harus aktif.

Hati-hati: mengubah nama, centang **Menambah hafalan**, atau centang
**Dihitung ke total hafalan** juga berlaku untuk setoran lama, sehingga total hafalan santri
bisa berubah. Kalau aturannya berubah hanya untuk ke depan, buat jenis atau nilai baru, lalu
nonaktifkan yang lama.

### Urutan hafalan

Di halaman yang sama, pilih **Urutan surah**, lalu **Simpan**:

- **Maju (Al-Fatihah sampai An-Nas)**: Al-Fatihah, Al-Baqarah, dan seterusnya sampai An-Nas.
- **Juz 30 dulu (An-Nas sampai An-Naba', lalu Al-Baqarah)**: Al-Fatihah, lalu An-Nas mundur
  sampai An-Naba', kemudian Al-Baqarah maju sampai Al-Mursalat.

Pada kedua urutan, santri yang belum punya setoran mulai dari **Al-Fatihah**. Urutan ini hanya
menentukan isian awal di formulir setoran. Ustadz tetap bisa memilih surah lain.

## Untuk ustadz

### Mencatat setoran

1. Buka **Hafalan**. Daftarnya berisi santri halaqah Anda beserta **Setoran terakhir**, yaitu
   **Tanggal setoran** paling baru. Untuk mencari, isi **Cari nama atau NIS**. Nama santri
   membuka rekapnya.
2. Tekan **Setor** pada nama santri.
3. Periksa isian yang sudah terisi, lalu isi **Ayat akhir** dan pilih **Nilai**.
4. **Catatan (boleh kosong)** paling banyak 200 huruf. **Tanggal setoran** sudah berisi hari
   ini; boleh dimundurkan, tidak boleh tanggal yang belum tiba.
5. Tekan **Simpan**. Muncul **Setoran … tersimpan** beserta tautan **Lihat**.

![Menu Hafalan di HP: daftar santri halaqah dengan tombol Setor](gambar/hafalan.png)

![Formulir Setor di HP: jenis, surah dan ayat, nilai, dan tanggal](gambar/setor.png)

Admin melihat satu halaqah pada satu waktu; ganti lewat pilihan **Halaqah**. Pencarian mencari
di semua halaqah. Daftar paling banyak menampilkan 100 santri; kalau muncul
**Terlalu banyak santri, ketik nama atau NIS untuk mencari**, pakai pencarian.

### Isian otomatis

- **Jenis setoran** berisi jenis yang terakhir dipakai untuk santri itu.
- **Surah awal** dan **Ayat awal** melanjutkan setoran terakhir yang menambah hafalan
  (misalnya Ziyadah), sesuai urutan hafalan.
- Kalau nilai setoran itu tidak dicentang **Dihitung ke total hafalan** (misalnya **Ulang**,
  atau nilai lain yang tidak dihitung), awalnya sama lagi, supaya diulang.
- "Setoran terakhir" ditentukan oleh **Tanggal setoran**, bukan waktu mencatatnya. Setoran susulan
  yang tanggalnya dimundurkan ke sebelum setoran terakhir tidak mengubah isian otomatis.
- **Murajaah** (jenis yang tidak menambah hafalan) tidak memajukan posisi. Untuk mencatat
  Murajaah, ganti **Surah awal** dan **Ayat awal** sesuai yang dibaca.
- Setoran yang dibatalkan tidak dipakai.
- Kalau urutan hafalan sudah habis, muncul
  **Urutan hafalan sudah selesai sampai surah terakhir**. **Surah awal** dan **Ayat awal**
  dikosongkan; pilih sendiri.

Selalu cocokkan isian otomatis dengan bacaan santri. Semuanya boleh diganti.

### Rentang lintas surah

**Surah akhir** otomatis mengikuti **Surah awal**. Kalau santri membaca sampai surah lain,
ganti **Surah akhir**, lalu isi **Ayat akhir**. Di bawahnya tertulis jumlah ayat surah tersebut.

Rentang selalu ditulis menurut urutan mushaf. Misalnya santri yang menyetor Al-Ikhlas sampai
An-Nas: **Surah awal** Al-Ikhlas ayat 1, **Surah akhir** An-Nas ayat 6, walaupun pondok memakai
urutan **Juz 30 dulu** dan santri menghafalnya dari An-Nas.

Kalau ditulis terbalik (**Surah awal** An-Nas, **Surah akhir** Al-Ikhlas), muncul
**Tulis menurut urutan mushaf: Surah awal Al-Ikhlas, Surah akhir An-Nas**. Tukar kedua surahnya,
lalu periksa lagi **Ayat awal** dan **Ayat akhir**.

### Membatalkan setoran yang salah

Setoran tidak bisa diubah atau dihapus. Batalkan yang salah, lalu catat ulang.

1. Buka setorannya: tekan **Lihat** sesudah menyimpan, atau tekan tanggalnya di **Riwayat**
   pada rekap santri.
2. Tekan **Batalkan setoran**, isi **Alasan pembatalan**, lalu **Ya, batalkan**.

Yang bisa membatalkan hanya pencatatnya (selama santrinya masih di halaqahnya) dan admin.
Setoran yang dibatalkan tetap terlihat di riwayat, dicoret.

Kalau muncul **Setoran ini sudah tersimpan sebelumnya**, formulir yang sama terkirim dua kali.
Setoran hanya tersimpan sekali, jadi tidak perlu dibatalkan. Periksa apakah isinya sudah benar.

### Rekap santri

Buka **Santri** → nama santri → **Rekap hafalan**, atau tekan nama santri di daftar **Hafalan**.
Isinya:

- Baris paling atas: total hafalan, misalnya `± 3,5 juz · ± 70,2 halaman · 1.234 ayat`:
  - ayat: jumlah ayat yang sudah dihafal; ayat yang sama hanya dihitung sekali;
  - halaman dan juz: perkiraan (tanda ±) dari ayat tersebut, termasuk halaman atau
    juz yang baru dihafal sebagian.
- **Juz selesai**: juz yang semua ayatnya sudah dihafal.
- **Setoran 12 minggu terakhir**: grafik jumlah setoran per minggu (semua jenis, tidak termasuk
  yang dibatalkan). Tanggal di bawah batang adalah hari Senin.
- **Riwayat**: semua setoran, terbaru di atas, termasuk yang dibatalkan.

![Rekap hafalan di HP: total, grafik 12 minggu, dan riwayat](gambar/rekap-santri.png)

Yang masuk total hanya setoran yang sah (tidak dibatalkan), berjenis menambah hafalan,
dan nilainya dihitung.

### Rekap halaqah: santri belum setor

Buka **Hafalan** → **Santri belum setor**. Isi **Belum setor dalam berapa hari** (1 sampai 60,
bawaan 3, hari ini ikut dihitung), lalu **Tampilkan**. Setoran jenis apa pun dengan nilai apa
pun dianggap sudah setor, kecuali setoran yang dibatalkan. Santri yang paling lama tidak setor ada di atas, lalu yang
**belum pernah setor**. Admin bisa memilih **Semua halaqah** atau satu halaqah.

## Tanya jawab

### Kenapa total hafalan tidak naik?

Salah satu dari ini:

- setorannya **Murajaah** (atau jenis lain yang tidak menambah hafalan);
- nilainya **Ulang** (atau nilai lain yang tidak dihitung);
- setorannya sudah **dibatalkan**;
- ayatnya sudah pernah dihitung sebelumnya.

### Santri pindah halaqah. Bagaimana riwayatnya?

Admin cukup mengganti **Halaqah** di data santri. Riwayat dan total hafalan ikut santrinya.
Ustadz yang baru langsung bisa melihatnya. Ustadz yang lama tidak bisa lagi membuka santri itu,
termasuk membatalkan setoran yang dulu ia catat; minta admin kalau perlu dibatalkan.

### Kenapa halaman dan juz hanya perkiraan?

Hitungan halaman memakai Mushaf Madinah 604 halaman. Kalau santri memakai mushaf lain,
nomor halamannya bisa berbeda. Jumlah ayat tidak terpengaruh jenis mushaf.

### Muncul "Jenis setoran belum diatur"

Admin belum memilih susunan jenis. Lihat
[Memilih susunan jenis setoran](#memilih-susunan-jenis-setoran-sekali-di-awal).
