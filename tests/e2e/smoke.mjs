// Browser test of a fresh installation on a phone-sized screen: setup wizard,
// users, master data, import, guardians and what an ustadz may see.
//
// Run with tests/e2e/run.sh. To run against a server started by hand (with an
// empty data folder): BASE_URL=http://127.0.0.1:8080 node tests/e2e/smoke.mjs

import assert from 'node:assert/strict';
import { mkdirSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

// `require` also finds a globally installed Playwright through NODE_PATH.
const { chromium } = createRequire(import.meta.url)('playwright');

const BASE_URL = (process.env.BASE_URL ?? 'http://127.0.0.1:8080').replace(/\/$/, '');
const WIDTH = 360;
const SCREENSHOTS = fileURLToPath(new URL('../../target/screenshots/', import.meta.url));
const FIXTURE = fileURLToPath(new URL('../fixtures/santri_titikkoma_bom.csv', import.meta.url));

const ADMIN = { username: 'admin', password: 'rahasia-admin-1' };
const USTADZ = { username: 'ustadz.hasan', password: 'rahasia-ustadz-1' };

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

async function expectText(...parts) {
  const shown = await text();
  for (const part of parts) {
    assert.ok(shown.includes(part), `"${part}" is missing on ${page.url()}:\n${shown}`);
  }
}

async function logout() {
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
  await follow(button('Simpan'), '/');
  await expectText('Abdurrahman Hakim', 'Buka dari HP');
  await capture('beranda-admin');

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

  // 6. The ustadz sees the santri of their halaqah and nobody else.
  await logout();
  await capture('login');
  await login(USTADZ);
  await capture('beranda-ustadz');
  assert.equal(await link('Pengguna').count(), 0, 'no admin menu for an ustadz');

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

  await openRefused(other, 403, 'ustadz-santri-lain-ditolak');
  await expectText('Akses ditolak');
  assert.ok(!(await page.content()).includes('Siti Aminah'), 'the refusal names the santri');
  await openRefused('/pengguna', 403, 'ustadz-pengguna-ditolak');
  await openRefused('/tidak-ada', 404, 'tidak-ditemukan');

  console.log(`Lulus: ${shots} halaman, tangkapan layar di ${SCREENSHOTS}`);
} catch (error) {
  await page.screenshot({ path: `${SCREENSHOTS}gagal.png`, fullPage: true }).catch(() => {});
  throw error;
} finally {
  await browser.close();
}
