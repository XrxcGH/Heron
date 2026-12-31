// This is the UI audit. It opens the built app in a real browser, in many sizes, looks, and states, and measures it against the UI checklist.
//
//   npm run build && npm run audit:ui             every push, about a minute
//   npm run build && npm run audit:ui -- --full   every release: more sizes, looks, and extreme colors
//
// Exits with 1 when anything breaks a rule. Writes ui-audit/report/ with a list and marked screenshots.
// The full run also writes a picture of every state in every look, for a person to look at.
import axe from 'axe-core';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { availableParallelism } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright';
import { preview } from 'vite';
import { behavior } from './behavior.mjs';
import { combos, LIMITS, SETTINGS_KEY } from './limits.mjs';
import { report } from './report.mjs';
import { eachState } from './states.mjs';
import { writingProblems } from './writing.mjs';
import { hiddenText } from './text-shows.mjs';

const here = import.meta.dirname;
const full = process.argv.includes('--full');
const only = process.argv.find((a) => a.startsWith('--only='))?.slice(7);
const out = join(here, 'report');
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const server = await preview({ configFile: join(here, '../app/vite.config.ts'), preview: { port: 0, host: '127.0.0.1' }, logLevel: 'error' });
const url = `http://127.0.0.1:${server.httpServer.address().port}/`;
const browser = await chromium.launch({ channel: process.platform === 'win32' ? 'msedge' : 'chrome' });

const findings = [];
const excused = [];
const visited = [];
const words = new Map();
const pictured = new Set();
let shots = 0;

/** A page with the given look, that notes errors and any request to another address. */
async function openPage(combo, note) {
  const context = await browser.newContext({
    viewport: { width: combo.width, height: combo.height },
    deviceScaleFactor: combo.scale,
    forcedColors: combo.forcedColors ?? 'none',
    colorScheme: combo.settings.mode === 'dark' ? 'dark' : 'light',
    reducedMotion: 'no-preference',
    locale: 'en-US',
  });
  // Only once: a later reload keeps what the page itself saved.
  await context.addInitScript(([settings, key]) => {
    // Not in a message, which has no storage.
    if (window !== top || location.protocol === 'data:' || sessionStorage.getItem('ui-audit')) return;
    sessionStorage.setItem('ui-audit', '1');
    localStorage.setItem(key, JSON.stringify(settings));
  }, [combo.settings, SETTINGS_KEY]);
  await context.addInitScript({ path: join(here, 'page-checks.js') });
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  page.on('pageerror', (error) => note('no-errors', `The page threw an error: ${error.message}`));
  page.on('console', (message) => message.type() === 'error' && note('no-errors', `The console shows an error: ${message.text().slice(0, 200)}`));
  await context.route((address) => !address.href.startsWith(url) && !/^(data|blob):/.test(address.href), (route) => {
    note('no-outside-requests', `The app asked for ${new URL(route.request().url()).origin}.`);
    return route.abort();
  });
  return { context, page };
}

async function audit(combo) {
  let state = 'loading';
  let seen = 0;
  const note = (rule, detail, more = {}) => findings.push({ rule, combo: combo.name, state, detail, where: '', text: '', ...more });
  const { context, page } = await openPage(combo, note);
  // Text scales with the user's setting, so its floor does too.
  const limits = { ...LIMITS, smallestText: LIMITS.smallestText * Math.min(1, (combo.settings.textSize ?? 100) / 100) };
  try {
    await eachState(page, () => page.goto(url), async (name) => {
      state = name;
      visited.push(`${combo.name}: ${name}`);
      if (full) {
        const file = `${String(++seen).padStart(2, '0')}-${name.replace(/\W+/g, '-')}.jpg`;
        await page.screenshot({ path: join(out, 'looks', combo.name, file), type: 'jpeg', quality: 80 });
      }
      const result = await page.evaluate((l) => window.__uiAudit(l), limits);
      if (name === 'start') console.log(`${combo.name}: ${result.counts.pairs} graphics beside text, at most ${result.counts.farthest} px from its middle`);
      if (name === 'start' && !result.counts.pairs) note('no-errors', 'No graphic beside text was found, so none was checked.');
      if (!result.counts.texts) note('no-errors', 'Nothing is on screen.');
      // Windows picks every color in high contrast mode, so contrast is not ours to measure there.
      const mine = result.found.filter((f) => !(combo.forcedColors && f.rule.startsWith('contrast')));
      for (const f of mine) note(f.rule, f.detail, f);
      if (combo.forcedColors) for (const f of await hiddenText(page)) { mine.push({ rule: 'text-shows', ...f }); note('text-shows', f.detail, f); }
      excused.push(...result.excused);
      const fresh = mine.filter((f) => !pictured.has(`${f.rule}|${f.where}`));
      for (const f of fresh) pictured.add(`${f.rule}|${f.where}`);
      if (fresh.length) {
        const file = `${String(++shots).padStart(2, '0')}-${combo.name}-${name.replace(/\W+/g, '-')}.png`;
        await mark(page, mine);
        await page.screenshot({ path: join(out, file) });
        await page.evaluate(() => document.getElementById('ui-audit-marks')?.remove());
        for (const f of findings.slice(-mine.length)) f.shot = file;
      }
      if (name === 'hard text' || name === 'longer words') return;
      for (const item of await visibleWords(page)) words.set(`${item.kind}|${item.text}`, { ...item, state: name });
      if (['start', 'message open', 'settings', 'search: found'].includes(name) || name.startsWith('dialog')) {
        await page.evaluate(axe.source);
        const { violations } = await page.evaluate(() => window.axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] }));
        for (const v of violations) if (!(combo.forcedColors && v.id === 'color-contrast')) note('axe', `${v.help} (${v.id})`, { where: v.nodes.slice(0, 3).map((n) => n.target.join(' ')).join(' | ') });
      }
    });
  } catch (error) {
    note('no-errors', `The check could not finish: ${error.message.split('\n')[0]}`);
  } finally {
    await context.close();
  }
}

function mark(page, list) {
  return page.evaluate((boxes) => {
    const host = document.createElement('div');
    host.id = 'ui-audit-marks';
    host.popover = 'manual';
    host.style.cssText = 'position:fixed;inset:0;width:100%;height:100%;margin:0;padding:0;border:0;background:none;pointer-events:none;overflow:hidden';
    boxes.forEach(([x, y, w, h], i) => {
      const box = document.createElement('div');
      box.textContent = i + 1;
      box.style.cssText = `position:absolute;left:${x - 2}px;top:${y - 2}px;width:${w + 4}px;height:${h + 4}px;border:2px solid #ff1f4b;box-sizing:border-box;font:700 10px/12px sans-serif;color:#ff1f4b`;
      host.append(box);
    });
    document.body.append(host);
    host.showPopover();
  }, list.map((f) => f.box));
}

/** Every word the user meets: text, names for screen readers, tooltips, and placeholders. Mail itself is left out. */
function visibleWords(page) {
  return page.evaluate(() => {
    const list = [];
    const mail = '[role=option], [role=article], article, [data-user-text]';
    for (const el of document.body.querySelectorAll('*')) {
      if (el.closest(`${mail}, [aria-hidden=true]`) || /^(SCRIPT|STYLE)$/.test(el.tagName) || !el.checkVisibility()) continue;
      const block = el.matches('p, li, h1, h2, h3, h4, dt, dd, label, button, [role=menuitem], [role=menuitemradio], [role=menuitemcheckbox], [role=tab], legend, th, td, footer span');
      const kind = el.matches('p, dd') ? 'sentence' : 'label';
      if (block && !el.querySelector('p, li, button, label, h1, h2, h3')) {
        // Letter tiles and icons are drawings, and screen readers skip them too.
        const drawn = [...el.querySelectorAll('[aria-hidden=true]')].map((d) => d.innerText).filter(Boolean);
        const text = drawn.reduce((words, d) => words.replace(d, ' '), el.innerText);
        list.push({ kind, text: text.replace(/\s+/g, ' ').trim() });
      }
      for (const name of ['aria-label', 'title', 'placeholder', 'alt']) if (el.getAttribute(name)) list.push({ kind: 'label', text: el.getAttribute(name).trim() });
    }
    return list.filter((item) => /\p{L}/u.test(item.text));
  });
}

const started = Date.now();
const queue = combos(!full).filter((c) => !only || c.name.includes(only));
if (!queue.length) throw new Error('No look has that name.');
const names = queue.map((c) => c.name);
const workers = Math.max(2, Math.min(8, availableParallelism()));
await Promise.all(Array.from({ length: workers }, async () => {
  for (let combo = queue.shift(); combo; combo = queue.shift()) await audit(combo);
}));
if (!only) await behavior({ openPage, url, full, limits: LIMITS, findings, visited });
for (const problem of await writingProblems([...words.values()])) findings.push({ combo: 'any', where: '', ...problem });
await browser.close();
await new Promise((done) => server.httpServer.close(done));

const { text, rules } = report({ findings, excused, visited, looks: names, seconds: (Date.now() - started) / 1000 });
writeFileSync(join(out, 'report.md'), text);
writeFileSync(join(out, 'findings.json'), JSON.stringify(findings, null, 1));
console.log(text);
process.exitCode = rules ? 1 : 0;
