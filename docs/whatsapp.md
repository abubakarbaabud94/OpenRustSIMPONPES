# Panduan WhatsApp untuk Admin dan Bendahara

Panduan ini untuk admin dan bendahara pondok. Tulisan **tebal** adalah nama menu, tombol, atau
isian yang ada di layar. Nama menu di situs Meta dan Cloudflare ditulis dalam bahasa Inggris,
sama seperti di situsnya.

Program bisa mengirim empat jenis pesan ke wali: **tagihan**, **konfirmasi pembayaran**,
**bukti transfer ditolak**, dan **rekap hafalan**.

Siapa bisa apa:

- **Admin**: semua. Menu **WhatsApp** di bagian atas membuka **Pengaturan WhatsApp**, dengan
  tautan ke **Kirim pesan**, **Semua pesan**, **Kotak masuk**, dan **Pendaftaran**.
- **Bendahara**: hanya **Keuangan** → **Kirim pesan**, dan hanya pesan tagihan, konfirmasi
  pembayaran, dan bukti ditolak. Rekap hafalan dan balasan dikirim oleh admin.

## 1. Memilih mode

Di **Pengaturan WhatsApp**, bagian **Mode**:

| | **Manual** (bawaan) | **API resmi** |
|---|---|---|
| Cara kirim | Satu per satu dari HP atau WhatsApp Web | Otomatis oleh program |
| Persiapan | Tidak ada | Akun Meta, nomor khusus, domain, tunnel |
| Biaya | Seperti memakai WhatsApp biasa | Dikenai biaya per pesan oleh Meta (bagian 4) |
| Wali daftar sendiri (`DAFTAR`), perintah `SPP`, kirim foto bukti | Tidak | Ya |
| **Kotak masuk** dan **Pendaftaran** | Tidak terisi | Terisi |

**Mode manual disarankan sampai sekitar 300 santri.** Di atas itu, menekan tombol satu per satu
akan memakan banyak waktu, terutama kalau rekap hafalan mingguan dinyalakan.

## 2. Siapa yang mendapat pesan

Pesan tagihan, konfirmasi, dan rekap hanya dibuat untuk wali yang:

1. menjadi **Kontak utama** santri itu,
2. berstatus **Terdaftar**, dan
3. punya nomor WA.

Pesan **bukti ditolak** dikirim ke wali yang mengirim fotonya lewat WhatsApp; untuk bukti yang
diunggah bendahara, ke kontak utama santrinya.

Kalau syaratnya tidak terpenuhi, pesannya **tidak dibuat sama sekali**, dan tidak disusulkan
setelah wali terdaftar.

Kontak utama diatur di halaman santri: tombol **Jadikan kontak utama**.

**Nomor luar negeri belum didukung.** Hanya nomor Indonesia (`08…` atau `+62…`) yang bisa
disimpan. Wali yang mengirim pesan dari nomor luar negeri dijawab "Nomor luar negeri belum
didukung. Silakan hubungi admin pondok."

## 3. Mode manual

### Mencatat persetujuan wali

Di mode manual, persetujuan dicatat **per wali**, satu per satu, oleh admin. Lakukan **hanya
setelah wali benar-benar setuju** (formulir kertas, atau pesan dari wali sendiri). Contoh
formulir ada di bagian 6.

1. Buka **Santri** → nama santri → **Ubah wali**. Kalau walinya belum ada, **Tambah wali** dulu,
   simpan, lalu buka **Ubah wali** (centang persetujuan hanya ada di halaman ubah).
2. Centang **Wali sudah setuju menerima pesan WhatsApp**.
3. Isi **Cara persetujuan**, misalnya `formulir kertas 2026-12-01`.
4. Tekan **Simpan**. Status di halaman santri menjadi **Terdaftar**.

Perhatikan:

- Mengganti nomor WA menghapus persetujuan. Untuk nomor baru, tulis cara persetujuan yang baru.
- Kalau wali minta berhenti (di mode manual pesannya masuk ke HP Anda, bukan ke program),
  **hilangkan centang** itu lalu **Simpan**. Statusnya menjadi **Belum terdaftar**.
- Wali berstatus **Berhenti** hanya bisa didaftarkan lagi dengan **Cara persetujuan** yang baru.

### Mengirim pesan

1. Buka **Keuangan** → **Kirim pesan** (bendahara) atau **WhatsApp** → **Kirim pesan** (admin).
2. Tekan **Buka WhatsApp**. WhatsApp terbuka dengan nomor dan teks yang sudah terisi.
3. Kirim pesannya di WhatsApp.
4. Kembali ke program, tekan **Sudah dikirim**. Statusnya menjadi **Ditandai manual**.

Program tidak tahu apakah pesan benar-benar terkirim. Ia hanya mencatat bahwa Anda menekan
**Sudah dikirim**.

Kalau ada pesan yang **tidak ingin dikirim**, tekan **Sudah dikirim** tanpa mengirimnya, supaya
hilang dari daftar. Pesan itu tetap tercatat sebagai **Ditandai manual**.

**Kalau pembayaran dibatalkan**, konfirmasinya yang belum terkirim otomatis ditahan (lihat
"Pesan yang ditahan"). Konfirmasi yang **sudah terkirim tidak bisa ditarik**: bendahara harus
memberi tahu wali sendiri bahwa pembayarannya dibatalkan.

### Pesan tagihan

Pesan tagihan dibuat otomatis saat tagihan dibuat (satu pesan per santri). Untuk mengingatkan
lagi, buka halaman santri, bagian **Keuangan**, tekan **Kirim pesan tagihan ke wali**. Pesan itu
berisi **semua** tagihan santri yang belum lunas, sebesar sisanya.

**Kalau rekening pondok diubah** (diganti, ditambah, atau dinonaktifkan di **Keuangan** →
**Pengaturan**), nomor rekening di pesan tagihan yang masih **Menunggu** atau **Gagal** ikut
diperbarui. Muat ulang halaman **Kirim pesan** sebelum mengirim lagi. Pesan yang sudah terkirim,
atau sedang dikirim tepat saat itu, tetap memuat rekening lama: beri tahu walinya.

### Pesan yang ditahan

Kadang tombol **Buka WhatsApp** tidak ada, diganti tulisan merah dan tombol
**Keluarkan dari daftar**. Pesan itu sudah tidak boleh dikirim:

| Tulisan | Artinya |
|---|---|
| **Wali sudah berhenti berlangganan** | Wali sudah mengirim `BERHENTI` |
| **Wali belum terdaftar WhatsApp** | Persetujuan wali sudah dicabut atau belum ada |
| **Nomor wali sudah diganti** | Pesan ditujukan ke nomor lama |
| **Kontak utama santri sudah diganti** | Penerimanya bukan lagi kontak utama santri itu, atau sudah dilepas dari santri itu |
| **Pembayaran sudah dibatalkan** | Pesan konfirmasi untuk pembayaran yang lalu dibatalkan |
| **Tagihan sudah lunas atau dibatalkan** | Salah satu tagihan di pesan itu sudah lunas atau dibatalkan |
| **Tagihan sudah dibayar sebagian** | Ada pembayaran setelah pesan dibuat, jadi angkanya sudah salah |

Pesan **bukti ditolak** untuk foto yang dikirim lewat WhatsApp tetap boleh dikirim ke pengirim
fotonya, walaupun ia bukan kontak utama.

Tekan **Keluarkan dari daftar**. Kalau masih ada sisa tagihan (juga kalau pesan itu memuat dua
tagihan dan baru satu yang lunas, atau kalau kontak utamanya diganti), buat pesan baru dari
halaman santri dengan **Kirim pesan tagihan ke wali**. Konfirmasi dan rekap tidak dibuat ulang
untuk kontak yang baru.

## 4. Mode API: persiapan

Langkah-langkah di situs Meta **bisa berubah**. Isi bagian ini diperiksa pada
**24 Desember 2026** dari halaman resmi yang ditautkan. Kalau tampilan di layar berbeda, ikuti
halaman resminya.

Siapkan:

- akun Facebook untuk mengelola akun Meta Business pondok;
- **nomor HP baru khusus pondok** yang bisa menerima SMS atau telepon;
- cara pembayaran (kartu atau yang lain yang diterima Meta);
- sebuah **domain** yang dikelola di Cloudflare;
- untuk menerbitkan aplikasi, Meta meminta: halaman **kebijakan privasi** pondok di internet,
  halaman yang menjelaskan **cara meminta penghapusan data** (boleh di situs yang sama), dan
  **ikon aplikasi** (gambar persegi 512 sampai 1024 piksel, di bawah 5 MB);
- komputer server yang selalu menyala dan tersambung internet.

Kerjakan berurutan.

### 4.1. Membuat aplikasi Meta

Sumber: [WhatsApp Cloud API Get Started](https://developers.facebook.com/documentation/business-messaging/whatsapp/get-started).

1. Buka Meta App Dashboard di `developers.facebook.com`, tekan **Create App**.
2. Isi nama aplikasi dan email, pilih **Connect with customers through WhatsApp**, tekan **Next**.
3. Pilih atau buat **business portfolio** pondok, lanjutkan sampai **Create app**.
4. Tekan **Start using the API** untuk membuka **API Setup**, lalu pilih atau buat akun WhatsApp
   Business.

Meta sedang memecah "WhatsApp Business Account" menjadi **WhatsApp account** (nomor) dan
**Messaging account** (template dan tagihan biaya). Menurut
[penjelasan Meta](https://developers.facebook.com/documentation/business-messaging/whatsapp/account-model-evolution),
**WABA ID** yang diminta program sama dengan **Messaging account ID**.

### 4.2. Menambahkan nomor

Sumber: [Business phone numbers](https://developers.facebook.com/documentation/business-messaging/whatsapp/business-phone-numbers/phone-numbers)
dan [Register a business phone number](https://developers.facebook.com/documentation/business-messaging/whatsapp/business-phone-numbers/registration).

**Pakai nomor baru.** Menurut Meta, nomor yang sedang dipakai di WhatsApp tidak bisa
didaftarkan, kecuali akun WhatsApp-nya dihapus lebih dulu.

1. Di **API Setup**, tambahkan nomor pondok dan verifikasi dengan SMS atau telepon. Meta juga
   meminta **nama tampilan** (display name), yaitu nama yang dilihat wali. Pakai nama pondok.
2. Catat **Phone Number ID** dan **WABA ID** (Messaging account ID) yang tampil di sana. Pakai
   ID nomor pondok, **bukan** ID nomor uji (test number).
3. **Nomor itu masih harus didaftarkan ke Cloud API.** Menurut Meta, menambahkan dan
   memverifikasi nomor di dashboard belum cukup, dan pendaftaran hanya bisa lewat API. Program
   ini belum melakukannya. Setelah punya token (4.3), jalankan **sekali** di Command Prompt
   Windows (bukan PowerShell) atau terminal Linux. Ganti `PHONE_NUMBER_ID`, `TOKEN`, dan
   `123456` (PIN 6 angka; **catat PIN itu**). Untuk nomor baru, PIN-nya bebas Anda pilih. Kalau
   nomor itu **sudah punya verifikasi dua langkah** (two-step verification), isi PIN **yang sudah
   ada**, jangan menebak: tiap PIN yang salah memakai satu dari 10 percobaan di bawah. PIN diatur
   di **WhatsApp Manager** → **Account tools** → **Phone numbers** → pilih nomornya →
   **Two-step verification**. Kalau PIN-nya lupa, ikuti
   [panduan Meta](https://developers.facebook.com/documentation/business-messaging/whatsapp/business-phone-numbers/phone-numbers).

   ```sh
   curl "https://graph.facebook.com/v26.0/PHONE_NUMBER_ID/register" -H "Authorization: Bearer TOKEN" -H "Content-Type: application/json" -d "{\"messaging_product\":\"whatsapp\",\"pin\":\"123456\"}"
   ```

   Jangan mengulang-ulang kalau gagal: Meta membatasi 10 percobaan per nomor dalam 72 jam. Kalau
   langkah ini terlewat, pengiriman **berhenti sementara** dengan kode `(#133010)` dan pesannya
   tetap **Menunggu** (lihat bagian 9).

### 4.3. Membuat token tetap (System User)

Token di **API Setup** hanya sementara. Buat token System User.
Sumber: [Access tokens](https://developers.facebook.com/documentation/business-messaging/whatsapp/access-tokens).

1. Buka **Business settings** → **System users** → **+Add**, beri nama, buat.
2. Pilih system user itu → **Assign assets**: pilih aplikasi Anda dengan izin **Manage app**, dan
   akun WhatsApp **serta** Messaging account dengan kendali penuh.
3. Tekan **Generate token**, pilih aplikasi, pilih masa berlaku, dan centang izin
   `business_management`, `whatsapp_business_management`, dan `whatsapp_business_messaging`.
4. Salin token itu.

**Perhatikan masa berlaku token.** Contoh di dokumentasi Meta memakai 60 hari. Pilih yang
paling lama yang tersedia di layar (kalau ada pilihan tanpa batas, pilih itu). Kalau tokennya
punya masa berlaku, catat tanggalnya dan ganti sebelum habis.

### 4.4. App Secret

Buka aplikasi di App Dashboard → **App settings** → **Basic**, lalu tampilkan **App Secret** dan
salin ([contoh di dokumentasi Meta](https://developers.facebook.com/documentation/instagram-platform/webhooks/setup)).
Program memakainya untuk memastikan pesan yang masuk benar-benar dari Meta.

### 4.5. Cara pembayaran dan biaya

Buka WhatsApp Manager atau Billing Hub di akun Meta, lalu tambahkan cara pembayaran. Menurut
[halaman harga Meta](https://developers.facebook.com/documentation/business-messaging/whatsapp/pricing):

- biaya dihitung **per pesan yang sampai**, menurut jenis pesan dan negara penerima;
- **template utility** (tagihan, konfirmasi, dan lainnya) berbayar;
- sejak **1 Oktober 2026**, **pesan balasan** (teks bebas, termasuk jawaban `SPP`, `HAFALAN`, dan
  balasan admin) juga berbayar, setelah **1.000 pesan gratis per nomor per bulan**;
- tanpa cara pembayaran, Meta tidak lagi mengirim pesan balasan yang berbayar.

Besar tarifnya tidak ditulis di sini karena bisa berubah. Lihat daftar tarif untuk Indonesia di
halaman tersebut atau di
[WhatsApp Business Platform Pricing](https://whatsappbusiness.com/products/platform-pricing/).

### 4.6. Membuat empat template

Di mode API, pesan yang dimulai pondok **harus** memakai template yang sudah disetujui Meta.
Buka **WhatsApp Manager** → menu **Account tools** → **Message templates**, buat template baru
untuk tiap jenis, dengan:

- **Kategori**: **Utility**;
- **Bahasa**: **Indonesian** (kode `id`, sama dengan isian **Bahasa template** di program);
- **Nama**: huruf kecil, angka, dan garis bawah, misalnya `tagihan_pondok`;
- **Body**: salin teks di bawah. Jangan menambah header atau tombol yang memakai variabel;
  program hanya mengisi variabel di Body;
- **contoh isi** untuk setiap variabel (diminta saat peninjauan).

**Jangan mengubah urutan atau jumlah `{{…}}`.** Program mengisinya menurut urutan di tabel.

**Tagihan** — nama contoh `tagihan_pondok`

```
Assalamu'alaikum {{1}}. Tagihan pondok untuk {{2}}: {{3}}. Transfer ke {{4}} dengan nominal persis (termasuk kode unik). Balas SPP untuk melihat tagihan kapan saja.
```

| Variabel | Isi | Contoh |
|---|---|---|
| `{{1}}` | nama wali | Bapak Slamet |
| `{{2}}` | nama santri | Ahmad Fauzi |
| `{{3}}` | daftar tagihan | SPP Januari 2027 Rp 300.027 (kode 027) |
| `{{4}}` | rekening | Bank Syariah Indonesia 7123456789 a.n. Yayasan Darussalam |

**Konfirmasi pembayaran** — nama contoh `konfirmasi_pembayaran`

```
Assalamu'alaikum {{1}}. Pembayaran {{2}} untuk {{3}} sebesar {{4}} sudah kami terima pada {{5}}. No. kuitansi {{6}}. Jazakumullah khairan.
```

| Variabel | Isi | Contoh |
|---|---|---|
| `{{1}}` | nama wali | Bapak Slamet |
| `{{2}}` | nama tagihan | SPP Januari 2027 |
| `{{3}}` | nama santri | Ahmad Fauzi |
| `{{4}}` | uang diterima | Rp 300.027 |
| `{{5}}` | tanggal bayar | 10 Januari 2027 |
| `{{6}}` | nomor kuitansi | KW-2027-000001 |

**Bukti transfer ditolak** — nama contoh `bukti_ditolak`

```
Assalamu'alaikum {{1}}. Mohon maaf, bukti transfer yang dikirim pada {{2}} belum bisa kami terima: {{3}}. Silakan kirim ulang atau hubungi bendahara.
```

| Variabel | Isi | Contoh |
|---|---|---|
| `{{1}}` | nama wali | Bapak Slamet |
| `{{2}}` | tanggal bukti dikirim | 10 Januari 2027 |
| `{{3}}` | alasan penolakan | foto tidak terbaca |

**Rekap hafalan** — nama contoh `rekap_hafalan`

```
Assalamu'alaikum {{1}}. Rekap hafalan {{2}} {{3}}: {{4}} setoran, {{5}} ayat disetor. Total hafalan {{6}}. Jazakumullah khairan.
```

| Variabel | Isi | Contoh |
|---|---|---|
| `{{1}}` | nama wali | Bapak Slamet |
| `{{2}}` | nama santri | Ahmad Fauzi |
| `{{3}}` | periode | minggu 4 Januari – 10 Januari 2027 |
| `{{4}}` | jumlah setoran | 5 |
| `{{5}}` | ayat disetor | 40 |
| `{{6}}` | total hafalan | ± 1,2 juz · ± 24 halaman · 320 ayat |

Keempat teks di atas sama dengan teks bawaan program. Kalau Anda mengubah teksnya di Meta,
jangan mengawali atau mengakhirinya dengan variabel, karena Meta menolak template seperti itu.

Menurut [aturan peninjauan Meta](https://developers.facebook.com/documentation/business-messaging/whatsapp/templates/template-review/),
peninjauan bisa sampai 24 jam, dan template juga bisa ditolak kalau variabelnya terlalu banyak
untuk panjang pesannya. Kalau ditolak karena itu, tambahkan kalimat biasa (tanpa variabel), lalu
ajukan lagi. Meta juga bisa memindahkan template ke kategori marketing kalau isinya dianggap
promosi ([Utility templates](https://developers.facebook.com/documentation/business-messaging/whatsapp/templates/utility-templates/utility-templates));
periksa kategorinya setelah disetujui.

Di mode API, **yang diterima wali adalah teks template di Meta**. Mengubah **Teks** di program
tidak mengubahnya; teks di program dipakai untuk mode manual dan untuk tampilan daftar pesan.

### 4.7. Alamat tetap dengan Cloudflare Tunnel

Meta mengirim pesan dari wali ke **URL webhook** program, jadi program harus punya alamat
`https://` yang tetap. Alamat sementara yang berubah-ubah tidak cukup.

**Yang dibuka ke internet cukup satu alamat: `/wa/webhook`.** Halaman masuk, data santri, dan
keuangan tetap hanya bisa dibuka dari jaringan pondok. Langkah di bawah mengatur seperti itu.

Sebelum mulai:

- **Selesaikan dulu pengaturan awal program** (membuat akun admin).
- Pasang tunnel **di komputer server itu sendiri**, dan pakai **hanya `cloudflared`** dari
  Cloudflare, bukan program tunnel lain.

Sumber: [Set up Cloudflare Tunnel](https://developers.cloudflare.com/tunnel/setup/) dan
[Create a tunnel](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/get-started/create-remote-tunnel/)
(diperiksa 24 Desember 2026).

1. Di dashboard Cloudflare: **Networking** → **Tunnels** → **Create Tunnel**, beri nama.
2. Pilih sistem operasi komputer server, lalu jalankan perintah **Install and Run** yang
   ditampilkan di komputer itu. Jaga token tunnel: siapa pun yang memilikinya bisa menjalankan
   tunnel Anda.
3. Setelah tunnel tersambung, buka tunnel itu → **Routes** → **Add route** →
   **Published application**.
4. Isi subdomain (misalnya `wa`) dan pilih domain Anda.
5. Pada isian path, tulis persis:

   ```
   ^/wa/webhook$
   ```

   **Jangan dikosongkan.** Menurut
   [dokumentasi Cloudflare](https://developers.cloudflare.com/tunnel/advanced/local-management/configuration-file/)
   (diperiksa 24 Desember 2026), path dibaca sebagai regular expression, dan aturan tanpa path
   cocok dengan **semua** alamat. Tanda `^` dan `$` berarti "persis alamat ini". Dokumentasi itu
   menjelaskan file konfigurasi `cloudflared`; aturan isian di dashboard tidak ditulis terpisah,
   jadi **pemeriksaan di bawah wajib dilakukan**.
6. **Service URL**: `http://localhost:8080` (sesuaikan kalau port program diubah).
7. Tekan **Add route**.

URL webhook Anda menjadi `https://wa.domainanda.com/wa/webhook`.

**Periksa dari HP dengan data seluler** (bukan Wi-Fi pondok):

- `https://wa.domainanda.com/login` dan `https://wa.domainanda.com/` harus **tidak ditemukan**
  (404). Kalau halaman masuk program muncul, path belum benar: betulkan sebelum lanjut.
- Alamat webhook-nya sendiri diuji Meta saat Anda menyimpannya di bagian 4.9. Kalau Meta tidak
  bisa memverifikasi padahal program sudah di mode **API resmi** dan verify token-nya sama,
  periksa lagi isian path.

Jangan memasang halaman login Cloudflare Access di depan `/wa/webhook`, karena Meta tidak bisa
melewatinya.

#### Pilihan terpisah: membuka seluruh program dari luar pondok

WhatsApp **tidak membutuhkan ini**. Lakukan hanya kalau pengurus memang harus bekerja dari luar
pondok, dan **hanya dengan Cloudflare Access di depannya**. Access meminta pengunjung masuk
dengan email yang Anda izinkan sebelum halaman program terbuka.

Sebelum membuka:

1. **Pengaturan awal program harus sudah selesai.** Kalau belum, orang luar bisa membuka halaman
   pengaturan awal.
2. **Semua akun memakai password kuat dan username yang sulit ditebak** (bukan `admin` atau
   `bendahara`), dan **akun yang tidak dipakai dinonaktifkan** di **Pengguna**. Username tidak bisa
   diubah: buat akun baru, lalu nonaktifkan yang lama.
3. **`cloudflared` berjalan di komputer server itu sendiri, dan hanya `cloudflared`.** Kalau
   dipasang di komputer lain, program melihat semua pengunjung internet sebagai satu alamat, jadi
   20 kali salah password oleh siapa pun mengunci semuanya. Program tunnel lain bisa membuat
   pengunjung tampak seperti komputer server sendiri, sehingga pengaturan awal tidak meminta kode
   dan pembatasan login bisa dikelabui.
4. **Nyalakan Always Use HTTPS** di Cloudflare: **SSL/TLS** → **Edge Certificates**
   ([panduan](https://developers.cloudflare.com/ssl/edge-certificates/additional-options/always-use-https/)).
   Tanpa itu, tanda masuk (cookie) bisa terkirim lewat `http://` yang tidak terenkripsi.

**Arti penguncian login.** Lima kali salah password mengunci username itu selama 15 menit, untuk
**semua orang**, termasuk pemiliknya yang memakai password benar dari dalam pondok. Orang luar
yang tahu username bisa mengulanginya terus, sehingga pemiliknya tidak bisa masuk. Cloudflare
Access mencegahnya, karena orang luar tidak sampai ke halaman masuk program.

Langkahnya, dengan urutan ini
([panduan Cloudflare](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/self-hosted-public-app/),
diperiksa 24 Desember 2026):

1. **Buat aplikasi Access dulu**: **Zero Trust** → **Access controls** → **Applications** →
   **Create new application** → **Self-hosted and private** → **Add public hostname**. Isi
   subdomain dan domain yang sama, kosongkan path. Di **Access policies**, izinkan hanya email
   pengurus yang perlu.
2. Buka aplikasi itu lagi (**Edit**) → **Destinations** → **Public path overrides** →
   **Manage public paths**, tambahkan `/wa/webhook` saja. Tanpa ini, pesan dari wali tidak masuk.
3. **Baru setelah itu** ubah route di tunnel: kosongkan path.
4. Periksa dari HP dengan data seluler: `https://wa.domainanda.com/login` harus menampilkan
   halaman Cloudflare Access, bukan halaman masuk program.

### 4.8. Mengisi pengaturan di program

**Sebelum pindah dari Manual ke API resmi, bersihkan dulu daftar Kirim pesan.** Semua pesan yang
masih **Menunggu** dan dibuat dalam 14 hari terakhir akan langsung dikirim program. Yang tidak
ingin dikirim: tekan **Sudah dikirim** atau **Keluarkan dari daftar**. Pesan yang lebih lama
menjadi **Gagal** dengan "Tidak terkirim dalam 14 hari".

**Tunggu sampai keempat template disetujui Meta** (bagian 4.6) sebelum memilih **API resmi**.
Kalau belum, pesan yang memakai template itu menjadi **Gagal**.

Di **Pengaturan WhatsApp**:

1. **Mode**: **API resmi**.
2. **Token akses**, **Phone Number ID**, **App Secret**: isi (wajib). **WABA ID**: isi untuk catatan
   (boleh kosong).
3. **Verify token**: biarkan kosong, program membuatnya saat disimpan.
4. **Versi Graph API** dan **Bahasa template**: biarkan `v26.0` dan `id`.
5. **Batas penerima per 24 jam**: biarkan `250` (lihat bagian 5).
6. Pada tiap jenis pesan, isi **Nama template di Meta** persis seperti di WhatsApp Manager.
7. Tekan **Simpan**.

Setelah disimpan, token dan App Secret hanya tampil sebagai `••••` dan empat karakter terakhir.
Kosongkan isiannya kalau tidak diubah. Salin **Verify token** yang sekarang terisi.

### 4.9. Menyambungkan webhook

Sumber: [Create a webhook endpoint](https://developers.facebook.com/documentation/business-messaging/whatsapp/webhooks/create-webhook-endpoint).

1. Di App Dashboard: **Use cases** → **Customize** → **Configuration** (pada sebagian aplikasi:
   **WhatsApp** → **Configuration**).
2. **Callback URL**: URL webhook Anda (`https://…/wa/webhook`). **Verify token**: tempel dari
   program. Simpan. Program harus sudah di mode **API resmi**, kalau tidak Meta mendapat
   "tidak ditemukan".
3. Pada daftar field, **subscribe** field **`messages`**.
4. **Terbitkan aplikasi**: menu **Publish**. Meta meminta alamat kebijakan privasi, ikon
   aplikasi, dan alamat penghapusan data
   ([rincian](https://developers.facebook.com/documentation/development/create-an-app/whatsapp-use-case)).
   Menurut Meta, sebagian pesan webhook tidak dikirim selama aplikasi masih mode pengembangan.

### 4.10. Uji coba

**Jangan memakai NIS santri sungguhan.** Pesan uji bisa sampai ke wali yang sebenarnya, dan
menyetujui HP Anda bisa mengganti nomor wali itu. Pakai HP yang nomornya belum tercatat di program.

1. **Santri** → **Tambah santri**: buat santri uji, misalnya `Santri Uji` dengan NIS yang belum
   dipakai, misalnya `99999`. **Jangan menambahkan wali.**
2. **Keuangan** → **Tagihan** → **Buat tagihan**: pilih jenis tagihan, **Satu santri**,
   NIS `99999`, dan nominal kecil, misalnya `1000`.
3. Dari HP Anda, kirim `DAFTAR 99999` ke nomor pondok. Balasan biasanya datang dalam setengah
   menit.
4. Di **Pendaftaran**, buka **Wali baru** pada permintaan itu. Isi nama dan **Hubungan**, centang
   **Jadikan kontak utama**, lalu tekan **Setujui sebagai wali baru**.
5. Di halaman santri uji, bagian **Keuangan**, tekan **Kirim pesan tagihan ke wali** (tombolnya
   hanya ada kalau masih ada tagihan yang belum lunas). Lihat statusnya di **Semua pesan**.
6. **Setelah selesai**: di halaman santri uji tekan **Lepas wali**, buka semua tagihannya
   dan tekan **Batalkan tagihan**, lalu di **Ubah data santri** ganti statusnya dari `aktif`
   supaya tidak ikut ditagih bulan depan.

Kalau pesan uji dari dashboard Meta masuk tetapi pesan dari HP tidak, daftarkan aplikasi ke akun
WhatsApp Business Anda, sekali saja (`WABA_ID` dan `TOKEN` diganti):

```sh
curl -X POST "https://graph.facebook.com/v26.0/WABA_ID/subscribed_apps" -H "Authorization: Bearer TOKEN"
```

### Coexistence dan library tidak resmi

- **Coexistence** (satu nomor dipakai di aplikasi WhatsApp Business dan API sekaligus) **belum
  dijadikan andalan**. Menurut
  [Meta](https://developers.facebook.com/documentation/business-messaging/whatsapp/embedded-signup/onboarding-business-app-users),
  pemasangannya lewat Solution Partner atau Tech Provider, bukan sendiri. Apakah tersedia untuk
  nomor Indonesia tidak bisa kami pastikan; tanyakan ke partner resmi.
- **Library tidak resmi** (misalnya Baileys) **tidak didukung**, karena nomor pondok berisiko
  diblokir. Lihat [Unauthorized use of automated or bulk messaging on WhatsApp](https://faq.whatsapp.com/5957850900902049).

## 5. Batas penerima dan verifikasi bisnis

Menurut [Messaging limits](https://developers.facebook.com/documentation/business-messaging/whatsapp/messaging-limits)
(diperiksa 24 Desember 2026), business portfolio baru hanya bisa mengirim pesan yang dimulai
bisnis ke **250 nomor berbeda dalam 24 jam**. Batas naik menjadi 2.000 antara lain dengan
**verifikasi bisnis**, setelah Meta meninjau mutu pesan.

**Pondok dengan lebih dari sekitar 250 wali sebaiknya mengurus verifikasi bisnis**: buka
**Security Center** di Meta Business Suite, tekan **Start verification**, dan siapkan dokumen
resmi lembaga ([panduan Meta](https://www.facebook.com/business/help/2058515294227817)).

Batas Anda yang sebenarnya dilihat di **WhatsApp Manager** → **Account tools** →
**Messaging limits**. Kalau sudah naik, ubah juga **Batas penerima per 24 jam** di program;
program tidak mengetahuinya sendiri.

Cara program menghitung:

- yang dihitung adalah **nomor berbeda** yang dikirimi tagihan, konfirmasi, bukti ditolak, atau
  rekap dalam 24 jam terakhir;
- **balasan tidak ditahan** oleh batas ini;
- pesan yang tertahan tetap **Menunggu** dan terkirim pada hari-hari berikutnya. Misalnya 600
  tagihan dengan batas 250 selesai dalam sekitar tiga hari.

## 6. Pendaftaran wali (mode API)

### Teks siap cetak untuk wali

Ganti bagian dalam kurung siku.

> **Informasi WhatsApp [Nama Pondok]**
>
> Kirim pesan ke nomor resmi pondok: **[nomor]**
>
> `DAFTAR <NIS santri>` (contoh: `DAFTAR 12345`)
>
> Dengan mengirim DAFTAR, Anda setuju menerima pesan WhatsApp dari [Nama Pondok] tentang
> tagihan, pembayaran, dan hafalan santri. Admin pondok akan memeriksa permintaan Anda.
>
> Setelah disetujui:
> - `SPP` atau `TAGIHAN`: tagihan yang belum lunas
> - `HAFALAN`: rekap hafalan 4 minggu terakhir
> - Kirim foto bukti transfer: untuk diperiksa bendahara
> - `BERHENTI`: berhenti menerima pesan dari pondok

Untuk mode manual, pakai formulir kertas, misalnya: "Saya, ……, wali dari ……, setuju menerima
pesan WhatsApp dari [Nama Pondok] di nomor ……. Saya bisa berhenti kapan saja. Tanggal, tanda
tangan."

### Menyetujui

**Beranda** admin menampilkan "… permintaan pendaftaran WhatsApp menunggu". Buka
**Pendaftaran**. Setiap permintaan menampilkan nomor pengirim, santri yang diminta, dan wali
yang sudah tercatat (label **cocok** kalau nomornya sama).

- **Setujui untuk …**: wali yang sudah tercatat. Kalau nomornya berbeda, ada peringatan bahwa
  nomor lama akan diganti.
- **Hubungkan …**: nomor itu sudah dipakai wali santri lain (kakak atau adik). Pilih
  **Hubungan** lebih dulu.
- **Wali baru** → **Setujui sebagai wali baru**.
- **Tolak**: tidak ada pesan yang dikirim.

Centang **Jadikan kontak utama** kalau wali ini yang harus menerima tagihan dan rekap. Setelah
disetujui, wali mendapat pesan sambutan berisi daftar perintah.

**Setujui dalam 24 jam sejak wali mengirim `DAFTAR`.** Lewat dari itu (misalnya setelah libur),
WhatsApp tidak lagi mengizinkan pesan sambutan: pesannya **Gagal** dengan "Jendela 24 jam sudah
lewat". Wali tetap **Terdaftar** dan tetap mendapat tagihan, tetapi beri tahu dia sendiri bahwa
pendaftarannya sudah disetujui.

### Hati-hati: menyetujui berarti membuka data

Menyetujui sebuah nomor membuka **tagihan dan hafalan semua anak** wali tersebut kepada pemegang
nomor itu (lihat baris **Akses mencakup juga**). Siapa pun bisa mengirim `DAFTAR` dengan NIS
santri lain.

**Tolak** kalau:

- Anda tidak yakin nomor itu milik wali santri (pastikan dengan menelepon nomor wali yang sudah
  tercatat, atau tanya langsung);
- nomor itu akan mengganti nomor wali yang tercatat, dan walinya belum Anda konfirmasi;
- nomor itu milik santri, teman, atau orang yang tidak berhak;
- wali tidak berhak atas salah satu anak di **Akses mencakup juga**.

### Kalau HP wali hilang

Segera buka **Ubah wali**:

- kalau sudah ada nomor baru, ganti **Nomor WA** dan catat persetujuannya;
- kalau belum, **kosongkan Nomor WA** (atau hilangkan centang persetujuan), lalu **Simpan**.

Nomor lama tidak bisa lagi membaca `SPP` dan `HAFALAN`, dan pesan yang masih antre untuknya,
termasuk jawaban `SPP`, tidak dikirim. Kecuali yang sedang dikirim tepat saat Anda menyimpan. Kalau
yang dihilangkan hanya centangnya, jawaban yang ditahan bisa dicoba lagi setelah nomor yang sama
terdaftar lagi; kalau nomornya diganti atau dikosongkan, tidak bisa.

Tolak permintaan `DAFTAR` yang datang dari nomor lama. Wali juga bisa mendaftar sendiri dengan
`DAFTAR <NIS>` dari nomor barunya, lalu Anda setujui.

### BERHENTI dan mendaftar lagi

Wali yang mengirim `BERHENTI` berstatus **Berhenti**: tidak ada lagi tagihan, konfirmasi, atau
rekap untuknya, termasuk yang sudah antre. Permintaan pendaftarannya yang masih menunggu ikut
ditolak. Untuk mendaftar lagi, wali mengirim `DAFTAR <NIS>` lalu disetujui admin.

### Perintah dan balasan

- `SPP` atau `TAGIHAN`: tagihan belum lunas semua anaknya, dengan nominal transfer dan rekening.
- `HAFALAN`: rekap 4 minggu terakhir untuk anak yang masih aktif. **"Ayat disetor" ikut
  menghitung ulangan**, jadi bukan jumlah ayat baru.
- Foto: masuk ke **Keuangan** → **Verifikasi transfer** (JPG, PNG, atau WebP, maksimal 5 MB).
- Nomor yang belum terdaftar tidak bisa membaca apa pun; ia hanya bisa mendaftar. Ia mendapat
  **paling banyak 10 balasan dalam 24 jam**. Setelah itu pesannya tidak dijawab, dan permintaan
  `DAFTAR`-nya tidak dicatat.

## 7. Kotak masuk dan jendela 24 jam

**Kotak masuk** berisi pesan bebas dari wali terdaftar, pesan bukan teks (suara, stiker, dan
lainnya), dan foto yang gagal disimpan. Pesan dari nomor yang belum terdaftar tidak masuk ke
sini.

- Tulis di **Balasan** (paling banyak 1.000 karakter), lalu **Kirim balasan**.
- **Tandai selesai tanpa balasan** kalau tidak perlu dijawab.

**Teks bebas hanya bisa dikirim dalam 24 jam** sejak pesan terakhir wali. Lewat dari itu muncul
"Jendela 24 jam sudah lewat": hubungi wali langsung (telepon atau HP lain), atau tunggu wali
mengirim pesan lagi. Wali yang sudah berhenti masih bisa Anda jawab, dengan tanda **Wali sudah
berhenti berlangganan**.

Komputer server yang mati tidak menghilangkan pesan seketika: Meta mengulang pengiriman webhook
sampai 7 hari.

## 8. Rekap hafalan

Di **Pengaturan WhatsApp**, **Rekap hafalan**: **Mati** (bawaan), **Mingguan**, atau
**Bulanan**.

- **Mingguan**: rekap Senin sampai Minggu yang lalu.
- **Bulanan**: rekap bulan lalu, hanya dibuat pada tanggal 1 sampai 7.
- **Saat dinyalakan, rekap periode terakhir langsung dibuat bila belum pernah dibuat** (dalam satu
  jam) untuk **semua** santri aktif yang walinya terdaftar (untuk **Bulanan**, hanya kalau hari
  itu tanggal 1 sampai 7; kalau tidak, menunggu bulan depan). Di mode API pesan itu langsung terkirim dan dikenai
  biaya.
- **"Ayat disetor" ikut menghitung ulangan.**
- Rekap baru **menggantikan** rekap lama santri itu yang belum terkirim; yang lama menjadi
  **Ditandai manual** dengan keterangan "Diganti rekap yang lebih baru".

## 9. Antrean pesan

**Semua pesan** menampilkan semua pesan keluar.

| Status | Artinya |
|---|---|
| **Menunggu** | Belum dikirim |
| **Terkirim** | Sudah diterima Meta. Kalau Meta lalu melaporkan gagal sampai, berubah **Gagal** |
| **Gagal** | Tidak terkirim; alasannya tertulis merah |
| **Ditandai manual** | Ditandai dari daftar **Kirim pesan**, atau rekap lama yang diganti |

Di mode API:

- program mengirim tiap 15 detik; balasan didahulukan, lalu konfirmasi dan penolakan, lalu
  tagihan, lalu rekap;
- kalau internet putus, program mencoba lagi dengan jeda makin lama (paling lama 1 jam);
- pesan menjadi **Gagal** 48 jam setelah percobaan pertama, atau setelah 14 hari kalau belum
  pernah dicoba (misalnya tertahan batas harian);
- pesan **Gagal** muncul di **Kirim pesan**. Setelah penyebabnya diperbaiki, tekan **Coba lagi**
  atau **Coba lagi semua**. Bisa juga dikirim sendiri dengan **Buka WhatsApp** lalu
  **Sudah dikirim**;
- **pesan bisa terkirim dua kali**, jarang sekali: kalau program dimatikan, listrik padam, atau
  internet lambat atau putus tepat saat sedang mengirim. Meta mungkin sudah menerima pesannya
  sebelum jawabannya sampai ke program, lalu program mengirim lagi.

### "Pengiriman WhatsApp berhenti sementara"

Muncul kalau masalahnya ada di akun, bukan di satu pesan: token habis atau dicabut, izin kurang,
masalah pembayaran, nomor belum didaftarkan, atau akun dibatasi Meta. Selama itu **tidak ada**
pesan yang dikirim, termasuk balasan. Pesannya tetap **Menunggu**.

1. Baca keterangan di pesan tersebut.
2. Token (biasanya kode 190): buat token baru (4.3). Pembayaran (kode 131042): periksa cara
   pembayaran. Nomor belum didaftarkan ke Cloud API (kode 133010): jalankan langkah 3 di bagian
   4.2. Akun dibatasi (368 atau 131031): periksa pemberitahuan di akun Meta.
3. Buka **Pengaturan WhatsApp**, isi yang perlu diganti, tekan **Simpan**. Program langsung
   mencoba lagi. Tanpa disimpan pun program mencoba lagi setiap 15 menit.

Daftar kode: [WhatsApp error codes](https://developers.facebook.com/documentation/business-messaging/whatsapp/support/error-codes).

## 10. Keamanan

- **Buka hanya `/wa/webhook` ke internet** (bagian 4.7). Membuka seluruh program adalah pilihan
  terpisah, dengan Cloudflare Access di depannya.
- **Token akses dan App Secret tersimpan di file database** (`data.db` di folder data). Siapa pun
  yang punya salinan folder data atau cadangannya memiliki keduanya.
- Simpan cadangan di tempat yang aman, dan jangan mengirimnya lewat grup.
- **Kalau ada salinan yang hilang**, segera cabut token di Meta: **Business settings** →
  **Users** → **System users** → pilih → **Revoke tokens**. Ganti juga (reset)
  App Secret di **App settings** → **Basic**, lalu isi yang baru di **Pengaturan WhatsApp**.
- Jangan membagikan token, App Secret, token tunnel, atau PIN nomor.

## 11. Tanya jawab

### Gagal: "Nama template Meta untuk … belum diisi"

Isi **Nama template di Meta** untuk jenis itu di **Pengaturan WhatsApp**, **Simpan**, lalu
**Coba lagi semua** di **Kirim pesan**.

### Gagal dengan kode `(#132000)`, `(#132001)`, atau `(#132012)`

Template tidak cocok: belum disetujui, nama atau bahasanya salah, atau jumlah variabelnya beda.
Bandingkan dengan bagian 4.6, betulkan, lalu **Coba lagi semua**.

### Gagal: "Jendela 24 jam sudah lewat"

Balasan tidak sempat terkirim dalam 24 jam sejak pesan wali (misalnya komputer mati lama).
Hubungi wali langsung. Tombol **Coba lagi** tidak membantu sebelum wali mengirim pesan lagi.

### Wali tidak menerima pesan

Periksa berurutan:

1. Di halaman santri, apakah wali itu **Kontak utama**?
2. Statusnya **Terdaftar**?
3. Nomor WA-nya benar?
4. Di **Semua pesan**, adakah pesannya? Kalau tidak ada, pesan dibuat sebelum syarat di atas
   terpenuhi: untuk tagihan, tekan **Kirim pesan tagihan ke wali**.
5. Kalau **Menunggu**: mode manual belum dikirim, atau mode API tertahan batas harian atau
   "berhenti sementara".
6. Kalau **Gagal**: baca alasannya.
7. Kalau **Terkirim** tetapi tidak sampai: minta wali memastikan nomornya aktif di WhatsApp dan
   aplikasinya sudah diperbarui.

### Token tidak bisa disimpan

Salin ulang dari Meta tanpa spasi. Setelah ada isian yang ditolak, **Token akses** dan
**App Secret** yang baru diketik harus diisi ulang.
