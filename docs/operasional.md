# Panduan Operasional untuk Admin

Panduan ini untuk admin yang memasang dan merawat program di PC server pondok. Tulisan **tebal**
adalah nama menu, tombol, atau isian yang ada di layar.

Daftar isi:

1. [Sebelum mulai](#1-sebelum-mulai)
2. [Memasang di Windows](#2-memasang-di-windows)
3. [Memasang di Linux dan Raspberry Pi](#3-memasang-di-linux-dan-raspberry-pi)
4. [Mengatur layanan](#4-mengatur-layanan)
5. [Backup](#5-backup)
6. [Memulihkan data](#6-memulihkan-data)
7. [Pindah ke PC baru](#7-pindah-ke-pc-baru)
8. [Memperbarui program](#8-memperbarui-program)
9. [Akses dari luar (tunnel)](#9-akses-dari-luar-tunnel)
10. [Masalah umum](#10-masalah-umum)

**Yang sudah dan belum dicoba.** Pemasangan layanan diuji otomatis di Windows Server 2022 dan
Ubuntu 24.04. Program untuk ARM64 diuji otomatis di Ubuntu, tetapi **belum dicoba di Raspberry Pi
sungguhan**. Langkah tunnel di bagian 9 disusun dari dokumentasi Cloudflare dan **belum dicoba
seluruhnya**.

## 1. Sebelum mulai

Yang diperlukan:

- Satu PC yang menjadi **server**. PC ini harus menyala selama program dipakai, jadi matikan
  pengaturan tidur otomatis (sleep) di Windows atau Linux.
- Sistem 64-bit: Windows 10 atau 11, Ubuntu 22.04 ke atas, Debian 12 ke atas, atau Raspberry Pi OS
  64-bit yang berbasis Debian 12 ke atas.
- HP dan komputer lain tersambung ke jaringan yang sama dengan PC server.

Unduh program dari halaman
[Releases](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases). Pilih file sesuai PC:

| PC server | File |
|---|---|
| Windows | `openrustsimponpes-v…-x86_64-windows.zip` |
| Linux di PC atau laptop biasa | `openrustsimponpes-v…-x86_64-linux.tar.gz` |
| Raspberry Pi 64-bit | `openrustsimponpes-v…-aarch64-linux.tar.gz` |

Semua data pondok ada di satu folder bernama `data` di samping file program. Folder ini disebut
**folder data**. Jangan menghapus atau mengubah isinya dengan tangan, kecuali yang ditulis di
panduan ini.

**PC server sebaiknya hanya dipakai orang yang dipercaya.** Siapa pun yang bisa mengganti file
program atau membaca folder data bisa membuka data pondok.

## 2. Memasang di Windows

### Menyiapkan folder

1. Buat folder `C:\OpenRustSIMPONPES`.
2. Buka file `.zip` yang diunduh, lalu salin `openrustsimponpes.exe` ke folder itu.

Jangan menjalankan program dari folder Downloads: layanan tidak mau dipasang dari sana. Jangan
juga menaruhnya langsung di `C:\` atau di drive jaringan.

### Peringatan SmartScreen

Program ini **belum ditandatangani secara digital**, jadi Windows bisa menampilkan peringatan
"Windows protected your PC". Peringatan ini berarti Windows belum mengenal filenya.

Periksa dulu bahwa file `.zip` benar-benar yang asli:

1. Unduh juga `SHA256SUMS` dari halaman rilis yang sama, lalu buka dengan Notepad.
2. Buka Command Prompt di folder unduhan dan jalankan perintah ini. Ganti nama filenya:

   ```bat
   certutil -hashfile openrustsimponpes-v0.1.0-x86_64-windows.zip SHA256
   ```

3. Bandingkan deretan huruf dan angkanya dengan yang ada di `SHA256SUMS`. Kalau berbeda, jangan
   dijalankan. Hapus lalu unduh lagi.

Kalau sama dan peringatannya muncul, klik **More info**, lalu **Run anyway**. Tulisan di Windows
berbahasa Indonesia bisa berbeda. Jangan mematikan SmartScreen untuk seluruh PC.

### Memasang layanan

Dengan layanan, program menyala sendiri setiap PC dihidupkan, tanpa ada yang login.

1. Cari **Command Prompt** di menu Start, klik kanan, lalu pilih **Run as administrator**
   (Jalankan sebagai administrator).
2. Jalankan:

   ```bat
   cd /d C:\OpenRustSIMPONPES
   openrustsimponpes.exe install-service
   ```

3. Tunggu sampai muncul "Layanan terpasang. Program ikut menyala setiap PC dihidupkan." Di
   bawahnya ada alamat untuk HP dan komputer lain, setelah tulisan "Dari HP/LAN". **Catat alamat
   itu.**
4. Lanjutkan ke [Pengaturan awal](#pengaturan-awal).

Pemasangan juga membuka jalan di firewall Windows, hanya untuk jaringan yang sama. Setelah PC
dihidupkan, layanan baru mulai beberapa saat setelah Windows siap. Tunggu beberapa menit.

### Menjalankan tanpa layanan

Untuk sekadar mencoba, klik dua kali `openrustsimponpes.exe`. Browser terbuka sendiri. Program
berjalan selama jendela hitamnya terbuka. Untuk berhenti, tekan Ctrl+C di jendela itu.

Windows bisa bertanya apakah program boleh memakai jaringan. **Izinkan**, untuk jaringan pribadi
(private). Kalau dibatalkan, Windows membuat aturan yang memblokir program, sehingga HP tidak bisa
membuka halamannya. `install-service` menghapus aturan yang memblokir itu.

Tutup program ini sebelum memasang layanan.

### Pengaturan awal

1. Di **PC server**, buka `http://127.0.0.1:8080/` di browser.
2. Isi data pondok dan akun admin pertama, lalu tekan **Simpan**.
3. Login, lalu coba buka alamat "Dari HP/LAN" dari HP.

Lakukan dari PC server. Kalau dibuka dari HP, halaman meminta **Kode pengaturan awal**, dan kode
itu tidak bisa dilihat kalau program berjalan sebagai layanan Windows.

Alamat PC server bisa berubah setelah router dimatikan. Supaya tetap, atur agar router selalu
memberi alamat yang sama ke PC itu (biasanya bernama DHCP reservation).

## 3. Memasang di Linux dan Raspberry Pi

### Memilih file

Jalankan `dpkg --print-architecture` di terminal:

- `amd64`: pakai file `x86_64-linux`;
- `arm64`: pakai file `aarch64-linux`;
- `armhf`: sistemnya 32-bit dan **tidak didukung**. Pasang Raspberry Pi OS versi 64-bit. Menurut
  [Raspberry Pi](https://www.raspberrypi.com/documentation/computers/os.html), versi itu untuk
  Raspberry Pi 3, 4, dan 5.

### Menyiapkan folder

Buka terminal di folder unduhan. Ganti nama filenya sesuai yang diunduh:

```sh
sha256sum --check --ignore-missing SHA256SUMS
mkdir -p ~/openrustsimponpes
tar -xzf openrustsimponpes-v0.1.0-x86_64-linux.tar.gz -C ~/openrustsimponpes --strip-components=1
cd ~/openrustsimponpes
./openrustsimponpes --version
```

Baris pertama memeriksa keaslian file dan perlu file `SHA256SUMS` dari halaman rilis yang sama.
Hasilnya harus `OK`.

### Memasang layanan

Jalankan dari **akun biasa** dengan `sudo`, bukan langsung dari akun root:

```sh
cd ~/openrustsimponpes
sudo ./openrustsimponpes install-service
```

Layanan berjalan memakai akun Anda, bukan root. Setelah muncul "Layanan terpasang.", catat alamat
"Dari HP/LAN" dan lanjutkan ke [Pengaturan awal](#pengaturan-awal).

**Peringatan "akun lain bisa mengubah …"** sering muncul di Ubuntu, karena folder di sana biasanya
boleh diubah oleh grup pengguna. Tidak apa-apa kalau grup itu hanya berisi akun Anda. Kalau PC
dipakai beberapa orang, tutup hak itu:

```sh
chmod go-w ~/openrustsimponpes ~/openrustsimponpes/openrustsimponpes
```

**Firewall.** Di Linux, program tidak mengubah firewall. Kalau `sudo ufw status` menjawab `active`
dan HP tidak bisa membuka halaman, izinkan jaringan pondok. Ganti `192.168.1.0/24` dengan jaringan
Anda:

```sh
sudo ufw allow from 192.168.1.0/24 to any port 8080 proto tcp
```

### Menjalankan tanpa layanan

```sh
~/openrustsimponpes/openrustsimponpes
```

Program berjalan selama terminal terbuka. Untuk berhenti, tekan Ctrl+C.

## 4. Mengatur layanan

Di Windows, jalankan semua perintah ini di Command Prompt sebagai administrator.

| Keperluan | Windows | Linux |
|---|---|---|
| Melihat keadaan | `sc.exe query openrustsimponpes` | `systemctl status openrustsimponpes` |
| Menghentikan | `net stop openrustsimponpes` | `sudo systemctl stop openrustsimponpes` |
| Memulai | `net start openrustsimponpes` | `sudo systemctl start openrustsimponpes` |
| Melihat galat | `C:\OpenRustSIMPONPES\data\log\layanan.log` | `sudo journalctl -u openrustsimponpes -n 30` |

Di Windows, `layanan.log` hanya dibuat kalau ada galat.

Kalau program berhenti karena galat, layanan memulainya lagi setelah 5 detik.

### Mencopot layanan

```bat
cd /d C:\OpenRustSIMPONPES
openrustsimponpes.exe uninstall-service
```

Di Linux: `cd ~/openrustsimponpes`, lalu `sudo ./openrustsimponpes uninstall-service`.

**Isi folder data tidak diubah.** Di Windows, aturan firewall program ini ikut dihapus.

### Mengganti port atau memindah folder program

Layanan mengingat port dan lokasi program saat dipasang. Kalau salah satunya diganti, layanan harus
dipasang ulang:

1. Copot layanan dengan `uninstall-service`.
2. Untuk mengganti port, buka `config.toml` di folder data dengan Notepad atau editor teks, lalu
   ubah angkanya, misalnya `port = 8090`. Di Linux pakai 1024 atau lebih.
3. Untuk memindah program, pindahkan seluruh foldernya, termasuk folder `data`.
4. Jalankan `install-service` dari folder yang baru.

Kalau memakai tunnel, ubah juga nomor port di `config.yml` milik tunnel
(lihat [bagian 9](#mengubah-pengaturan-tunnel)).

### Memilih folder data yang lain

Tambahkan `--data-dir` saat memasang:

```bat
openrustsimponpes.exe --data-dir "D:\Data Pondok" install-service
```

Untuk layanan Windows, folder data harus berada di disk PC itu sendiri, bukan drive jaringan.

## 5. Backup

**File backup berisi data santri dan token WhatsApp. Simpan di tempat yang aman.** Jangan
mengirimnya lewat grup.

Menu **Backup** hanya terlihat oleh akun **Admin**.

### Backup otomatis

Program membuat backup setiap hari selama menyala. Tidak ada yang perlu ditekan. Hasilnya ada di
halaman **Backup**, bagian **Daftar file**, dan di folder `backups` di dalam folder data:

| Jenis | Dibuat | Disimpan |
|---|---|---|
| Harian | setiap hari, dan saat **Buat backup sekarang** ditekan | 30 hari terakhir |
| Sebelum pembaruan | saat versi baru mengubah susunan database | 5 terakhir |
| Sebelum pemulihan | saat memulihkan data | 5 terakhir |

File backup otomatis berisi database, **tanpa foto**. Foto disalin terpisah ke `backups/uploads`.

### Backup lengkap

Tekan **Unduh backup lengkap**. Satu file ini berisi database dan semua foto. Simpan di luar PC
server, misalnya di laptop pengurus.

Lakukan **sebulan sekali**, dan **sebelum memperbarui program atau pindah PC**. Program tidak
membuat backup lengkap sendiri.

### Folder kedua

Kalau disk PC server rusak, backup di dalamnya ikut hilang. Karena itu pakai folder kedua, misalnya
di flashdisk:

1. Buat folder baru di flashdisk, misalnya `D:\Backup Pondok` atau `/media/nama/USB/backup`.
2. **Hanya kalau program berjalan sebagai layanan Windows**, beri layanan hak menulis ke folder
   itu. Jalankan di Command Prompt sebagai administrator:

   ```bat
   icacls "D:\Backup Pondok" /grant "*S-1-5-19:(OI)(CI)M" /Q
   ```

   Kode `S-1-5-19` adalah akun LocalService yang dipakai layanan. Langkah ini tidak perlu kalau
   folder kedua sudah tersimpan **sebelum** layanan dipasang.
3. Di halaman **Backup**, isi **Folder kedua** dengan jalur lengkapnya, lalu tekan
   **Simpan folder**.
4. Tekan **Buat backup sekarang**, lalu lihat apakah filenya muncul di flashdisk.

Yang perlu diketahui:

- **Ganti flashdisk?** Buat foldernya, ulangi langkah 2, lalu tekan **Simpan folder** lagi. Program
  sengaja tidak menulis ke folder yang belum disimpan ulang.
- **Drive jaringan** (misalnya `Z:`) tidak bisa dipakai layanan Windows, karena huruf drive itu
  milik pengguna yang login. Pakai flashdisk atau disk di PC server.
- Backup jenis **Sebelum pemulihan** dan backup lengkap tidak disalin ke folder kedua.
- Folder kedua juga berisi data santri dan token. Simpan flashdisknya baik-baik.

### Peringatan di Beranda

| Peringatan | Yang dilakukan |
|---|---|
| Backup belum berhasil sejak … | Buka **Backup**, baca sebabnya, lalu tekan **Buat backup sekarang**. |
| Folder backup kedua tidak bisa ditulis. | Pasang flashdisknya. Kalau baru diganti, simpan ulang foldernya. Di layanan Windows, periksa langkah `icacls`. |
| Jam PC sepertinya salah. … | Betulkan tanggal dan jam PC. Pada PC lama, baterai jam di papan induk sering sudah habis. |
| Ada foto yang tidak ikut dibackup | Databasenya tetap dibackup. Baca foto mana yang bermasalah di keterangannya. |

## 6. Memulihkan data

Memulihkan berarti **mengganti data sekarang dengan isi backup**. Semua yang dicatat setelah
tanggal backup hilang dari program.

1. Buka **Backup**.
2. Kalau backupnya ada di **Daftar file**, tekan **Pulihkan** di file itu. Kalau berupa file di
   komputer Anda, pilih di **File backup (.zip)**, lalu tekan **Unggah dan periksa**. Ukuran file
   paling besar 20 GB.
3. Program memeriksa file itu dan menampilkan tanggal, nama pondok, jumlah santri, dan jumlah
   pembayaran. **Data sekarang belum berubah.** Pastikan isinya benar.
4. Isi **Ketik PULIHKAN untuk melanjutkan** dengan `PULIHKAN`, lalu tekan **Pulihkan sekarang**.
   Kalau tidak jadi, tekan **Batal, tetap pakai data sekarang**.
5. Tunggu sampai halaman login terbuka. Jangan mematikan PC server.
6. Login dengan username dan password **dari backup itu**.

Setelah itu:

- **WhatsApp berada di mode Manual**, supaya pesan lama tidak terkirim ulang. Tagihan bulan yang
  hilang dibuat lagi oleh program, dan wali mungkin sudah pernah menerima pesannya. Periksa daftar
  pesan dulu sebelum kembali ke **API resmi** (lihat [panduan WhatsApp](whatsapp.md)).
- Catat ulang pembayaran dan setoran yang terjadi setelah tanggal backup.
- Baca pemberitahuan di halaman **Backup**, lalu tekan **Tutup pemberitahuan**.

Data yang tadi diganti tidak langsung hilang. Program membuat backup **Sebelum pemulihan** dulu,
dan file itu bisa dipulihkan dengan cara yang sama. Kalau database lama rusak sehingga tidak bisa
dibackup, salinan mentahnya disimpan di `backups/rusak-…` dan tidak pernah dihapus program.

## 7. Pindah ke PC baru

1. Di **PC lama**, tekan **Unduh backup lengkap** dan simpan filenya di flashdisk.
2. **Copot layanan di PC lama** (`uninstall-service`), atau tutup programnya, dan jangan dipakai
   lagi. Kalau dua PC berjalan bersamaan, data terpecah dan pesan WhatsApp bisa terkirim dua kali.
3. Kalau PC lama memakai tunnel, matikan juga tunnelnya di PC lama.
4. Di **PC baru**, pasang program seperti bagian 2 atau 3.
5. Selesaikan pengaturan awal dengan **akun sementara**. Data ini akan diganti.
6. Buka **Backup**, pulihkan file dari langkah 1 seperti bagian 6.
7. Login dengan **akun lama**. Akun sementara sudah tidak ada.
8. Isi dan simpan lagi **Folder kedua**. Kalau folder yang dulu ditolak dengan "Folder ini sudah
   dipakai pemasangan lain", buat subfolder baru di flashdisk dan pakai itu.
9. Beri tahu pengguna alamat yang baru. Kalau memakai tunnel, pasang tunnel di PC baru (bagian 9).
10. Kalau memakai WhatsApp otomatis, periksa pengaturannya lalu pilih lagi **API resmi**.

Port tidak ikut pindah bersama backup. Kalau dulu bukan 8080, ubah juga di PC baru (bagian 4).

### Kalau PC lama sudah rusak

Pakai file `.zip` terbaru dari **folder kedua** (flashdisk) di langkah 6. File itu tidak berisi
foto, jadi setelah langkah 7:

1. Buka folder `uploads` di folder kedua.
2. Salin semua isinya ke folder `data/uploads` di PC baru.

## 8. Memperbarui program

1. Tekan **Unduh backup lengkap** di halaman **Backup**, dan simpan filenya.
2. Unduh dan periksa versi baru, seperti waktu memasang.
3. Hentikan layanan, simpan program lama, taruh yang baru, lalu mulai lagi.

**Windows**, di Command Prompt sebagai administrator:

```bat
cd /d C:\OpenRustSIMPONPES
net stop openrustsimponpes
move /Y openrustsimponpes.exe openrustsimponpes-lama.exe
```

**Salin** (copy, bukan pindahkan) `openrustsimponpes.exe` yang baru ke `C:\OpenRustSIMPONPES`, lalu:

```bat
openrustsimponpes.exe --version
net start openrustsimponpes
```

**Linux.** Ganti nama file unduhannya:

```sh
cd ~/openrustsimponpes
sudo systemctl stop openrustsimponpes
mv openrustsimponpes openrustsimponpes-lama
tar -xzf ~/Downloads/openrustsimponpes-v0.2.0-x86_64-linux.tar.gz --strip-components=1
./openrustsimponpes --version
sudo systemctl start openrustsimponpes
```

Kalau susunan database berubah, program membuat backup **Sebelum pembaruan** dulu, jadi mulainya
bisa lebih lama. Jangan mematikan PC. Buka halaman program dan pastikan datanya benar.

### Kembali ke versi lama

Coba cara pendek dulu: hentikan layanan, kembalikan `openrustsimponpes-lama` ke nama semula, lalu
mulai layanan.

Kalau program tidak mau berjalan dan galatnya berbunyi "Database ini dibuat oleh versi program yang
lebih baru", database sudah diubah oleh versi baru. Data harus dikembalikan dari backup sebelum
pembaruan, dan **yang dicatat setelah pembaruan hilang**:

1. Copot layanan dengan `uninstall-service`.
2. Ganti nama folder `data` menjadi `data-lama`. **Jangan dihapus.**
3. Pastikan `openrustsimponpes` di folder program adalah versi lama, lalu jalankan tanpa layanan.
4. Selesaikan pengaturan awal dengan akun sementara.
5. Pulihkan backup lengkap yang diunduh sebelum memperbarui (bagian 6). Kalau tidak punya, pakai
   file terbaru berakhiran `-migrasi.zip` di `data-lama/backups`, lalu salin isi
   `data-lama/uploads` ke `data/uploads`.
6. Login dengan akun lama dan periksa datanya.
7. Tutup program dengan Ctrl+C, lalu jalankan `install-service`.

Kalau port dulu bukan 8080, ubah `config.toml` di folder `data` yang baru sebelum langkah 7.

## 9. Akses dari luar (tunnel)

Tunnel hanya diperlukan untuk WhatsApp mode **API resmi**. Program tetap bisa dipakai di jaringan
pondok tanpa tunnel.

**Yang dibuka ke internet cukup satu alamat: `/wa/webhook`.** Halaman login, data santri, dan
keuangan tetap hanya bisa dibuka dari jaringan pondok.

Sebelum mulai:

- selesaikan pengaturan awal program;
- siapkan **domain** yang dikelola di Cloudflare;
- pasang `cloudflared` **di PC server itu sendiri**, dan jangan memakai program tunnel lain.

Contoh di bawah memakai `sim.pondok.id` dan port 8080. Ganti dengan milik pondok.

### Memasang cloudflared

**Windows.** Unduh versi Windows 64-bit dari
[halaman unduhan Cloudflare](https://developers.cloudflare.com/cloudflare-one/networks/connectors/cloudflare-tunnel/downloads/).
Buat folder `C:\Cloudflared\bin`, salin filenya ke sana, lalu ganti namanya menjadi
`cloudflared.exe`. Buka Command Prompt sebagai administrator dan jalankan
`cd /d C:\Cloudflared\bin`. Semua perintah `cloudflared` di bawah dijalankan dari jendela itu.

**Linux.** Untuk PC biasa:

```sh
curl -L -O https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64.deb
sudo apt install ./cloudflared-linux-amd64.deb
```

Untuk Raspberry Pi 64-bit, ganti `amd64` dengan `arm64` di kedua baris.

### Membuat tunnel

1. Hubungkan ke akun Cloudflare. Browser terbuka, lalu pilih domain pondok:

   ```sh
   cloudflared tunnel login
   ```

2. Buat tunnel. Catat **ID** dan lokasi file `.json` yang ditampilkan:

   ```sh
   cloudflared tunnel create pondok
   ```

3. Arahkan alamatnya ke tunnel:

   ```sh
   cloudflared tunnel route dns pondok sim.pondok.id
   ```

4. Buat file `config.yml` di folder `.cloudflared`, tempat file `.json` tadi. Di Windows:
   `notepad "%USERPROFILE%\.cloudflared\config.yml"`. Di Linux: `nano ~/.cloudflared/config.yml`.
   Isinya:

   ```yaml
   tunnel: ID-TUNNEL
   credentials-file: LOKASI-LENGKAP-FILE-JSON
   ingress:
     - hostname: sim.pondok.id
       path: ^/wa/webhook$
       service: http://localhost:8080
     - service: http_status:404
   ```

   Tulis baris `path` **persis seperti itu**. Tanpa baris itu, seluruh program terbuka ke internet.
5. Coba jalankan, dan biarkan jendelanya terbuka:

   ```sh
   cloudflared tunnel run pondok
   ```

6. Di program, buka **Akses dari luar**. Isi **Alamat (kosongkan untuk menghapus)** dengan
   `https://sim.pondok.id`, tekan **Simpan**, lalu **Periksa tunnel**.

Hasil yang benar: **Tersambung. Hanya webhook yang terbuka.** Kalau tertulis "Seluruh program bisa
dibuka dari internet.", tutup tunnel dengan Ctrl+C dan betulkan baris `path`.

Periksa juga dari HP dengan data seluler, bukan Wi-Fi pondok: `https://sim.pondok.id/login` harus
**tidak ditemukan** (404).

Kalau berhasil, tutup tunnel dengan Ctrl+C dan jadikan layanan seperti di bawah.

**Jaga file di folder `.cloudflared`.** File `.json` dan `cert.pem` adalah kunci tunnel dan akun.

### Tunnel sebagai layanan di Linux

Ganti `NAMA` dengan nama pengguna Linux Anda:

```sh
sudo cloudflared --config /home/NAMA/.cloudflared/config.yml service install
```

Nyalakan ulang PC, lalu tekan **Periksa tunnel** sekali lagi.

### Tunnel sebagai layanan di Windows

Layanan Windows tidak membaca folder pengguna Anda. Karena itu filenya disalin ke folder sistem, dan
layanan diberi tahu tempatnya. Langkah ini mengikuti
[petunjuk Cloudflare](https://developers.cloudflare.com/tunnel/advanced/local-management/as-a-service/windows/),
dan **belum kami coba di PC Windows sungguhan**.

Jalankan di **Command Prompt sebagai administrator** (bukan PowerShell), dengan akun Windows yang
sama seperti waktu membuat tunnel.

1. Pasang layanannya:

   ```bat
   cd /d C:\Cloudflared\bin
   cloudflared.exe service install
   ```

2. Salin file tunnel ke folder sistem:

   ```bat
   mkdir C:\Windows\System32\config\systemprofile\.cloudflared
   copy "%USERPROFILE%\.cloudflared\*.*" C:\Windows\System32\config\systemprofile\.cloudflared
   ```

   Kalau `mkdir` berkata foldernya sudah ada, lanjutkan saja.
3. Buka salinan `config.yml`:

   ```bat
   notepad C:\Windows\System32\config\systemprofile\.cloudflared\config.yml
   ```

   Ubah baris `credentials-file`, lalu simpan. Ganti `ID-TUNNEL` dengan nama file `.json` Anda:

   ```yaml
   credentials-file: C:\Windows\System32\config\systemprofile\.cloudflared\ID-TUNNEL.json
   ```

4. Beri tahu layanan tempat filenya. Salin **satu baris utuh**, termasuk spasi setelah `binPath=`:

   ```bat
   sc.exe config Cloudflared binPath= "C:\Cloudflared\bin\cloudflared.exe --config=C:\Windows\System32\config\systemprofile\.cloudflared\config.yml tunnel run"
   ```

5. Nyalakan ulang PC, tunggu beberapa menit, lalu tekan **Periksa tunnel** sekali lagi.

Petunjuk Cloudflare mengubah nilai yang sama di langkah 4 lewat Registry Editor.

`cloudflared` di Windows tidak memperbarui dirinya sendiri. Untuk memperbarui, jalankan
`sc.exe stop Cloudflared`, ganti `cloudflared.exe` dengan unduhan baru, lalu
`sc.exe start Cloudflared`.

### Mengubah pengaturan tunnel

Layanan memakai **salinan** `config.yml`, jadi ubah salinan itu, bukan yang di folder pengguna. Lalu
mulai ulang layanannya:

| | Windows | Linux |
|---|---|---|
| File | `C:\Windows\System32\config\systemprofile\.cloudflared\config.yml` | `/etc/cloudflared/config.yml` |
| Mulai ulang | `sc.exe stop Cloudflared`, lalu `sc.exe start Cloudflared` | `sudo systemctl restart cloudflared` |

Setiap kali selesai mengubah, tekan **Periksa tunnel**.

Untuk membuka **seluruh program** dari luar pondok, baca dulu
[syaratnya di panduan WhatsApp](whatsapp.md#pilihan-terpisah-membuka-seluruh-program-dari-luar-pondok).

## 10. Masalah umum

### HP tidak bisa membuka halaman program

Periksa berurutan:

1. Di PC server, apakah `http://127.0.0.1:8080/` terbuka? Kalau tidak, lihat bagian berikutnya.
2. Apakah HP memakai Wi-Fi pondok, bukan data seluler? Wi-Fi tamu sering dipisah dari jaringan
   utama.
3. Apakah alamat PC server berubah? Di Windows jalankan `ipconfig`, di Linux `hostname -I`.
4. Apakah alamatnya diawali `http://` (bukan `https://`) dan diakhiri `:8080`?
5. Di Windows tanpa layanan: mungkin pertanyaan firewall pernah dibatalkan. Pasang sebagai layanan,
   atau izinkan program itu di pengaturan Windows Firewall.

### Program tidak berjalan setelah PC dihidupkan

Tunggu beberapa menit. Kalau tetap tidak bisa, lihat galatnya ([bagian 4](#4-mengatur-layanan)):

| Galat | Yang dilakukan |
|---|---|
| Folder data sedang dipakai program lain. | Program juga dijalankan dengan tangan. Tutup jendelanya. Layanan mencoba lagi sendiri. |
| port 8080 tidak bisa dipakai | Program lain memakai port itu. Tutup program itu, atau ganti port ([bagian 4](#mengganti-port-atau-memindah-folder-program)). |
| Database ini dibuat oleh versi program yang lebih baru. … | Program yang terpasang lebih lama dari datanya. Pasang versi terbaru, atau ikuti [Kembali ke versi lama](#kembali-ke-versi-lama). |

### Layanan tidak bisa dipasang

| Pesan | Yang dilakukan |
|---|---|
| Perintah ini butuh hak administrator. … | Windows: buka Command Prompt sebagai administrator. Linux: awali dengan `sudo`. |
| Layanan sudah terpasang. … | Jalankan `uninstall-service` dulu, lalu pasang lagi. |
| Program ada di folder sementara atau folder unduhan … | Pindahkan program ke folder tetap, misalnya `C:\OpenRustSIMPONPES`. |
| Folder data sedang dipakai. … | Tutup program yang masih berjalan. |
| Port … sedang dipakai. … | Tutup program lain yang memakai port itu, atau ganti port. |
| Layanan terpasang dan berjalan, tetapi belum menjawab … | Layanan **tetap terpasang**. Tunggu beberapa menit, lalu buka halamannya. |

### Hasil "Periksa tunnel" tidak seperti yang diharapkan

- **Alamat tidak bisa dihubungi.** Tunnel mati, atau alamatnya salah. Periksa layanan `cloudflared`
  dan sambungan internet PC server.
- **Alamat ini menjawab, tetapi bukan sebagai program ini.** Periksa baris `hostname`, `path`, dan
  nomor port di `config.yml`.
- **Pemeriksaan tidak bisa diselesaikan.** Belum pasti halaman lain tertutup. Coba lagi beberapa
  saat kemudian, jangan dianggap aman dulu.

Pemeriksaan ini mencoba beberapa alamat saja. Kalau baris `path` diubah sendiri, misalnya menjadi
`/wa/.*`, halaman lain bisa ikut terbuka tanpa diketahui pemeriksaan. Pakai baris `path` persis
seperti di panduan.

### Lupa password admin

Minta admin lain membuka **Pengguna**, memilih akun itu, lalu menekan **Atur ulang password**.
Karena itu sebaiknya pondok punya **dua akun admin**.
