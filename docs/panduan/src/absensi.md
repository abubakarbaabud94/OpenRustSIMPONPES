# Panduan Absensi Jamaah

Tulisan **tebal** adalah nama menu, tombol, atau isian yang ada di layar.

Satu petugas mencatat salat berjamaah dari HP. Semua santri dianggap hadir, jadi petugas hanya
menandai yang tidak hadir. Putra dan putri dicatat terpisah.

Menu **Absensi** hanya terlihat oleh **Admin** dan ustadz yang ditunjuk sebagai petugas.

## Untuk admin

### Menunjuk petugas

1. Kalau petugasnya belum punya akun, [buat akun](admin.md#menambah-pengguna) dengan peran **Ustadz**.
2. Buka **Absensi** → **Pengaturan**.
3. Pada nama petugas, centang **Mencatat putra**, **Mencatat putri**, atau keduanya. Satu bagian boleh
   punya beberapa petugas.
4. Tekan **Simpan**.

Petugas melihat nama semua santri di bagiannya dan alasan tidak hadirnya, **termasuk haid**. Pilih
petugas putri dengan pertimbangan itu.

### Memilih salat

Di halaman yang sama, centang **Salat yang diabsen**. Awalnya lima salat wajib. **Tahajud** dan
**Duha** bisa ditambahkan. Salat Jumat dicatat sebagai **Zuhur**.

Mematikan satu salat tidak menghapus catatan lamanya.

### Menghapus lembar yang salah

Kalau petugas mencatat di tanggal atau salat yang keliru, buka lembarnya, tekan **Hapus lembar ini**,
lalu **Ya, hapus lembar ini**. Salat itu kembali "Belum dicatat".

## Untuk petugas

### Mencatat satu salat

1. Sambungkan HP ke Wi-Fi pondok, lalu buka **Absensi**.
2. Tekan **Belum dicatat** pada salatnya.
3. Cari santri yang tidak hadir: ketik di **Cari nama atau NIS**, atau tekan nama kamarnya.
4. Tekan tandanya: **Masbuk** (terlambat), **Izin**, **Sakit**, **Haid** (hanya putri), atau **Alpa**
   (tanpa alasan). Salah tekan? Tekan **Hadir** lagi.
5. Cocokkan jumlah **tidak hadir** di tiap kamar dengan saf yang kosong.
6. Tekan **Simpan**.

![Lembar absen di HP: kotak cari, jumlah tidak hadir, dan tanda untuk tiap santri](gambar/absensi.png)

Yang tidak ditandai tercatat **hadir**. Jadi periksa jumlahnya sebelum menyimpan.

**Salin uzur** menandai santri yang izin, sakit, atau haid di salat sebelumnya, supaya tidak perlu
ditandai lagi satu per satu. Tombol ini muncul kalau ada yang bisa disalin dari 24 jam terakhir.
Periksa hasilnya, karena bisa saja ada yang sudah hadir.

### Membetulkan

Buka lagi lembarnya, ganti tandanya, lalu tekan **Simpan**. Petugas bisa mencatat dan membetulkan
sampai 7 hari ke belakang. Yang lebih lama hanya bisa oleh admin.

### Kalau gagal menyimpan

- **"tidak tersambung ke server"**: HP lepas dari Wi-Fi. Jangan tutup halamannya, tandanya masih ada.
  Sambungkan lagi, lalu tekan **Simpan**.
- **"baru saja disimpan orang lain"**: petugas lain menyimpan lembar yang sama sesudah Anda
  membukanya. Muat ulang halamannya, lalu tandai yang belum ada.

## Rekap

Buka **Absensi** → **Rekap**. Awalnya berisi 30 hari terakhir, dengan alpa terbanyak di atas. Bisa
dipilih per kamar dan tanggal, dan diunduh lewat **Unduh CSV**. Tekan nama santri untuk melihat
tanggal dan salatnya.

![Rekap absensi di HP, alpa terbanyak di atas](gambar/absensi-rekap.png)

- **Uzur** adalah gabungan izin, sakit, dan haid. Rekap dan CSV sengaja tidak memisahkannya, supaya
  haid tidak terbaca atau tertebak. Rinciannya hanya ada di lembar absen dan halaman santri.
- **Kehadiran** = (hadir + masbuk) dibagi (hadir + masbuk + alpa). Uzur tidak mengurangi kehadiran.
- **Belum dicatat** tidak dihitung, jadi salat yang lupa dicatat tidak merugikan santri.

## Tanya jawab

### Santri baru tidak ada di lembar lama

Daftar santri ditetapkan saat lembar pertama kali disimpan. Santri yang masuk atau pindah kamar
sesudahnya tidak mengubah lembar itu. Ia muncul mulai lembar berikutnya.

### Apakah wali diberi tahu?

Tidak. Absensi tidak dikirim lewat WhatsApp.

### Siapa lagi yang bisa membaca data haid?

Siapa pun yang memegang file backup, karena backup berisi seluruh data. Simpan backup dan flashdisknya
di tempat yang aman.
