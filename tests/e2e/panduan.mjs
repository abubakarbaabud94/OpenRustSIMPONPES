// Makes the pictures of the guide, docs/panduan/src/gambar/, from the demo.
//
// Run by hand after a page changed that is in a picture:
//
//   cargo build --release
//   NODE_PATH="$(npm root -g)" node tests/e2e/panduan.mjs
//
// It starts the demo itself, with new example data in a temporary folder. Only
// those invented data get into the pictures, never the address of this PC. The
// dates follow from today. Look at every new picture before committing it, also
// at the text next to it, and remove the ones that no page uses any more
// (docs/panduan/periksa.mjs names them).

import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, rmSync, statSync } from 'node:fs';
import { createServer } from 'node:net';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

// `require` also finds a globally installed Playwright through NODE_PATH.
const { chromium } = createRequire(import.meta.url)('playwright');

const repository = fileURLToPath(new URL('../../', import.meta.url));
const PROGRAM = join(process.env.CARGO_TARGET_DIR ?? join(repository, 'target'), 'release/openrustsimponpes');
const PICTURES = join(repository, 'docs/panduan/src/gambar');
const MAX_BYTES = 150_000;
const MAX_TOTAL_BYTES = 3_200_000;
/** Of the pages for a PC, and of those that are used on a phone. */
const WIDE = 1000;
const PHONE = 360;
const PASSWORD = 'demo12345';

// A file as a pondok might have it, with its own column names and one mistake.
const IMPORT = `No;Nomor Induk;Nama Santri;L/P;Tgl Lahir;Kelas;Asrama;Halaqoh;Nama Ayah;Telepon Ayah
1;13001;Hasan Contoh;L;14/03/2013;VII A;Abu Bakar;Al-Fatih;Bapak Contoh Satu;0800-1111-2222
2;13002;Husna Contoh;P;02/11/2013;VII B;Khadijah;Al-Kautsar;Bapak Contoh Dua;0800-3333-4444
3;13003;Umar Contoh;L;31/02/2013;VII A;Umar bin Khattab;Al-Furqan;Bapak Contoh Tiga;0800-5555-6666
`;

const folder = mkdtempSync(join(tmpdir(), 'panduan-'));
const port = await new Promise((resolve) => {
  const probe = createServer().listen(0, () => {
    const { port } = probe.address();
    probe.close(() => resolve(port));
  });
});
const server = spawn(PROGRAM, ['--demo', '--data-dir', join(folder, 'data'), '--port', port, '--no-browser'], {
  stdio: ['ignore', 'pipe', 'inherit'],
});
const stopped = new Promise((resolve) => server.once('close', resolve));
let browser;
try {
  await new Promise((resolve, reject) => {
    let output = '';
    server.stdout.on('data', (part) => {
      output += part;
      if (output.includes('berjalan')) resolve();
    });
    server.once('error', reject);
    server.once('close', () => reject(new Error(`the demo did not start:\n${output}`)));
  });

  rmSync(PICTURES, { recursive: true, force: true });
  mkdirSync(PICTURES, { recursive: true });
  // Dates and file fields are drawn by the browser, in its own language.
  browser = await chromium.launch({ args: ['--lang=id'], env: { ...process.env, LANGUAGE: 'id' } });

  async function tab(width, deviceScaleFactor = 1) {
    const context = await browser.newContext({
      viewport: { width, height: 800 },
      deviceScaleFactor,
      baseURL: `http://127.0.0.1:${port}`,
      locale: 'id-ID',
    });
    context.setDefaultTimeout(30_000);
    return context.newPage();
  }

  /**
   * Takes the picture of a page: from its top, or from `from`, to its end, or to
   * `to`, with a little space around them if they are not items of a list.
   */
  async function picture(page, name, { from, to } = {}) {
    await page.waitForLoadState('load');
    // The header stays at the top of what is in view.
    await page.evaluate(() => window.scrollTo(0, 0));
    const edge = async (locator, side) => {
      const box = await locator.boundingBox();
      const [scrolled, space] = await locator.evaluate((one) => [window.scrollY, one.matches('li') ? 0 : 16]);
      return scrolled + (side === 'top' ? box.y - space : box.y + box.height + space);
    };
    const { width, height } = await page.evaluate(() => ({
      width: document.documentElement.scrollWidth,
      height: document.documentElement.scrollHeight,
    }));
    const top = from ? Math.max(0, await edge(from, 'top')) : 0;
    const bottom = to ? Math.min(height, await edge(to, 'bottom')) : height;
    await page.screenshot({
      path: join(PICTURES, `${name}.png`),
      fullPage: true,
      clip: { x: 0, y: Math.round(top), width, height: Math.round(bottom - top) },
    });
    console.log(`${name}.png  ${width} x ${Math.round(bottom - top)}`);
  }

  const button = (page, name) => page.getByRole('button', { name, exact: true });
  const link = (page, name) => page.getByRole('link', { name, exact: true });
  const press = (locator) => Promise.all([locator.page().waitForNavigation(), locator.click()]);
  async function login(page, username) {
    await page.goto('/login');
    await page.getByLabel('Username').fill(username);
    await page.getByLabel('Password').fill(PASSWORD);
    await press(button(page, 'Masuk'));
  }

  // --- The admin ------------------------------------------------------------
  const admin = await tab(WIDE);
  await admin.goto('/login');
  await picture(admin, 'demo-masuk');
  await login(admin, 'admin');
  await picture(admin, 'beranda');
  await admin.goto('/pengaturan');
  await picture(admin, 'pengaturan');
  await admin.goto('/mulai');
  await picture(admin, 'mulai', { to: admin.locator('main ol.items > li').nth(3) });

  await admin.goto('/impor');
  await admin.locator('input[type=file]').setInputFiles({
    name: 'santri-baru.csv',
    mimeType: 'text/csv',
    buffer: Buffer.from(IMPORT),
  });
  await press(button(admin, 'Unggah'));
  await admin.locator('[name=nis]').selectOption('1');
  await admin.locator('[name=nama_wali]').selectOption('8');
  await admin.locator('[name=wa_wali]').selectOption('9');
  await picture(admin, 'impor-kolom');
  await press(button(admin, 'Lihat pratinjau'));
  await picture(admin, 'impor-pratinjau');

  await admin.goto('/pengguna/baru');
  await admin.getByLabel('Username').fill('siti.bendahara');
  await admin.getByLabel('Nama lengkap').fill('Siti Contoh');
  await admin.getByLabel('Password (minimal 8 karakter)').fill('contoh-saja');
  await admin.getByLabel('Bendahara', { exact: true }).check();
  await picture(admin, 'pengguna-baru');

  await admin.goto('/santri');
  await admin.locator('.filters > summary').click();
  await admin.locator('form.stack [name=class_id]').first().selectOption({ label: 'VII A' });
  await admin.locator('[name=halaqah_id]').selectOption({ label: 'Al-Fatih' });
  await press(button(admin, 'Cari'));
  const picks = admin.locator('input.pick');
  assert.ok((await picks.count()) >= 2, 'too few santri to choose from');
  for (const pick of await picks.all()) await pick.check();
  await admin.getByLabel('Kelas tujuan').selectOption({ label: 'VIII A' });
  await picture(admin, 'pindah-kelas', { to: button(admin, 'Pindahkan yang dicentang') });

  await admin.goto('/santri?q=12004');
  await press(admin.locator('#results li a').first());
  await press(link(admin, 'Ubah wali').first());
  await admin.getByLabel('Wali sudah setuju menerima pesan WhatsApp').check();
  await admin.getByLabel('Cara persetujuan').fill('formulir kertas');
  await picture(admin, 'wali-setuju');

  await admin.goto('/wa/pengaturan');
  await picture(admin, 'whatsapp-mode', { to: admin.locator('fieldset.choices').first() });
  await admin.goto('/backup');
  await press(button(admin, 'Buat backup sekarang'));
  await picture(admin, 'backup', { to: button(admin, 'Simpan folder') });

  // --- The treasurer --------------------------------------------------------
  // Sharp, as the README shows it first.
  const small = await tab(PHONE, 2);
  await login(small, 'bendahara');
  await picture(small, 'beranda-hp', { to: small.locator('.tiles') });

  const treasurer = await tab(WIDE);
  await login(treasurer, 'bendahara');
  await treasurer.goto('/keuangan');
  await picture(treasurer, 'keuangan');
  await treasurer.goto('/keuangan/jenis/baru');
  await treasurer.getByLabel('Nama', { exact: true }).fill('Uang kitab');
  await treasurer.getByLabel('Nominal (Rp)').fill('150.000');
  await picture(treasurer, 'jenis-tagihan');
  await treasurer.goto('/keuangan/tagihan');
  await picture(treasurer, 'tagihan', { to: treasurer.locator('main ul.items > li').nth(3) });
  await treasurer.goto('/keuangan/laporan/tunggakan');
  await picture(treasurer, 'tunggakan', { to: treasurer.locator('main ul.items > li').first() });
  await treasurer.goto('/bayar?q=12015');
  await press(link(treasurer, 'Salsabila Husna'));
  await press(link(treasurer, 'Bayar').nth(1));
  await picture(treasurer, 'bayar');
  await press(button(treasurer, 'Simpan'));
  await press(link(treasurer, 'Cetak kuitansi'));
  await picture(treasurer, 'kuitansi');

  // --- The ustadz, on a phone -----------------------------------------------
  const ustadz = await tab(PHONE);
  await login(ustadz, 'ustadz');
  await ustadz.goto('/hafalan');
  await picture(ustadz, 'hafalan', { to: ustadz.locator('main ul.items > li').nth(3) });
  await press(ustadz.locator('main ul.items > li').first().getByRole('link', { name: 'Setor' }));
  const first = Number(await ustadz.getByLabel('Ayat awal').inputValue());
  const last = Number((await ustadz.locator('#surah-hint').innerText()).match(/(\d+) ayat/)[1]);
  await ustadz.getByLabel('Ayat akhir').fill(String(Math.min(first + 4, last)));
  await ustadz.getByLabel('Jayyid', { exact: true }).check();
  await picture(ustadz, 'setor');
  await ustadz.goto('/hafalan');
  await press(ustadz.locator('main ul.items > li a').first());
  await picture(ustadz, 'rekap-santri', { to: ustadz.locator('main ul.items > li').nth(2) });

  await ustadz.goto('/absensi');
  await press(ustadz.locator('.prayers td a').first());
  const room = ustadz.locator('.room').first();
  await room.locator('summary').click();
  await room.locator('.person').nth(0).getByLabel('Sakit', { exact: true }).check();
  await room.locator('.person').nth(2).getByLabel('Alpa', { exact: true }).check();
  await picture(ustadz, 'absensi', { to: room.locator('.person').nth(3) });
  await ustadz.goto('/absensi/rekap');
  await picture(ustadz, 'absensi-rekap', {
    from: ustadz.getByRole('heading', { name: 'Putra', exact: true }),
    to: ustadz.locator('main ul.items > li').nth(3),
  });

  // --- The scenario of the demo chapter -------------------------------------
  const phone = await tab(PHONE);
  /** Sends something as the guardian and waits until the answer shows. */
  async function send(name, answer) {
    await press(button(phone, name));
    await phone.locator('.bubble:not(.own)', { hasText: answer }).last().waitFor();
  }
  /** The phone with the end of the conversation and the buttons. */
  const phonePicture = (name) => picture(phone, name, { from: phone.locator('#hp'), to: phone.locator('#hp') });
  await phone.goto('/simulator');
  await picture(phone, 'simulator');
  await press(link(phone, 'Joko Waluyo'));
  await send('DAFTAR 12345', 'sudah kami terima');
  await phonePicture('wali-daftar');

  await admin.goto('/wa/pendaftaran');
  const request = admin.locator('main > ul.items > li', { hasText: '6280031358025 mendaftar' });
  await picture(admin, 'pendaftaran', { from: request, to: request });
  await press(button(request, 'Setujui untuk Joko Waluyo'));
  await phone.locator('.bubble', { hasText: 'Pendaftaran disetujui.' }).waitFor();

  await send('SPP', 'Putri Husna:');
  await phonePicture('wali-spp');
  const bills = await phone.locator('.bubble', { hasText: 'Putri Husna:' }).last().innerText();
  await send('Kirim contoh foto bukti', 'Bukti diterima');
  await phonePicture('wali-foto');

  await treasurer.goto('/keuangan/transfer');
  await press(link(treasurer, 'Putri Husna'));
  await treasurer.getByLabel('Nominal diterima').fill(bills.match(/transfer Rp ([\d.]+)/)[1]);
  await treasurer.getByText('Cocok dengan kode unik:').waitFor();
  await treasurer.waitForFunction(() => !document.querySelector('.htmx-request, .htmx-swapping, .htmx-settling'));
  await picture(treasurer, 'bukti-transfer', {
    from: treasurer.getByRole('heading', { name: 'Terima', exact: true }),
    to: button(treasurer, 'Terima dan catat pembayaran'),
  });
  await press(button(treasurer, 'Terima dan catat pembayaran'));
  await phone.locator('.bubble', { hasText: 'No. kuitansi' }).waitFor();
  await phonePicture('wali-konfirmasi');

  // --- Their sizes ----------------------------------------------------------
  let total = 0;
  const large = [];
  const names = readdirSync(PICTURES);
  for (const name of names) {
    const { size } = statSync(join(PICTURES, name));
    total += size;
    if (size > MAX_BYTES) large.push(`${name}: ${size} byte`);
  }
  console.log(`${names.length} gambar, ${total} byte`);
  assert.deepEqual(large, [], `larger than ${MAX_BYTES} bytes`);
  assert.ok(total <= MAX_TOTAL_BYTES, `together more than ${MAX_TOTAL_BYTES} bytes`);
  assert.ok(names.length >= 15 && names.length <= 30, 'not 15 to 30 pictures');
} finally {
  await browser?.close();
  server.kill();
  await stopped;
  rmSync(folder, { recursive: true, force: true });
}
