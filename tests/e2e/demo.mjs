// Browser test of the demo on a phone-sized screen: the scenario of the chapter
// "Mencoba dengan mode demo" of the guide, from a guardian who registers to the
// confirmation of the payment, and then the reset. Two tabs are open, as the
// guide says: the simulator, which nobody reloads, and the office.
//
// Run with tests/e2e/run.sh, which starts the demo with its example data and
// tests/e2e/stub.mjs as its proxy, so that every request for elsewhere is seen.

import assert from 'node:assert/strict';
import { mkdirSync, rmSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

// `require` also finds a globally installed Playwright through NODE_PATH.
const { chromium } = createRequire(import.meta.url)('playwright');

const { BASE_URL, STUB_URL } = process.env;
assert.ok(BASE_URL && STUB_URL, 'BASE_URL or STUB_URL is not set: run tests/e2e/run.sh');
const WIDTH = 360;
const SCREENSHOTS = fileURLToPath(new URL('../../target/screenshots/demo/', import.meta.url));

const BANNER = 'MODE DEMO: data contoh, tidak ada pesan yang benar-benar dikirim.';
const PASSWORD = 'demo12345';
/** The guardian of the scenario, who has not registered yet. */
const GUARDIAN = { name: 'Joko Waluyo', number: '6280031358025', nis: '12345', santri: 'Putri Husna' };

rmSync(SCREENSHOTS, { recursive: true, force: true });
mkdirSync(SCREENSHOTS, { recursive: true });

const browser = await chromium.launch();
const context = await browser.newContext({
  viewport: { width: WIDTH, height: 740 },
  deviceScaleFactor: 1,
  baseURL: BASE_URL,
});
// Slow PCs run this too; nothing here waits longer than it has to.
context.setDefaultTimeout(60_000);

/** Script errors, error responses and requests for elsewhere. */
const problems = [];
// Never let out, and still a problem.
await context.route(
  (url) => url.origin !== new URL(BASE_URL).origin,
  (route) => {
    problems.push(`request for elsewhere: ${route.request().url()}`);
    return route.abort();
  },
);
context.on('response', (response) => {
  const found = `${response.status()} ${new URL(response.url()).pathname}`;
  // The browser asks for an icon by itself; the program has none.
  if (response.status() >= 400 && found !== '404 /favicon.ico') {
    problems.push(`unexpected response: ${found}`);
  }
});

async function newTab() {
  const tab = await context.newPage();
  tab.on('pageerror', (error) => problems.push(`script error: ${error.message}`));
  tab.on('console', (message) => {
    // Failed requests are judged by their status above.
    if (message.type() === 'error' && !message.text().startsWith('Failed to load resource')) {
      problems.push(`console error: ${message.text()}`);
    }
  });
  return tab;
}

const phone = await newTab();
const office = await newTab();
let shots = 0;

/** Checks the page that is open in a tab and takes its screenshot. */
async function capture(tab, name) {
  await tab.waitForLoadState('load');
  const width = await tab.evaluate(() => document.documentElement.scrollWidth);
  const file = `${String(++shots).padStart(2, '0')}-${name}.png`;
  await tab.screenshot({ path: SCREENSHOTS + file, fullPage: true });
  assert.ok(width <= WIDTH, `${name} (${tab.url()}) scrolls sideways: ${width}px wide`);
  assert.ok(await tab.getByText(BANNER).isVisible(), `${name} does not say that it is the demo`);
  assert.deepEqual(problems, [], `problems up to ${name}`);
  console.log(`ok demo/${file}  ${new URL(tab.url()).pathname}  ${width}px`);
}

/** Clicks a button or link and waits for the page it leads to. */
async function follow(locator, path) {
  const tab = locator.page();
  await Promise.all([
    tab.waitForURL((url) => (path instanceof RegExp ? path.test(url.pathname) : url.pathname === path)),
    locator.click(),
  ]);
}

const button = (tab, name) => tab.getByRole('button', { name, exact: true });
const link = (tab, name) => tab.getByRole('link', { name, exact: true });

async function expectText(tab, ...parts) {
  const shown = await tab.locator('main').innerText();
  for (const part of parts) {
    assert.ok(shown.includes(part), `"${part}" is missing on ${tab.url()}:\n${shown}`);
  }
}

async function login(username) {
  await office.getByLabel('Username').fill(username);
  await office.getByLabel('Password').fill(PASSWORD);
  await follow(button(office, 'Masuk'), '/');
}

/** Logs out, which is done from the home page. */
async function leave() {
  await follow(link(office, 'Beranda'), '/');
  await follow(button(office, 'Keluar'), '/login');
}

const answers = () => phone.locator('.bubble:not(.own)');

/** Does something and returns the text of the first answer after it that holds `part`. The page shows it by itself. */
async function answered(part, action) {
  const before = await answers().filter({ hasText: part }).count();
  await action();
  const answer = answers().filter({ hasText: part }).nth(before);
  await answer.waitFor();
  return answer.innerText();
}

/** Presses a button under the conversation, which loads the page again. */
const send = (name) => Promise.all([phone.waitForNavigation(), button(phone, name).click()]);

try {
  // 1. What the demo says of itself; the phone of a guardian needs no login.
  await phone.goto('/');
  assert.equal(new URL(phone.url()).pathname, '/login');
  await expectText(phone, 'Akun contoh', 'admin', 'bendahara', 'ustadz', PASSWORD);
  await capture(phone, 'masuk');
  await follow(link(phone, 'Tentang demo'), '/demo');
  await expectText(phone, 'Jangan isi data santri asli di mode demo.', PASSWORD);
  await capture(phone, 'tentang');
  await follow(link(phone, 'Buka simulator'), '/simulator');
  await capture(phone, 'simulator');
  await Promise.all([phone.waitForNavigation(), link(phone, GUARDIAN.name).click()]);
  await expectText(phone, `HP ${GUARDIAN.name}`, `Kirim DAFTAR ${GUARDIAN.nis} untuk mendaftar`, 'Belum ada pesan.');
  await capture(phone, 'hp-wali');

  // 2. The guardian registers.
  await answered(`Permintaan pendaftaran untuk NIS ${GUARDIAN.nis} sudah kami terima`, () =>
    send(`DAFTAR ${GUARDIAN.nis}`),
  );
  await expectText(phone, 'Buka Pendaftaran WhatsApp sebagai admin untuk menyetujui.');
  await capture(phone, 'hp-daftar');

  // 3. The admin approves; the phone shows it without being touched.
  await office.goto('/login');
  await login('admin');
  await capture(office, 'beranda-admin');
  await follow(link(office, '3 permintaan pendaftaran WhatsApp menunggu'), '/wa/pendaftaran');
  const requests = office.locator('main > ul.items > li');
  const request = requests.filter({ hasText: `${GUARDIAN.number} mendaftar untuk NIS ${GUARDIAN.nis}` });
  await capture(office, 'pendaftaran');
  await answered('Pendaftaran disetujui.', async () => {
    await Promise.all([
      office.waitForNavigation(),
      request.getByRole('button', { name: `Setujui untuk ${GUARDIAN.name}`, exact: true }).click(),
    ]);
    await expectText(office, 'Pendaftaran disetujui');
    assert.equal(await requests.count(), 2, 'the other requests are not touched');
  });
  await capture(phone, 'hp-disetujui');

  // 4. The guardian asks what is to be paid, and sends the example photo.
  const bills = await answered(`${GUARDIAN.santri}:`, () => send('SPP'));
  const bill = bills.match(/- (SPP [^:]+): transfer (Rp [\d.]+) \(kode \d+\)/);
  assert.ok(bill, `no bill for SPP in the answer:\n${bills}`);
  const [, title, amount] = bill;
  assert.ok(bills.includes('Bank Syariah Contoh'), `no account in the answer:\n${bills}`);
  await capture(phone, 'hp-spp');
  await answered(`${GUARDIAN.santri}:`, () => send('HAFALAN'));
  await answered('Bukti diterima, menunggu verifikasi bendahara.', () => send('Kirim contoh foto bukti'));
  await expectText(phone, 'Foto bukti dikirim', 'Buka Verifikasi transfer sebagai bendahara');
  await capture(phone, 'hp-foto');

  // 5. The treasurer checks the photo and accepts the money.
  await leave();
  await login('bendahara');
  await follow(link(office, 'Keuangan'), '/keuangan');
  await follow(link(office, 'Verifikasi transfer'), '/keuangan/transfer');
  await capture(office, 'verifikasi');
  await follow(link(office, GUARDIAN.santri), /^\/keuangan\/transfer\/\d+$/);
  await expectText(office, 'lewat WhatsApp', GUARDIAN.santri);
  const photo = office.getByAltText('Foto bukti transfer');
  assert.ok(await photo.evaluate((image) => image.complete && image.naturalWidth > 0), 'the photo does not show');
  await office.getByLabel('Nominal diterima').fill(amount.replace('Rp ', ''));
  await office.getByText('Cocok dengan kode unik:').waitFor();
  await expectText(office, title, `Alokasi untuk ${GUARDIAN.santri}`);
  await capture(office, 'bukti');
  const confirmation = await answered('No. kuitansi', async () => {
    // The page keeps its address; only its status tells that the money is recorded.
    await button(office, 'Terima dan catat pembayaran').click();
    await office.locator('dd').getByText('Diterima', { exact: true }).waitFor();
  });
  assert.ok(confirmation.includes(`Pembayaran ${title} untuk ${GUARDIAN.santri} sebesar ${amount}`), confirmation);
  await capture(office, 'diterima');
  await capture(phone, 'hp-konfirmasi');

  // 6. What is paid is not asked for any more.
  const rest = await answered(`${GUARDIAN.santri}:`, () => send('SPP'));
  assert.ok(!rest.includes(`${title}:`), `paid, but still in the answer:\n${rest}`);

  // The officer marks who is away at a prayer. A lost connection costs nothing.
  await leave();
  await login('ustadz');
  await follow(link(office, 'Absensi'), '/absensi');
  await capture(office, 'absensi');
  await follow(office.locator('.prayers tr', { hasText: 'Subuh' }).locator('a').nth(1), /\/subuh\/putri$/);
  // Also in a room that is closed, which no role finds.
  const person = (name) => office.locator(`.person[aria-label="${name}"]`);
  const pick = (name, mark) => person(name).getByLabel(mark, { exact: true }).check();
  const tally = office.locator('#hitungan');
  await expectText(office, 'Tidak hadir: 0 dari 60');
  assert.equal(await person(GUARDIAN.santri).isVisible(), false, 'the rooms start closed');
  await office.getByLabel('Cari nama atau NIS').fill(GUARDIAN.nis);
  assert.equal(await office.locator('.person:visible').count(), 1);
  await office.getByLabel('Cari nama atau NIS').press('Enter');
  await pick(GUARDIAN.santri, 'Alpa');
  assert.equal(await tally.innerText(), 'Tidak hadir: 1 dari 60');
  await capture(office, 'absen-cari');
  await office.getByLabel('Cari nama atau NIS').fill('');
  await office.getByRole('button', { name: /^Salin uzur dari Isya/ }).click();
  const away = Number((await tally.innerText()).match(/hadir: (\d+) dari/)[1]);
  assert.ok(away > 1, 'nobody was copied');
  assert.ok(await person(GUARDIAN.santri).getByLabel('Alpa').isChecked(), 'a mark was replaced');
  await capture(office, 'absen-lembar');
  await context.route('**/subuh/putri', (route) =>
    route.request().method() === 'POST' ? route.abort() : route.fallback(),
  );
  await button(office, 'Simpan').click();
  await office.getByText('Belum tersimpan: tidak tersambung ke server.').waitFor();
  assert.ok(await person(GUARDIAN.santri).getByLabel('Alpa').isChecked(), 'the marks are gone');
  await context.unroute('**/subuh/putri');
  // htmx reports the request that was cut off, and nothing else went wrong.
  assert.ok(problems.every((problem) => problem.startsWith('console error: htmx:')), problems.join());
  problems.length = 0;
  await follow(button(office, 'Simpan'), '/absensi');
  await expectText(office, 'Absen Subuh Putri tersimpan.', '1 alpa');
  await follow(link(office, 'Rekap'), '/absensi/rekap');
  await capture(office, 'absen-rekap');
  await follow(office.locator('main ul.items > li a').first(), /^\/absensi\/santri\/\d+$/);
  await capture(office, 'absen-santri');

  // 7. Only the admin may put the example data back. Everybody is logged out.
  await office.goto('/demo');
  assert.equal(await button(office, 'Kembalikan data contoh').count(), 0, 'a reset for a treasurer');
  await leave();
  await login('admin');
  await follow(link(office, 'Tentang demo'), '/demo');
  await capture(office, 'reset');
  await follow(button(office, 'Kembalikan data contoh'), '/login');
  await capture(office, 'masuk-lagi');
  await login('admin');
  await link(office, '2 permintaan pendaftaran WhatsApp menunggu').waitFor();
  // The tab with the phone has noticed it by itself.
  await phone.getByText('Belum ada pesan.').waitFor();
  await phone.getByText(`Kirim DAFTAR ${GUARDIAN.nis} untuk mendaftar`).waitFor();
  await capture(phone, 'hp-sesudah-reset');

  // Neither the pages nor the program asked for anything elsewhere.
  assert.deepEqual(problems, []);
  const { sent, registered, subscribed, outside, unknown } = await (await fetch(`${STUB_URL}/_log`)).json();
  assert.deepEqual({ sent, registered, subscribed, outside, unknown }, {
    sent: [],
    registered: [],
    subscribed: [],
    outside: [],
    unknown: [],
  });

  console.log(`Lulus: mode demo, ${shots} halaman, tangkapan layar di ${SCREENSHOTS}`);
} catch (error) {
  for (const [name, tab] of Object.entries({ hp: phone, kantor: office })) {
    await tab.screenshot({ path: `${SCREENSHOTS}gagal-${name}.png`, fullPage: true }).catch(() => {});
  }
  throw error;
} finally {
  await browser.close();
}
