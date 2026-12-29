# Panduan OpenRustSIMPONPES

OpenRustSIMPONPES adalah sistem informasi pesantren. Program ini mencatat data santri dan wali,
tagihan dan pembayaran, setoran hafalan, serta absensi jamaah. Kabar untuk wali dikirim lewat WhatsApp.

Program berjalan di satu PC di pondok. Orang lain membukanya lewat browser, dari HP atau komputer
di jaringan yang sama. Kerja sehari-hari tidak memerlukan internet. Internet diperlukan untuk
WhatsApp.

## Baca yang mana?

| Anda | Mulai dari |
|---|---|
| Ingin melihat dulu, belum mau memasang untuk pondok | [Mencoba dengan mode demo](demo.md) |
| Memasang untuk pondok | [Mulai cepat](mulai-cepat.md) |
| Admin | [Admin](admin.md) |
| Bendahara | [Bendahara](keuangan.md) |
| Ustadz | [Ustadz](hafalan.md#untuk-ustadz) |
| Petugas absen jamaah | [Absensi jamaah](absensi.md) |
| Mengurus pesan ke wali | [WhatsApp](whatsapp.md) |
| Memberi penjelasan kepada wali | [Lembar untuk wali](wali.md) |
| Merawat PC server: backup, pembaruan, pindah PC | [Pemasangan, backup, pembaruan, tunnel](operasional.md) |
| Ingin ikut mengembangkan program | [Kontributor](kontributor.md) |

## Cara membaca panduan ini

- Tulisan **tebal** adalah nama menu, tombol, atau isian yang ada di layar.
- Tanda → berarti "lalu tekan". Contoh: **Keuangan** → **Tagihan**.
- Semua menu ada di **Beranda**. Tombol **Beranda** ada di kiri atas setiap halaman. Yang diatur sekali
  saja, seperti **Kelas**, **Pengguna**, dan **Backup**, ada di **Beranda** → **Pengaturan** (khusus
  admin). Tombol **Keluar** ada di kanan atas **Beranda**.
- **PC server** adalah PC di pondok tempat program berjalan.
- Semua gambar diambil dari mode demo. Nama, nomor, dan rekening di dalamnya rekaan. Garis kuning
  **MODE DEMO** di gambar tidak ada di program biasa.

## Membaca tanpa internet

Unduhan program dari halaman
[Releases](https://github.com/abubakarbaabud94/OpenRustSIMPONPES/releases) juga berisi buku ini,
lengkap dengan gambarnya, di folder `panduan`. Ekstrak dulu unduhannya. Lalu buka `index.html` di
folder itu dengan browser. Kalau dibuka langsung dari dalam file `.zip`, gambarnya tidak tampil.

Buku ini juga bisa dibaca di GitHub atau
[dibangun sendiri](kontributor.md#membangun-buku).

## Yang belum ada

- Sebagian langkah belum pernah kami coba di keadaan sungguhan, misalnya pendaftaran ke Meta,
  tunnel Cloudflare, dan Raspberry Pi. Bab yang bersangkutan menyebutkannya.
