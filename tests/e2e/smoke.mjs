// Browser test of a fresh installation on a phone-sized screen: setup wizard,
// users, master data, import, guardians, the finance pages as the treasurer,
// what an ustadz may see, the hafalan pages, WhatsApp, backup and restore, and
// access from outside.
//
// Run with tests/e2e/run.sh. It also starts tests/e2e/stub.mjs in the place of
// Meta; a server started by hand must be given that stub too, see run.sh, and
// this script its address in STUB_URL.

import assert from 'node:assert/strict';
import { createHmac } from 'node:crypto';
import { mkdirSync, readFileSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

// `require` also finds a globally installed Playwright through NODE_PATH.
const { chromium } = createRequire(import.meta.url)('playwright');

const BASE_URL = (process.env.BASE_URL ?? 'http://127.0.0.1:8080').replace(/\/$/, '');
const STUB_URL = process.env.STUB_URL;
assert.ok(STUB_URL, 'STUB_URL is not set: run tests/e2e/run.sh');
const WIDTH = 360;
const SCREENSHOTS = fileURLToPath(new URL('../../target/screenshots/', import.meta.url));
const FIXTURE = fileURLToPath(new URL('../fixtures/santri_titikkoma_bom.csv', import.meta.url));
const PHOTO = fileURLToPath(new URL('../fixtures/bukti.jpg', import.meta.url));

const ADMIN = { username: 'admin', password: 'rahasia-admin-1' };
const USTADZ = { username: 'ustadz.hasan', password: 'rahasia-ustadz-1' };
const BENDAHARA = { username: 'bendahara.aisyah', password: 'rahasia-bendahara-1' };

rmSync(SCREENSHOTS, { recursive: true, force: true });
mkdirSync(SCREENSHOTS, { recursive: true });

const browser = await chromium.launch();
const context = await browser.newContext({
  viewport: { width: WIDTH, height: 740 },
  deviceScaleFactor: 1,
  baseURL: BASE_URL,
});
context.setDefaultTimeout(10_000);
const page = await context.newPage();

/** Script errors and error responses nobody asked for. */
const problems = [];
const expectedErrors = new Set();
page.on('pageerror', (error) => problems.push(`script error: ${error.message}`));
page.on('console', (message) => {
  // Failed requests are judged by their status below.
  if (message.type() === 'error' && !message.text().startsWith('Failed to load resource')) {
    problems.push(`console error: ${message.text()}`);
  }
});
page.on('response', (response) => {
  const found = `${response.status()} ${new URL(response.url()).pathname}`;
  // The browser asks for an icon by itself; the program has none.
  if (response.status() >= 400 && !expectedErrors.has(found) && found !== '404 /favicon.ico') {
    problems.push(`unexpected response: ${found}`);
  }
});

let shots = 0;

/** Checks the page that is open and takes its screenshot. */
async function capture(name) {
  await page.waitForLoadState('load');
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  const file = `${String(++shots).padStart(2, '0')}-${name}.png`;
  await page.screenshot({ path: SCREENSHOTS + file, fullPage: true });
  assert.ok(width <= WIDTH, `${name} (${page.url()}) scrolls sideways: ${width}px wide`);
  assert.deepEqual(problems, [], `problems up to ${name}`);
  console.log(`ok ${file}  ${new URL(page.url()).pathname}  ${width}px`);
}

async function open(path, name) {
  const response = await page.goto(path);
  assert.equal(response.status(), 200, `status of ${path}`);
  assert.equal(new URL(page.url()).pathname, path.split('?')[0], `redirected from ${path}`);
  await capture(name);
}

async function openRefused(path, status, name) {
  expectedErrors.add(`${status} ${path}`);
  const response = await page.goto(path);
  assert.equal(response.status(), status, `status of ${path}`);
  await capture(name);
}

/** Clicks a button or link and waits for the page it leads to. */
async function follow(locator, path) {
  await Promise.all([
    page.waitForURL((url) => (path instanceof RegExp ? path.test(url.pathname) : url.pathname === path)),
    locator.click(),
  ]);
}

const button = (name) => page.getByRole('button', { name, exact: true });
const link = (name) => page.getByRole('link', { name, exact: true });
const text = () => page.locator('main').innerText();
/** The value that follows a term of a description list. */
const value = (term) => page.locator(`dt:text-is("${term}") + dd`).innerText();
/** Rupiah as the program writes them. */
const rupiah = (amount) => `Rp ${String(amount).replace(/\B(?=(\d{3})+$)/g, '.')}`;

/** Waits until htmx has finished swapping and settling. */
async function settled() {
  await page.waitForFunction(() => !document.querySelector('.htmx-request, .htmx-swapping, .htmx-settling, .htmx-added'));
}

/** Waits for the line under the setoran form that says how long the surah is. */
async function surahHint(expected) {
  await page.locator('#surah-hint', { hasText: expected }).waitFor();
  await settled();
}

/** Downloads the CSV behind the link and checks that a spreadsheet can read it. */
async function downloadCsv(header) {
  const [download] = await Promise.all([page.waitForEvent('download'), link('Unduh CSV').click()]);
  const bytes = readFileSync(await download.path());
  assert.deepEqual([...bytes.subarray(0, 3)], [0xef, 0xbb, 0xbf], 'the CSV has no BOM');
  const content = bytes.subarray(3).toString('utf8');
  assert.equal(content.split('\r\n')[0], header);
  console.log(`ok csv ${download.suggestedFilename()}`);
  return content;
}

async function expectText(...parts) {
  const shown = await text();
  for (const part of parts) {
    assert.ok(shown.includes(part), `"${part}" is missing on ${page.url()}:\n${shown}`);
  }
}

/** What the stand-in for Meta has recorded. */
const stubLog = async () => (await fetch(`${STUB_URL}/_log`)).json();

/** Waits until a message that `wanted` accepts has reached the stand-in. The server sends every 15 s. */
async function sentToMeta(description, wanted) {
  const deadline = Date.now() + 45_000;
  for (;;) {
    const { sent, outside } = await stubLog();
    const found = sent.find(({ message }) => wanted(message));
    if (found) {
      console.log(`ok terkirim: ${description}`);
      return found;
    }
    assert.ok(Date.now() < deadline, `never sent: ${description}; asked elsewhere: ${outside.join(', ') || 'nothing'}`);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** Opens something from the home page, as people do. */
async function menu(name, path) {
  if (new URL(page.url()).pathname !== '/') await follow(link('Beranda'), '/');
  await follow(link(name), path);
}

/** Opens one of the admin's settings. */
async function setting(name, path) {
  await menu('Pengaturan', '/pengaturan');
  await follow(link(name), path);
}

async function logout() {
  if (new URL(page.url()).pathname !== '/') await follow(link('Beranda'), '/');
  await follow(button('Keluar'), '/login');
}

async function login({ username, password }) {
  await page.getByLabel('Username').fill(username);
  await page.getByLabel('Password').fill(password);
  await follow(button('Masuk'), '/');
}

try {
  // 1. Setup wizard. Loopback requests are not asked for the setup code.
  await page.goto('/');
  assert.equal(new URL(page.url()).pathname, '/setup', 'the data folder must be empty');
  await capture('setup');
  await page.getByLabel('Nama pondok').fill('Pondok Pesantren Darussalam Al-Hidayah');
  await page.getByLabel('Alamat').fill('Jl. Raya Pesantren No. 12, Desa Sukamaju, Kabupaten Bogor');
  await page.getByLabel('Nama lengkap').fill('Abdurrahman Hakim');
  await page.getByLabel('Username').fill(ADMIN.username);
  await page.locator('[name=password]').fill(ADMIN.password);
  await page.locator('[name=password_confirm]').fill(ADMIN.password);
  await follow(button('Simpan'), '/mulai');
  await expectText('0 dari 6 langkah wajib selesai.', 'Impor santri dan wali', 'Belum ada santri');
  await capture('mulai');
  await follow(link('Impor santri dan wali'), '/impor');
  await follow(link('Beranda'), '/');
  await expectText('Abdurrahman Hakim', 'Persiapan: 0 dari 6 langkah wajib selesai.', 'Buka dari HP');
  await capture('beranda-admin');

  // The name of the pondok and its logo, which the login page and the receipt show.
  /** Whether the logo is on the page, and really drawn. */
  async function expectLogo() {
    await page.waitForLoadState('load');
    const drawn = await page.locator('img.logo').evaluate((img) => img.naturalWidth > 0);
    assert.ok(drawn, `the logo is not shown on ${page.url()}`);
  }
  await setting('Data pondok', '/pengaturan/pondok');
  assert.equal(await page.getByLabel('Nama pondok').inputValue(), 'Pondok Pesantren Darussalam Al-Hidayah');
  await capture('pondok');
  await page.getByLabel('Nama pondok').fill('Pondok Pesantren Darussalam Al-Hidayah Bogor');
  // Any picture will do: one of this page.
  const logo = await page.locator('h1').screenshot();
  await page.locator('input[type=file]').setInputFiles({ name: 'lambang.png', mimeType: 'image/png', buffer: logo });
  await Promise.all([page.waitForNavigation(), button('Simpan').click()]);
  await expectText('Data pondok disimpan.', 'Logo sekarang');
  await expectLogo();
  await capture('pondok-tersimpan');
  await page.locator('input[type=file]').setInputFiles(PHOTO);
  await Promise.all([page.waitForNavigation(), button('Simpan').click()]);
  await expectText('Data pondok disimpan.');
  await expectLogo();

  // 2. An ustadz account.
  await open('/pengguna', 'pengguna-awal');
  await follow(link('Tambah pengguna'), '/pengguna/baru');
  await capture('pengguna-baru');
  await page.getByLabel('Username').fill(USTADZ.username);
  await page.getByLabel('Nama lengkap').fill('Ustadz Muhammad Hasan Basri');
  await page.getByLabel('Password (minimal 8 karakter)').fill(USTADZ.password);
  await page.getByLabel('Ustadz', { exact: true }).check();
  await follow(button('Simpan'), '/pengguna');
  await expectText(USTADZ.username);
  await capture('pengguna-daftar');
  await follow(link(USTADZ.username), /^\/pengguna\/\d+$/);
  await capture('pengguna-ubah');

  // A treasurer account.
  await setting('Pengguna', '/pengguna');
  await follow(link('Tambah pengguna'), '/pengguna/baru');
  await page.getByLabel('Username').fill(BENDAHARA.username);
  await page.getByLabel('Nama lengkap').fill('Aisyah Nur Rahmawati');
  await page.getByLabel('Password (minimal 8 karakter)').fill(BENDAHARA.password);
  await page.getByLabel('Bendahara', { exact: true }).check();
  await follow(button('Simpan'), '/pengguna');
  await expectText(BENDAHARA.username);

  // 3. Master data: a class, a room and two halaqahs, one of them the ustadz's.
  async function addMaster(path, noun, slug, name, fill) {
    await open(path, `${slug}-awal`);
    await follow(link(`Tambah ${noun}`), `${path}/baru`);
    await capture(`${slug}-baru`);
    await page.getByLabel('Nama', { exact: true }).fill(name);
    await fill?.();
    await follow(button('Simpan'), path);
    await expectText(name);
  }
  await addMaster('/tahun-ajaran', 'tahun ajaran', 'tahun-ajaran', '2026/2027', async () => {
    await page.getByLabel('Tanggal mulai').fill('2026-07-13');
    await page.getByLabel('Tanggal selesai').fill('2027-06-19');
    await page.locator('[name=active]').check();
  });
  await capture('tahun-ajaran-daftar');
  await addMaster('/kelas', 'kelas', 'kelas', '7A');
  await capture('kelas-daftar');
  await follow(link('7A'), /^\/kelas\/\d+$/);
  await capture('kelas-ubah');
  await addMaster('/kamar', 'kamar', 'kamar', 'Al-Fatih 1');
  await capture('kamar-daftar');
  await addMaster('/halaqah', 'halaqah', 'halaqah', 'Halaqah Abu Bakar', async () => {
    await page.locator('[name=ustadz_user_id]').selectOption({ label: 'Ustadz Muhammad Hasan Basri' });
  });
  await follow(link('Tambah halaqah'), '/halaqah/baru');
  await page.getByLabel('Nama', { exact: true }).fill('Halaqah Umar');
  await follow(button('Simpan'), '/halaqah');
  await expectText('Halaqah Abu Bakar', 'Ustadz Muhammad Hasan Basri', 'Halaqah Umar', 'belum ditentukan');
  await capture('halaqah-daftar');

  // What has been done so far shows on the page Mulai, and on the home page
  // until it is hidden there.
  await follow(link('Beranda'), '/');
  await expectText('Persiapan: 3 dari 6 langkah wajib selesai.');
  await follow(link('Lanjutkan'), '/mulai');
  await expectText('1 kelas, 1 kamar', '1 bendahara, 1 ustadz', '1 dari 2 halaqah punya ustadz');
  await capture('mulai-sebagian');
  await menu('Pengaturan', '/pengaturan');
  await capture('pengaturan');
  await follow(link('Beranda'), '/');
  await Promise.all([page.waitForNavigation(), button('Sembunyikan').click()]);
  assert.ok(!(await text()).includes('Persiapan:'), 'the progress is still on the home page');
  await setting('Mulai', '/mulai');

  // 4. Import the semicolon separated CSV with a BOM.
  await open('/impor', 'impor-unggah');
  await page.locator('input[type=file]').setInputFiles(FIXTURE);
  await follow(button('Unggah'), /^\/impor\/[0-9a-f]+\/kolom$/);
  await expectText('2 baris data');
  await capture('impor-kolom');
  await follow(button('Lihat pratinjau'), /^\/impor\/[0-9a-f]+\/pratinjau$/);
  await expectText('2 baris siap', '0 baris bermasalah', '00123', 'Ahmad Fauzi');
  await capture('impor-pratinjau');
  await follow(button('Simpan 2 santri'), /^\/impor\/[0-9a-f]+\/simpan$/);
  await expectText('2 santri diimpor, 0 baris dilewati');
  await capture('impor-selesai');

  // 5. Santri pages. The file has no halaqah column, so they are placed here.
  await open('/santri', 'santri-daftar');
  await expectText('2 santri', 'Ahmad Fauzi', 'Siti Aminah', 'NIS 00123');
  await open('/santri/baru', 'santri-baru');

  async function place(name, halaqah, slug) {
    await open('/santri', `penempatan-${slug}-daftar`);
    await follow(link(name), /^\/santri\/\d+$/);
    const path = new URL(page.url()).pathname;
    await capture(`penempatan-${slug}-sebelum`);
    await follow(link('Ubah data santri'), `${path}/ubah`);
    await capture(`penempatan-${slug}-ubah`);
    await page.locator('[name=class_id]').selectOption({ label: '7A' });
    await page.locator('[name=room_id]').selectOption({ label: 'Al-Fatih 1' });
    await page.locator('[name=halaqah_id]').selectOption({ label: halaqah });
    await follow(button('Simpan'), path);
    await capture(`penempatan-${slug}-tersimpan`);
    // The detail page, not the form again: the form also contains the name, as an option.
    assert.equal(await page.locator('select[name=halaqah_id]').count(), 0, `${name} was not saved`);
    const saved = await page.locator('dt:text-is("Halaqah") + dd').innerText();
    assert.equal(saved, halaqah, `halaqah of ${name}`);
    return path;
  }
  const other = await place('Siti Aminah', 'Halaqah Umar', 'siti');
  const own = await place('Ahmad Fauzi', 'Halaqah Abu Bakar', 'ahmad');
  await open('/santri', 'santri-daftar-ditempatkan');
  await expectText('2 santri', 'Halaqah Halaqah Umar', 'Halaqah Halaqah Abu Bakar');
  await open(`${own}/ubah`, 'santri-ubah');

  await open(own, 'santri-detail');
  await follow(link('Tambah wali'), `${own}/wali/baru`);
  await capture('wali-baru');
  await page.getByLabel('Nama wali', { exact: true }).fill('Bapak Slamet Riyadi');
  await page.getByLabel('Nomor WA (boleh kosong)').fill('0812-3456-7890');
  await page.locator('[name=relation]').selectOption('Ayah');
  await page.getByLabel('Jadikan kontak utama').check();
  await follow(button('Simpan'), own);
  await expectText('Bapak Slamet Riyadi', 'Kontak utama', '6281234567890');
  await capture('santri-detail-dengan-wali');
  await page.getByText('Lepas wali', { exact: true }).click();
  await capture('santri-detail-lepas-wali');
  await follow(link('Ubah wali'), /^\/wali\/\d+\/ubah$/);
  await capture('wali-ubah');

  // Finding the same guardian for another santri.
  await open(`${other}/wali/baru?cari=Slamet`, 'wali-cari');
  await expectText('Bapak Slamet Riyadi', '6281234567890');

  // A class is moved from a search that names it, then the old page is used again.
  await addMaster('/kelas', 'kelas', 'kelas', '7B');
  await open('/santri');
  const classes = page.locator('form.stack[method=get] [name=class_id]');
  assert.ok(await classes.isHidden(), 'the filters are not folded');
  await page.locator('.filters > summary').click();
  await classes.selectOption({ label: '7A' });
  await page.waitForURL((url) => url.searchParams.get('class_id'));
  await page.getByText('2 santri, halaman 1 dari 1').waitFor();
  await page.getByLabel('Pilih Ahmad Fauzi').check();
  await page.getByLabel('Kelas tujuan').selectOption({ label: '7B' });
  await Promise.all([page.waitForNavigation(), button('Pindahkan yang dicentang').click()]);
  const top = await page.getByRole('status').evaluate((notice) => notice.getBoundingClientRect().top);
  assert.ok(top >= 0 && top < 700, `the message is out of sight at ${top}`);
  await expectText('1 santri dipindah ke 7B.', 'Masih ada 1 santri di pencarian ini.', 'Siti Aminah');
  await capture('santri-pindah-kelas');
  await page.goBack();
  // Whether the browser shows the old list or the new one, no tick may be on
  // somebody else.
  const others = page.locator('input.pick:checked:not([aria-label="Pilih Ahmad Fauzi"])');
  assert.equal(await others.count(), 0, 'the tick moved to another santri');
  await open('/santri?q=Ahmad');
  await page.getByLabel('Pilih Ahmad Fauzi').check();
  await page.getByLabel('Kelas tujuan').selectOption({ label: '7A' });
  await Promise.all([page.waitForNavigation(), button('Pindahkan yang dicentang').click()]);
  await expectText('1 santri dipindah ke 7A.', 'Pencarian ini berisi 1 santri, termasuk yang sudah dipindah.');
  assert.equal(await page.getByLabel('Cari nama atau NIS').inputValue(), 'Ahmad');
  await capture('santri-pindah-kelas-nama');

  // 6. The treasurer: settings, a bank account and a monthly fee.
  await logout();
  await expectText('Pondok Pesantren Darussalam Al-Hidayah Bogor');
  await expectLogo();
  await capture('login');
  await login(BENDAHARA);
  await capture('beranda-bendahara');
  assert.equal(await link('Pengaturan').count(), 0, 'no admin menu for a treasurer');
  await menu('Keuangan', '/keuangan');
  await capture('keuangan-menu-awal');

  await follow(link('Pengaturan'), '/keuangan/pengaturan');
  await page.getByLabel('Tanggal pembuatan tagihan bulanan (1 sampai 28)').fill('10');
  await page.getByLabel('Zona waktu pondok').selectOption('WIB');
  await follow(button('Simpan'), '/keuangan/pengaturan');
  await capture('keuangan-pengaturan');
  await follow(link('Tambah rekening'), '/keuangan/rekening/baru');
  await page.getByLabel('Nama bank').fill('Bank Syariah Indonesia');
  await page.getByLabel('Nomor rekening').fill('7123-456-789');
  await page.getByLabel('Atas nama').fill('Yayasan Darussalam Al-Hidayah');
  await capture('rekening-baru');
  await follow(button('Simpan'), '/keuangan/pengaturan');
  await expectText('Bank Syariah Indonesia 7123456789');
  await capture('keuangan-pengaturan-rekening');

  await open('/keuangan/jenis', 'jenis-awal');
  await follow(link('Tambah jenis tagihan'), '/keuangan/jenis/baru');
  await page.getByLabel('Nama', { exact: true }).fill('SPP');
  await page.getByLabel('Nominal (Rp)').fill('300.000');
  // The first monthly fee asks when to begin; one that is billed once does not.
  const start = page.getByRole('group', { name: 'Mulai menagih' });
  await page.getByLabel('Pengulangan').selectOption('sekali');
  assert.ok(await start.isHidden(), 'a fee billed once asks when to begin');
  await page.getByLabel('Pengulangan').selectOption('bulanan');
  await expectText('Mulai menagih', '2 santri aktif belum punya wali yang terdaftar di WhatsApp.');
  assert.equal(await start.locator('input:checked').count(), 0, 'an answer is preselected');
  await capture('jenis-baru');
  await Promise.all([page.waitForNavigation(), button('Simpan').click()]);
  await expectText('Pilih mulai menagih: bulan ini atau bulan depan');
  await capture('jenis-baru-mulai');
  await page.getByLabel(/^Bulan depan \(/).check();
  await follow(button('Simpan'), '/keuangan/jenis');
  await expectText('SPP', 'Rp 300.000 · Bulanan · Semua santri');
  await capture('jenis-daftar');

  // 7. This month's bills.
  await open('/keuangan/tagihan', 'tagihan-awal');
  await follow(button('Buat tagihan bulan ini'), '/keuangan/tagihan');
  await expectText('2 tagihan dibuat', 'Ahmad Fauzi', 'Siti Aminah');
  await capture('tagihan-dibuat');

  // What Siti's wali has to transfer: the fee plus the unique code of the bill.
  await follow(page.getByRole('link', { name: /^Siti Aminah - SPP/ }), /^\/keuangan\/tagihan\/\d+$/);
  const transfer = (await value('Nominal transfer')).match(/^Rp ([\d.]+) \(kode \d{3,}\)$/);
  assert.ok(transfer, 'no transfer amount on the bill');
  const nominal = Number(transfer[1].replaceAll('.', ''));
  const code = nominal - 300_000;
  assert.ok(code > 0 && code < 10_000, `unique code ${code}`);
  await capture('tagihan-detail');

  // 8. A cash payment in part (cicilan), up to the printed receipt.
  await menu('Keuangan', '/keuangan');
  await follow(link('Terima bayaran'), '/bayar');
  await page.getByLabel('Cari nama atau NIS').pressSequentially('Ahmad');
  await link('Ahmad Fauzi').waitFor();
  await capture('bayar-cari');
  await follow(link('Ahmad Fauzi'), /^\/bayar\/santri\/\d+$/);
  await capture('bayar-santri');
  await follow(link('Bayar'), /^\/bayar\/tagihan\/\d+$/);
  // The rounding field belongs to transfers only (CSS `:has()`).
  const rounding = page.getByLabel('Selisih kode unik');
  assert.ok(await rounding.isHidden(), 'the rounding field is shown for cash');
  await capture('bayar-tunai');
  await page.getByLabel('Transfer (tanpa bukti)').check();
  assert.ok(await rounding.isVisible(), 'the rounding field is hidden for a transfer');
  await capture('bayar-transfer');
  await page.getByLabel('Tunai', { exact: true }).check();
  assert.ok(await rounding.isHidden(), 'the rounding field stays after choosing cash');
  // Typed key by key: the preview follows the keyboard.
  await page.getByLabel('Nominal', { exact: true }).clear();
  await page.getByLabel('Nominal', { exact: true }).pressSequentially('200000');
  await page.getByText('Akan dicatat: Rp 200.000').waitFor();
  await follow(button('Simpan'), /^\/pembayaran\/\d+$/);
  await expectText('Rp 200.000', 'Tunai', 'Aisyah Nur Rahmawati');
  assert.equal(await value('Sisa tagihan setelah pembayaran ini'), 'Rp 100.000');
  await capture('pembayaran-tunai');

  await follow(link('Cetak kuitansi'), /^\/pembayaran\/\d+\/kuitansi$/);
  await expectText('Ahmad Fauzi', 'Rp 200.000', 'Dua ratus ribu rupiah', 'Rp 100.000');
  await expectText('Pondok Pesantren Darussalam Al-Hidayah Bogor');
  await expectLogo();
  await capture('kuitansi');
  const nav = page.locator('header.bar');
  const footer = page.locator('.site-footer');
  assert.ok(await nav.isVisible());
  await page.emulateMedia({ media: 'print' });
  assert.ok(await nav.isHidden(), 'the menu is printed');
  assert.ok(await footer.isHidden(), 'the footer is printed');
  assert.ok(await button('Cetak').isHidden(), 'the print button is printed');
  assert.ok(await page.locator('.receipt').isVisible(), 'the receipt is not printed');
  assert.ok(await page.locator('.receipt img.logo').isVisible(), 'the logo is not printed');
  await capture('kuitansi-cetak');
  await page.emulateMedia({ media: 'screen' });

  // 9. A transfer proof: upload, matched by the amount, accepted with rounding.
  await open('/keuangan/transfer/unggah', 'transfer-unggah');
  await page.locator('input[type=file]').setInputFiles(PHOTO);
  await follow(button('Unggah'), /^\/keuangan\/transfer\/\d+$/);
  const proofPath = new URL(page.url()).pathname;
  const photo = page.getByRole('img', { name: 'Foto bukti transfer' });
  await page.waitForLoadState('load');
  assert.ok(await photo.evaluate((img) => img.naturalWidth > 0), 'the photo is not shown');
  await capture('transfer-detail');
  await page.getByLabel('Nominal diterima').pressSequentially(String(nominal));
  await page.getByText('Alokasi untuk Siti Aminah').waitFor();
  await expectText(`Selisih ${rupiah(code)} (kode unik)`);
  assert.ok(await page.getByLabel('Pembulatan (paling banyak Rp 9.999)').isChecked());
  await capture('transfer-cocok');
  // A date typed after the list was drawn survives choosing a santri from it.
  const transferDate = page.getByLabel('Tanggal transfer');
  const shownDate = await transferDate.inputValue();
  await page.getByLabel('Cari santri lain (boleh kosong)').fill('Siti');
  const choice = page.locator('#cocok button.choice', { hasText: 'Siti Aminah' }).last();
  await choice.waitFor();
  await transferDate.fill('2026-01-05');
  await Promise.all([page.waitForURL((url) => url.searchParams.has('ganti')), choice.click()]);
  await page.getByText('Alokasi untuk Siti Aminah').waitFor();
  assert.equal(await page.getByLabel('Tanggal transfer').inputValue(), '2026-01-05', 'the typed date was lost');
  await page.getByLabel('Tanggal transfer').fill(shownDate);
  await follow(button('Terima dan catat pembayaran'), proofPath);
  await page.getByRole('heading', { name: 'Pembayaran' }).waitFor();
  assert.equal(await value('Status'), 'Diterima');
  assert.equal(await value('Nominal diterima'), rupiah(nominal));
  await capture('transfer-diterima');
  await follow(page.locator('main').getByRole('link', { name: /^KW-/ }), /^\/pembayaran\/\d+$/);
  assert.equal(await value('Selisih kode unik'), rupiah(code));
  assert.equal(await value('Sisa tagihan setelah pembayaran ini'), 'Rp 0');
  await capture('pembayaran-transfer');
  await open('/keuangan/transfer', 'transfer-antrean');
  await open('/keuangan/kelebihan', 'kelebihan');

  // 10. Reports and the CSV files.
  await open('/keuangan', 'keuangan-menu');
  await follow(link('Laporan tunggakan'), '/keuangan/laporan/tunggakan');
  await expectText('Ahmad Fauzi', 'Rp 100.000', '1 santri');
  assert.ok(!(await text()).includes('Siti Aminah'), 'a paid santri is in arrears');
  await capture('laporan-tunggakan');
  const arrears = await downloadCsv('NIS;Nama;Kelas;Kamar;Tagihan;Bulan;Sisa');
  assert.ok(arrears.includes('00123;Ahmad Fauzi;7A;Al-Fatih 1;SPP '), arrears);
  await follow(link('Kembali ke menu keuangan'), '/keuangan');
  await follow(link('Rekap pemasukan'), '/keuangan/laporan/rekap');
  await expectText(rupiah(200_000 + nominal));
  await capture('laporan-rekap');
  await downloadCsv('Tanggal;Tunai;Transfer;Selisih kode unik;Uang masuk');
  await follow(button('Rekap bulanan'), '/keuangan/laporan/rekap');
  await expectText(rupiah(200_000 + nominal));
  await capture('laporan-rekap-bulanan');
  await open(own, 'santri-detail-keuangan');
  await expectText('Keuangan', 'SPP', 'Sisa Rp 100.000');

  // 11. The ustadz sees the santri of their halaqah and nobody else.
  await logout();
  await login(USTADZ);
  await capture('beranda-ustadz');
  assert.equal(await link('Pengaturan').count(), 0, 'no admin menu for an ustadz');
  assert.equal(await link('Keuangan').count(), 0, 'no finance menu for an ustadz');

  await open('/santri', 'ustadz-santri-daftar');
  await expectText('1 santri', 'Ahmad Fauzi');
  assert.ok(!(await text()).includes('Siti Aminah'), 'santri of another halaqah is listed');
  assert.equal(await link('Tambah santri').count(), 0);

  // Searching by name, which htmx answers without reloading, finds nothing either.
  await page.getByLabel('Cari nama atau NIS').pressSequentially('Siti');
  await page.getByText('Tidak ada santri yang cocok.').waitFor();
  await expectText('0 santri');
  await capture('ustadz-santri-cari');

  await open(own, 'ustadz-santri-detail');
  await expectText('Ahmad Fauzi', 'Bapak Slamet Riyadi');
  assert.equal(await link('Ubah data santri').count(), 0);
  assert.ok(!(await text()).includes('SPP'), 'an ustadz sees money');

  await openRefused(other, 403, 'ustadz-santri-lain-ditolak');
  await expectText('Akses ditolak');
  assert.ok(!(await page.content()).includes('Siti Aminah'), 'the refusal names the santri');
  await openRefused('/pengguna', 403, 'ustadz-pengguna-ditolak');
  await openRefused('/keuangan', 403, 'ustadz-keuangan-ditolak');
  await expectText('Akses ditolak');
  await openRefused('/tidak-ada', 404, 'tidak-ditemukan');

  // 12. Hafalan settings, by the admin: the types, the order and one more grade.
  await page.goto('/');
  await logout();
  await login(ADMIN);
  await menu('Hafalan', '/hafalan');
  await expectText('Jenis setoran belum diatur.', 'Ahmad Fauzi');
  assert.equal(await link('Setor').count(), 0, 'setoran are offered before the types are chosen');
  await capture('hafalan-belum-diatur');
  await follow(link('Pengaturan'), '/hafalan/pengaturan');
  await capture('hafalan-pengaturan-awal');
  await page.getByLabel('2 jenis: Ziyadah, Murajaah').check();
  await follow(button('Pakai susunan ini'), '/hafalan/pengaturan');
  await link('Ziyadah').waitFor();
  await expectText('Ziyadah', 'Murajaah', 'Menambah hafalan', 'Tidak menambah hafalan');
  assert.equal(await button('Pakai susunan ini').count(), 0, 'the preset is offered twice');
  await page.getByLabel('Urutan surah').selectOption('juz30');
  // The address does not change, so wait for the answer itself.
  await Promise.all([page.waitForNavigation(), button('Simpan').click()]);
  assert.equal(await page.getByLabel('Urutan surah').inputValue(), 'juz30', 'the order was not saved');
  await capture('hafalan-pengaturan');
  await follow(link('Tambah nilai'), '/hafalan/nilai/baru');
  await page.getByLabel('Nama', { exact: true }).fill('Jayyid Jiddan');
  assert.ok(await page.getByLabel('Dihitung ke total hafalan').isChecked());
  await capture('hafalan-nilai-baru');
  await follow(button('Simpan'), '/hafalan/pengaturan');
  await expectText('Jayyid Jiddan');
  await capture('hafalan-pengaturan-nilai');
  await follow(link('Ziyadah'), /^\/hafalan\/jenis\/\d+$/);
  await capture('hafalan-jenis-ubah');
  await open('/hafalan', 'hafalan-beranda-admin');
  await expectText('Ahmad Fauzi');
  assert.ok(!(await text()).includes('Siti Aminah'), 'two halaqahs are listed at once');
  await page.locator('[name=halaqah]').selectOption({ label: 'Halaqah Umar' });
  await page.getByText('Siti Aminah').waitFor();
  await settled();
  await capture('hafalan-beranda-admin-halaqah');

  // 13. The ustadz records a setoran from the list of their santri.
  await logout();
  await login(USTADZ);
  await menu('Hafalan', '/hafalan');
  await expectText('Ahmad Fauzi', 'Setoran terakhir: belum pernah');
  assert.ok(!(await text()).includes('Siti Aminah'), 'santri of another halaqah is listed');
  await capture('hafalan-beranda-ustadz');
  // The button keeps its word on one line, however long the text beside it.
  const lines = await link('Setor').evaluate((a) => {
    const range = document.createRange();
    range.selectNodeContents(a);
    return range.getClientRects().length;
  });
  assert.equal(lines, 1, 'the Setor button wraps');

  const setorPath = `/hafalan${own}/setor`;
  const field = (label) => page.getByLabel(label, { exact: true });
  const surahStart = page.locator('[name=start_surah]');
  const surahEnd = page.locator('[name=end_surah]');

  // The flow a setoran takes, timed: from the list to the saved message.
  const before = performance.now();
  await follow(link('Setor'), setorPath);
  await field('Ayat akhir').fill('7');
  await page.getByLabel('Mumtaz').check();
  await follow(button('Simpan'), '/hafalan');
  await page.getByRole('status').filter({ hasText: 'tersimpan' }).waitFor();
  const flow = Math.round(performance.now() - before);
  console.log(`waktu alur Setor (daftar sampai tersimpan): ${flow} ms`);
  await expectText('Setoran Ahmad Fauzi tersimpan', 'Al-Fatihah 1–7');
  await capture('hafalan-tersimpan');

  // The next one starts where this one ended, in the order chosen.
  await follow(link('Setor'), setorPath);
  assert.equal(await surahStart.inputValue(), '114', 'Juz 30 first continues with An-Nas');
  assert.equal(await field('Ayat awal').inputValue(), '1');
  assert.equal(await surahEnd.inputValue(), '114');
  assert.ok(await page.getByLabel('Ziyadah').isChecked(), 'the type used last is not chosen');
  await surahHint('Surah An-Nas: 6 ayat');
  await capture('hafalan-setor-lanjutan');

  // The end surah follows the start surah and can be changed; htmx keeps the
  // number of ayat below up to date.
  await surahStart.selectOption('112');
  await surahHint('Surah Al-Ikhlas: 4 ayat');
  assert.equal(await surahEnd.inputValue(), '112', 'the end surah does not follow');
  await surahEnd.selectOption('114');
  await surahHint('Surah An-Nas: 6 ayat');
  await field('Ayat akhir').fill('6');
  await page.getByLabel('Jayyid Jiddan').check();
  await field('Catatan (boleh kosong)').fill('Lancar, perhatikan mad');
  await capture('hafalan-setor-lintas-surah');
  await follow(button('Simpan'), '/hafalan');
  await expectText('tersimpan', 'Al-Ikhlas 1 – An-Nas 6');
  await follow(link('Lihat'), /^\/hafalan\/setoran\/\d+$/);
  await expectText('Al-Ikhlas 1 – An-Nas 6', 'Ustadz Muhammad Hasan Basri', 'Lancar, perhatikan mad');
  await capture('hafalan-setoran-detail');

  // A wrong setoran is cancelled, not deleted.
  await follow(link('Setor lagi'), setorPath);
  await field('Ayat akhir').fill('1');
  await page.getByLabel('Ulang').check();
  await follow(button('Simpan'), '/hafalan');
  await follow(link('Lihat'), /^\/hafalan\/setoran\/\d+$/);
  await page.getByText('Batalkan setoran', { exact: true }).click();
  await field('Alasan pembatalan').fill('Salah santri');
  await capture('hafalan-batal');
  await Promise.all([page.waitForNavigation(), button('Ya, batalkan').click()]);
  await expectText('DIBATALKAN', 'Salah santri');
  await capture('hafalan-dibatalkan');

  // 14. The santri's recap: 7 + 15 ayat; the cancelled one is not counted.
  await open(own, 'hafalan-santri-detail');
  await expectText('22 ayat');
  await follow(link('Rekap hafalan'), `/hafalan${own}`);
  await expectText('22 ayat', 'halaman', 'juz', 'Juz selesai: belum ada', 'Al-Fatihah 1–7', 'dibatalkan');
  assert.ok(await page.locator('svg.chart').isVisible(), 'no chart');
  assert.equal(await page.locator('svg.chart rect').count(), 12, 'not 12 weeks');
  await capture('hafalan-rekap-santri');

  // The halaqah recap: Ahmad recited today, so nobody is waiting.
  await follow(link('Daftar santri'), '/hafalan');
  await follow(link('Santri belum setor'), '/hafalan/halaqah');
  await expectText('0 santri belum setor sejak');
  await capture('hafalan-rekap-halaqah');

  // Another halaqah's santri is refused, and so is a treasurer.
  await openRefused(`/hafalan${other}`, 403, 'hafalan-santri-lain-ditolak');
  await openRefused(`/hafalan${other}/setor`, 403, 'hafalan-setor-lain-ditolak');
  assert.ok(!(await page.content()).includes('Siti Aminah'), 'the refusal names the santri');
  await openRefused('/hafalan/pengaturan', 403, 'hafalan-pengaturan-ditolak');
  await page.goto('/');
  await logout();
  await login(BENDAHARA);
  assert.equal(await link('Hafalan').count(), 0, 'no hafalan menu for a treasurer');
  await openRefused('/hafalan', 403, 'hafalan-bendahara-ditolak');
  await expectText('Akses ditolak');

  // The admin sees who has not recited, in every halaqah.
  await page.goto('/');
  await logout();
  await login(ADMIN);
  await open('/hafalan/halaqah', 'hafalan-rekap-halaqah-admin');
  await expectText('1 santri belum setor', 'Siti Aminah', 'belum pernah setor');

  // 15. WhatsApp settings. The API keys are stored and shown masked; then back
  // to manual mode.
  const TOKEN = 'EAAGtokenpalsu1234567890WXYZ';
  const APP_SECRET = 'rahasiaaplikasipalsu5678';
  const PHONE_ID = '111222333444555';
  const save = () => Promise.all([page.waitForNavigation(), button('Simpan').click()]);
  await setting('WhatsApp', '/wa/pengaturan');
  await capture('wa-pengaturan-manual');
  // The built-in text offers an answer only where something answers.
  const billText = () => page.locator('[name=text_tagihan]').inputValue();
  assert.match(await billText(), /\(termasuk kode unik\)\.$/);
  await page.getByLabel('API resmi').check();
  await page.getByLabel('Token akses').fill(TOKEN);
  await page.getByLabel('Phone Number ID').fill(PHONE_ID);
  await page.getByLabel('WABA ID').fill('999888777666555');
  await page.getByLabel('App Secret').fill(APP_SECRET);
  await save();
  await expectText('Tersimpan: ••••WXYZ', 'Tersimpan: ••••5678');
  const settingsHtml = await page.content();
  assert.ok(!settingsHtml.includes(TOKEN) && !settingsHtml.includes(APP_SECRET), 'a secret is shown');
  assert.match(await page.getByLabel('Verify token').inputValue(), /^[0-9a-f]{32}$/);
  assert.match(await billText(), /Balas SPP untuk melihat tagihan kapan saja\.$/);
  await capture('wa-pengaturan-api');

  // The number is registered, after a wrong PIN, and the webhook subscribed.
  const WRONG_PIN = '864209';
  await page.getByLabel('PIN verifikasi dua langkah (6 angka)').fill(WRONG_PIN);
  await Promise.all([page.waitForNavigation(), button('Daftarkan nomor').click()]);
  await expectText('PIN salah', '(#133005)');
  assert.ok(!(await page.content()).includes(WRONG_PIN), 'the PIN is shown');
  await capture('wa-pengaturan-pin-salah');
  const PIN = '482913';
  await page.getByLabel('PIN verifikasi dua langkah (6 angka)').fill(PIN);
  await Promise.all([page.waitForNavigation(), button('Daftarkan nomor').click()]);
  await expectText('Meta menyatakan pendaftaran nomor berhasil.');
  assert.ok(!(await page.content()).includes(PIN), 'the PIN is shown');
  assert.equal(await page.getByLabel('PIN verifikasi dua langkah (6 angka)').inputValue(), '');
  await capture('wa-pengaturan-nomor-terdaftar');
  await Promise.all([page.waitForNavigation(), button('Sambungkan webhook').click()]);
  await expectText('Meta menyatakan aplikasi tersambung ke akun WhatsApp.');
  await capture('wa-pengaturan-webhook-tersambung');
  await page.reload();
  const { registered, subscribed } = await stubLog();
  assert.deepEqual(
    registered,
    [WRONG_PIN, PIN].map((pin) => ({
      path: `/v26.0/${PHONE_ID}/register`,
      authorization: `Bearer ${TOKEN}`,
      body: { messaging_product: 'whatsapp', pin },
    })),
  );
  assert.deepEqual(subscribed, [
    { path: '/v26.0/999888777666555/subscribed_apps', authorization: `Bearer ${TOKEN}`, body: '' },
  ]);

  await page.getByLabel('Manual', { exact: true }).check();
  await save();
  assert.ok(await page.getByLabel('Manual', { exact: true }).isChecked());
  await expectText('Tersimpan: ••••WXYZ');
  assert.match(await billText(), /\(termasuk kode unik\)\.$/);

  // 16. The consent of a wali, recorded by hand on their edit form.
  await open(own, 'wa-santri-sebelum-optin');
  await follow(link('Ubah wali'), /^\/wali\/\d+\/ubah$/);
  await page.getByLabel('Wali sudah setuju menerima pesan WhatsApp').check();
  await page.getByLabel('Cara persetujuan').fill('formulir kertas 2026-12-01');
  await capture('wa-wali-optin');
  await follow(button('Simpan'), own);
  await expectText('WA 6281234567890 · Terdaftar');

  // 17. The treasurer makes a bill; its message is sent by hand.
  await logout();
  await login(BENDAHARA);
  await open('/keuangan/jenis/baru', 'wa-jenis-sekali');
  await page.getByLabel('Nama', { exact: true }).fill('Uang Gedung');
  await page.getByLabel('Nominal (Rp)').fill('500.000');
  await page.getByLabel('Pengulangan').selectOption('sekali');
  await follow(button('Simpan'), '/keuangan/jenis');
  await open('/keuangan/tagihan/baru', 'wa-tagihan-baru');
  await page.getByLabel('Jenis tagihan').selectOption({ index: 2 });
  assert.match(await page.locator('[name=fee_type_id] option:checked').innerText(), /Uang Gedung/);
  await page.getByLabel('NIS atau nama santri (untuk satu santri)').fill('00123');
  await follow(button('Buat tagihan'), '/keuangan/tagihan');
  await expectText('1 tagihan dibuat');

  // A reminder of everything still open, from the santri's page.
  await open(own, 'wa-santri-kirim-tagihan');
  await follow(button('Kirim pesan tagihan ke wali'), own);
  await expectText('Pesan tagihan masuk antrean');
  await capture('wa-santri-tagihan-antre');

  const rows = page.locator('main ul.items > li');
  await menu('Keuangan', '/keuangan');
  await follow(link('Kirim pesan'), '/wa/kirim');
  await expectText('2 pesan', 'Tekan Buka WhatsApp');
  const href = await rows.first().getByRole('link', { name: 'Buka WhatsApp' }).getAttribute('href');
  assert.match(href, /^https:\/\/wa\.me\/6281234567890\?text=Assalamu%27alaikum%20/);
  await capture('wa-kirim');
  await Promise.all([page.waitForNavigation(), rows.first().getByRole('button', { name: 'Sudah dikirim' }).click()]);
  await expectText('1 pesan');

  // A payment in part makes the other message out of date: it is blocked.
  await page.waitForTimeout(1100); // the times compared are whole seconds
  await open('/bayar?q=Ahmad', 'wa-bayar-cari');
  await follow(link('Ahmad Fauzi'), /^\/bayar\/santri\/\d+$/);
  await follow(link('Bayar').first(), /^\/bayar\/tagihan\/\d+$/);
  await page.getByLabel('Nominal', { exact: true }).fill('50000');
  await follow(button('Simpan'), /^\/pembayaran\/\d+$/);
  await open('/wa/kirim', 'wa-kirim-diblokir');
  await expectText('2 pesan', 'Tagihan sudah dibayar sebagian', 'Konfirmasi pembayaran');
  assert.equal(await button('Keluarkan dari daftar').count(), 1);

  // 18. API mode, with the template of one message filled in: the waiting
  // confirmation goes out, the blocked reminder fails.
  await logout();
  await login(ADMIN);
  await open('/wa/pengaturan', 'wa-pengaturan-api-lagi');
  await page.getByLabel('API resmi').check();
  await page.locator('[name=meta_konfirmasi]').fill('konfirmasi_pembayaran');
  await save();
  // Messages wait, so it must be chosen what to do with them.
  await expectText('Belum disimpan: ada pesan yang menunggu');
  await capture('wa-pengaturan-pilih');
  await page.getByLabel(/^Kirim \d+ pesan yang menunggu$/).check();
  await save();
  assert.ok(await page.getByLabel('API resmi').isChecked());
  const verifyToken = await page.getByLabel('Verify token').inputValue();
  const handshake = await fetch(
    `${BASE_URL}/wa/webhook?hub.mode=subscribe&hub.verify_token=${verifyToken}&hub.challenge=12345`,
  );
  assert.equal(await handshake.text(), '12345');

  let incoming = 0;
  async function webhook(from, body, secret = APP_SECRET) {
    const message = {
      id: `wamid.e2e-${++incoming}`,
      from,
      timestamp: String(Math.floor(Date.now() / 1000)),
      type: 'text',
      text: { body },
    };
    const payload = JSON.stringify({
      object: 'whatsapp_business_account',
      entry: [{ changes: [{ value: { metadata: { phone_number_id: PHONE_ID }, messages: [message] } }] }],
    });
    const signature = createHmac('sha256', secret).update(payload).digest('hex');
    const response = await fetch(`${BASE_URL}/wa/webhook`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Hub-Signature-256': `sha256=${signature}` },
      body: payload,
    });
    return response.status;
  }
  assert.equal(await webhook('6289876543210', 'DAFTAR 00124', 'bukan-rahasianya'), 401);
  // Ahmad's father registers for Siti too, and so does a number nobody knows.
  assert.equal(await webhook('6281234567890', 'DAFTAR 00124'), 200);
  assert.equal(await webhook('6289876543210', 'DAFTAR 00124'), 200);

  await open('/', 'wa-beranda-pendaftaran');
  await follow(link('2 permintaan pendaftaran WhatsApp menunggu'), '/wa/pendaftaran');
  await expectText('6281234567890 mendaftar untuk NIS 00124', 'Akses mencakup juga: Ahmad Fauzi (00123)');
  await capture('wa-pendaftaran');

  // An approval that is refused: the relation is left out, past the browser's own check.
  const known = rows.filter({ hasText: '6281234567890 mendaftar' }).first();
  await known.locator('select[name=relation]').first().evaluate((select) => select.removeAttribute('required'));
  await Promise.all([
    page.waitForNavigation(),
    known.getByRole('button', { name: 'Hubungkan Bapak Slamet Riyadi' }).click(),
  ]);
  await expectText('Hubungan wajib dipilih', 'Akses mencakup juga: Ahmad Fauzi (00123)');
  await capture('wa-pendaftaran-galat');
  await known.locator('select[name=relation]').first().selectOption('Ayah');
  await Promise.all([
    page.waitForNavigation(),
    known.getByRole('button', { name: 'Hubungkan Bapak Slamet Riyadi' }).click(),
  ]);
  await expectText('Pendaftaran disetujui');

  const unknown = rows.filter({ hasText: '6289876543210 mendaftar' }).first();
  await unknown.getByText('Wali baru', { exact: true }).click();
  await unknown.getByLabel('Nama wali').fill('Ibu Khadijah');
  await unknown.locator('details select[name=relation]').selectOption('Ibu');
  await capture('wa-pendaftaran-wali-baru');
  await Promise.all([
    page.waitForNavigation(),
    unknown.getByRole('button', { name: 'Setujui sebagai wali baru' }).click(),
  ]);
  await expectText('Pendaftaran disetujui', 'Tidak ada permintaan yang menunggu.');

  // 19. A free message of a wali, and the admin's answer.
  assert.equal(await webhook('6281234567890', 'Ustadz, kapan libur semester?'), 200);
  await open('/wa/masuk', 'wa-masuk');
  await expectText('Bapak Slamet Riyadi', 'Ustadz, kapan libur semester?');
  await page.getByLabel('Balasan').fill('Libur mulai tanggal 19 Juni, insya Allah.');
  await Promise.all([page.waitForNavigation(), button('Kirim balasan').click()]);
  await expectText('Kotak masuk kosong.');
  await capture('wa-masuk-terjawab');

  // What has reached Meta by now, through the stand-in.
  const text_ = (to, part) => (message) =>
    message.to === to && message.type === 'text' && message.text.body.includes(part);
  const welcome = await sentToMeta('sambutan', text_('6289876543210', 'Pendaftaran disetujui.'));
  assert.equal(welcome.authorization, `Bearer ${TOKEN}`);
  assert.equal(welcome.path, `/v26.0/${PHONE_ID}/messages`);
  await sentToMeta('jawaban DAFTAR', text_('6289876543210', 'sudah kami terima'));
  await sentToMeta('balasan admin', text_('6281234567890', 'Libur mulai tanggal 19 Juni'));
  const confirmation = await sentToMeta(
    'konfirmasi pembayaran',
    (message) => message.type === 'template' && message.template.name === 'konfirmasi_pembayaran',
  );
  assert.equal(confirmation.message.template.language.code, 'id');
  assert.equal(confirmation.message.template.components[0].parameters.length, 6);
  const { outside, unknown: unexpected } = await stubLog();
  assert.deepEqual(outside, [], 'a request left for another host');
  assert.deepEqual(unexpected, [], 'the stand-in got an unknown request');

  await open('/wa/kirim', 'wa-kirim-api');
  await expectText('Pesan yang gagal terkirim otomatis.', 'Tagihan sudah dibayar sebagian');
  await follow(button('Keluarkan dari daftar'), '/wa/kirim');
  await expectText('Tidak ada pesan yang perlu dikirim.');
  await open('/wa/antrean', 'wa-antrean');
  await expectText('Terkirim', 'Ditandai manual');

  // 20. Backups: one is made, the full one is downloaded.
  await setting('Backup', '/backup');
  await expectText('File backup berisi data santri dan token WhatsApp');
  await capture('backup');
  await follow(button('Buat backup sekarang'), '/backup');
  await expectText('Backup dibuat.', 'Tanpa foto bukti transfer');
  await capture('backup-dibuat');
  const [full] = await Promise.all([page.waitForEvent('download'), link('Unduh backup lengkap').click()]);
  assert.match(full.suggestedFilename(), /^openrustsimponpes-\d{8}-\d{6}-lengkap\.zip$/);
  assert.equal(readFileSync(await full.path()).subarray(0, 2).toString(), 'PK');
  await page.getByLabel('Folder kedua').fill('/tidak/ada/folder-backup-yang-panjang-sekali-namanya');
  await Promise.all([page.waitForNavigation(), button('Simpan folder').click()]);
  await expectText('Folder itu tidak ada.');
  await capture('backup-folder-ditolak');

  // 21. A santri gets another name after the backup.
  const renameTo = async (name) => {
    await page.goto(`${own}/ubah`);
    await page.locator('[name=full_name]').fill(name);
    await follow(button('Simpan'), own);
  };
  await renameTo('Ahmad Sesudah Backup');
  await page.goto('/santri');
  await expectText('Ahmad Sesudah Backup');
  assert.ok(!(await text()).includes('Ahmad Fauzi'), 'the old name is still there');
  await setting('Backup', '/backup');

  // The full backup is put back: a text file is refused, the backup is
  // checked, confirmed, and the server restarts by itself.
  await page.getByLabel('File backup (.zip)').setInputFiles(FIXTURE);
  await Promise.all([page.waitForNavigation(), button('Unggah dan periksa').click()]);
  await expectText('Ini bukan file backup.');
  await page.getByLabel('File backup (.zip)').setInputFiles({
    name: full.suggestedFilename(),
    mimeType: 'application/zip',
    buffer: readFileSync(await full.path()),
  });
  await follow(button('Unggah dan periksa'), '/backup/pulihkan');
  await expectText('akan hilang dari program.', full.suggestedFilename());
  await capture('pulihkan');
  await page.getByLabel('Ketik PULIHKAN untuk melanjutkan').fill('PULIHKAN');
  await follow(button('Pulihkan sekarang'), '/backup/pulihkan/konfirmasi');
  await expectText('Data sedang dipulihkan');
  await capture('pulihkan-tunggu');
  await page.waitForURL((url) => url.pathname === '/login', { timeout: 90_000 });
  await login(ADMIN);
  await expectText('Data dipulihkan dari backup', 'WhatsApp dipindah ke mode Manual');
  await capture('pulihkan-selesai');
  await follow(button('Tutup pemberitahuan'), '/');
  assert.equal(await page.getByText('Data dipulihkan dari backup').count(), 0);
  // The name of the backup is back, and the later one is gone.
  await page.goto('/santri');
  await expectText('Ahmad Fauzi');
  assert.ok(!(await text()).includes('Ahmad Sesudah Backup'), 'a change made after the backup is still there');
  await capture('pulihkan-nama-lama');

  // 22. Access from outside: addresses that cannot be right are refused, and
  // one that leads nowhere is told by the check.
  await setting('Akses dari luar', '/akses-luar');
  await expectText('Nyalakan ulang PC, lalu tekan "Periksa tunnel" sekali lagi.');
  assert.match(
    await link('langkah untuk Windows di panduan').getAttribute('href'),
    /docs\/panduan\/src\/operasional\.md#tunnel-sebagai-layanan-di-windows$/,
  );
  assert.equal(await button('Periksa tunnel').count(), 0, 'a check without an address');
  await capture('akses-luar');
  const address = page.getByLabel('Alamat (kosongkan untuk menghapus)');
  const saveAddress = async (typed) => {
    await address.fill(typed);
    await Promise.all([page.waitForNavigation(), button('Simpan').click()]);
  };
  for (const [typed, why] of [
    ['http://sim.pondok.example', 'Alamat harus diawali https://'],
    ['https://192.168.1.10', 'bukan alamat IP atau localhost'],
    ['https://sim.pondok.example/wa/webhook', 'Tulis alamatnya saja'],
  ]) {
    await saveAddress(typed);
    await expectText(why);
    assert.equal(await address.inputValue(), typed, 'what was typed is lost');
  }
  await capture('akses-luar-ditolak');
  await saveAddress('https://sim.pondok.example');
  await expectText('Alamat disimpan.', 'https://sim.pondok.example/wa/webhook');
  await capture('akses-luar-disimpan');
  await Promise.all([page.waitForNavigation(), button('Periksa tunnel').click()]);
  await expectText('Alamat tidak bisa dihubungi.');
  await capture('akses-luar-tidak-terhubung');
  // The stand-in is the proxy, so the check went there and no further.
  assert.deepEqual((await stubLog()).outside, ['sim.pondok.example:443']);

  // 23. An ustadz may not open the WhatsApp settings, the backups or this page.
  await logout();
  await login(USTADZ);
  assert.equal(await link('Kirim WhatsApp').count(), 0, 'no WhatsApp menu for an ustadz');
  await openRefused('/wa/pengaturan', 403, 'wa-pengaturan-ustadz-ditolak');
  await expectText('Akses ditolak');
  await openRefused('/backup', 403, 'backup-ustadz-ditolak');
  await openRefused('/akses-luar', 403, 'akses-luar-ustadz-ditolak');

  console.log(`Lulus: ${shots} halaman, tangkapan layar di ${SCREENSHOTS}`);
} catch (error) {
  await page.screenshot({ path: `${SCREENSHOTS}gagal.png`, fullPage: true }).catch(() => {});
  throw error;
} finally {
  await browser.close();
}
