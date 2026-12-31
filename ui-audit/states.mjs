// Puts the app into each state worth measuring. Everything is found by role and name, never by class.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { SETTINGS_KEY } from './limits.mjs';

const settle = (page) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    const running = document.getAnimations().filter((a) => a.effect?.getTiming().iterations !== Infinity);
    await Promise.race([Promise.allSettled(running.map((a) => a.finished)), new Promise((done) => setTimeout(done, 1000))]);
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  });

const LONG = 'Rindfleischetikettierungsueberwachungsaufgabenuebertragungsgesetz'.repeat(3);
/** Text that breaks layouts: no spaces, right to left, stacked marks, emoji, and huge numbers. */
const HARD = [LONG, 'مرحبا بالعالم، هذه رسالة طويلة جدا لاختبار الاتجاه من اليمين إلى اليسار', '👩‍👩‍👧‍👦🏳️‍🌈👍🏽'.repeat(12), 'Ấẵỗ gjpqy ÅÇĢ', '9,999,999,999'];

const MISLEADING = { address: `https://${'accounts.'.repeat(6)}example.net/sign-in?from=mail`, names: 'bank.example.com', unknown: false };

/** Stands in for the part of the app that cleans messages, which a plain browser does not have. Runs in the page, before the app. */
function standIn(document_) {
  if (window !== top) return;
  const calls = [];
  const heard = new Map();
  let id = 0;
  const server = (host, port) => ({ host, port, security: 'tls', login: 'address' });
  const servers = { imap: server('imap.example.com', 993), smtp: server('smtp.example.com', 465) };
  const account = (id, name, address, more) => ({ id, name, address, kind: 'imap', lastSync: Date.UTC(2026, 0, 5, 12), problem: null, ...more });
  const accounts = [
    account('1', 'Studio', 'ana@example.com', { problem: { from: 'check', side: 'reading', error: 'refused' } }),
    account('2', 'Home', `${'ana.'.repeat(12)}long@${'mail.'.repeat(8)}example.com`, { kind: 'gmail' }),
    account('3', 'Garden club', 'garden@example.org', { lastSync: null }),
  ];
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
    transformCallback(call) {
      calls.push(call);
      return calls.length - 1;
    },
    async invoke(command, values) {
      if (command === 'show_message') return { id: ++id, address: document_, links: ['https://example.net/plan'], waiting: !values.pictures, plain: false };
      if (command === 'choose_updates') return { is: 'unknown' };
      if (command === 'list_accounts') return sessionStorage.getItem('ui-audit-accounts') === 'none' ? [] : accounts;
      if (command === 'account_details') return values.id === '2' ? { signIn: 'google' } : { signIn: 'password', servers, reading: 'ana@example.com', sending: 'ana@example.com' };
      if (command === 'find_servers') return [{ ...servers, signIn: 'password', source: 'dns', confirm: true }];
      if (command === 'check_sign_in') return { side: 'reading', error: 'refused' };
      if (command === 'has_google_client') return false;
      if (command === 'open_mail') return JSON.parse(sessionStorage.getItem('ui-audit-stored') ?? '{"is":"ready"}');
      // On, so that the offer to turn it on does not cover the other states.
      if (command === 'starts_with_windows') return sessionStorage.getItem('ui-audit-startup') !== 'off';
      if (command === 'plugin:event|listen') heard.set(values.event, calls[values.handler]);
      return 0;
    },
  };
  window.__tell = async (event, payload) => {
    // The page starts to listen a moment after it shows.
    for (const end = Date.now() + 10_000; !heard.has(event); await new Promise((done) => setTimeout(done, 20))) if (Date.now() > end) throw new Error(`The page never listened for "${event}".`);
    heard.get(event)({ event, id: 0, payload });
  };
}

/** Every answer about stored mail that shows a dialog. */
const STORED = [
  { is: 'unreadable' },
  { is: 'keyMissing' },
  { is: 'keyDamaged' },
  { is: 'aside', folders: [`C:\\Users\\Public\\${'com.example.heron.'.repeat(6)}\\mail\\Damaged mail 1`] },
  { is: 'inUse' },
  { is: 'newer' },
  { is: 'failed', reason: 'Access is denied.' },
];

/** A message in a frame says how tall it is, and which link is under the pointer. */
const FRAME = `data:text/html,${encodeURIComponent('<!doctype html><html lang="en"><title>Message</title><body style="margin:0;font:14px/20px Arial"><p>Hello</p><script>parent.postMessage({ height: 300 }, "*"); parent.postMessage({ link: "https://example.net/plan" }, "*")</script>')}`;

const source = (path) => readFileSync(join(import.meta.dirname, '..', 'app', path), 'utf8');
/** Plain text with a link and an open quote, with the styles that Heron gives every message. `root` has the look of the app. */
const messageText = (root) =>
  `data:text/html;charset=utf-8,${encodeURIComponent(`<!doctype html><html lang="en" ${root}><title>Message</title><style>${source('src/theme/tokens.css')}${source('src-tauri/src/frame.css')}</style><body><heron-box style="display:block"><div class="heron-text">Hello Ana,\n\nthe plan is at <a href="https://example.net/plan">example.net/plan</a>.\n\n<details class="heron-quoted" open><summary>Quoted text</summary><blockquote type="cite">When is it ready?\n<blockquote type="cite">Soon.</blockquote></blockquote></details></div></heron-box></body></html>`)}`;

/** Runs `visit(name)` in each state. */
export async function eachState(page, reload, visit) {
  const open = async () => {
    await reload();
    await page.getByRole('listbox').or(page.getByRole('grid')).first().waitFor();
    await settle(page);
  };
  const state = async (name) => {
    await settle(page);
    await visit(name);
  };

  await open();
  await state('start');
  const row = page.getByRole('option').or(page.getByRole('listbox').locator('[role=row]')).nth(1);
  await row.hover();
  await state('row under the pointer');
  await row.click();
  await state('message open');

  await open();
  const menus = page.locator('[aria-haspopup]:visible');
  for (let i = 0, count = await menus.count(); i < count; i++) {
    const button = menus.nth(i);
    const name = (await button.getAttribute('aria-label')) ?? (await button.innerText());
    await button.click();
    await state(`menu: ${name}`);
    await page.keyboard.press('Escape');
    await settle(page);
  }

  // Dialogs that a menu opens.
  for (const [menu, item] of [['Help', 'Keyboard shortcuts'], ['Help', /^About/]]) {
    await open();
    const button = page.getByRole('button', { name: menu, exact: true });
    if (!(await button.count())) continue;
    await button.click();
    await page.getByRole('menuitem', { name: item }).click();
    await state(`dialog: ${String(item).replace(/\W/g, ' ').trim()}`);
  }

  await open();
  const search = page.getByRole('combobox').or(page.getByRole('searchbox')).first();
  if (await search.count()) {
    for (const [name, words] of [['search: found', 'dark'], ['search: nothing found', 'zzqx']]) {
      await search.fill(words);
      await state(name);
    }
  }

  await open();
  const tabs = page.getByRole('tab');
  for (let i = 0, count = await tabs.count(); i < count; i++) {
    await tabs.nth(i).click();
    await state(`tab: ${(await tabs.nth(i).innerText()).split('\n')[0]}`);
  }

  await open();
  await page.evaluate((hard) => {
    const rows = [...document.querySelectorAll('[role=option], [role=listbox] [role=row], nav li')];
    rows.forEach((el, i) => {
      const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      let k = 0;
      for (let n = walk.nextNode(); n; n = walk.nextNode()) if (/\p{L}{2}/u.test(n.data) && !/\d|^(Yesterday|Today|(Mon|Tues|Wednes|Thurs|Fri|Satur|Sun)day|Unread|Starred|Has attachment| messages| unread)/.test(n.data)) n.data = hard[(i + k++) % hard.length];
    });
  }, HARD);
  await state('hard text');

  // Words about half as long again, as in many other languages.
  await open();
  await page.evaluate(() => {
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) if (/\p{L}{3}/u.test(n.data) && !n.parentElement.closest('script, style, svg')) n.data = n.data.replace(/\p{L}{3,}(?=\P{L}*$)/u, (word) => `${word} ${'mnoe '.repeat(Math.ceil((n.data.length * 0.4) / 5)).trim()}`);
  });
  await state('longer words');

  // What people who need more room between letters and lines set for themselves (WCAG 1.4.12).
  await open();
  const spacing = await page.addStyleTag({ content: '* { line-height: 1.5 !important; letter-spacing: 0.12em !important; word-spacing: 0.16em !important }' });
  await state('wide text spacing');
  await spacing.evaluate((el) => el.remove());

  await open();
  await openSettings(page);
  await state('settings');
  const find = page.getByRole('textbox', { name: /find|search/i }).or(page.getByRole('searchbox', { name: /setting/i })).last();
  if (await find.count()) {
    await find.fill('zzqx');
    await state('settings: nothing found');
  }
  await frameStates(page, open, state);
}

/** The states that need a message in a frame. Always last, because the stand-in stays. */
async function frameStates(page, open, state) {
  await page.addInitScript(standIn, FRAME);
  await page.evaluate((key) => localStorage.setItem(key, JSON.stringify({ ...JSON.parse(localStorage.getItem(key)), pictures: 'ask' })), SETTINGS_KEY);
  await open();
  await page.getByRole('tab', { name: /Newsletters/ }).click();
  await page.getByRole('option', { name: /What to plant this month/ }).first().click();
  await page.getByRole('button', { name: 'Show pictures' }).first().waitFor();
  await page.locator('.link-address').first().waitFor();
  await state('message in a frame');
  for (const [name, question] of [
    ['misleading link', MISLEADING],
    ['mail address', { address: 'mailto:ana@example.com', names: null, unknown: false }],
    ['mail link without an address', { address: 'mailto:?subject=Hello', names: null, unknown: false }],
    ['link that cannot open', { address: 'https://odd.example.net/', names: null, unknown: true }],
  ]) {
    await page.evaluate((q) => window.__tell('link', q), question);
    await page.getByRole('dialog').waitFor();
    await state(`dialog: ${name}`);
    if (name === 'mail address') {
      for (const [after, works, said] of [['copied', true, 'Copied.'], ['not copied', false, 'did not allow copying']]) {
        await page.evaluate((ok) => {
          navigator.clipboard.writeText = () => (ok ? Promise.resolve() : Promise.reject(new Error('no')));
        }, works);
        await page.getByRole('button', { name: 'Copy address' }).click();
        await page.getByRole('status').filter({ hasText: said }).waitFor();
        await state(`dialog: mail address, ${after}`);
      }
    }
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
  }
  await open();
  await page.evaluate(() => window.__tell('closing', null));
  await page.getByRole('dialog', { name: 'Heron keeps running' }).waitFor();
  await state('dialog: the first close');
  for (const stored of STORED) {
    await page.evaluate((answer) => sessionStorage.setItem('ui-audit-stored', answer), JSON.stringify(stored));
    await open();
    await page.getByRole('dialog').waitFor();
    await state(`dialog: stored mail ${stored.is}`);
  }
  await page.evaluate(() => sessionStorage.removeItem('ui-audit-stored'));
  await page.evaluate(() => sessionStorage.setItem('ui-audit-startup', 'off'));
  await open();
  await page.getByRole('dialog', { name: 'Start Heron with Windows?' }).waitFor();
  await state('dialog: start with Windows');
  await page.evaluate(() => sessionStorage.removeItem('ui-audit-startup'));
  await open();
  await openSettings(page);
  await page.getByRole('radiogroup', { name: 'Start with Windows' }).scrollIntoViewIfNeeded();
  await state('settings: start with Windows');
  await accountStates(page, open, state);
  await open();
  const view = page.getByRole('button', { name: 'Gmail-style view', exact: true });
  if ((await view.getAttribute('aria-disabled')) === 'true') {
    // The reason shows only to someone who uses the keyboard.
    await page.keyboard.press('Tab');
    await view.focus();
    await page.locator('.button-why').waitFor();
    await state('why the view cannot change');
  }
  // An update, in the status bar and in Settings.
  await open();
  const update = (is) => page.evaluate((progress) => window.__tell('update', progress), { is, version: '10.20.30-beta.40' });
  await update('offered');
  await page.getByRole('button', { name: 'Download', exact: true }).waitFor();
  await state('update offered');
  await page.getByRole('button', { name: 'Download', exact: true }).click();
  await update('downloading');
  await state('update downloading');
  await update('broken');
  await state('update broken');
  await update('refused');
  await state('update refused');
  await update('unstarted');
  await state('update that did not start');
  await openSettings(page);
  await page.getByRole('radiogroup', { name: 'Heron updates' }).scrollIntoViewIfNeeded();
  await update('ready');
  await state('settings: update ready');
  // Alone, because the checks cannot look into a frame.
  const root = await page.evaluate(() => ['data-theme', 'style'].map((name) => `${name}="${(document.documentElement.getAttribute(name) ?? '').replaceAll('"', "'")}"`).join(' '));
  await page.goto(messageText(root));
  await state('text of a message');
}

/** The page of the accounts, and each step of its dialogs. */
async function accountStates(page, open, state) {
  const press = (name) => page.getByRole('button', { name, exact: true }).click();
  const openAccounts = async () => {
    await open();
    await openSettings(page);
    await press('Manage accounts');
    await page.getByRole('heading', { name: 'Accounts', exact: true }).waitFor();
  };
  await page.evaluate(() => sessionStorage.setItem('ui-audit-accounts', 'none'));
  await openAccounts();
  await page.getByText('No accounts yet.').waitFor();
  await state('accounts: none');
  await page.evaluate(() => sessionStorage.removeItem('ui-audit-accounts'));
  await openAccounts();
  await page.getByRole('heading', { name: 'Garden club' }).waitFor();
  await state('accounts');
  await press('Add account');
  await state('dialog: add an account');
  await press('Find servers');
  await state('dialog: add an account, nothing typed');
  await page.getByLabel('Account name').fill('Work');
  await page.getByLabel('Email address').fill('sam@example.com');
  await press('Find servers');
  await page.getByRole('dialog', { name: 'Check these servers' }).waitFor();
  await state('dialog: check these servers');
  await press('Change servers');
  await page.getByLabel('Password', { exact: true }).fill('made-up');
  await press('Sign in and add');
  await page.getByRole('alert').first().waitFor();
  await state('dialog: the server refuses');
  await openAccounts();
  await press('Edit Home');
  await page.getByLabel('Google client file').waitFor();
  await state('dialog: Google client file');
  await openAccounts();
  await press('Remove Studio');
  await state('dialog: remove an account');
}

export async function openSettings(page) {
  await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
  await settle(page);
}

export { settle };
