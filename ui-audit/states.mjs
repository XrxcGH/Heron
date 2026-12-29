// Puts the app into each state worth measuring. Everything is found by role and name, never by class.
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
}

export async function openSettings(page) {
  await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
  await settle(page);
}

export { settle };
