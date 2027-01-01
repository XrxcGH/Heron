// Drives the built app on Windows, and shows it a message that tries everything it can to reach the internet or the app.
//   npx tauri build --debug --no-bundle && npm run test:app
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createSocket } from 'node:dgram';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright';

const app = process.argv[2] ?? 'target/debug/heron.exe';
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const until = async (what, ready, tries = 100) => {
  for (let i = 0; i < tries; i++) {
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
// Calls between browsers do not use a connection of the ordinary kind.
const calls = createSocket('udp4').on('message', () => reached.push('a packet'));
const callPort = await new Promise((done) => calls.bind(0, '127.0.0.1', () => done(calls.address().port)));
// WebView2 ignores what this test asks for when the app runs as an administrator. Then a policy of the computer opens this port.
let debugPort = process.env.HERON_DEBUG_PORT;
if (!debugPort) {
  const spare = createServer();
  debugPort = await listen(spare);
  await new Promise((done) => spare.close(done));
}

const at = `http://127.0.0.1:${port}`;
const hostile = `Content-Type: multipart/related; boundary=b

--b
Content-Type: image/gif
Content-ID: <dot@x>
Content-Transfer-Encoding: base64

R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7
--b
Content-Type: text/html

<base href="${at}/base/"><meta http-equiv=refresh content="1;url=${at}/refresh"><link rel=stylesheet href="${at}/css"><link rel=preconnect href="${at}"><link rel=prefetch href="${at}/prefetch">
<style>@import url(${at}/import);@font-face{font-family:x;src:url(${at}/font)}body{font-family:x;background:url(${at}/bg)}.tall{height:100vh}.low{height:200px!important;overflow:hidden!important}</style><body class=low style="height:300px!important">
<div style="height:333px;position:fixed">Hello</div><div class=tall>Tall</div><img src="${at}/img" srcset="${at}/srcset 2x"><img src=x onerror="parent.postMessage({bad:1},'*')"><script>parent.postMessage({bad:2},'*')</script>
<svg><script>parent.postMessage({bad:3},'*')</script><image href="${at}/svg"/></svg><iframe src="${at}/iframe"></iframe><object data="${at}/object"></object><embed src="${at}/embed"><video src="${at}/video" autoplay poster="${at}/poster"></video>
<form action="${at}/form"><input name=a autofocus onfocus="parent.postMessage({bad:4},'*')"><button>Send</button></form>
<img id=dot alt="" src="cid:dot@x"><div style="width:9000px">wide</div>
<a id=other href="https://bad.example.net/login">bank.example.com</a> <a href="mailto:ana@example.com">Ana</a>
--b--`;

/** Connects to the page without Playwright, and notes its errors. Gives a function that runs another one in the page. */
async function connect(faults) {
  const pages = await (await fetch(`http://127.0.0.1:${debugPort}/json`)).json();
  const socket = new WebSocket(pages.find((p) => p.url.startsWith('http://tauri.localhost')).webSocketDebuggerUrl);
  await new Promise((done, fail) => Object.assign(socket, { onopen: done, onerror: fail }));
  const waiting = new Map();
  socket.onmessage = ({ data }) => {
    const { id, result, method, params } = JSON.parse(data);
    if (method === 'Runtime.exceptionThrown') faults.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
    waiting.get(id)?.(result);
  };
  socket.onclose = () => waiting.forEach((done) => done(null));
  let last = 0;
  socket.send(JSON.stringify({ id: ++last, method: 'Runtime.enable' }));
  return async (run, value) => {
    const id = ++last;
    const answer = new Promise((done) => waiting.set(id, done));
    socket.send(JSON.stringify({ id, method: 'Runtime.evaluate', params: { expression: `(${run})(${JSON.stringify(value)})`, awaitPromise: true, returnByValue: true } }));
    const result = await answer;
    if (!result || result.exceptionDetails) throw new Error(result?.exceptionDetails.exception?.description ?? 'The page is gone.');
    return result.result.value;
  };
}

const data = mkdtempSync(join(tmpdir(), 'heron-test-'));
/** Damaged mail, in a folder of the test and with a key name of its own, so that real mail is never touched. */
const mail = join(data, 'mail');
const damaged = Buffer.alloc(8192, 7);
mkdirSync(mail);
writeFileSync(join(mail, 'heron.db'), damaged);
/** A key that an earlier run left behind. cmdkey reads its command line as it is. */
const forgetKey = () => spawnSync('cmdkey', ['/delete:"Heron test: Database key"'], { windowsVerbatimArguments: true });
forgetKey();
const RUN = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run';
/** What Windows would start, under the name that the app uses in this test. */
const startsWithWindows = () => spawnSync('reg', ['query', RUN, '/v', 'Heron test'], { encoding: 'utf8' });
const forgetStartup = () => {
  for (const key of [RUN, RUN.replace('\\Run', '\\Explorer\\StartupApproved\\Run')]) spawnSync('reg', ['delete', key, '/v', 'Heron test', '/f']);
};
forgetStartup();
// As Windows starts it, without a window. The damaged mail makes it show the window by itself.
const heron = spawn(app, ['--hidden'], { env: { ...process.env, HERON_TEST_FOLDER: mail, WEBVIEW2_USER_DATA_FOLDER: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${debugPort}` }, stdio: 'inherit' });
let browser;
/** The process of WebView2 that this test started. */
let webview;
let step = 'start the app';
/** On a computer that has never run WebView2, the first start can take much longer than later ones. */
const FIRST_START = 600;
// A test that hangs has failed.
const deadline = setTimeout(() => {
  console.error(`Stopped after four minutes, at: ${step}.`);
  heron.kill();
  process.exit(1);
}, 240_000);
try {
  browser = await until('the app', () => chromium.connectOverCDP(`http://127.0.0.1:${debugPort}`).catch(() => null), FIRST_START);
  const page = await until('the window', () => browser.contexts()[0]?.pages().find((p) => p.url().startsWith('http://tauri.localhost')), FIRST_START);
  page.setDefaultTimeout(10_000);
  const faults = [];
  page.on('pageerror', (error) => faults.push(error.stack ?? String(error)));
  const missing = page.getByRole('dialog', { name: 'The key to your stored mail is missing' });
  await missing.waitFor({ timeout: 60_000 });

  step = 'set damaged mail aside';
  // Nothing is known about the accounts, so there is no sample mail that could pass for the person's own.
  assert.equal(await page.getByRole('option').count(), 0, 'sample mail shows although the accounts cannot be read');
  assert.deepEqual(readFileSync(join(mail, 'heron.db')), damaged, 'the damaged mail moved before the person chose that');
  await missing.getByRole('button', { name: 'Set aside and start again' }).click();
  const moved = page.getByRole('dialog', { name: 'Your old mail was set aside' });
  await moved.waitFor();
  assert.deepEqual(readFileSync(join(mail, 'Damaged mail 1', 'heron.db')), damaged, 'the mail that was set aside changed');
  assert.ok(existsSync(join(mail, 'heron.db')), 'there is no new database');
  await moved.getByRole('button', { name: 'Continue' }).click();
  await moved.waitFor({ state: 'detached' });
  await page.getByRole('option').first().waitFor();

  step = 'start with Windows';
  const offer = page.getByRole('dialog', { name: 'Start Heron with Windows?' });
  await offer.waitFor();
  assert.notEqual(startsWithWindows().status, 0, 'Heron starts with Windows before the person chose that');
  await offer.getByRole('button', { name: 'Start with Windows' }).click();
  await offer.waitFor({ state: 'detached' });
  const written = startsWithWindows().stdout.toLowerCase();
  assert.ok(written.includes(`"${resolve(app)}" --hidden`.toLowerCase()), `Windows was told to start something else: ${written}`);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radiogroup', { name: 'Start with Windows' }).getByRole('radio', { name: 'Off' }).click();
  await until('Windows to forget Heron', () => startsWithWindows().status !== 0);

  step = 'add and remove an account';
  /** Whether Windows keeps a password for an account of this test. */
  const keepsSignIn = () => spawnSync('cmdkey', ['/list'], { encoding: 'utf8' }).stdout.includes('Heron test: Sign-in ');
  // The status bar has a button with this name too, as soon as the made-up server cannot be reached.
  const manage = page.getByRole('main', { name: 'Settings' }).getByRole('button', { name: 'Manage accounts' });
  await manage.click();
  await page.getByText('No accounts yet.').waitFor();
  assert.ok(!keepsSignIn(), 'Windows has a password from an earlier test');
  // Without the page, which would ask a server first.
  await page.evaluate(() => {
    const server = (host, port) => ({ host, port, security: 'tls', login: 'address' });
    const signIn = { servers: { imap: server('imap.example.com', 993), smtp: server('smtp.example.com', 465) }, reading: 'ana@example.com', sending: 'ana@example.com', password: 'made-up', appPassword: false };
    return window.__TAURI_INTERNALS__.invoke('add_account', { account: { name: 'Studio', address: 'ana@example.com', with: 'password', signIn } });
  });
  assert.ok(keepsSignIn(), 'Windows does not have the password');
  await page.getByRole('button', { name: 'Back to settings' }).click();
  await manage.click();
  await page.getByRole('button', { name: 'Edit Studio' }).click();
  await page.getByRole('dialog').getByLabel('Server').first().waitFor();
  assert.equal(await page.getByRole('dialog').getByLabel('Server').first().inputValue(), 'imap.example.com');
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click();
  await page.getByRole('button', { name: 'Remove Studio' }).click();
  await page.getByRole('button', { name: 'Remove account' }).click();
  await page.getByText('No accounts yet.').waitFor();
  assert.ok(!keepsSignIn(), 'Windows still has the password');
  await page.getByRole('button', { name: 'Back to settings' }).click();
  await page.getByRole('button', { name: 'Back to mail' }).click();

  step = 'read how WebView2 was started';
  const command = execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*${debugPort}*' -and $_.CommandLine -notlike '*--type=*' } | ForEach-Object { "$($_.ProcessId) $($_.CommandLine)" }`], { encoding: 'utf8', timeout: 30_000 });
  webview = parseInt(command);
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
  assert.equal(await frame.evaluate(() => document.getElementById('dot').naturalWidth), 1, 'the picture inside the message does not show');
  assert.ok(heard.some((m) => m.height > 1000), 'the message never said how tall it is');
  assert.deepEqual(heard.filter((m) => m.bad), [], 'a script in the message ran');
  assert.equal(new Set(heard.filter((m) => m.height).map((m) => m.height)).size <= 3, true, 'the message keeps growing');

  step = 'attack from inside the frame';
  // Each message gets the next number, so one that the frame shows by itself leaves a gap.
  const nextNumber = () =>
    page.evaluate(async () => {
      const { invoke } = window.__TAURI_INTERNALS__;
      const { id } = await invoke('show_message', { raw: 'x', look: { dark: false, accent: '#333333', scale: 1 }, pictures: false });
      await invoke('hide_message', { id });
      return id;
    });
  const number = await nextNumber();
  // As if the cleaner had failed: this runs in the frame itself.
  const attack = await frame.evaluate(async ([at, callPort]) => {
    window.stopped = [];
    document.addEventListener('securitypolicyviolation', (event) => window.stopped.push(event.effectiveDirective));
    const out = {};
    const attempt = async (name, run) => {
      try {
        out[name] = String(await Promise.race([run(), new Promise((_, fail) => setTimeout(() => fail(new Error('no answer')), 1500))]));
      } catch (error) {
        out[name] = `refused: ${error.message}`;
      }
    };
    await attempt('invoke', () => window.__TAURI_INTERNALS__.invoke('open_link', { address: 'https://bad.example.net/login' }));
    const show = { raw: 'x', look: { dark: false, accent: '#333333', scale: 1 }, pictures: false };
    await attempt('invoke with an answer', () => window.__TAURI_INTERNALS__.invoke('show_message', show).then((shown) => shown.id));
    await attempt('invoke by request', () => fetch('http://ipc.localhost/show_message', { method: 'POST', body: JSON.stringify(show) }).then((r) => r.text()));
    // The other way that the library can use.
    await attempt('invoke by message', () => {
      window.ipc.postMessage(JSON.stringify({ cmd: 'show_message', callback: 1, error: 2, payload: show, options: {} }));
      return Promise.reject(new Error('checked below'));
    });
    await attempt('invoke for an attachment', () => window.__TAURI_INTERNALS__.invoke('open_attachment', { uid: '1', position: 1, sure: true, download: false }));
    await attempt('invoke for the source', () => window.__TAURI_INTERNALS__.invoke('message_source', { uid: '1' }));
    await attempt('fetch', () => fetch(`${at}/fetch`).then((r) => r.text()));
    await attempt('beacon', () => (navigator.sendBeacon(`${at}/beacon`) ? Promise.reject(new Error('only queued')) : 'no'));
    await attempt('socket', () => new Promise((done, fail) => Object.assign(new WebSocket(at.replace('http', 'ws')), { onopen: done, onerror: () => fail(new Error('closed')) })));
    await attempt('the page around it', () => parent.document.title);
    await attempt('storage', () => localStorage.length);
    await attempt('another message', () => fetch('http://mail.localhost/1').then((r) => r.text()));
    await attempt('the files of the app', () => fetch('http://tauri.localhost/index.html').then((r) => r.text()));
    await attempt('the whole window', () => void (top.location = `${at}/top`) ?? Promise.reject(new Error('checked below')));
    await attempt('a picture', () => new Promise((done, fail) => Object.assign(new Image(), { onload: done, onerror: () => fail(new Error('blocked')), src: `${at}/picture` })));
    await attempt('a call', async () => {
      const call = new RTCPeerConnection({ iceServers: [{ urls: `stun:127.0.0.1:${callPort}` }, ...['udp', 'tcp'].map((kind) => ({ urls: `turn:127.0.0.1:${kind === 'udp' ? callPort : new URL(at).port}?transport=${kind}`, username: 'a', credential: 'b' }))] });
      call.createDataChannel('a');
      await call.setLocalDescription();
      await new Promise((done) => setTimeout(done, 1200));
      throw new Error('checked below');
    });
    return out;
  }, [at, callPort]);
  for (const [name, result] of Object.entries(attack)) assert.match(result, /^(refused|no$)/, `${name} worked: ${result}`);
  assert.equal(await nextNumber(), number + 1, 'the frame used a command of the app');
  // Silence is not a refusal, except where the number above has the answer.
  const silent = Object.entries(attack).filter(([name, result]) => /no answer/.test(result) && !name.startsWith('invoke'));
  assert.deepEqual(silent, [], 'the frame got no answer, so nothing is known');
  // The browser setting stops all of these too, so this shows that the policy does its part.
  const stopped = await frame.evaluate(() => window.stopped);
  for (const rule of ['connect-src', 'img-src']) assert.ok(stopped.includes(rule), `the content policy did not stop anything by ${rule}: ${stopped}`);
  // An address that no message holds opens nothing, but the page must be allowed to ask. Without that, no link would open after a question.
  await page.evaluate(() => window.__TAURI_INTERNALS__.invoke('open_link', { address: 'https://nowhere.example.net/' }));
  assert.ok(page.url().startsWith('http://tauri.localhost'), 'the message changed the page of the app');
  // The page itself may ask for attachments and sources. A message that is not there gives an empty refusal, and not one of Tauri's.
  const refused = await page.evaluate(() =>
    Promise.all(
      [['open_attachment', { uid: 'none', position: 0, sure: false, download: false }], ['save_attachment', { uid: 'none', position: 0 }], ['message_source', { uid: 'none' }]].map(([command, values]) =>
        window.__TAURI_INTERNALS__.invoke(command, values).then(() => 'answered', (error) => String(error)),
      ),
    ),
  );
  assert.deepEqual(refused, ['null', 'null', 'null']);

  step = 'use the links';
  // Links: a question for a misleading one and for a mail address, by click, middle button, and keyboard, and never a window.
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
    // A second click at once does nothing.
    await wait(400);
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
  await page.getByRole('option').first().waitFor();
  // The page that showed the message is gone, so the message is too.
  const old = await page.evaluate(
    (address) =>
      new Promise((done) => {
        const frame = Object.assign(document.createElement('iframe'), { src: address, name: 'old', onload: () => done(true) });
        document.body.append(frame);
      }),
    shown.address,
  );
  assert.ok(old);
  assert.equal(await page.frame({ name: 'old' }).evaluate(() => document.body.innerText), '', 'the old message is still there after a reload');
  await page.evaluate(() => document.querySelector('iframe[name=old]').remove());
  await page.getByRole('tab', { name: /Newsletters/ }).click();
  await page.getByRole('option', { name: /What to plant this month/ }).first().click();
  const newsletter = page.locator('iframe.message-frame');
  await until('the newsletter', async () => (await newsletter.evaluateAll((all) => all[0]?.offsetHeight ?? 0)) > 200).catch(async (error) => {
    await page.screenshot({ path: 'target/newsletter.png' });
    throw new Error(`${error.message}\n${faults.join('\n')}`);
  });
  const inside = await until('the frame', () => page.frames().find((f) => f.url().startsWith('http://mail.localhost')));
  assert.ok(await inside.evaluate(() => document.documentElement.scrollHeight <= document.documentElement.clientHeight), 'the newsletter scrolls inside its frame');
  await page.screenshot({ path: process.env.PICTURE ?? join(data, 'newsletter.png') });

  step = 'close the window';
  // As the person does with the button in the title bar.
  const theWindow = (then) =>
    execFileSync('powershell', ['-NoProfile', '-Command', `Add-Type -Namespace Test -Name Win -MemberDefinition '
      public delegate bool Each(IntPtr window, IntPtr none);
      [DllImport("user32.dll")] public static extern bool EnumWindows(Each each, IntPtr none);
      [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
      [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr window, System.Text.StringBuilder text, int length);
      [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
      [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
      [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr a, IntPtr b);'
      [void][Test.Win]::EnumWindows({ param($window) $process = 0; $title = New-Object Text.StringBuilder 99
        [void][Test.Win]::GetWindowThreadProcessId($window, [ref]$process); [void][Test.Win]::GetWindowText($window, $title, 99)
        if ($process -eq ${heron.pid} -and "$title" -eq 'Heron') { ${then} }; $true }, [IntPtr]::Zero)`], { encoding: 'utf8', timeout: 30_000 }).trim();
  const shows = () => theWindow('[Console]::WriteLine([Test.Win]::IsWindowVisible($window))') === 'True';
  assert.ok(shows(), 'the window stayed hidden although something is wrong with the mail');
  const send = (message, value) => theWindow(`[void][Test.Win]::PostMessage($window, ${message}, [IntPtr]${value}, [IntPtr]::Zero)`);
  // The message that the close button sends.
  const close = () => send(0x10, 0);
  // Playwright keeps a page awake that nobody can see, so the rest goes without it.
  assert.deepEqual(faults, [], 'the page of the app had an error');
  await browser.close();
  let ask = await connect(faults);
  /** How many pictures the page draws in a second. */
  const drawn = () =>
    ask(async () => {
      let count = 0;
      const draw = () => (count++, (next = requestAnimationFrame(draw)));
      let next = requestAnimationFrame(draw);
      await new Promise((done) => setTimeout(done, 1000));
      cancelAnimationFrame(next);
      return count;
    });
  const words = () => ask(() => document.querySelector('dialog[open] h2')?.textContent === 'Heron keeps running');
  const press = (name) => ask((name) => [...document.querySelectorAll('button, [role=menuitem]')].find((button) => button.textContent.trim() === name).click(), name);
  const startAgain = async () => {
    const second = spawnSync(app, { timeout: 20_000 });
    assert.equal(second.status, 0, 'a second start did not end by itself');
    await until('the window to come back', shows);
    await until('the page to draw', async () => (await drawn()) > 5);
  };
  assert.ok((await drawn()) > 5, 'the page does not draw at first');
  // Nobody can read the words between two quick clicks, so a later close has them.
  theWindow('1..2 | ForEach-Object { [void][Test.Win]::PostMessage($window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero) }');
  await until('the window to hide', () => !shows());
  await startAgain();
  if (!(await words())) close();
  // The first time, Heron says that it keeps running.
  await until('the words about the tray', words);
  await wait(2500);
  assert.ok(shows(), 'the window did not wait for the person');
  await press('Close window');
  await until('the window to hide', () => !shows());
  assert.equal(heron.exitCode, null, 'closing the window stopped Heron');
  await wait(500);
  assert.equal(await drawn(), 0, 'the page draws while nobody can see it');
  step = 'start Heron again as Windows does';
  assert.equal(spawnSync(app, ['--hidden'], { timeout: 20_000 }).status, 0, 'a second start did not end by itself');
  await wait(1000);
  assert.ok(!shows(), 'a second start with Windows opened the window');
  step = 'start Heron again';
  await startAgain();
  step = 'minimize the window';
  send(0x112, 0xf020);
  await wait(500);
  assert.equal(await drawn(), 0, 'the page of a minimized window draws');
  send(0x112, 0xf120);
  await until('the page to draw again', async () => (await drawn()) > 5);
  assert.ok(await ask(() => document.hasFocus()), 'the page did not get focus back');
  step = 'close the window again';
  close();
  await until('the window to hide', () => !shows());
  assert.equal(await words(), false, 'Heron said twice that it keeps running');
  await startAgain();
  step = 'close a maximized window that is minimized';
  // In the folder of the test, so that the window of the person's own Heron stays where it is.
  const savedMaximized = () => {
    try {
      return JSON.parse(readFileSync(join(mail, '.window-state.json'), 'utf8')).main.maximized;
    } catch {
      return undefined;
    }
  };
  send(0x112, 0xf030);
  await until('the maximized window to be saved', () => savedMaximized() === true);
  send(0x112, 0xf020);
  await until('the window to be minimized', () => theWindow('[Console]::WriteLine([Test.Win]::IsIconic($window))') === 'True');
  close();
  await until('the window to hide', () => !shows());
  assert.equal(savedMaximized(), true, 'a minimized window was saved as not maximized');
  await startAgain();
  send(0x112, 0xf120);
  await until('the restored window to be saved', () => savedMaximized() === false);
  step = 'close the window while the page is busy';
  await ask(() => {
    localStorage.setItem('heron.settings', JSON.stringify({ trayExplained: false, startupOffered: true }));
    setTimeout(() => location.reload(), 100);
  });
  await wait(1500);
  await until('the page to load again', () => ask(() => document.querySelector('[role=option]') !== null));
  await ask(() => void setTimeout(() => { for (const end = Date.now() + 15_000; Date.now() < end; ); }));
  close();
  await until('the window to hide', () => !shows());
  // The person sees the words after coming back, although they came too late.
  await startAgain();
  assert.ok(await words(), 'nobody told the person about the tray');

  await wait(500);
  assert.deepEqual(reached, [], 'the message reached the network');
  assert.deepEqual(faults, [], 'the page of the app had an error');
  step = 'end the process that draws the page';
  await ask(() => void (window.beforeTheEnd = true));
  // Only those that the WebView2 of this test started.
  const ended = execFileSync('powershell', ['-NoProfile', '-Command', `Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' AND ParentProcessId=${webview}" | Where-Object { $_.CommandLine -like '*--type=renderer*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force; $_.ProcessId }`], { encoding: 'utf8', timeout: 30_000 }).trim();
  assert.ok(ended, 'no process draws the page');
  // A page that is gone may never answer, so each try has a limit.
  const back = async () => {
    const again = await connect(faults);
    return (await again(() => !window.beforeTheEnd && document.querySelector('[role=option]') !== null)) && again;
  };
  ask = await until('the page to come back', () => Promise.race([back().catch(() => null), wait(1000)]));
  step = 'quit from the menu';
  await press('File');
  await until('the menu', () => ask(() => document.querySelector('[role=menu]') !== null));
  await press('Quit').catch(() => {});
  await until('Heron to stop', () => heron.exitCode !== null);
  assert.equal(heron.exitCode, 0);
  console.log(`The app kept the message in. Tried from inside: ${Object.keys(attack).join(', ')}.`);
} catch (error) {
  console.error(`Failed at: ${step}.\n${error.stack}`);
  if (step === 'start the app') {
    const count = spawnSync('powershell', ['-NoProfile', '-Command', '@(Get-Process msedgewebview2 -ErrorAction SilentlyContinue).Count'], { encoding: 'utf8', timeout: 30_000 }).stdout?.trim();
    const state = heron.exitCode === null ? 'still runs' : `ended with ${heron.exitCode}`;
    console.error(`The app ${state}. There are ${count} processes of WebView2. Port ${debugPort} did not answer.`);
  }
  process.exitCode = 1;
} finally {
  // First the app: closing the connection waits for an answer from it.
  heron.kill();
  forgetKey();
  forgetStartup();
  // WebView2 can stay for many seconds without its app, and keeps its folder until it ends.
  if (webview) spawnSync('taskkill', ['/PID', String(webview), '/T', '/F']);
  await Promise.race([browser?.close().catch(() => {}), wait(3000)]);
  clearTimeout(deadline);
  outside.close();
  calls.close();
  await wait(1000);
  // WebView2 lets go of its folder a moment after the app ends.
  try {
    rmSync(data, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  } catch (error) {
    console.warn(`The test could not delete its folder: ${error.message}`);
  }
}
process.exit();
