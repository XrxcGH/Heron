// Puts the app into each state worth measuring. Everything is found by role and name, never by class.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { SETTINGS_KEY } from './limits.mjs';

const settle = (page) =>
  page.evaluate(async () => {
    await document.fonts.ready;
    // A message has no height until its frame says it, and then everything below it moves.
    const end = performance.now() + 5000;
    while (performance.now() < end && [...document.querySelectorAll('iframe')].some((frame) => !frame.clientHeight)) await new Promise(requestAnimationFrame);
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
  // A state that breaks the page on purpose says so, or the words about it in the console would count as a fault.
  if (location.protocol !== 'data:' && sessionStorage.getItem('ui-audit-crash')) console.error = () => {};
  const calls = [];
  const heard = new Map();
  let id = 0;
  const server = (host, port) => ({ host, port, security: 'tls', login: 'address' });
  const servers = { imap: server('imap.example.com', 993), smtp: server('smtp.example.com', 465) };
  const account = (id, name, address, more) => ({ id, name, address, kind: 'imap', lastSync: Date.UTC(2026, 0, 5, 12), problem: null, removing: false, ...more });
  const accounts = [
    account('1', 'Studio', 'ana@example.com', { problem: { from: 'check', side: 'reading', error: 'refused' } }),
    account('2', 'Home', `${'ana.'.repeat(12)}long@${'mail.'.repeat(8)}example.com`, { kind: 'gmail' }),
    account('3', 'Garden club', 'garden@example.org', { lastSync: null }),
    account('4', 'Old shop', 'shop@example.net', { removing: true }),
  ];
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
    transformCallback(call) {
      calls.push(call);
      return calls.length - 1;
    },
    async invoke(command, values) {
      if (command === 'show_message') return { id: ++id, address: document_, links: ['https://example.net/plan'], waiting: !values.pictures, plain: false, inside: [] };
      if (command === 'choose_updates') return { is: 'unknown' };
      // What a state wants instead: an answer, or 'waits' or 'fails'.
      const wanted = JSON.parse(sessionStorage.getItem('ui-audit-accounts') ?? '{}');
      if (command === 'remove_account' && wanted[command] === 'waits') calls[values.progress.id]({ index: 0, message: [10_000, 50_000] });
      if (wanted[command] === 'waits') return new Promise(() => {});
      if (wanted[command] === 'fails') throw new Error('made up');
      if (command in wanted) return wanted[command];
      if (command === 'list_accounts') return accounts;
      // Real mail, only for the states that ask for it. Without it there is no account, so the sample mail shows.
      const mail = JSON.parse(sessionStorage.getItem('ui-audit-mail') ?? 'null');
      if (command === 'mail_accounts') {
        if (mail?.accounts === 'fails') throw new Error('made up');
        if (!mail) return [];
        const others = [{ id: 'long', name: '2026'.repeat(40) }, ...Array.from({ length: 200 }, (_, n) => ({ id: `f${n}`, name: `Folder ${n}` }))];
        const state = mail.state ?? { is: 'ready' };
        const lastSync = mail.first ? null : Date.UTC(2026, 0, 5, 12);
        return [
          { id: '1', name: 'Studio', address: 'ana@example.com', others, state, lastSync },
          { id: '2', name: 'Home and the garden club of the north side', address: 'ana@example.net', others: [], state, lastSync },
        ];
      }
      if (command === 'mail_unread') {
        if (mail.unread === 'fails') throw new Error('made up');
        return { 'all/inbox': 1200, '1/inbox': 1200, '1/other/f1': 3 };
      }
      const row = (n) => ({ id: `r${n}`, accountId: n % 2 ? '2' : '1', subject: `Plans for week ${n}`, people: [{ name: 'Lee Park', address: 'lee@example.net' }], preview: 'Here is the plan.', date: Date.UTC(2026, 0, 5, 12) - n * 60_000, count: 2, unread: n < 3, starred: n % 5 === 0, attachment: n % 4 === 0 });
      if (command === 'list_mail') {
        if (mail.list === 'fails') throw new Error('made up');
        if (mail.list === 'waits') return new Promise(() => {});
        if (mail.list === 'empty') return { total: 0, rows: [], at: values.keep.map(() => null) };
        return { total: 5000, rows: Array.from({ length: values.count }, (_, n) => row(values.from + n)), at: values.keep.map((id) => Number(id.slice(1))) };
      }
      if (command === 'read_conversation') {
        if (mail.conversation === 'fails') throw new Error('made up');
        if (mail.conversation === 'gone') return null;
        const { accountId, subject, people } = row(Number(values.id.slice(1)));
        const message = (id, more) => ({ id, from: people[0], to: [{ name: 'Ana', address: 'ana@example.com' }], date: Date.UTC(2026, 0, 5, 12), read: false, preview: 'Here is the plan.', damaged: false, cutOff: false, attachments: [], ...more });
        return { id: values.id, accountId, subject, spam: false, messages: [message('1', { damaged: true }), message('2', { cutOff: true, attachments: [{ name: `${'plan'.repeat(30)}.pdf`, size: 123_456, position: 1, kept: true }, { name: 'photos.zip', size: 2_000_000, position: 2, kept: false }] })] };
      }
      if (command === 'message_source') return { text: `Subject: Plans\r\nX-Long: ${'plan'.repeat(200)}\r\n\r\n${'Here is the plan.\r\n'.repeat(100)}`, cut: true, missing: true };
      if (command === 'open_attachment') return { is: 'ask', name: `${'plan'.repeat(30)}.html`, kind: 'a web page or drawing that can run scripts' };
      if (command === 'account_details') return values.id === '2' ? { signIn: 'google' } : { signIn: 'password', servers, reading: 'ana@example.com', sending: 'ana@example.com', appPassword: false };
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

const ASIDE = `C:\\Users\\Public\\${'com.example.heron.'.repeat(6)}\\mail\\Damaged mail 1`;
/** Every answer about stored mail that shows a dialog. */
const STORED = [
  { is: 'unreadable' },
  { is: 'keyMissing' },
  { is: 'keyDamaged' },
  { is: 'keyRefused' },
  { is: 'diskUnreadable' },
  { is: 'aside', folders: [ASIDE], copies: [], older: false },
  { is: 'aside', folders: [ASIDE], copies: [`${ASIDE}\\heron.db.before-upgrade`], older: false, also: ' with a good copy' },
  { is: 'aside', folders: [ASIDE], copies: [], older: true, also: ' from an older copy' },
  { is: 'inUse' },
  { is: 'newer' },
  { is: 'failed', reason: 'Access is denied.' },
];

/** A message in a frame says how tall it is, and which link is under the pointer. */
const FRAME = `data:text/html,${encodeURIComponent('<!doctype html><html lang="en"><title>Message</title><body style="margin:0;font:14px/20px Arial"><p>Hello</p><script>parent.postMessage({ height: 300 }, "*"); parent.postMessage({ link: "https://example.net/plan" }, "*"); addEventListener("message", (event) => event.data.find && parent.postMessage({ found: 3 }, "*"))</script>')}`;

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
    await state(`dialog: stored mail ${stored.is}${stored.also ?? ''}`);
  }
  // An answer without its folders cannot be drawn, so the error screen shows.
  await page.evaluate(() => {
    sessionStorage.setItem('ui-audit-stored', '{"is":"aside"}');
    sessionStorage.setItem('ui-audit-crash', 'on');
  });
  await page.reload();
  await page.getByRole('alertdialog').waitFor();
  await state('dialog: Heron ran into a problem');
  await page.evaluate(() => sessionStorage.removeItem('ui-audit-crash'));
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
  await mailStates(page, open, state);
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

/** The mail of real accounts. `wanted` says what differs from the usual answers. */
async function mailStates(page, open, state) {
  const openMail = async (wanted) => {
    await page.evaluate(([text, key]) => {
      sessionStorage.setItem('ui-audit-mail', text);
      // So that the note about unread mail shows again.
      localStorage.setItem(key, JSON.stringify({ ...JSON.parse(localStorage.getItem(key)), readNoticeSeen: false }));
    }, [JSON.stringify(wanted), SETTINGS_KEY]);
    await open();
  };
  const message = () => page.getByRole('option', { name: /Plans for week 1\b/ }).click();
  await openMail({});
  await page.getByText('Mail was last checked').waitFor();
  await state('mail: up to date, with other folders');
  await openSettings(page);
  await state('mail: settings');
  await openMail({});
  await message();
  await page.getByRole('button', { name: 'Close this note' }).waitFor();
  await state('mail: damaged message, and the note about unread mail');
  await page.getByRole('button', { name: 'Find in this conversation' }).click();
  await page.getByRole('textbox', { name: 'Find in this conversation' }).fill('plan');
  await page.getByText('1 of 3').waitFor();
  await state('mail: find in the conversation');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: /^More for the message/ }).first().click();
  await page.getByRole('menuitem', { name: 'View source and headers' }).click();
  await page.getByRole('region', { name: 'Source of the message' }).waitFor();
  await state('dialog: source and headers');
  await page.keyboard.press('Escape');
  await page.getByRole('dialog').waitFor({ state: 'detached' });
  await page.getByRole('button', { name: /^Open plan/ }).click();
  await page.getByRole('dialog', { name: 'Open this file?' }).waitFor();
  await state('dialog: a risky file');
  await openMail({ state: { is: 'syncing', done: 12_000, total: 50_000 } });
  await page.getByText('Getting mail').waitFor();
  await state('mail: getting mail');
  await openMail({ state: { is: 'problem', problem: { from: 'check', side: 'reading', error: 'refused' } } });
  await page.getByRole('button', { name: 'Manage accounts' }).waitFor();
  await state('mail: an account with a problem');
  await openMail({ first: true, state: { is: 'syncing', done: 12_000, total: 50_000 } });
  await page.getByText('Getting your mail for the first time').waitFor();
  await state('mail: getting mail for the first time');
  await openMail({ unread: 'fails' });
  await page.getByText('Heron could not count your unread mail.').waitFor();
  await state('mail: unread mail not counted');
  await openMail({ list: 'waits' });
  await page.getByText('Loading this folder').waitFor();
  await state('mail: loading');
  await openMail({ list: 'fails' });
  await page.getByText('Heron could not read this folder.').waitFor();
  await state('mail: folder not read');
  for (const [conversation, words] of [['gone', 'no longer here'], ['fails', 'could not read this conversation']]) {
    await openMail({ conversation });
    await message();
    await page.getByText(words).waitFor();
    await state(`mail: conversation ${conversation}`);
  }
  // Without a list of messages, so `open` would wait for one.
  for (const [name, wanted, words] of [
    ['accounts not read', { accounts: 'fails' }, 'Heron could not read your accounts'],
    ['nothing here', { list: 'empty' }, 'Nothing here.'],
    ['no mail yet', { list: 'empty', first: true }, 'Heron is getting your mail.'],
    ['no mail yet, and an account with a problem', { list: 'empty', first: true, state: { is: 'problem', problem: { from: 'check', side: 'reading', error: 'refused' } } }, 'Choose Manage accounts to see why.'],
  ]) {
    await page.evaluate((text) => sessionStorage.setItem('ui-audit-mail', text), JSON.stringify(wanted));
    await page.reload();
    await page.getByText(words).first().waitFor();
    await state(`mail: ${name}`);
  }
  await page.evaluate(() => sessionStorage.removeItem('ui-audit-mail'));
}

/** The page of the accounts, and each step of its dialogs. */
async function accountStates(page, open, state) {
  const press = (name) => page.getByRole('button', { name, exact: true }).click();
  const dialog = (name) => page.getByRole('dialog', { name }).waitFor();
  const server = (host, port) => ({ host, port, security: 'tls', login: 'address' });
  const found = (more) => [{ imap: server('imap.example.com', 993), smtp: server('smtp.example.com', 465), signIn: 'password', source: 'known', confirm: false, ...more }];
  /** `wanted` has the answers of the app that differ from the usual ones. */
  const openAccounts = async (wanted = {}) => {
    await page.evaluate((text) => sessionStorage.setItem('ui-audit-accounts', text), JSON.stringify(wanted));
    await open();
    await openSettings(page);
    await press('Manage accounts');
    await page.getByRole('heading', { name: 'Accounts', exact: true }).waitFor();
  };
  const find = async (wanted) => {
    await openAccounts(wanted);
    await press('Add account');
    await page.getByLabel('Account name').fill('Work');
    await page.getByLabel('Email address').fill('sam@example.com');
    await press('Find servers');
  };
  await page.getByRole('button', { name: 'Manage accounts' }).scrollIntoViewIfNeeded();
  await state('settings: accounts');
  await openAccounts({ list_accounts: [] });
  await page.getByText('No accounts yet.').waitFor();
  await state('accounts: none');
  await openAccounts({ list_accounts: 'fails' });
  await page.getByRole('button', { name: 'Try again' }).waitFor();
  await state('accounts: not loaded');
  await openAccounts();
  await page.getByRole('heading', { name: 'Garden club' }).waitFor();
  await state('accounts');
  await page.getByRole('button', { name: 'Finish removing Old shop' }).scrollIntoViewIfNeeded();
  await state('accounts: removal that stopped');
  await press('Add account');
  await state('dialog: add an account');
  await press('Find servers');
  await state('dialog: add an account, nothing typed');
  await find({ find_servers: 'waits' });
  await dialog('Looking for your servers');
  await state('dialog: looking for servers');
  await find({ find_servers: found({ smtp: null, confirm: true }) });
  await dialog('Check these servers');
  await state('dialog: one server found');
  await find();
  await dialog('Check these servers');
  await state('dialog: check these servers');
  await press('Change servers');
  await page.getByLabel('Password', { exact: true }).fill('made-up');
  await press('Sign in and add');
  await page.getByRole('alert').first().waitFor();
  await state('dialog: the server refuses');
  await find({ find_servers: found(), check_sign_in: null, add_account: true });
  await dialog('Sign in');
  await state('dialog: sign in');
  await page.getByLabel('Password', { exact: true }).fill('made-up');
  await press('Sign in and add');
  await dialog('Account added');
  await state('dialog: account added');
  await find({ find_servers: found({ signIn: 'appPassword' }), check_sign_in: 'fails' });
  await page.getByLabel('App password', { exact: true }).fill('made-up');
  await state('dialog: app password');
  await press('Sign in and add');
  await page.getByRole('alert').first().waitFor();
  await state('dialog: a call that fails');
  await find({ find_servers: found({ signIn: 'google' }), has_google_client: true, google_sign_in: 'waits' });
  await page.getByRole('button', { name: 'Sign in with Google' }).waitFor();
  await state('dialog: sign in with Google');
  await press('Sign in with Google');
  await page.getByRole('button', { name: 'Stop waiting' }).waitFor();
  await state('dialog: waiting for Google');
  await find({ find_servers: found({ signIn: 'microsoft' }) });
  await dialog('Heron cannot add this account yet');
  await state('dialog: a provider that Heron cannot use yet');
  await openAccounts();
  await press('Edit Home');
  await page.getByLabel('Google client file').waitFor();
  await state('dialog: Google client file');
  await press('Use an app password');
  await page.getByLabel('App password', { exact: true }).waitFor();
  await state('dialog: app password instead of Google');
  await openAccounts();
  await press('Edit Garden club');
  await page.getByLabel('Password', { exact: true }).waitFor();
  await state('dialog: edit an account');
  await openAccounts();
  await press('Sign in again to Studio');
  await page.getByLabel('Password', { exact: true }).waitFor();
  await state('dialog: sign in again');
  await openAccounts({ remove_account: 'waits' });
  await press('Remove Studio');
  await state('dialog: remove an account');
  await press('Remove account');
  await page.getByRole('progressbar').waitFor();
  await state('dialog: removal under way');
  await openAccounts({ remove_account: 'fails' });
  await press('Remove Studio');
  await press('Remove account');
  await page.getByRole('alert').waitFor();
  await state('dialog: removal that failed');
  await page.evaluate(() => sessionStorage.removeItem('ui-audit-accounts'));
}

export async function openSettings(page) {
  await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
  await settle(page);
}

export { settle };
