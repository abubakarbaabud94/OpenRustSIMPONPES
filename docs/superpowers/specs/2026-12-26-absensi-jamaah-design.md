# Desain: absensi jamaah

Tanggal: 2026-12-26 · Status: **menunggu persetujuan pemilik** · Asal: usulan di issue 7

Penanda: **[pemilik]** = diputuskan pemilik proyek. **[Claude]** = usulan Claude, boleh dikoreksi.

## 1. Tujuan

Pengurus cepat tahu santri mana yang sering tidak berjamaah, supaya bisa dibina. **[Claude: tujuan ini dugaan yang belum dibantah]**

**Berhasil kalau** petugas selesai mencatat satu salat untuk 200 santri dengan 10 yang tidak hadir dalam waktu paling lama 3 menit di HP. Ini target, belum diukur.

**Gagal walau jalan kalau:**
- petugas harus mengetuk tiap santri yang hadir;
- salat yang lupa dicatat membuat santri terhitung alpa;
- data haid terbaca oleh orang yang tidak bertugas.

## 2. Tidak termasuk

Kirim WA ke wali, tanggal hijriah, kartu atau sidik jari, absensi pelajaran, jadwal waktu salat, dan mencatat tanpa sambungan ke server.

## 3. Cara yang dipertimbangkan

| Cara | Untung | Rugi |
|---|---|---|
| **A. Daftar per kamar dengan kotak cari, tandai yang tidak hadir** **[pemilik: dipilih]** | Paling sedikit ketukan | Yang luput dari petugas tercatat hadir |
| B. Centang yang hadir | Yang luput ketahuan | Sampai 1.000 ketukan sehari untuk 200 santri |
| C. Cetak lembar, lalu salin | Tidak perlu HP di masjid | Kerja dua kali, rekap terlambat |

## 4. Siapa boleh apa

- Pencatatnya **satu petugas di masjid** **[pemilik]**, memakai akun ustadz. Tidak ada peran baru.
- **Admin menunjuk petugas**: akun ustadz mana untuk putra, mana untuk putri. Satu akun boleh memegang keduanya, dan satu bagian boleh punya beberapa petugas pengganti. **[Claude]** Alasannya: ustadz sekarang hanya melihat santri halaqahnya sendiri, sedangkan petugas melihat nama semua santri.

| | Admin | Petugas | Ustadz lain, bendahara |
|---|---|---|---|
| Mencatat dan membetulkan | Ya | Bagiannya saja | Tidak |
| Rekap dan riwayat | Ya | Bagiannya saja | Tidak |
| Pengaturan | Ya | Tidak | Tidak |

Menu "Absensi" hanya tampil untuk admin dan petugas. Hak petugas hilang begitu akunnya dinonaktifkan, peran ustadznya dicabut, atau penunjukannya dihapus.

## 5. Halaman

**Beranda absensi:** satu hari, bisa pindah tanggal. Tiap salat dan bagian menampilkan "Belum dicatat" atau jumlah yang tidak hadir.

```
Sabtu 26 Desember 2026        [< kemarin]
          Putra              Putri
Subuh     3 alpa, 2 uzur     Belum dicatat
Zuhur     Belum dicatat      Belum dicatat
```

**Mengisi absen:**

```
Subuh · Sabtu 26 Des · Putra       Cari: [ahm___]
Tidak hadir: 3 dari 214    [Salin uzur dari Isya 25 Des]
▸ Kamar Al-Fatih 1 (12)    1 tidak hadir
▾ Kamar Al-Fatih 2 (10)
   Ahmad Fauzi  (•)Hadir ( )Masbuk ( )Izin ( )Sakit ( )Alpa
                                           [Simpan]
```

- Daftarnya santri **aktif** dari bagian itu, dikelompokkan per kamar. Yang belum punya kamar masuk kelompok "Tanpa kamar".
- Semua mulai dari **Hadir**. **Haid** hanya ada untuk putri, dan server menolaknya untuk putra.
- **Salin uzur** menandai Izin, Sakit dan Haid seperti pada salat terakhir yang tercatat dalam 24 jam sebelumnya. Petugas tetap memeriksa sebelum menyimpan. **[Claude]**
- Kotak cari menyaring daftar di HP tanpa menghapus tanda yang sudah dibuat. Tanpa JavaScript, kotak cari dan tombol salin tidak tampil; daftar penuh tetap bisa diisi dan disimpan.
- Kalau sambungan putus saat menyimpan, tanda yang sudah dibuat tetap ada di layar dan petugas bisa menekan Simpan lagi.

**Rekap:** pilih rentang tanggal (bawaan 30 hari terakhir), bagian, dan kamar. Urutannya alpa terbanyak dulu. Bisa diunduh sebagai CSV.

| Santri | Kamar | Hadir | Masbuk | Uzur | Alpa | Kehadiran |
|---|---|---|---|---|---|---|

**Riwayat satu santri:** daftar salat yang tidak dihadiri tepat waktu, dibuka dari rekap.

**Pengaturan:** salat yang diabsen dan petugasnya.

## 6. Aturan

- **Salat yang bisa dipilih:** Subuh, Zuhur, Asar, Magrib, Isya (aktif sejak awal), serta Tahajud dan Duha (mati sejak awal). Salat Jumat dicatat sebagai Zuhur. Mematikan satu salat tidak menghapus catatan lamanya. **[Claude]**
- **Uzur** = Izin + Sakit + Haid. Rekap dan CSV **selalu** menulis gabungannya, untuk putra maupun putri, supaya haid tidak bisa ditebak dari sisa hitungan. Rinciannya hanya tampil di lembar absen dan riwayat santri.
- **Kehadiran** = (Hadir + Masbuk) ÷ (Hadir + Masbuk + Alpa). Uzur tidak dihitung. Kalau pembaginya nol, tertulis "-". **[Claude]**
- **Belum dicatat** tidak masuk hitungan apa pun.
- **Tanggal:** tidak boleh di masa depan. Petugas boleh mencatat atau membetulkan sampai 7 hari ke belakang, admin tanpa batas. **[Claude]**
- **Daftar santri dibekukan saat pertama disimpan.** Santri yang masuk, lulus atau pindah kamar sesudahnya tidak mengubah lembar lama.
- **Dua orang menyimpan lembar yang sama:** yang kedua tidak menimpa diam-diam. Programnya memberi tahu bahwa lembar sudah diubah dan meminta memuat ulang.
- **Lembar salah tanggal atau salat** bisa dihapus oleh admin, sehingga kembali "Belum dicatat".
- **Log aktivitas** mencatat siapa, kapan, lembar mana, dan berapa santri yang berubah, **tanpa** nama dan tanpa haid.

## 7. Data

Migrasi baru `0005`; migrasi lama tidak diubah.

- **Lembar:** tanggal, salat, bagian (L/P), pencatat, waktu, nomor versi. Unik per tanggal + salat + bagian.
- **Isi lembar:** lembar, santri, status. Satu baris untuk **setiap** santri di daftar, termasuk yang hadir, supaya hitungan tidak bergantung pada data santri hari ini. 200 santri dan lima waktu berarti 365.000 baris setahun, jadi tabelnya dibuat ringkas dan ukuran serta kecepatan rekapnya **diukur** dengan data tiga tahun sebelum digabung ke `main`.
- **Petugas:** akun dan bagian. **Salat aktif:** di pengaturan yang sudah ada.

Santri yang punya catatan absen tidak bisa dihapus, sama seperti yang punya setoran. Backup lama tetap bisa dipulihkan dan absensinya kosong.

## 8. Ikut dikerjakan

- **Mode demo:** contoh absen 14 hari dan petugas contoh.
- **Panduan:** halaman baru "Absensi jamaah", dengan catatan bahwa isi backup memuat data haid.
- **README:** absensi jamaah pindah dari daftar "belum ada" ke daftar fitur.
- **Uji browser** di lebar layar 360 px, termasuk mencatat 200 santri.

## 9. Diserahkan ke pembangun

Nama alamat halaman dan tabel, pembagian file, dan bentuk tombol status, selama aturan di atas terpenuhi.
