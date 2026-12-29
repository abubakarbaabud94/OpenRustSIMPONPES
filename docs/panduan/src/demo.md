# Mencoba dengan mode demo

Mode demo adalah program yang sama, tetapi berisi data contoh: satu pondok dengan sekitar 120
santri, walinya, tagihan tiga bulan, setoran hafalan, dan absensi jamaah. Semuanya rekaan. Tidak ada pesan yang
benar-benar dikirim, dan Anda tidak perlu akun Meta.

## Sebelum mencoba

- **Jangan isi data santri asli di mode demo.** Password akunnya tertulis di halaman masuk, dan siapa
  pun di Wi-Fi yang sama bisa membukanya. Nama dan percakapan di simulator terlihat tanpa login.
- Mode demo menyimpan datanya di folder sendiri, `data-demo`. Data pondok yang asli tidak tersentuh,
  dan kedua program boleh berjalan bersamaan di satu PC.
- **Jangan menjalankan demo dengan port 8080** di PC yang memakai tunnel Cloudflare. Tunnel meneruskan
  pesan dari internet ke port itu. Tanpa diatur, demo memakai port 8081, dan itu yang benar.

## Menjalankan demo

Siapkan dulu programnya: [unduh atau bangun](mulai-cepat.md#2-pasang-program), lalu taruh di foldernya
seperti di [Windows](operasional.md#menyiapkan-folder) atau
[Linux](operasional.md#menyiapkan-folder-1). Layanan tidak perlu dipasang.

**Windows**

Klik dua kali `Coba demo.bat` di folder program. Lewat perintah:

1. Buka **Command Prompt** dari menu Start.
2. Jalankan:

   ```bat
   cd /d C:\OpenRustSIMPONPES
   openrustsimponpes.exe --demo
   ```

**Linux**

1. Buka terminal.
2. Jalankan:

   ```sh
   cd ~/openrustsimponpes
   ./openrustsimponpes --demo
   ```

Pertama kali, program menyiapkan data contoh. Tunggu sebentar. Lalu browser terbuka di
`http://127.0.0.1:8081/`. Kalau tidak terbuka, ketik sendiri alamat itu. Biarkan jendela hitamnya
terbuka selama Anda mencoba.

Untuk membuka demo dari HP, sambungkan HP ke Wi-Fi yang sama, lalu ketik alamat di belakang tulisan
"Dari HP/LAN" di jendela hitam. Windows bisa bertanya apakah program boleh memakai jaringan.
**Izinkan**, untuk jaringan pribadi (private). **Jangan tekan Batal: itu bisa memblokir program asli
juga**, karena demo dan program asli adalah file yang sama. Akibatnya, HP tidak bisa lagi membuka
program asli.

Kalau sudah terlanjur dibatalkan, tutup demo dengan Ctrl+C, lalu:

- Kalau program asli dipasang sebagai layanan, copot lalu pasang lagi layanannya. Data tidak berubah,
  dan aturan yang memblokir ikut dihapus. Di **Command Prompt sebagai administrator**:

  ```bat
  cd /d C:\OpenRustSIMPONPES
  openrustsimponpes.exe uninstall-service
  openrustsimponpes.exe install-service
  ```

  Kalau dulu dipasang dengan `--data-dir`, tulis lagi `--data-dir` yang sama saat memasang.

- Kalau tidak, izinkan `openrustsimponpes.exe` di pengaturan Windows Firewall.

Soal tombol Batal ini **belum kami coba di PC Windows sungguhan**.

Untuk berhenti, tekan Ctrl+C di jendela itu. Isi demo tetap ada sampai dijalankan lagi.

![Halaman Masuk di mode demo, dengan daftar akun contoh dan passwordnya](gambar/demo-masuk.png)

Ada tiga akun contoh: `admin`, `bendahara`, dan `ustadz`. Password ketiganya `demo12345`.

## Skenario: dari pendaftaran sampai konfirmasi

Anda berperan sebagai tiga orang: wali, admin, dan bendahara. Siapkan **dua tab** di browser: satu
untuk HP wali, satu untuk kantor pondok. Kami memperkirakan sekitar 10 menit.

### Wali mendaftar

1. Di tab pertama, tekan **Tentang demo** di garis kuning, lalu **Buka simulator**. Halaman ini
   meniru HP wali.
2. Pilih **Joko Waluyo**. Ia wali Putri Husna, NIS 12345, dan nomornya belum terdaftar.
3. Tekan tombol **DAFTAR 12345**.
4. Tunggu beberapa detik. Pondok menjawab "Permintaan pendaftaran untuk NIS 12345 sudah kami terima.
   Admin pondok akan memeriksanya."

![Simulator: wali mengirim DAFTAR 12345 dan mendapat jawaban](gambar/wali-daftar.png)

### Admin menyetujui

1. Buka tab kedua di `http://127.0.0.1:8081/`, lalu masuk sebagai `admin`.
2. Di **Beranda**, tekan **3 permintaan pendaftaran WhatsApp menunggu**.
3. Cari permintaan dari nomor `6280031358025`. Label **cocok** berarti nomornya sama dengan yang
   tercatat di data wali.
4. Tekan **Setujui untuk Joko Waluyo**.
5. Kembali ke tab HP wali, tanpa memuat ulang. Muncul "Pendaftaran disetujui." dan daftar perintah.

![Permintaan pendaftaran Joko Waluyo dengan tombol Setujui dan Tolak](gambar/pendaftaran.png)

### Wali menanyakan tagihan

1. Di tab HP wali, tekan **SPP**.
2. Jawabannya berisi tagihan Putri Husna. Setiap tagihan punya nominal transfer dengan
   [kode unik](keuangan.md#apa-itu-kode-unik-dan-kenapa-nominal-transfernya-ganjil).
3. **Catat nominal transfer SPP yang paling atas**, misalnya Rp 300.113. Angka di layar Anda bisa
   berbeda.

![Simulator: jawaban SPP berisi dua tagihan dan rekening pondok](gambar/wali-spp.png)

### Wali mengirim foto bukti

1. Tekan **Kirim contoh foto bukti**. Program membuat gambar bukti transfer untuk tagihan paling atas.
2. Pondok menjawab "Bukti diterima, menunggu verifikasi bendahara."

![Simulator: foto bukti dikirim dan pondok menjawab sudah menerimanya](gambar/wali-foto.png)

### Bendahara menerima

1. Di tab kantor, buka **Beranda**, tekan **Keluar**, lalu masuk sebagai `bendahara`.
2. Buka **Keuangan** → **Verifikasi transfer**.
3. Tekan **Putri Husna**. Fotonya tampil.
4. Isi **Nominal diterima** dengan angka di foto. Bagian di bawahnya terisi sendiri: tagihannya
   **Cocok dengan kode unik**.
5. Tekan **Terima dan catat pembayaran**.

![Formulir Terima: nominal cocok dengan kode unik dan alokasi sudah terisi](gambar/bukti-transfer.png)

### Wali mendapat konfirmasi

1. Kembali ke tab HP wali. Muncul konfirmasi pembayaran dengan nomor kuitansinya.
2. Tekan **SPP** sekali lagi. Tagihan yang tadi dibayar tidak ada lagi di jawabannya.

![Simulator: konfirmasi pembayaran dengan nomor kuitansi](gambar/wali-konfirmasi.png)

Di program asli dengan mode **API resmi**, urutannya sama. Bedanya, wali memakai WhatsApp di HP-nya
sendiri.

## Coba juga

Simulator berisi beberapa wali dengan keadaan yang berbeda. Keterangannya ada di bawah setiap nama.

![Simulator: daftar HP wali yang bisa dipilih](gambar/simulator.png)

**Mencatat setoran hafalan**

1. Masuk sebagai `ustadz`, lebih baik dari HP.
2. Ikuti [Mencatat setoran](hafalan.md#mencatat-setoran).

**Wali berhenti**

1. Di simulator, tekan **Ganti HP wali**, lalu pilih **Dewi Kurniasih**.
2. Tekan **BERHENTI**. Sejak itu tidak ada tagihan atau rekap untuknya.

**Mengirim dengan mode Manual**

1. Masuk sebagai `admin`, lalu buka **Pengaturan** → **WhatsApp**.
2. Pilih **Manual**, lalu tekan **Simpan** di bawah.
3. Buka **Santri**, cari `Safira Lestari`, lalu tekan namanya.
4. Tekan **Kirim pesan tagihan ke wali**.
5. Di **Beranda**, tekan **Kirim WhatsApp**. Tekan **Buka simulator** untuk melihat HP walinya. Di program
   asli, tombol ini bernama **Buka WhatsApp**.
6. Kembali ke **Kirim pesan**, lalu tekan **Sudah dikirim**. Pesannya muncul di HP wali.
7. Untuk kembali, pilih **API resmi** di **Pengaturan** → **WhatsApp**, lalu tekan **Simpan**.

## Yang tidak bisa dicoba di demo

- Menghubungkan nomor ke Meta, memeriksa tunnel, dan memakai folder backup kedua. Program menjawab
  "Tidak tersedia di mode demo."
- Memasang demo sebagai layanan.
- Memindahkan data demo ke program asli. Backup demo ditolak oleh program asli, dan sebaliknya.

## Batas di mode demo

Demo berjalan di PC yang sama dengan program asli, dan siapa pun di Wi-Fi bisa membukanya. Supaya disk
dan memori PC tidak habis, demo punya batas. Program asli tidak memakai batas ini.

| Pesan | Artinya |
|---|---|
| Demo sudah penuh, … | Isi folder `data-demo` sudah 300 MB, biasanya karena banyak foto besar. Halaman masih bisa dibuka, tetapi tidak ada lagi yang bisa disimpan. [Kembalikan data contoh](#mengembalikan-data-contoh). |
| Demo sedang sibuk dengan file lain. | Beberapa orang sedang mengirim file, atau ada backup yang sedang dibuat. Tunggu sebentar, lalu coba lagi. |
| Kiriman tidak selesai dalam satu menit. | Sambungan terlalu lambat atau terputus. Coba lagi lebih dekat ke pemancar Wi-Fi. |
| Di mode demo, file yang dikirim paling besar 25 MB. | Pakai file yang lebih kecil. |
| Isi backup ini terlalu besar untuk mode demo (lebih dari 100 MB). | Pakai backup demo yang lebih kecil. |

## Mengembalikan data contoh

Tanggal di data contoh mengikuti hari data itu dibuat. Kalau demo dibuka lagi berminggu-minggu
kemudian, datanya terasa lama. Reset membuatnya baru lagi, dan menghapus semua yang Anda ubah,
termasuk foto dan backup di demo. Data asli tidak tersentuh.

1. Masuk sebagai `admin`.
2. Tekan **Tentang demo** di garis kuning.
3. Tekan **Kembalikan data contoh**. Tunggu sampai halaman **Masuk** terbuka.

Kalau disk PC benar-benar penuh, reset bisa gagal: hentikan demo, hapus folder `data-demo` (**bukan**
folder `data`), lalu jalankan demo lagi.

Semua orang harus login lagi. Kalau muncul "Demo sedang dipakai orang lain, …", coba lagi sebentar
lagi.

## Kalau demo tidak mau berjalan

| Tulisan di jendela hitam | Yang dilakukan |
|---|---|
| Database di folder ini tidak bisa diperiksa, … | Tutup demo lain yang masih berjalan, lalu coba lagi. Kalau tetap muncul, data demo rusak: hapus folder `data-demo`, lalu jalankan lagi. **Jangan menghapus folder `data`**, itu data pondok yang asli. |
| Folder data sedang dipakai program lain. | Demo sudah berjalan di jendela lain, mungkin dengan port lain. Pakai yang itu, atau tutup dulu. |
| Folder ini bukan folder demo. Mode demo tidak menyentuh data asli. | Anda memakai `--data-dir` ke folder yang bukan milik demo. Jalankan tanpa `--data-dir`. |
| Folder ini berisi data demo. Jalankan dengan --demo, atau pilih folder lain. | Program biasa dijalankan pada folder demo. Pakai folder data yang benar. |
| port 8081 tidak bisa dipakai | Program lain memakai port itu. Tambahkan port lain, misalnya `--demo --port 8082`. Jangan memakai 8080. |

## Setelah mencoba

Kalau cocok, lanjutkan ke [Mulai cepat](mulai-cepat.md). Folder `data-demo` boleh dihapus setelah demo
ditutup.
