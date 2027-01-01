// Updates an installed Heron 0.0.1 to 0.0.2, from a server on this computer that stands in for GitHub. It trusts a new
// certificate and points github.com here, so it runs only on GitHub's throwaway computers, as an administrator. The folder holds
// both installers, and the key whose public half is in them. Its password is in HERON_TEST_KEY_PASSWORD.
//   node scripts/test-update.mjs FOLDER
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { lookup } from 'node:dns/promises';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:https';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright';
import { latest, signatureProblems } from './latest.mjs';

if (!process.env.GITHUB_ACTIONS) {
  console.error('This test changes which certificates and addresses Windows trusts. It runs only on GitHub.');
  process.exit(1);
}

const folder = resolve(process.argv[2]);
const debugPort = process.env.HERON_DEBUG_PORT;
const password = process.env.HERON_TEST_KEY_PASSWORD;
const app = join(process.env.LOCALAPPDATA, 'Heron', 'heron.exe');
const database = join(process.env.LOCALAPPDATA, 'app.heron.desktop', 'mail', 'heron.db');
const hosts = join(process.env.SystemRoot, 'System32', 'drivers', 'etc', 'hosts');
const RELEASES = '/XrxcGH/Heron/releases';
const OLD = '0.0.1';
const NEW = '0.0.2';
const setup = (version) => join(folder, `Heron_${version}_x64-setup.exe`);

const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const until = async (what, ready, seconds = 60) => {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await wait(200)) {
    const value = await ready();
    if (value) return value;
  }
  throw new Error(`Waited too long for ${what}.`);
};
const run = (file, args) => execFileSync(file, args, { encoding: 'utf8', timeout: 120_000, stdio: 'pipe' });
const powershell = (command) => spawnSync('powershell', ['-NoProfile', '-Command', command], { encoding: 'utf8', timeout: 30_000 }).stdout.trim();
const installed = () => powershell(`(Get-Item -LiteralPath '${app}').VersionInfo.ProductVersion`);
/** The installed Heron that runs, as "id title". The title is empty until it has a window. */
const running = () => powershell(`Get-Process heron -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq '${app}' } | ForEach-Object { "$($_.Id) $($_.MainWindowTitle)" }`).split(/\r?\n/).filter(Boolean);

/** The text of latest.json for the new installer, signed with the key in this file. */
function announce(key, keyPassword) {
  const tauri = (...args) => run(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'signer', ...args]);
  tauri('sign', '--private-key-path', key, '--password', keyPassword, '--app-version', NEW, setup(NEW));
  const signature = readFileSync(`${setup(NEW)}.sig`, 'utf8').trim();
  const problems = signatureProblems({ installer: readFileSync(setup(NEW)), signature, key: readFileSync(join(folder, 'key.pub'), 'utf8').trim(), version: NEW });
  return { problems, text: JSON.stringify(latest({ name: `Heron_${NEW}_x64-setup.exe`, signature, version: NEW, date: new Date().toISOString() })) };
}

function certificate() {
  const at = (name) => join(folder, name);
  writeFileSync(
    at('openssl.cnf'),
    `[req]
distinguished_name=dn
x509_extensions=ca
prompt=no
[dn]
CN=Heron test CA
[ca]
basicConstraints=critical,CA:TRUE
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
[leaf]
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=DNS:github.com
authorityKeyIdentifier=keyid
`,
  );
  const config = ['-config', at('openssl.cnf')];
  const key = ['-newkey', 'rsa:2048', '-nodes', '-keyout'];
  run('openssl', ['req', '-x509', ...config, ...key, at('ca.key'), '-out', at('ca.pem'), '-days', '2']);
  run('openssl', ['req', '-new', ...config, ...key, at('leaf.key'), '-out', at('leaf.csr'), '-subj', '/CN=github.com']);
  run('openssl', ['x509', '-req', '-in', at('leaf.csr'), '-CA', at('ca.pem'), '-CAkey', at('ca.key'), '-CAcreateserial', '-days', '2', '-extfile', at('openssl.cnf'), '-extensions', 'leaf', '-out', at('leaf.pem')]);
  return { key: readFileSync(at('leaf.key')), cert: `${readFileSync(at('leaf.pem'))}${readFileSync(at('ca.pem'))}` };
}

/** What Heron asked for, and the name that it gave. */
const asked = [];
const pages = new Map();
let step = 'sign the new installer';
let server;
let heron;
let browser;
let page;
let hostsBefore;
let trusted = false;

/** Connects to the window of the Heron that runs now. */
async function connect() {
  browser = await until('the app', () => chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`).catch(() => null), 90);
  page = await until('the window', () => browser.contexts()[0]?.pages().find((p) => p.url().startsWith('http://tauri.localhost')), 90);
  page.setDefaultTimeout(30_000);
}
const button = (name) => page.getByRole('button', { name, exact: true });
const help = async (item) => {
  await button('Help').click();
  await page.getByRole('menuitem', { name: item }).click();
};
async function about(version) {
  await help('About Heron');
  const dialog = page.getByRole('dialog', { name: 'About Heron' });
  await dialog.getByText(`Version ${version}`, { exact: true }).waitFor();
  await dialog.getByRole('button', { name: 'Close' }).click();
  await dialog.waitFor({ state: 'detached' });
}

// A test that hangs has failed. The hosts file and the certificate go with the computer then.
const deadline = setTimeout(() => {
  console.error(`Stopped after ten minutes, at: ${step}.`);
  heron?.kill();
  process.exit(1);
}, 600_000);

try {
  const right = announce(join(folder, 'key'), password);
  assert.deepEqual(right.problems, [], 'Heron would refuse the signature of the new installer');
  const otherPassword = randomBytes(24).toString('hex');
  run(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'signer', 'generate', '--ci', '--password', otherPassword, '--write-keys', join(folder, 'other')]);
  const wrong = announce(join(folder, 'other'), otherPassword);
  assert.notDeepEqual(wrong.problems, [], 'the signature with another key passed');

  step = 'serve as github.com';
  const newName = `Heron_${NEW}_x64-setup.exe`;
  pages.set(`${RELEASES}/latest/download/latest.json`, wrong.text);
  pages.set(`${RELEASES}/download/v${NEW}/${newName}`, readFileSync(setup(NEW)));
  server = createServer(certificate(), (request, response) => {
    asked.push({ path: request.url, agent: request.headers['user-agent'] });
    const body = pages.get(request.url);
    response.writeHead(body ? 200 : 404, { 'Content-Length': body ? Buffer.byteLength(body) : 0 });
    response.end(body);
  });
  await new Promise((done, fail) => server.once('error', fail).listen(443, '127.0.0.1', done));
  // Heron reads the certificates once, when it first connects, so all of this comes before it starts.
  run('certutil', ['-addstore', '-f', 'Root', join(folder, 'ca.pem')]);
  trusted = true;
  hostsBefore = readFileSync(hosts);
  writeFileSync(hosts, Buffer.concat([hostsBefore, Buffer.from('\r\n127.0.0.1 github.com\r\n')]));
  run('ipconfig', ['/flushdns']);
  assert.equal((await lookup('github.com', { family: 4 })).address, '127.0.0.1', 'github.com does not lead here');

  step = `install ${OLD}`;
  run(setup(OLD), ['/S']);
  assert.equal(installed(), OLD, 'the installed file has another version');

  step = `start ${OLD} and choose Dark`;
  heron = spawn(app, [], { stdio: 'inherit' });
  await connect();
  const offer = page.getByRole('dialog', { name: 'Start Heron with Windows?' });
  await offer.getByText('Heron also keeps itself up to date from its page on GitHub.').waitFor({ timeout: 90_000 });
  await offer.getByRole('button', { name: 'Not now' }).click();
  await button('Settings').click();
  const dark = () => page.getByRole('radiogroup', { name: 'Mode' }).getByRole('radio', { name: 'Dark' });
  await dark().click();
  assert.ok(await dark().isChecked(), 'Dark is not chosen');

  step = 'refuse an installer that another key signed';
  await page.getByText(`Heron ${NEW} did not pass its safety check`).first().waitFor({ timeout: 120_000 });
  assert.ok(asked.some((one) => one.path.endsWith(newName)), 'Heron refused without downloading the installer');
  assert.equal(installed(), OLD, 'the refused installer ran');
  await about(OLD);

  step = 'download the corrected update';
  pages.set(`${RELEASES}/latest/download/latest.json`, right.text);
  await help('Check for updates');
  await page.getByText(`Heron ${NEW} is ready`).first().waitFor({ timeout: 120_000 });

  step = 'restart to update';
  await button('Back to mail').click();
  const oldId = String(heron.pid);
  // The app can end before it answers the click.
  await button('Restart to update').click().catch((error) => {
    if (heron.exitCode === null && !page.isClosed()) throw error;
  });
  await until(`${OLD} to stop`, () => heron.exitCode !== null, 90);
  await browser.close().catch(() => {});

  step = `wait for the installer to start ${NEW}`;
  await until(`${NEW} and its window`, () => running().some((one) => one.endsWith(' Heron') && one.split(' ')[0] !== oldId), 180);
  assert.equal(installed(), NEW, 'the installed file has another version');

  step = `check ${NEW}`;
  await connect();
  await page.getByRole('option').first().waitFor({ timeout: 90_000 });
  await about(NEW);
  // The dialogs about stored mail cover the page, so none may be open.
  assert.deepEqual(await page.locator('dialog[open] h2').allTextContents(), [], 'a dialog is open after the update');
  assert.ok(existsSync(database), 'the database is gone');
  assert.ok(!existsSync(join(database, '..', 'Damaged mail 1')), 'the stored mail was set aside');
  await button('Settings').click();
  assert.ok(await dark().isChecked(), 'Mode is no longer Dark');

  step = 'check what Heron asked for';
  const releases = asked.filter((one) => one.path.startsWith(RELEASES));
  assert.ok(releases.length >= 3, 'too few requests came here');
  assert.deepEqual(releases.filter((one) => one.agent !== 'Heron'), [], 'a request gave another name than Heron');
  console.log(`Heron refused a wrong signature, and updated itself from ${OLD} to ${NEW}.`);
} catch (error) {
  console.error(`Failed at: ${step}.\n${error.stack}\nRequests: ${asked.map((one) => one.path).join(', ') || 'none'}`);
  process.exitCode = 1;
} finally {
  if (hostsBefore) writeFileSync(hosts, hostsBefore);
  if (trusted) spawnSync('certutil', ['-delstore', 'Root', 'Heron test CA']);
  server?.closeAllConnections();
  server?.close();
  // Every Heron of this folder was started here, by this test or by its installer. /T ends WebView2 too.
  for (const one of running()) spawnSync('taskkill', ['/PID', one.split(' ')[0], '/T', '/F']);
  spawnSync('taskkill', ['/IM', `Heron-${NEW}-installer.exe`, '/T', '/F']);
  await Promise.race([browser?.close().catch(() => {}), wait(3000)]);
  clearTimeout(deadline);
}
process.exit();
