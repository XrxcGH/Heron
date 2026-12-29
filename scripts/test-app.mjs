// Drives the built app on Windows, and shows it a message that tries everything it can to reach the internet or the app.
//   npx tauri build --debug --no-bundle && npm run test:app
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright';

const app = process.argv[2] ?? 'target/debug/heron.exe';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const until = async (what, ready) => {
  for (let i = 0; i < 100; i++) {
    const value = await ready();
    if (value) return value;
    await wait(100);
  }
  throw new Error(`Waited too long for ${what}.`);
};
const listen = (server) => new Promise((done) => server.listen(0, '127.0.0.1', () => done(server.address().port)));

/** Everything that connects to this computer's own test server. Nothing should. */
const reached = [];
const outside = createServer((socket) => {
  reached.push('a connection');
  socket.on('data', (data) => reached.push(data.toString().split('\r\n')[0]));
  socket.on('error', () => {});
  socket.end('HTTP/1.1 200 Fine\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 2\r\n\r\nhi');
});
const port = await listen(outside);
const spare = createServer();
const debugPort = await listen(spare);
await new Promise((done) => spare.close(done));

const at = `http://127.0.0.1:${port}`;
const hostile = `Content-Type: text/html

<base href="${at}/base/"><meta http-equiv=refresh content="1;url=${at}/refresh"><link rel=stylesheet href="${at}/css"><link rel=preconnect href="${at}"><link rel=prefetch href="${at}/prefetch">
<style>@import url(${at}/import);@font-face{font-family:x;src:url(${at}/font)}body{font-family:x;background:url(${at}/bg)}.tall{height:100vh}</style>
<div style="height:333px;position:fixed">Hello</div><div class=tall>Tall</div><img src="${at}/img" srcset="${at}/srcset 2x"><img src=x onerror="parent.postMessage({bad:1},'*')"><script>parent.postMessage({bad:2},'*')</script>
<svg><script>parent.postMessage({bad:3},'*')</script><image href="${at}/svg"/></svg><iframe src="${at}/iframe"></iframe><object data="${at}/object"></object><embed src="${at}/embed"><video src="${at}/video" autoplay poster="${at}/poster"></video>
<form action="${at}/form"><input name=a autofocus onfocus="parent.postMessage({bad:4},'*')"><button>Send</button></form>
<a id=other href="https://bad.example.net/login">bank.example.com</a> <a href="mailto:ana@example.com">Ana</a>`;

const data = mkdtempSync(join(tmpdir(), 'heron-test-'));
const heron = spawn(app, { env: { ...process.env, WEBVIEW2_USER_DATA_FOLDER: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${debugPort}` }, stdio: 'inherit' });
let browser;
let step = 'start the app';
// A test that hangs has failed.
const deadline = setTimeout(() => {
  console.error(`Stopped after two minutes, at: ${step}.`);
  heron.kill();
  process.exit(1);
}, 120_000);
try {
  browser = await until('the app', () => chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`).catch(() => null));
  const page = await until('the window', () => browser.contexts()[0]?.pages().find((p) => p.url().startsWith('http://tauri.localhost')));
  page.setDefaultTimeout(10_000);
  const faults = [];
  page.on('pageerror', (error) => faults.push(error.stack ?? String(error)));
  await page.getByRole('option').first().waitFor();

  step = 'read how WebView2 was started';
  const command = execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${debugPort}*' -and $_.CommandLine -notlike '*--type=*' } | ForEach-Object CommandLine`], { encoding: 'utf8' });
  for (const part of ['MAP * ~NOTFOUND', 'msSmartScreenProtection', 'msWebOOUI']) assert.ok(command.includes(part), `WebView2 was started without ${part}: ${command}`);

  step = 'show the message';
  const shown = await page.evaluate(async (raw) => {
    window.heard = [];
    window.addEventListener('message', (event) => window.heard.push(event.data));
    const { invoke } = window.__TAURI_INTERNALS__;
    const shown = await invoke('show_message', { raw, look: { dark: false, accent: '#333333', scale: 1 }, pictures: true });
    const frame = Object.assign(document.createElement('iframe'), { src: shown.address, name: 'hostile', id: 'hostile' });
    frame.setAttribute('sandbox', 'allow-scripts allow-popups');
    frame.style.cssText = 'position:fixed;inset:0;width:100%;height:100%;z-index:99;background:white';
    document.body.append(frame);
    return shown;
  }, hostile);
  const frame = await until('the message', () => page.frames().find((f) => f.url() === shown.address));
  await frame.getByText('Hello').waitFor();
  await wait(2500);
  const heard = await page.evaluate(() => window.heard);
  assert.ok(heard.some((m) => m.height > 1000), 'the message never said how tall it is');
  assert.deepEqual(heard.filter((m) => m.bad), [], 'a script in the message ran');
  assert.equal(new Set(heard.filter((m) => m.height).map((m) => m.height)).size <= 3, true, 'the message keeps growing');

  step = 'attack from inside the frame';
  // As if the cleaner had failed: this runs in the frame itself.
  const attack = await frame.evaluate(async (at) => {
    const out = {};
    const attempt = async (name, run) => {
      try {
        out[name] = String(await Promise.race([run(), new Promise((_, fail) => setTimeout(() => fail(new Error('no answer')), 1500))]));
      } catch (error) {
        out[name] = `refused: ${error.message}`;
      }
    };
    await attempt('invoke', () => window.__TAURI_INTERNALS__.invoke('open_link', { address: 'https://bad.example.net/login' }));
    await attempt('invoke by request', () => fetch('http://ipc.localhost/open_link', { method: 'POST', body: '{}' }).then((r) => r.text()));
    await attempt('fetch', () => fetch(`${at}/fetch`).then((r) => r.text()));
    await attempt('beacon', () => (navigator.sendBeacon(`${at}/beacon`) ? Promise.reject(new Error('only queued')) : 'no'));
    await attempt('socket', () => new Promise((done, fail) => Object.assign(new WebSocket(at.replace('http', 'ws')), { onopen: done, onerror: () => fail(new Error('closed')) })));
    await attempt('the page around it', () => parent.document.title);
    await attempt('storage', () => localStorage.length);
    await attempt('another message', () => fetch('http://mail.localhost/1').then((r) => r.text()));
    await attempt('the files of the app', () => fetch('http://tauri.localhost/index.html').then((r) => r.text()));
    await attempt('the whole window', () => void (top.location = `${at}/top`) ?? Promise.reject(new Error('checked below')));
    await attempt('a picture', () => new Promise((done, fail) => Object.assign(new Image(), { onload: done, onerror: () => fail(new Error('blocked')), src: `${at}/picture` })));
    return out;
  }, at);
  for (const [name, result] of Object.entries(attack)) assert.match(result, /^(refused|no$)/, `${name} worked: ${result}`);
  assert.ok(page.url().startsWith('http://tauri.localhost'), 'the message changed the page of the app');

  step = 'use the links';
  // Links: a question for a misleading one and for a mail address, by click, middle click, and keyboard, and never a window.
  const windows = () => browser.contexts().flatMap((c) => c.pages()).length;
  const before = windows();
  await page.evaluate(() => (document.getElementById('hostile').style.zIndex = '1'));
  for (const [how, use] of [['click', (l) => l.click()], ['middle button', (l) => l.click({ button: 'middle' })], ['keyboard', (l) => l.press('Enter')], ['Ctrl and click', (l) => l.click({ modifiers: ['Control'] })]]) {
    await use(frame.locator('a').first());
    const dialog = page.getByRole('dialog');
    await dialog.waitFor().catch(() => assert.fail(`${how} on a misleading link asked nothing`));
    assert.match(await dialog.innerText(), /bank\.example\.com[\s\S]*bad\.example\.net/, how);
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await dialog.waitFor({ state: 'detached' });
  }
  await frame.getByText('Ana').click();
  await page.getByRole('dialog').getByText('ana@example.com').waitFor();
  await page.getByRole('button', { name: 'Cancel' }).click();
  assert.equal(windows(), before, 'a link opened a window');

  await frame.evaluate((to) => void (location.href = to), `${at}/self`).catch(() => {});
  await wait(1000);

  step = 'show the newsletter';
  // The sample newsletter, as people see it, in the frame of the app itself.
  await page.reload();
  await page.getByRole('tab', { name: /Newsletters/ }).click();
  await page.getByRole('option', { name: /What to plant this month/ }).first().click();
  const newsletter = page.locator('iframe.message-frame');
  await until('the newsletter', async () => (await newsletter.evaluateAll((all) => all[0]?.offsetHeight ?? 0)) > 200).catch(async (error) => {
    await page.screenshot({ path: 'target/newsletter.png' });
    throw new Error(`${error.message}\n${faults.join('\n')}`);
  });
  await page.screenshot({ path: process.env.PICTURE ?? join(data, 'newsletter.png') });

  await wait(500);
  assert.deepEqual(reached, [], 'the message reached the network');
  assert.deepEqual(faults, [], 'the page of the app had an error');
  console.log(`The app kept the message in. Tried from inside: ${Object.keys(attack).join(', ')}.`);
} catch (error) {
  console.error(`Failed at: ${step}.\n${error.stack}`);
  process.exitCode = 1;
} finally {
  // First the app: closing the connection waits for an answer from it.
  heron.kill();
  await Promise.race([browser?.close().catch(() => {}), wait(3000)]);
  clearTimeout(deadline);
  outside.close();
  await wait(1000);
  // WebView2 lets go of its folder a moment after the app ends.
  rmSync(data, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
}
process.exit();
