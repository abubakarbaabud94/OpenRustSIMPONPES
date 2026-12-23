# Desain MVP — OpenRustSIMPONPES (open source, Rust)

Tanggal: 2026-12-14 · Status: **disetujui pemilik (2026-12-23)** · Nama proyek: **OpenRustSIMPONPES** **[keputusan pemilik]**

Penanda: **[keputusan pemilik]** = diputuskan pemilik proyek. **[usulan disetujui]** = diusulkan Claude lalu disetujui. **[keputusan Claude]** = diputuskan Claude dan boleh dikoreksi.

---

## 1. Tujuan dan alasan

Ini sistem informasi pesantren open source yang bisa dipakai banyak pondok **[keputusan pemilik]**. Bedanya dari proyek yang sudah ada (hampir semuanya PHP untuk shared hosting/cPanel):

- **Bisa jalan di PC bekas milik pondok.** Hasilnya satu file program, tanpa perlu memasang PHP, MySQL, atau web server.
- **Tetap jalan saat internet putus.** Server ada di jaringan lokal pondok. Kalau internet menyala, sistem otomatis juga bisa diakses dari luar.
- **Data tetap di pondok.** Tidak ada server pusat milik pihak ketiga.
- **Wali santri tidak perlu aplikasi atau akun.** Semua informasi untuk wali dikirim lewat WhatsApp **[keputusan pemilik]**.

### Tanda MVP berhasil (target, belum diukur)
- Pondok dengan 300 santri bisa memasang dan mulai memakai sistem dalam ≤ 30 menit, tanpa bantuan teknisi. Ini sudah termasuk impor data santri.
- Bendahara mencatat satu pembayaran tunai dalam ≤ 1 menit.
- Ustadz mencatat satu setoran hafalan dari HP dalam ≤ 30 detik.
- Internet mati satu hari penuh tidak mengganggu kerja di dalam pondok, dan pesan WA yang tertunda terkirim sendiri begitu internet kembali.

## 2. Sasaran, bukan sasaran, dan anti-sasaran

### Sasaran MVP
1. Data santri, wali, kelas, kamar, dan halaqah (kelompok hafalan).
2. Tagihan dan pembayaran, baik tunai maupun transfer bank.
3. Pencatatan setoran hafalan.
4. Komunikasi ke wali lewat WhatsApp dengan dua mode: manual dan API resmi.
5. Backup otomatis.

### Bukan sasaran MVP (ditunda)
- Tabungan dan uang saku santri **[keputusan Claude: ditunda]**
- PPDB online
- Akademik: nilai, rapor, jadwal
- Absensi
- Payment gateway (VA, QRIS)
- Impor mutasi rekening bank
- Portal atau akun untuk wali
- Aplikasi Android native
- Beberapa pondok dalam satu server (setiap pondok memasang sendiri)
- Bahasa selain Indonesia

### Anti-sasaran (MVP dianggap gagal walau fitur jalan, kalau:)
- Kerja harian di pondok butuh internet.
- Pemasangan atau perawatan butuh keahlian sysadmin, misalnya menyunting file konfigurasi, memasang database, atau memakai terminal untuk hal rutin.
- Nomor WA pondok bisa terblokir gara-gara cara sistem mengirim pesan.
- Data santri keluar dari pondok tanpa pilihan sadar dari admin.
- Halaman terasa berat di HP Android murah.

## 3. Batasan lingkungan

- **Server:** PC bekas x86_64 dengan RAM 2 GB atau Raspberry Pi 4 (ARM64). Sistem operasinya Windows 10/11 atau Linux.
- **Pengguna:** staf pondok dengan keterampilan komputer dasar, kebanyakan memakai HP Android murah lewat Wi-Fi pondok.
- **Internet:** sering putus. Sistem harus menganggap internet tidak selalu ada.
- **Skala per pondok:** sampai sekitar 2.000 santri dan sekitar 50 pengguna staf.

## 4. Pilihan cara membangun

| Cara | Ringkasan | Untung | Rugi |
|---|---|---|---|
| **A. Satu file program, tampilan dibuat di server** (Axum + SQLite + Askama + htmx) | Server menyusun HTML; CSS, JS, dan ikon ikut di dalam program | Satu file; ringan di HP murah; satu alat build (cargo); kontributor cukup paham Rust dan HTML | Tampilan yang sangat interaktif lebih repot dibuat |
| B. Rust untuk API, Svelte untuk tampilan | Tampilan berupa SPA yang digabung ke dalam program | Tampilan lebih kaya; bisa jadi PWA | Dua bahasa dan dua alat build; halaman lebih berat; lebih banyak kode |
| C. Aplikasi desktop (Tauri) | — | — | Dibuang karena staf bekerja dari HP, bukan dari PC server |

**Dipilih: A [keputusan pemilik].** Alasannya, cara ini paling sesuai dengan tujuan proyek: PC bekas, satu file, jalan tanpa internet, dan mudah untuk kontributor.

## 5. Arsitektur

- **Bahasa:** Rust (stable).
- **Web:** Axum.
- **Template:** Askama.
- **Interaksi:** htmx. File JS dan CSS dimasukkan ke dalam program, tanpa CDN.
- **Database:** SQLite lewat SQLx dengan mode WAL. Migrasi dimasukkan ke dalam program dan dijalankan otomatis saat start.
- **Satu proses** menjalankan web server, penjadwal tugas (tagihan bulanan, backup, pengiriman ulang WA), dan pekerja antrean WA.
- **Folder data:** satu folder berisi `data.db`, `uploads/` (foto bukti transfer), `backups/`, dan `config` (hanya port dan lokasi folder data). Semua pengaturan lain disimpan di database dan diubah lewat halaman web.
- **Rilis:** program siap pakai untuk `x86_64-windows`, `x86_64-linux`, dan `aarch64-linux`, dibuat lewat GitHub Actions.
- **Kode dan komentar** dalam bahasa Inggris, **tampilan** dalam Bahasa Indonesia **[keputusan Claude]**.

### Akses jaringan
- **Di dalam pondok:** `http://<IP-PC>:8080`. Halaman awal menampilkan alamat ini beserta kode QR supaya mudah dibuka di HP.
- **Dari luar (opsional):** lewat Cloudflare Tunnel. Ada dua kendala:
  - Webhook Meta (mode API) butuh alamat yang tetap, jadi perlu *named tunnel* dan domain sendiri. Domain berbayar tahunan; harganya tergantung ekstensi dan belum saya periksa.
  - *Quick tunnel* yang gratis alamatnya berubah setiap kali dijalankan, jadi hanya cocok untuk mode manual.
- **Cloudflared tidak dimasukkan ke dalam program [keputusan Claude].** Program menyediakan halaman panduan pemasangan dan memeriksa apakah tunnel sudah tersambung.
- **Konsekuensi akses dari luar:** semua halaman bisa dijangkau dari internet. Karena itu login wajib dibatasi percobaannya (rate limit) dan sesi diberi batas waktu.

## 6. Pengguna dan peran

| Peran | Hak akses |
|---|---|
| **Admin** | Semua: pengaturan, pengguna, data induk, verifikasi wali, backup |
| **Bendahara** | Tagihan, pembayaran, verifikasi transfer, laporan keuangan, kirim pesan tagihan |
| **Ustadz** | Melihat santri di halaqah yang dipegangnya, mencatat dan melihat setoran hafalan |

- Login memakai username dan password (hash argon2) dengan sesi cookie.
- Satu orang boleh punya lebih dari satu peran.
- Wali tidak punya akun **[keputusan pemilik]**.

## 7. Data induk

- **Santri:** NIS (unik, dipakai wali untuk mendaftar), nama, jenis kelamin, tanggal lahir, alamat, kelas, kamar, halaqah, status (aktif / lulus / keluar), tanggal masuk.
- **Wali:** nama, hubungan dengan santri, nomor WA, status pendaftaran WA, tanda **kontak utama** (satu per santri, penerima pesan tagihan dan rekap). Satu santri bisa punya beberapa wali, dan satu wali bisa punya beberapa santri (kakak-adik).
- **Kelas, kamar, halaqah:** daftar sederhana. Setiap halaqah punya satu ustadz penanggung jawab.
- **Tahun ajaran:** penanda periode. Kenaikan kelas massal tidak termasuk MVP; pemindahan kelas dilakukan per santri atau per pilihan banyak santri sekaligus.
- **Impor CSV/Excel** untuk santri dan wali **[keputusan Claude: penting agar onboarding ≤ 30 menit]**:
  - Admin mengunggah file apa pun, misalnya spreadsheet pondok atau ekspor EMIS, lalu **mencocokkan kolom** file itu ke kolom sistem. Pondok tidak wajib memakai templat kita.
  - Pencocokan kolom disimpan untuk impor berikutnya.
  - Sebelum disimpan, ada pratinjau yang menandai baris bermasalah: NIS ganda, nomor WA tidak valid, atau tanggal tidak terbaca.
  - Templat unduhan tetap tersedia untuk pondok yang belum punya data digital.

## 8. Tagihan dan pembayaran

### Jenis tagihan
- Dibuat sendiri oleh pondok, misalnya SPP, uang makan, daftar ulang, atau seragam.
- Setiap jenis punya: nama, nominal bawaan, dan sifat (bulanan atau sekali bayar).
- Jenis tagihan bisa berlaku untuk semua santri aktif atau hanya kelompok tertentu (kelas, jenis kelamin).

### Potongan per santri
- Berupa nominal tetap atau persen, untuk jenis tagihan tertentu.
- Ada keterangan alasannya, misalnya yatim atau beasiswa.

### Pembuatan tagihan
- Tagihan bulanan dibuat otomatis setiap tanggal 1. Tanggalnya bisa diatur.
- Bendahara juga bisa membuat tagihan manual untuk santri atau kelompok tertentu.

### Kode unik
- Wali mentransfer **per tagihan**, bukan digabung **[keputusan pemilik]**. Karena itu kode unik melekat pada satu tagihan.
- Setiap tagihan yang belum lunas mendapat kode 3 digit (001–999) yang unik di antara tagihan terbuka pada periode yang sama.
- Nominal yang ditampilkan untuk transfer adalah **sisa tagihan** ditambah kode unik. Untuk tagihan yang sudah dicicil, kodenya tetap sama.
- Selisih akibat kode unik dicatat terpisah sebagai pembulatan dan tidak mengurangi atau menambah tagihan **[keputusan Claude]**.
- Kalau tagihan terbuka di satu periode lebih dari 999, kode dibuat 4 digit.

### Cicilan
Satu tagihan boleh dibayar beberapa kali. Statusnya: belum bayar, sebagian, atau lunas.

### Satu pembayaran = satu tagihan **[keputusan Claude]**
- Setiap pembayaran dicatat ke tepat satu tagihan.
- Kalau sesekali wali tetap mentransfer untuk beberapa tagihan sekaligus, bendahara memecahnya menjadi beberapa pembayaran di layar verifikasi.
- **Kelebihan bayar** di luar kode unik tidak disimpan sebagai saldo, karena saldo atau tabungan bukan bagian MVP. Bendahara memilih salah satu:
  - membayarkan kelebihan itu ke tagihan lain santri yang sama, atau
  - mencatatnya sebagai "kelebihan, harus dikembalikan" sampai ditandai sudah dikembalikan.

### Pembayaran tunai
1. Bendahara mencari santri (nama atau NIS).
2. Bendahara memilih tagihan dan mengisi nominal.
3. Bendahara menyimpan. Kuitansi bisa dicetak (halaman cetak ukuran A5) dan ringkasannya dimasukkan ke antrean WA untuk wali.

### Pembayaran transfer
1. Wali mentransfer dan mengirim foto bukti ke nomor WA pondok.
   - **Mode API:** foto otomatis masuk antrean "Menunggu verifikasi" dan dihubungkan ke wali sesuai nomor pengirim.
   - **Mode manual:** bendahara mengunggah foto dari HP-nya, atau langsung mencatat pembayaran tanpa foto.
2. Bendahara mencocokkan dengan mutasi di aplikasi bank pondok (di luar sistem), lalu menekan **Terima** (mengisi nominal dan tagihan yang dibayar) atau **Tolak** (mengisi alasan).
3. Wali menerima pesan konfirmasi atau penolakan.

### Koreksi pembayaran
Pembayaran tidak bisa dihapus. Koreksi dilakukan dengan **membatalkan** pembayaran disertai alasan, dan pembatalan itu tercatat.

### Laporan
- Daftar tunggakan per kelas, kamar, atau jenis tagihan.
- Rekap pemasukan harian dan bulanan, dipisah tunai dan transfer.
- Riwayat pembayaran per santri.
- Semua laporan bisa diekspor ke CSV.

### Rekening tujuan
Nomor rekening pondok diatur di halaman pengaturan dan ditampilkan di pesan tagihan.

## 9. Hafalan (tahfidz)

### Isi satu setoran
- santri, tanggal, ustadz
- jenis setoran (lihat di bawah)
- **surah dan ayat awal sampai surah dan ayat akhir [keputusan pemilik]**
- nilai
- catatan

### Jenis setoran diatur pondok **[keputusan pemilik]**
Pondok memilih salah satu preset saat pertama kali memakai modul ini, lalu boleh mengubah nama, menambah, atau menonaktifkan jenis:
- **Preset 2 jenis:** Ziyadah, Murajaah
- **Preset 3 jenis:** Sabaq, Sabqi, Manzil

Setiap jenis punya tanda **"menambah hafalan"**. Hanya setoran dengan jenis bertanda ini (misalnya Ziyadah atau Sabaq) yang dihitung ke total hafalan dan dipakai untuk mengisi otomatis ayat berikutnya.

### Nilai diatur pondok **[keputusan Claude]**
- Daftar nilai bisa diubah. Bawaannya: Mumtaz / Jayyid / Maqbul / Ulang.
- Nilai yang ditandai "ulang" tidak dihitung ke total hafalan.

### Urutan hafalan diatur pondok **[keputusan Claude]**
Pengaturannya: **maju** (Al-Fatihah → An-Nas) atau **juz 30 dulu** (mulai dari An-Naba' / An-Nas, lalu mundur per surah).
- Pengaturan ini hanya dipakai untuk mengisi otomatis setoran berikutnya.
- Ustadz tetap bebas memilih surah dan ayat apa pun.

### Data Al-Qur'an
114 surah, jumlah ayat, serta pembagian juz dan halaman mushaf standar Kemenag dimasukkan ke dalam program. Dipakai untuk memvalidasi rentang ayat dan menghitung juz dan halaman yang sudah dihafal.

### Layar input untuk HP
1. Ustadz memilih santri dari halaqahnya.
2. Jenis setoran terisi dengan jenis yang terakhir dipakai.
3. Surah dan ayat awal otomatis terisi dengan lanjutan dari setoran "menambah hafalan" terakhir, mengikuti urutan pondok.
4. Ustadz cukup mengisi ayat akhir dan nilai, lalu menyimpan.
- **Rekap per santri:** total hafalan (juz dan halaman perkiraan), grafik setoran mingguan, dan riwayat.
- **Rekap per halaqah:** daftar santri yang belum setor dalam N hari.

## 10. WhatsApp

### Mode kirim (dipilih per pondok di pengaturan) **[usulan disetujui]**
- **Manual (bawaan):**
  - Sistem menyusun pesan per wali dan menampilkannya sebagai daftar di halaman "Kirim pesan".
  - Setiap baris punya tombol yang membuka tautan `wa.me/<nomor>?text=<pesan>`. Setelah mengirim, admin menandai pesan sebagai "sudah dikirim".
  - Di mode ini tidak ada pesan masuk otomatis.
  - **Batasan yang ditulis terang di dokumentasi:** setiap pesan dikirim satu per satu oleh admin, jadi pondok di atas sekitar 300 santri disarankan memakai mode API **[keputusan Claude]**.
- **API resmi (WhatsApp Cloud API Meta):**
  - Pengiriman otomatis. Pesan masuk diterima lewat webhook, jadi butuh named tunnel (lihat bagian 5).
  - Token, Phone Number ID, dan WABA ID diisi di halaman pengaturan.
- **Nomor WA:** dokumentasi menyarankan satu nomor khusus yang baru untuk mode API. Fitur *coexistence* Meta (satu nomor dipakai sekaligus di aplikasi WA Business dan API) belum dipastikan tersedia di Indonesia, jadi tidak dijadikan andalan **[keputusan Claude]**. Di mode manual, admin mengirim dari HP yang memegang nomor pondok.
- **Library tidak resmi (Baileys dan sejenisnya) tidak didukung** karena melanggar ketentuan WhatsApp dan berisiko nomor diblokir **[usulan disetujui]**.

### Antrean keluar (outbox)
- Semua pesan keluar masuk tabel antrean lebih dulu, apa pun modenya.
- Pekerja antrean mengirim pesan di mode API dan mencoba ulang dengan jeda yang makin panjang kalau internet mati.
- Setiap pesan berstatus: menunggu, terkirim, gagal, atau ditandai manual.
- Ada batas kirim per hari yang bisa diatur, bawaannya 250 penerima unik per 24 jam. Angka ini sesuai batas awal akun Meta yang belum terverifikasi. Sisa pesan dilanjutkan hari berikutnya.
- **Urutan prioritas:**
  1. balasan perintah wali
  2. konfirmasi pembayaran
  3. tagihan
  4. rekap hafalan
- Dokumentasi menganjurkan verifikasi bisnis di Meta untuk pondok di atas 250 santri, supaya batas kirimnya naik **[keputusan Claude]**.
- **Penerima:** pesan dari pondok (tagihan, rekap) hanya dikirim ke wali yang ditandai **kontak utama**, satu per santri. Semua wali terdaftar tetap bisa memakai perintah `SPP` dan `HAFALAN` **[keputusan Claude]**.

### Pendaftaran wali (opt-in) **[usulan disetujui]**
1. Wali mengirim `DAFTAR <NIS>` ke nomor pondok.
2. Sistem mencatat permintaan: nomor pengirim, NIS, dan waktu.
3. Admin melihat permintaan di samping data santri dan wali yang tercatat, lalu **Setujui** atau **Tolak**. Persetujuan admin mencegah orang asing mendaftar memakai NIS santri lain.
4. Setelah disetujui, nomor tersebut terhubung ke santri dan tercatat sebagai sudah opt-in (bukti untuk kebijakan Meta). Wali mendapat pesan sambutan berisi daftar perintah.
5. Wali bisa berhenti dengan mengirim `BERHENTI`. Setelah itu sistem tidak lagi mengirim pesan yang dimulai pondok ke nomor itu.
6. Di mode manual, admin mendaftarkan nomor wali langsung di data wali. Status opt-in dicentang dengan keterangan cara persetujuannya, misalnya formulir kertas.

### Perintah dari wali (hanya mode API, untuk nomor yang sudah terdaftar)
| Pesan | Balasan |
|---|---|
| `SPP` / `TAGIHAN` | Daftar tagihan terbuka semua anaknya, nominal + kode unik, dan rekening tujuan |
| `HAFALAN` | Rekap hafalan 4 minggu terakhir per anak |
| Foto / gambar | Masuk antrean verifikasi transfer; dibalas "Bukti diterima, menunggu verifikasi bendahara" |
| Lainnya | Daftar perintah yang tersedia; pesan diteruskan ke kotak masuk admin |

- Balasan dikirim dalam jendela layanan 24 jam setelah pesan wali.
- **Kotak masuk admin:** halaman sederhana untuk membaca pesan bebas dari wali dan membalas dengan teks dalam jendela 24 jam. Ini bukan aplikasi chat lengkap.

### Pesan yang dimulai pondok (template resmi Meta, kategori utility)
1. Tagihan bulanan baru
2. Konfirmasi pembayaran diterima
3. Bukti transfer ditolak
4. Rekap hafalan, frekuensinya diatur pondok: mati / mingguan / bulanan. Bawaannya **mati** untuk menekan biaya **[keputusan Claude]**.

Teks template bisa diubah dari halaman pengaturan, dan nama template di Meta dipetakan di sana. Pada mode manual, teks yang sama dipakai untuk tautan wa.me.

## 11. Backup dan pembaruan

- **Backup otomatis harian** memakai SQLite online backup ke folder `backups/` (bisa diarahkan ke flashdisk atau folder jaringan). 30 backup terakhir disimpan, termasuk folder `uploads/`, dalam bentuk zip.
- **Tombol "Unduh backup sekarang"** di halaman admin.
- **Pemulihan:** lewat halaman admin dengan mengunggah file backup. Program memvalidasinya, mengganti database, lalu restart.
- **Pembaruan:** ganti file program dengan versi baru. Saat start, program membuat backup otomatis sebelum menjalankan migrasi database.
- **Menjalankan sebagai layanan:** program menyediakan perintah `install-service`.
  - Di Windows, program didaftarkan sebagai Windows Service.
  - Di Linux, dibuatkan unit systemd.
  - Ini satu-satunya langkah yang memakai terminal atau klik kanan, dan hanya sekali.

## 12. Pertama kali dijalankan

1. Program dijalankan, lalu otomatis membuka browser di PC server.
2. Wizard mengisi:
   - nama pondok, alamat, logo
   - akun admin pertama
   - rekening bank
   - mode WA
3. Halaman "Mulai": impor santri dan wali, buat kelas, kamar, dan halaqah, buat jenis tagihan, tambah pengguna.
4. Halaman awal menampilkan alamat LAN dan kode QR untuk dibuka staf di HP.

## 13. Keamanan dan privasi

- Password di-hash dengan argon2. Login dibatasi percobaannya per IP dan per akun.
- Setiap peran hanya bisa membuka data sesuai haknya. Ustadz hanya melihat santri di halaqahnya.
- Ada log aktivitas untuk perubahan keuangan dan data santri: siapa, kapan, apa.
- Token API WhatsApp disimpan di database dan tidak pernah ditampilkan utuh setelah disimpan.
- Webhook Meta diverifikasi dengan signature `X-Hub-Signature-256`.
- Akses LAN memakai HTTP biasa (tanpa HTTPS) di MVP. Akses dari luar mendapat HTTPS dari Cloudflare. **Risiko:** password bisa disadap di Wi-Fi pondok yang terbuka. Ini diterima untuk MVP dan dicatat di dokumentasi.

## 14. Diserahkan ke pembangun

- Struktur modul dan crate, skema tabel persis, dan nama rute.
- Pilihan crate pendukung: penjadwal, zip, CSV/Excel, argon2, rate limiting.
- Tampilan visual, selama ringan dan nyaman di layar HP 360 px.
- Strategi pengujian. Minimal: uji logika tagihan, kode unik, potongan, dan cicilan; uji perintah WA; serta uji migrasi.
- Format halaman cetak kuitansi.
- Isi teks template pesan bawaan.

## 15. Tutorial dan simulasi **[keputusan pemilik: wajib ada]**

Bentuknya ditentukan Claude **[keputusan Claude]**:

### Tutorial lengkap
Ditulis dalam Bahasa Indonesia, disertai tangkapan layar, di folder `docs/panduan/` dan diterbitkan sebagai situs dokumentasi (mdBook, GitHub Pages).
1. **Pemasangan:**
   - Windows dan Linux, termasuk menjalankan sebagai layanan.
   - Raspberry Pi.
   - Cloudflare Tunnel.
2. **Panduan per peran:**
   - **Admin:** wizard awal, impor data, pengguna, verifikasi wali, backup dan pemulihan, pembaruan.
   - **Bendahara:** jenis tagihan, potongan, pembayaran tunai, verifikasi transfer, laporan.
   - **Ustadz:** mencatat setoran dan membaca rekap.
3. **WhatsApp:**
   - Mode manual.
   - Mode API langkah demi langkah: akun Meta Business, verifikasi, nomor, template, webhook.
4. **Panduan untuk wali:** satu halaman siap cetak atau siap dibagikan, berisi cara `DAFTAR`, `SPP`, `HAFALAN`, dan kirim bukti transfer.
5. **Panduan kontributor:** struktur kode, cara menjalankan, dan cara menguji.

### Simulasi (mode demo)
- Perintah `--demo` menjalankan program dengan database terpisah berisi data contoh: 1 pondok, sekitar 120 santri, wali, kelas, kamar, halaqah, tagihan 3 bulan beserta tunggakan, dan riwayat setoran hafalan.
- Ada akun contoh untuk setiap peran. Spanduk "MODE DEMO" tampil di semua halaman.
- **Simulator WhatsApp:** halaman yang meniru HP wali. Di sana pengguna bisa mengetik `DAFTAR 12345`, `SPP`, `HAFALAN`, atau mengunggah "foto bukti transfer", lalu melihat balasan sistem dan pesan keluar dari pondok. Semuanya tanpa akun Meta dan tanpa mengirim WA sungguhan. Simulator ini juga dipakai dalam pengujian otomatis alur WA.
- Tombol "Reset demo" mengembalikan data contoh ke keadaan awal.
- Mode demo tidak bisa menyentuh database asli.

## 16. Belum diputuskan (milik pemilik)

- Lisensi open source
