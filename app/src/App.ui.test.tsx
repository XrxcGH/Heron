import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { cdp, page, userEvent } from 'vitest/browser';
import { version } from '../src-tauri/tauri.conf.json';
import { App } from './App';
import { render, settle, unmount } from './test/render';

const pane = (name: string) => document.querySelector<HTMLElement>(`section[aria-label="${name}"]`);
const panes = () => [...document.querySelectorAll('.pane')].filter((element) => element.checkVisibility({ visibilityProperty: true })).map((element) => element.getAttribute('aria-label'));
const list = () => document.querySelector<HTMLElement>('.message-list')!;
const rows = () => [...document.querySelectorAll<HTMLElement>('.message-list [role="option"]')];
const store = (settings: object) => localStorage.setItem('heron.settings', JSON.stringify(settings));
const button = (name: string) => page.getByRole('button', { name, exact: true });
const element = (name: string) => button(name).element() as HTMLElement;
const item = (words: string) => [...document.querySelectorAll<HTMLElement>('[role="menu"] button')].find((entry) => entry.textContent!.includes(words))!;
const openSettings = () => button('Settings').click();
const results = () => document.querySelector('.search-results')!.textContent!;
const emulate = (name: string, value: string) =>
  (cdp() as unknown as { send(method: string, params: object): Promise<unknown> }).send('Emulation.setEmulatedMedia', { features: [{ name, value }] });

async function menu(name: string, words: string) {
  await button(name).click();
  item(words).click();
  await settle();
}
async function press(keys: string) {
  await userEvent.keyboard(keys);
  await settle();
}

beforeEach(async () => {
  localStorage.clear();
  await page.viewport(1280, 800);
});
afterEach(unmount);

it('Escape goes from the reading pane to the list in three panes', async () => {
  await render(<App />);
  rows()[2]!.click();
  await settle();
  document.querySelector<HTMLElement>('.reading-scroll')!.focus();
  await press('{Escape}');
  expect(document.activeElement).toBe(list());
});

it('Escape goes from Settings back to the mail, and to what opened it', async () => {
  await render(<App />);
  await openSettings();
  await settle();
  await press('{Escape}');
  expect(document.querySelector('.settings')).toBeNull();
  expect(document.activeElement).toBe(element('Settings'));
});

it('Escape closes the folders of a small window', async () => {
  await page.viewport(320, 640);
  await render(<App />);
  await button('Folders').click();
  await settle();
  await press('{Escape}');
  expect(panes()).toEqual(['Message list']);
  expect(document.activeElement).toBe(list());
});

it('Escape in an empty search box gives focus back', async () => {
  await render(<App />);
  element('Settings').focus();
  await press('{Control>}f{/Control}');
  await press('{Escape}');
  expect(document.activeElement).toBe(element('Settings'));
  await press('{Control>}f{/Control}dark{Escape}');
  expect(document.activeElement?.id).toBe('search');
});

it('finds with Ctrl and the same key on a keyboard for another alphabet', async () => {
  await render(<App />);
  document.body.dispatchEvent(new KeyboardEvent('keydown', { key: '\u0430', code: 'KeyF', ctrlKey: true, bubbles: true, cancelable: true }));
  expect(document.activeElement?.id).toBe('search');
});

it('closes a menu when focus leaves it, and keeps focus out of it', async () => {
  await render(<App />);
  await button('View').click();
  await press('{Control>}f{/Control}');
  expect(document.querySelector('[role="menu"]')).toBeNull();
  await press('density roomy{Enter}');
  expect(document.activeElement).toBe(list());
});

it('describes the button that keeps the settings with the question', async () => {
  await render(<App />);
  await openSettings();
  await button('Reset all settings').click();
  const described = document.activeElement!.getAttribute('aria-describedby');
  expect(described && document.getElementById(described)?.textContent).toContain('Reset every setting');
});

it('brings the message list back in the same way after the Gmail-style view', async () => {
  await render(<App />);
  await menu('Message list options', 'Hide message list');
  await menu('View', 'Gmail-style');
  await menu('View', 'Three panes');
  expect(pane('Message list')).not.toBeNull();
});

it('checks the message list in the View menu while it is on screen', async () => {
  store({ layout: { view: 'single', hidden: ['list'] } });
  await render(<App />);
  await button('View').click();
  expect(item('Message list').getAttribute('aria-checked')).toBe('true');
});

it('says in About what Heron connects to, and which version this is', async () => {
  await render(<App />);
  await menu('Help', 'About Heron');
  const words = document.querySelector('dialog')!.textContent;
  expect(words).toContain('Sample mail. Heron is not connected to any account.');
  expect(words).not.toContain('GitHub');
  expect(words).toContain(`Version ${version}`);
  expect(words).not.toContain('connects to nothing');
});

it('finds the inbox tabs by their names and by what they do', async () => {
  await render(<App />);
  for (const words of ['newsletters', 'hide tab']) {
    await page.getByRole('combobox').fill(words);
    expect(results(), words).toContain('Inbox tabs');
  }
});

it('keeps the list position and the opened messages through a visit to Settings', async () => {
  await render(<App />);
  rows().find((row) => row.querySelector('.row-count'))!.click();
  await settle();
  const head = () => document.querySelector<HTMLElement>('.message-head')!;
  head().click();
  list().scrollTop = 4000;
  await settle();
  const opened = head().getAttribute('aria-expanded');
  await openSettings();
  await settle();
  expect(panes()).toEqual([]);
  await button('Back to mail').click();
  await settle();
  expect(list().scrollTop).toBe(4000);
  expect(head().getAttribute('aria-expanded')).toBe(opened);
});

it('keeps accounts closed after a restart and after Reset all settings', async () => {
  store({ closedAccounts: ['gone'] });
  await render(<App />);
  const account = () => document.querySelector<HTMLElement>('.nav-account button')!;
  account().click();
  await settle();
  await render(<App />);
  expect(account().getAttribute('aria-expanded')).toBe('false');
  await openSettings();
  await button('Reset all settings').click();
  await button('Reset all settings').click();
  await button('Back to mail').click();
  expect(account().getAttribute('aria-expanded')).toBe('false');
});

it('gives the Layout row a role and a name, and names every way to arrange panes', async () => {
  await render(<App />);
  await press('{Control>}f{/Control}layout panes arrangement{Enter}');
  await settle();
  const row = document.activeElement!;
  expect(row.getAttribute('role')).toBe('group');
  expect(document.getElementById(row.getAttribute('aria-labelledby') ?? '')?.textContent).toBe('Layout');
  expect(row.textContent).toContain('menu on the pane');
  expect(row.textContent).toContain('arrow keys');
});

it('Escape goes back to the list right after a click on the view button that does nothing', async () => {
  await page.viewport(320, 640);
  await render(<App />);
  rows()[2]!.click();
  await settle();
  expect(panes()).toEqual(['Reading pane']);
  // Disabled for a screen reader only, so the mouse can press it.
  await button('Gmail-style view').click({ force: true });
  expect(document.activeElement).toBe(element('Gmail-style view'));
  await press('{Escape}');
  expect(panes()).toEqual(['Message list']);
});

it('tells the keyboard and a screen reader why the view button does nothing', async () => {
  await page.viewport(480, 640);
  await render(<App />);
  const toggle = document.querySelector<HTMLElement>('[aria-label="Gmail-style view"]')!;
  const why = document.getElementById(toggle.getAttribute('aria-describedby') ?? '')!;
  expect(why.textContent).toBe('Three panes need a larger window');
  expect(why.checkVisibility({ visibilityProperty: true })).toBe(false);
  await press('{Tab}');
  toggle.focus();
  expect(why.checkVisibility({ visibilityProperty: true })).toBe(true);
  expect(why.getBoundingClientRect().right).toBeLessThanOrEqual(480);
  // It can lie over the search box, so Escape closes it, and the focus stays.
  await press('{Escape}');
  expect(why.checkVisibility({ visibilityProperty: true })).toBe(false);
  expect(document.activeElement).toBe(toggle);
  await press('{Tab}{Shift>}{Tab}{/Shift}');
  expect(document.activeElement).toBe(toggle);
  expect(why.checkVisibility({ visibilityProperty: true })).toBe(true);
  await page.viewport(1280, 800);
  await settle();
  expect(toggle.getAttribute('aria-describedby')).toBeNull();
});

it('does not mark the pane that is being dragged as a place to drop', async () => {
  await render(<App />);
  const data = new DataTransfer();
  const fire = (target: Element, type: string) => target.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: data }));
  const grip = pane('Folders')!.querySelector('.grip')!;
  fire(grip, 'dragstart');
  fire(pane('Folders')!, 'dragover');
  await settle();
  expect(pane('Folders')!.classList.contains('drop-target')).toBe(false);
  fire(pane('Reading pane')!, 'dragover');
  await settle();
  expect(pane('Reading pane')!.classList.contains('drop-target')).toBe(true);
  fire(grip, 'dragend');
});

it('names the groups of the View menu, and shows the name of the density group', async () => {
  await render(<App />);
  await button('View').click();
  const names = [...document.querySelectorAll('[role="menu"] [role="group"]')].map((group) => group.getAttribute('aria-label'));
  expect(names).toEqual(['Layout', 'Panes', 'Reading pane', 'Density']);
  const shown = document.querySelector('[role="menu"] .menu-name')!;
  expect(shown.textContent).toBe('Density');
  expect(getComputedStyle(shown).textTransform).toBe('none');
});

it('makes a divider clearer, not fainter, in forced colors', async () => {
  await emulate('forced-colors', 'active');
  try {
    await render(<App />);
    const line = document.querySelector<HTMLElement>('.splitter')!;
    await press('{Tab}');
    line.focus();
    expect(getComputedStyle(line, '::after').opacity).toBe('1');
  } finally {
    await emulate('forced-colors', '');
  }
});

it('draws the lines of a menu as borders, which forced colors keep', async () => {
  await render(<App />);
  await button('View').click();
  const line = document.querySelector('.menu-line')!;
  expect(getComputedStyle(line).borderTopStyle).toBe('solid');
  expect(line.getBoundingClientRect().height).toBe(1);
});

it('calls the folders pane and the reading pane by one name each', async () => {
  await render(<App />);
  const title = (name: string) => pane(name)!.querySelector('.pane-title')!.textContent;
  expect(title('Folders')).toBe('Folders');
  expect(title('Reading pane')).toBe('Reading pane');
  await menu('View', 'Gmail-style');
  await button('View').click();
  expect(item('Gmail-style view')).toBeDefined();
  item('Gmail-style view').click();
  rows()[2]!.click();
  await settle();
  expect(title('Reading pane')).toBe('Reading pane');
});

it('calls the update setting Heron updates, also to reset it', async () => {
  store({ updates: 'ask' });
  await render(<App />);
  await openSettings();
  await expect.element(page.getByRole('heading', { name: 'Heron updates' })).toBeVisible();
  expect(document.querySelector('[aria-label="Reset Heron updates"]')).not.toBeNull();
});

it('calls a row a conversation', async () => {
  await render(<App />);
  expect(document.querySelector('.pane-reading')!.textContent).toContain('Choose a conversation to read it here.');
  await menu('Help', 'Keyboard shortcuts');
  const keys = document.querySelector('dialog')!.textContent;
  expect(keys).toContain('Go to the first or last conversation');
  expect(keys).toContain('Open the conversation');
});

it.each([[480, 640, 150], [480, 480, 150], [480, 640, 100]])('gives the search box a whole line of its own at %i by %i and %i percent', async (width, height, textSize) => {
  store({ textSize });
  await page.viewport(width, height);
  await render(<App />);
  const box = (at: string) => document.querySelector(at)!.getBoundingClientRect();
  const [menus, search, end] = [box('.menus'), box('.search'), box('.topbar-end')];
  expect(end.top).toBeLessThan(menus.bottom);
  expect(end.right).toBeGreaterThan(width - 16);
  expect(search.top).toBeGreaterThanOrEqual(menus.bottom);
  expect(search.width).toBeGreaterThan(width - 16);
  // The whole hint fits.
  const input = document.querySelector<HTMLInputElement>('#search')!;
  const style = getComputedStyle(input);
  const pen = document.createElement('canvas').getContext('2d')!;
  pen.font = `${style.fontSize} ${style.fontFamily}`;
  expect(pen.measureText(input.placeholder).width).toBeLessThanOrEqual(input.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight));
});

it('shows a row of the list above the reading pane at the bottom at 1280 by 600', async () => {
  store({ layout: { reading: 'bottom' } });
  await page.viewport(1280, 600);
  await render(<App />);
  expect(list().clientHeight).toBeGreaterThanOrEqual(rows()[0]!.offsetHeight);
});

it('keeps the subject in view when a message opens in a short window', async () => {
  store({ textSize: 150, layout: { view: 'single' } });
  await page.viewport(480, 480);
  await render(<App />);
  rows()[2]!.click();
  await settle();
  await settle();
  expect(document.activeElement?.classList.contains('reading-scroll')).toBe(true);
  expect(document.querySelector('.reading')!.scrollTop).toBe(0);
});

it('keeps the pattern buttons inside a narrow window, and shows a whole account name on hover', async () => {
  await page.viewport(320, 640);
  await render(<App />);
  await openSettings();
  await settle();
  for (const pattern of document.querySelectorAll('.patterns button')) expect(pattern.getBoundingClientRect().right).toBeLessThanOrEqual(320);
  const name = document.querySelector<HTMLElement>('.account-look-name')!;
  expect(name.title).toBe(name.textContent);
});

it.each([[1280, 800, false], [480, 640, true]])('shows one state in the View menu and on the top bar button at %i by %i', async (width, height, single) => {
  await page.viewport(width, height);
  await render(<App />);
  const toggle = document.querySelector('[aria-label="Gmail-style view"]')!;
  expect(toggle.getAttribute('aria-pressed')).toBe(String(single));
  await button('View').click();
  expect(item('Gmail-style view').getAttribute('aria-checked')).toBe(String(single));
  expect(item('Three panes').getAttribute('aria-checked')).toBe(String(!single));
  expect(item('Reading pane off').getAttribute('aria-checked')).toBe(String(single));
  expect(item('Reading pane at the right').getAttribute('aria-checked')).toBe(String(!single));
});

it('keeps space around a menu item whose words take two lines', async () => {
  store({ textSize: 150 });
  await page.viewport(480, 640);
  await render(<App />);
  await button('View').click();
  const entry = item('Reading pane at the bottom');
  const words = document.createRange();
  words.selectNodeContents(entry.children[1]!);
  const [box, text] = [entry.getBoundingClientRect(), words.getBoundingClientRect()];
  expect(text.top - box.top).toBeGreaterThanOrEqual(3);
  expect(box.bottom - text.bottom).toBeGreaterThanOrEqual(3);
});

it('asks nothing about Start with Windows where there is no such setting', async () => {
  await render(<App />);
  await openSettings();
  await button('Reset all settings').click();
  expect(document.querySelector('.reset-all p')!.textContent).not.toContain('Start with Windows');
});

vi.setConfig({ testTimeout: 30_000 });
