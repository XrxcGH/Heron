// Proves that each check catches the fault it is for, and stays quiet on a clean example. Run with `npm run test:audit`.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright';
import { missingTokens, styleProblems, wordsIn } from './check-source.mjs';
import { ITEMS } from './checklist.mjs';
import { LIMITS } from './limits.mjs';
import { appId, gateProblems, SOURCES } from './release-gate.mjs';
import { hiddenText } from './text-shows.mjs';
import { problemsIn } from './writing.mjs';

const read = (file) => readFileSync(join(import.meta.dirname, file), 'utf8');
let browser;
let page;
before(async () => {
  browser = await chromium.launch({ channel: process.platform === 'win32' ? 'msedge' : 'chrome' });
  page = await browser.newPage({ viewport: { width: 600, height: 400 } });
});
after(() => browser.close());

async function rulesFor(html) {
  await page.setContent(`<!doctype html><html lang="en"><style>*{box-sizing:border-box}body{margin:0;font:14px/20px Arial,sans-serif;color:#222;background:#fff}button{font:inherit;border:1px solid #666;background:#eee;color:#222;height:32px;padding:0 12px}</style><body>${html}`);
  await page.evaluate(read('page-checks.js'));
  const { found } = await page.evaluate((l) => window.__uiAudit(l), LIMITS);
  return [...new Set(found.map((f) => f.rule))];
}

const icon = (style = '') => `<svg width="16" height="16" style="display:block;flex:none;${style}"><rect x="1" y="1" width="14" height="14" fill="#222"/></svg>`;
const row = (inner, style = '') => `<div style="display:flex;align-items:center;gap:8px;height:40px;padding:0 8px;${style}">${inner}</div>`;

/** Each rule, with a page that breaks it and one that is right. */
const CASES = {
  'scroll-sideways': ['<div style="width:700px;height:20px">Wide</div>', '<div style="width:500px;height:20px">Fits</div>'],
  'popup-inside': ['<div role="menu" style="position:fixed;left:-10px;top:0;width:100px;height:40px">Menu</div>', '<div role="menu" style="position:fixed;left:10px;top:0;width:100px;height:40px">Menu</div>'],
  'control-cut': ['<div style="width:60px;overflow:hidden"><button style="width:90px">Go</button></div>', '<div style="width:100px;overflow:hidden"><button style="width:90px">Go</button></div>'],
  'text-cut': ['<div style="height:13px;line-height:20px;overflow:hidden">Quickly jumping</div>', '<div style="height:20px;overflow:hidden">Quickly jumping</div>'],
  'cut-has-tooltip': ['<div style="width:80px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">A very long name indeed</div>', '<div title="A very long name indeed" style="width:80px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis">A very long name indeed</div>'],
  'text-overlap': ['<div style="position:relative;height:30px"><span style="position:absolute;left:0">First words</span><span style="position:absolute;left:20px">Second words</span></div>', '<div style="position:relative;height:30px"><span style="position:absolute;left:0">First words</span><span style="position:absolute;left:20px;background:#fff;z-index:1">Second words on top</span></div>'],
  'placeholder-text': ['<p>Hello undefined</p>', '<p>Hello there</p>'],
  'text-size': ['<p style="font-size:9px">Tiny</p>', '<p style="font-size:11px">Small</p>'],
  'whole-text-size': ['<p style="font-size:13.5px">Blurry</p>', '<p style="font-size:13px">Sharp</p>'],
  'control-covered': ['<button>Save this</button><div style="position:absolute;left:0;top:0;width:30px;height:32px;background:#fff"></div>', '<button>Save this</button>'],
  'padding-sides': ['<button style="padding:0 12px 0 4px">Save</button>', '<button>Save</button>'],
  'padding-ends': ['<button style="height:auto;padding:4px 12px 10px">Save</button>', '<button style="height:auto;padding:6px 12px">Save</button>'],
  'center-sideways': [`<button style="width:40px;padding:0;display:flex;align-items:center">${icon('margin-left:3px')}</button>`, `<button style="width:40px;padding:0;display:flex;align-items:center;justify-content:center">${icon()}</button>`],
  'center-upright': [`<button style="width:40px;padding:0;display:flex;align-items:flex-start;justify-content:center">${icon()}</button>`, `<button style="width:40px;padding:0;display:flex;align-items:center;justify-content:center">${icon()}</button>`],
  'icon-in-line': [row(`${icon('margin-top:-7px')}<span>All inboxes</span>`), row(`${icon()}<span>All inboxes</span>`)],
  'row-aligned': [row('<span>One</span><span style="margin-top:9px">Two</span>'), row('<span>One</span><span>Two</span>')],
  'same-height': [row('<button>One</button><button style="height:26px">Two</button>'), row('<button>One</button><button>Two</button>')],
  'even-gaps': ['<div style="display:flex"><button>A one</button><button style="margin-left:8px">B two</button><button style="margin-left:14px">C three</button></div>', '<div style="display:flex;gap:8px"><button>A one</button><button>B two</button><button>C three</button></div>'],
  'shared-edge': ['<div><p style="margin:0">One</p><p style="margin:0 0 0 3px">Two</p><p style="margin:0">Three</p></div>', '<div><p style="margin:0">One</p><p style="margin:0">Two</p><p style="margin:0">Three</p></div>'],
  'dialog-centered': ['<div role="dialog" aria-modal="true" style="position:fixed;left:50px;width:300px;height:90px">Hi</div>', '<div role="dialog" aria-modal="true" style="position:fixed;left:150px;width:300px;height:90px">Hi</div>'],
  'target-size': ['<button style="height:18px;padding:0 4px">x1</button>', '<button>x1</button>'],
  'contrast-text': ['<p style="color:#999">Faint</p>', '<p style="color:#666">Clear</p>'],
  'contrast-control': ['<input aria-label="Name" style="border:1px solid #ddd;height:32px">', '<input aria-label="Name" style="border:1px solid #777;height:32px">'],
  'picture-loads': ['<img src="data:image/png;base64,AAAA" alt="Broken" width="30" height="30">', `<img src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='30' height='30'/%3E" alt="Fine">`],
  'option-is-plain': ['<div role="listbox"><div role="option">Row <button>Delete</button></div></div>', '<div role="listbox"><div role="option" style="height:32px">Row</div></div>'],
};

for (const [rule, [bad, good]] of Object.entries(CASES)) {
  test(`${rule} catches its fault and passes a clean example`, async () => {
    assert.ok((await rulesFor(bad)).includes(rule), 'the fault was missed');
    assert.deepEqual(await rulesFor(good), [], 'a clean example was refused');
  });
}

test('the open list of a search box may cover what is under it, and a closed one may not', async () => {
  const search = (open) =>
    `<div style="position:relative"><input role="combobox" aria-label="Find" aria-expanded="${open}" aria-controls="list" style="height:32px;border:1px solid #666"><div style="position:absolute;top:32px;left:0;width:300px;height:60px;background:#fff"><div id="list" role="listbox" aria-label="Results"><div role="option" style="height:32px">Row</div></div></div></div><button>Save this</button>`;
  assert.ok(!(await rulesFor(search(true))).includes('control-covered'));
  assert.ok((await rulesFor(search(false))).includes('control-covered'));
});

test('a covered control is found in a dialog, under a wide edge, and beside an ordinary one', async () => {
  const over = 'position:absolute;left:0;top:0;width:30px;height:32px;background:#fff';
  const dialog = (inner) => `<div role="dialog" aria-modal="true" aria-label="Ask" style="position:fixed;left:200px;top:100px;width:200px;height:100px;background:#fff">${inner}</div>`;
  const edge = (style) => `<div role="separator" aria-label="Edge" style="position:absolute;top:0;height:200px;${style}"></div>`;
  const found = async (html) => (await rulesFor(html)).includes('control-covered');
  assert.ok(await found(dialog(`<button>Save this</button><div style="${over}"></div>`)));
  assert.ok(!(await found(`<button style="position:absolute;left:210px;top:110px">Save this</button>${dialog('Text')}`)));
  assert.ok(await found(`<button>Save this</button>${edge('left:0;width:30px')}`));
  const thin = '<style>[role=separator]::after{content:"";position:absolute;inset:0 -5px}</style>';
  const beside = (inner) => `${thin}<button style="position:absolute;left:41px">Save this</button>${edge('left:40px;width:1px')}${inner}`;
  assert.ok(!(await found(beside(''))));
  assert.ok(await found(beside('<div style="position:absolute;left:100px;top:0;width:40px;height:32px;background:#fff"></div>')));
});

test('an allowed exception needs a reason', async () => {
  assert.deepEqual(await rulesFor('<button data-ui-ok="padding-sides: room for a check mark" style="padding:0 12px 0 4px">Save</button>'), []);
  assert.ok((await rulesFor('<button data-ui-ok="padding-sides:" style="padding:0 12px 0 4px">Save</button>')).includes('padding-sides'));
});

test('text-shows catches selected text that a contrast theme hides', async () => {
  const themed = await browser.newPage({ viewport: { width: 400, height: 200 }, forcedColors: 'active' });
  const chosen = (style) => `<!doctype html><p style="font:14px/20px Arial;background:Highlight;color:HighlightText;${style}">Chosen message</p><p>Another one</p>`;
  await themed.setContent(chosen(''));
  assert.deepEqual((await hiddenText(themed)).map((f) => f.text), ['Chosen message']);
  await themed.setContent(chosen('forced-color-adjust:none'));
  assert.deepEqual(await hiddenText(themed), []);
  await themed.close();
});

test('every rule in the code is on the checklist, and every scripted rule exists', () => {
  const code = ['page-checks.js', 'run.mjs', 'behavior.mjs'].map(read).join('\n');
  const used = new Set([...code.matchAll(/\b(?:add|note)\('([\w-]+)'/g)].map((m) => m[1]));
  used.add('writing').add('source');
  const listed = new Set(ITEMS.flatMap((i) => i.rules ?? []));
  assert.deepEqual([...used].filter((r) => !listed.has(r)), []);
  assert.deepEqual([...listed].filter((r) => !used.has(r)), []);
  assert.equal(new Set(ITEMS.map((i) => i.id)).size, ITEMS.length);
  assert.deepEqual([...read('page-checks.js').matchAll(/\badd\('([\w-]+)'/g)].map((m) => m[1]).filter((r) => !CASES[r]), []);
});

test('writing rules catch faults and pass clean text', async () => {
  const bad = ['Change the colour.', 'Archive, move and delete mail.', 'Wait \u2014 loading.', 'An error occured.', 'It deletes the the file.', 'Files, e.g. pictures.', 'Loading...', 'She sent it.'];
  for (const text of bad) assert.notDeepEqual(await problemsIn(text, 'sentence'), [], text);
  for (const text of ['Reset All Settings', 'Saved!', 'Oops']) assert.notDeepEqual(await problemsIn(text, 'label'), [], text);
  for (const text of ['Reset all settings', 'Search or run a command', 'Sort by sender, date, or size.', 'Press Ctrl+F to search.', 'About Heron', 'Gmail', 'Edit Studio', 'ana@example.com']) assert.deepEqual(await problemsIn(text, 'label'), [], text);
});

test('source rules catch raw values and pass tokens', () => {
  const bad = ['a{color:#123456}', 'a{padding:6px 2px}', 'a{gap:10px}', 'a{font-size:13px}', 'a{color:white}', 'a{margin-left:-5px}', 'a{background:url(https://x.example.com/a.png)}', 'a{color:var(--nope)}', 'a{forced-color-adjust:none}', '.tile,.row{forced-color-adjust:none}', '.row{forced-color-adjust:none;color:HighlightText}'];
  for (const css of bad) assert.equal(styleProblems(css, false, new Set(['--text'])).length > 0, true, css);
  assert.deepEqual(styleProblems('a{color:var(--text);padding:0 var(--space-2);border:1px solid var(--text);margin:0 auto}', false, new Set(['--text', '--space-2'])), []);
  assert.deepEqual(styleProblems('.row{forced-color-adjust:none;background:Highlight;color:HighlightText}', false), []);
  assert.equal(styleProblems(':root{--accent:#2563eb}', true).length, 1);
  assert.deepEqual(missingTokens(":root[data-theme='light']{--a:1;--b:2}:root[data-theme='dark']{--a:1}"), ['--b is set in only one of light and dark.']);
});

test('comments and interface text are found in code', () => {
  const code = "import a from 'Some Module name';\n// First part,\nconst size = 4; // px\n/** Says hello. */\nexport const X = () => <p title=\"Open the file\">{/* Inside. */}Good morning</p>;\n// eslint-disable-next-line rule\n";
  assert.deepEqual(wordsIn('x.tsx', code), [[2, 'First part,', 'prose'], [3, 'px', 'note'], [4, 'Says hello.', 'prose'], [5, 'Open the file', 'label'], [5, 'Inside.', 'note'], [5, 'Good morning', 'label']]);
});

test('the release gate wants every rule checked for this very app', () => {
  const items = [{ id: 'X1', by: 'person', text: 'x' }, { id: 'X2', by: 'test', text: 'y', when: 'sending' }, { id: 'X3', by: 'script', text: 'z' }];
  const approvals = { developer: 'approved a', auditor: 'approved a' };
  assert.deepEqual(gateProblems({ app: 'a', approvals, rules: { X1: 'pass', X2: 'not built: sending' } }, 'a', items), []);
  assert.equal(gateProblems({ app: 'b', approvals, rules: { X1: 'pass', X2: 'pass' } }, 'a', items).length, 1);
  assert.equal(gateProblems({ app: 'a', approvals, rules: { X1: 'not built: later', X2: '' } }, 'a', items).length, 2);
});

test('the release gate wants both approvals of this very app', () => {
  const both = { developer: 'approved a', auditor: 'approved a' };
  const count = (approvals, app = 'a') => gateProblems({ app, approvals, rules: {} }, app, []).length;
  assert.equal(count(both), 0);
  assert.equal(count(undefined), 2);
  assert.equal(count({ developer: 'no', auditor: 'no' }), 2);
  for (const who of ['developer', 'auditor']) for (const wrong of ['', 'no', 'approved', 'approved b']) assert.equal(count({ ...both, [who]: wrong }), 1, `${who}: ${wrong}`);
  // The app changed after they approved it.
  assert.equal(count(both, 'b'), 2);
});

test('a change to any file the app is built from makes a release record out of date', () => {
  // It decides how lines end in the files that ship.
  assert.ok(SOURCES.includes('.gitattributes'));
  const repo = mkdtempSync(join(tmpdir(), 'gate-'));
  const git = (...args) => execFileSync('git', ['-C', repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.com', '-c', 'commit.gpgsign=false', '-c', 'core.hooksPath=none', ...args], { stdio: 'pipe' });
  const save = (name, text) => {
    const file = ['app', 'crates', 'scripts', '.cargo'].includes(name) ? `${name}/file` : name;
    mkdirSync(dirname(join(repo, file)), { recursive: true });
    writeFileSync(join(repo, file), text);
    git('add', '-A');
    git('commit', '-q', '-m', 'TEST: Change');
  };
  try {
    git('init', '-q');
    for (const name of [...SOURCES, 'README.md']) save(name, 'first');
    const seen = new Set([appId(repo)]);
    save('README.md', 'second');
    assert.equal(seen.has(appId(repo)), true);
    for (const name of SOURCES) {
      save(name, 'second');
      assert.equal(seen.has(appId(repo)), false, name);
      seen.add(appId(repo));
    }
    git('rm', '-rq', 'crates');
    git('commit', '-q', '-m', 'TEST: Change');
    assert.throws(() => appId(repo), /crates/);
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});
