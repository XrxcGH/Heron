// Checks that need a key press, a pointer, or two moments to compare.
import { combos } from './limits.mjs';
import { openSettings, settle } from './states.mjs';

export async function behavior({ openPage, url, full, limits, findings, visited }) {
  const looks = combos(true).filter((c) => (full ? ['light', 'dark', 'narrow', 'large-text'] : ['light', 'dark']).includes(c.name));
  await Promise.all(looks.map((combo) => run(combo)));

  async function run(combo) {
    let state = 'keyboard';
    const note = (rule, detail, where = '') => findings.push({ rule, combo: combo.name, state, detail, where, text: '' });
    const { context, page } = await openPage(combo, note);
    // Compares two pictures. A window of its own, because a page behind another tab runs slowly.
    const { context: labContext, page: lab } = await openPage(combo, () => {});
    const step = async (name, action) => {
      state = name;
      visited.push(`${combo.name}: ${name}`);
      try {
        await page.goto(url);
        await page.getByRole('listbox').or(page.getByRole('grid')).first().waitFor();
        await settle(page);
        await action();
      } catch (error) {
        note('no-errors', `The check could not finish: ${error.message.split('\n')[0]}`);
      }
    };

    await step('keyboard: mail', () => tabThrough(page, lab, note, limits));
    await step('keyboard: settings', async () => {
      await openSettings(page);
      await tabThrough(page, lab, note, limits);
    });

    await step('Escape closes and focus returns', async () => {
      const menus = page.locator('[aria-haspopup]:visible');
      for (let i = 0, count = await menus.count(); i < count; i++) {
        const button = menus.nth(i);
        const name = (await button.getAttribute('aria-label')) ?? (await button.innerText());
        await button.focus();
        await page.keyboard.press('Enter');
        await settle(page);
        if ((await button.getAttribute('aria-expanded')) !== 'true') note('expanded-is-true', `"${name}" opens a menu but does not say so with aria-expanded.`);
        await page.keyboard.press('Escape');
        await settle(page);
        if (!(await button.evaluate((el) => el === document.activeElement))) note('focus-returns', `After Escape, focus does not go back to "${name}".`);
        if ((await button.getAttribute('aria-expanded')) === 'true') note('escape-closes', `Escape does not close the "${name}" menu.`);
      }
      const help = page.getByRole('button', { name: 'Help', exact: true });
      if (!(await help.count())) return;
      await help.click();
      await page.getByRole('menuitem', { name: 'Keyboard shortcuts' }).click();
      const dialog = page.getByRole('dialog');
      await dialog.waitFor();
      for (let i = 0; i < 6; i++) await page.keyboard.press('Tab');
      if (!(await page.evaluate(() => document.activeElement === document.body || Boolean(document.activeElement.closest('dialog, [role=dialog]'))))) note('focus-stays', 'Tab leaves an open dialog.');
      await page.keyboard.press('Escape');
      await settle(page);
      if (await dialog.count()) note('escape-closes', 'Escape does not close the dialog.');
      else if (await page.evaluate(() => document.activeElement === document.body)) note('focus-returns', 'After a dialog closes, nothing has focus.');
    });

    await step('the pointer moves nothing', async () => {
      const spots = page.locator('button:visible, [role=tab]:visible, [role=option]:visible');
      const count = Math.min(await spots.count(), full ? 60 : 30);
      const layout = () =>
        page.evaluate(() => [...document.querySelectorAll('button, [role=tab], [role=option], h1, h2, h3, input')].map((el) => { const r = el.getBoundingClientRect(); return [Math.round(r.left * 2), Math.round(r.top * 2), Math.round(r.width * 2), Math.round(r.height * 2)].join(); }).join('|'));
      await page.mouse.move(0, 0);
      await settle(page);
      const before = await layout();
      for (let i = 0; i < count; i++) {
        const box = await spots.nth(i).boundingBox();
        if (!box || box.x < 0 || box.y < 0 || box.y + box.height > combo.height || box.x + box.width > combo.width) continue;
        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
        if ((await layout()) !== before) {
          note('no-jump', 'Pointing at this moves or resizes something.', await spots.nth(i).evaluate((el) => `${el.tagName.toLowerCase()} "${(el.getAttribute('aria-label') ?? el.innerText).slice(0, 40)}"`));
          await page.mouse.move(0, 0);
          await settle(page);
        }
      }
    });

    await step('the window never scrolls', async () => {
      const moved = await page.evaluate(() => {
        scrollTo(400, 400);
        document.body.scrollTo(400, 400);
        return [scrollX, scrollY, document.body.scrollLeft, document.body.scrollTop];
      });
      if (moved.some(Boolean)) note('scroll-sideways', `The whole window can be scrolled, to ${moved.join(', ')}.`);
    });

    await step('narrow, then wide again', async () => {
      const width = () => page.evaluate(() => [...document.querySelectorAll('main, nav, section, [role=listbox], [role=region]')].filter((e) => e.checkVisibility()).map((e) => Math.round(e.getBoundingClientRect().width)).join());
      const before = await width();
      for (const w of [900, 700, 480, 700, 900, combo.width]) {
        await page.setViewportSize({ width: w, height: combo.height });
        await settle(page);
        const over = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
        if (over > 0) note('scroll-sideways', `At ${w} px wide, the window is ${over} px too wide.`);
      }
      if ((await width()) !== before) note('panes-come-back', 'After the window gets narrow and wide again, the panes have other sizes.');
    });

    await step('less motion', async () => {
      await page.emulateMedia({ reducedMotion: 'reduce' });
      const long = await page.evaluate(() =>
        [...document.querySelectorAll('*')].flatMap((el) => {
          const s = getComputedStyle(el);
          const ms = (v) => Math.max(...v.split(',').map((t) => parseFloat(t) * (t.trim().endsWith('ms') ? 1 : 1000)));
          const moving = (ms(s.transitionDuration) > 100 && /all|transform|top|left|width|height/.test(s.transitionProperty)) || (s.animationName !== 'none' && ms(s.animationDuration) > 100);
          return moving ? [el.tagName.toLowerCase()] : [];
        }));
      if (long.length) note('less-motion', `${long.length} elements still move when the system asks for less motion.`);
      await page.emulateMedia({ reducedMotion: 'no-preference' });
    });

    // Every choice in Settings, one at a time: it changes something, it is still there after a restart, and it breaks nothing.
    await step('settings: each choice', async () => {
      await openSettings(page);
      const radios = page.getByRole('radio');
      const total = await radios.count();
      if (!total && !(await page.getByRole('combobox').count())) note('no-errors', 'No choices were found in Settings.');
      for (let i = 0; i < total; i++) {
        const radio = radios.nth(i);
        const name = await radio.evaluate((el) => `${el.closest('[role=radiogroup], fieldset')?.getAttribute('aria-label') ?? ''}: ${el.getAttribute('aria-label') ?? el.closest('label')?.innerText ?? ''}`);
        await radio.check({ force: true });
        await settle(page);
        state = `settings: ${name}`;
        const { found } = await page.evaluate((l) => window.__uiAudit(l), { ...limits, smallestText: limits.smallestText * 0.9 });
        for (const f of found) note(f.rule, f.detail, f.where);
        await page.reload();
        await page.getByRole('listbox').or(page.getByRole('grid')).first().waitFor();
        await openSettings(page);
        if (!(await radio.isChecked())) note('settings-stay', `"${name}" is not kept after a restart.`);
      }
    });

    await context.close();
    await labContext.close();
  }
}

async function tabThrough(page, lab, note, limits) {
  await page.evaluate(() => document.activeElement?.blur());
  const seen = new Set();
  for (let i = 0; i < 80; i++) {
    await page.keyboard.press('Tab');
    await settle(page);
    const stop = await page.evaluate((pad) => {
      const el = document.activeElement;
      if (!el || el === document.body) return null;
      window.__stops ??= new Map();
      if (!window.__stops.has(el)) window.__stops.set(el, window.__stops.size);
      const own = el.getBoundingClientRect();
      const r = own.width < 4 || own.height < 4 || getComputedStyle(el).opacity === '0' ? (el.closest('label') ?? el.parentElement).getBoundingClientRect() : own;
      const left = Math.max(0, r.left - pad);
      const top = Math.max(0, r.top - pad);
      return {
        id: window.__stops.get(el),
        where: `${el.tagName.toLowerCase()}${el.getAttribute('role') ? `[${el.getAttribute('role')}]` : ''} "${(el.getAttribute('aria-label') ?? el.innerText ?? '').slice(0, 40)}"`,
        shown: r.width > 0 && r.right > 0 && r.bottom > 0 && r.left < innerWidth && r.top < innerHeight,
        around: 2 * (r.width + r.height),
        clip: { x: left, y: top, width: Math.min(innerWidth, r.right + pad) - left, height: Math.min(innerHeight, r.bottom + pad) - top },
      };
    }, 5);
    if (!stop || seen.has(stop.id)) break;
    seen.add(stop.id);
    if (!stop.shown) {
      note('focus-visible', 'Focus goes to something that is not on screen.', stop.where);
      continue;
    }
    const on = await page.screenshot({ clip: stop.clip, scale: 'css' });
    await page.evaluate(() => { window.__last = document.activeElement; window.__last.blur(); });
    await settle(page);
    const off = await page.screenshot({ clip: stop.clip, scale: 'css' });
    await page.evaluate(() => window.__last.focus({ focusVisible: true, preventScroll: true }));
    const changed = await lab.evaluate(compare, [on.toString('base64'), off.toString('base64'), limits.contrastLarge]);
    if (changed < Math.min(stop.around, 200) * 0.75) note('focus-visible', 'Focus is hard to see here: too little changes, or it changes too faintly.', stop.where);
  }
  if (seen.size < 3) note('no-errors', `Tab reaches only ${seen.size} things.`);
}

/** How many pixels differ between two pictures by at least the given contrast. */
async function compare([a, b, need]) {
  const read = async (data) => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const pen = canvas.getContext('2d');
    pen.drawImage(bitmap, 0, 0);
    return pen.getImageData(0, 0, bitmap.width, bitmap.height).data;
  };
  const [p, q] = [await read(a), await read(b)];
  const channel = (v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  const light = (d, i) => 0.2126 * channel(d[i]) + 0.7152 * channel(d[i + 1]) + 0.0722 * channel(d[i + 2]);
  let count = 0;
  for (let i = 0; i < p.length; i += 4) {
    const [x, y] = [light(p, i), light(q, i)];
    if ((Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05) >= need) count++;
  }
  return count;
}
