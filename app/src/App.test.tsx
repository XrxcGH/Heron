import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { App } from './App';
import { render, settle, unmount } from './test/render';

const pane = (name: string) => document.querySelector<HTMLElement>(`section[aria-label="${name}"]`);
/** The panes as they are seen: left to right, then top to bottom. */
const order = () =>
  [...document.querySelectorAll('.pane')]
    .map((element) => ({ name: element.getAttribute('aria-label'), box: element.getBoundingClientRect() }))
    .sort((a, b) => a.box.left - b.box.left || a.box.top - b.box.top)
    .map(({ name }) => name);
const list = () => document.querySelector<HTMLElement>('.message-list')!;
const focused = () => document.activeElement?.getAttribute('aria-label') ?? document.activeElement?.textContent;
const divider = (name: string) => document.querySelector<HTMLElement>(`[role="separator"][aria-label="${name}"]`)!;
const rows = () => [...document.querySelectorAll<HTMLElement>('.message-list [role="option"]')];
const store = (settings: object) => localStorage.setItem('heron.settings', JSON.stringify(settings));

async function menu(button: string, item: string) {
  await page.getByRole('button', { name: button, exact: true }).click();
  await page.getByRole('menu').getByText(item, { exact: true }).click();
  await settle();
}

function drag(element: HTMLElement, dx: number, dy = 0) {
  const { x, y } = element.getBoundingClientRect();
  const fire = (type: string, clientX: number, clientY: number) =>
    element.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId: 1, button: 0, clientX, clientY }));
  element.setPointerCapture = () => {};
  fire('pointerdown', x, y);
  fire('pointermove', x + dx / 2, y + dy / 2);
  fire('pointermove', x + dx, y + dy);
  fire('lostpointercapture', x + dx, y + dy);
}

beforeEach(async () => {
  localStorage.clear();
  await page.viewport(1280, 800);
});
afterEach(unmount);

describe('panes', () => {
  it('resizes by dragging and by keyboard', async () => {
    await render(<App />);
    drag(divider('Resize the folders'), 60);
    await settle();
    expect(pane('Folders')!.offsetWidth).toBe(224 + 60);
    divider('Resize the folders').focus();
    await userEvent.keyboard('{ArrowLeft}');
    await settle();
    expect(pane('Folders')!.offsetWidth).toBe(224 + 60 - 16);

    const before = pane('Reading pane')!.offsetWidth;
    drag(divider('Resize the reading pane'), -40);
    await settle();
    expect(pane('Reading pane')!.offsetWidth).toBe(before + 40);
  });

  it('hides a pane from its menu, and View brings it back', async () => {
    await render(<App />);
    await menu('Folders options', 'Hide folders');
    expect(order()).toEqual(['Message list', 'Reading pane']);
    await menu('View', 'Folders');
    expect(order()).toEqual(['Folders', 'Message list', 'Reading pane']);
  });

  it('moves a pane from its menu', async () => {
    await render(<App />);
    await menu('Folders options', 'Move right');
    expect(order()).toEqual(['Message list', 'Folders', 'Reading pane']);
    await menu('Folders options', 'Move right');
    expect(order()).toEqual(['Message list', 'Reading pane', 'Folders']);
  });

  it('swaps two panes by dragging a grip', async () => {
    await render(<App />);
    await userEvent.dragAndDrop(pane('Folders')!.querySelector('.grip')!, pane('Reading pane')!);
    await settle();
    expect(order()).toEqual(['Reading pane', 'Message list', 'Folders']);
  });

  it.each([
    [['nav', 'list', 'reading']],
    [['nav', 'reading', 'list']],
    [['list', 'nav', 'reading']],
    [['list', 'reading', 'nav']],
    [['reading', 'nav', 'list']],
    [['reading', 'list', 'nav']],
  ])('draws and resizes in the order %j', async (wanted) => {
    store({ layout: { order: wanted } });
    await render(<App />);
    const names = { nav: 'Folders', list: 'Message list', reading: 'Reading pane' } as Record<string, string>;
    expect(order()).toEqual(wanted.map((id) => names[id]));
    // The divider must be beside the pane it sizes, and follow the pointer.
    for (const [label, name] of [
      ['Resize the folders', 'Folders'],
      ['Resize the reading pane', 'Reading pane'],
    ] as const) {
      const box = pane(name)!.getBoundingClientRect();
      const line = divider(label).getBoundingClientRect();
      const atEnd = Math.abs(line.left - box.right) < 2;
      expect(atEnd || Math.abs(line.right - box.left) < 2).toBe(true);
      drag(divider(label), atEnd ? 20 : -20);
      await settle();
      expect(pane(name)!.offsetWidth).toBe(Math.round(box.width) + 20);
    }
  });

  it('keeps the arrangement after a restart, and Reset layout undoes it', async () => {
    await render(<App />);
    await menu('Folders options', 'Move right');
    await menu('View', 'Reading pane at the bottom');
    await render(<App />);
    expect(order()).toEqual(['Message list', 'Reading pane', 'Folders']);
    await menu('View', 'Reset layout');
    expect(order()).toEqual(['Folders', 'Message list', 'Reading pane']);
  });

  it.each([480, 640, 700, 760, 1280])('fits at %i pixels wide', async (width) => {
    store({ layout: { sizes: { nav: 420, reading: 1200 } } });
    await page.viewport(width, 640);
    await render(<App />);
    expect(document.documentElement.scrollWidth).toBe(width);
    for (const element of document.querySelectorAll('.pane, .topbar-end, .statusbar')) {
      expect(Math.round(element.getBoundingClientRect().right)).toBeLessThanOrEqual(width);
    }
    expect(pane('Message list')!.offsetWidth).toBeGreaterThanOrEqual(238);
  });

  it('opens with damaged settings', async () => {
    localStorage.setItem('heron.settings', '{"layout":{"order":[1,2],"hidden":"nav"},"density":');
    await render(<App />);
    expect(order()).toHaveLength(3);
  });
});

describe('after a change to the panes', () => {
  const STEPS: [string, string][] = [
    ['Folders options', 'Move right'],
    ['Folders options', 'Move right'],
    ['Folders options', 'Move left'],
    ['View', 'Reading pane at the bottom'],
    ['Message list options', 'Move down'],
    ['Message list options', 'Move up'],
    ['Folders options', 'Hide folders'],
    ['View', 'Folders'],
    ['View', 'Reading pane at the right'],
    ['View', 'Message list'],
    ['View', 'Message list'],
    ['View', 'Gmail-style'],
    ['View', 'Three panes'],
  ];

  it('every pane keeps a usable size, and together they fill the window', async () => {
    await render(<App />);
    for (const [button, item] of STEPS) {
      await menu(button, item);
      const boxes = [...document.querySelectorAll('.pane')].map((element) => element.getBoundingClientRect());
      for (const box of boxes) {
        expect(box.width, item).toBeGreaterThanOrEqual(180);
        expect(box.height, item).toBeGreaterThanOrEqual(140);
      }
      const main = document.querySelector('.panes')!.getBoundingClientRect();
      const area = boxes.reduce((sum, box) => sum + box.width * box.height, 0);
      expect(area / (main.width * main.height), item).toBeGreaterThan(0.99);
      if (pane('Message list')) expect(rows().length, item).toBeGreaterThan(2);
    }
  });

  it('the list keeps its place when nothing is selected', async () => {
    await render(<App />);
    list().scrollTop = 20000;
    await settle();
    for (const [button, item] of STEPS.slice(0, 9)) {
      await menu(button, item);
      expect(list().scrollTop, item).toBe(20000);
    }
  });

  it('the keyboard follows the panes as they are seen', async () => {
    store({ layout: { order: ['reading', 'list', 'nav'] } });
    await render(<App />);
    const seen: (string | null | undefined)[] = [];
    document.querySelector<HTMLElement>('[aria-label="Settings"]')!.focus();
    for (let i = 0; i < 40; i++) {
      await userEvent.keyboard('{Tab}');
      const name = document.activeElement?.closest('.pane')?.getAttribute('aria-label');
      if (name && !seen.includes(name)) seen.push(name);
    }
    expect(seen).toEqual(['Reading pane', 'Message list', 'Folders']);
  });

  it('focus stays with a moved pane, and goes to the mail from a hidden one', async () => {
    await render(<App />);
    await menu('Folders options', 'Move right');
    expect(focused()).toBe('Folders options');
    await menu('Folders options', 'Hide folders');
    expect(focused()).toBe('All inboxes, People');
    await menu('Message list options', 'Hide message list');
    expect(focused()).toBe('Show message list');
    await userEvent.keyboard('{Enter}');
    await settle();
    expect(focused()).toBe('All inboxes, People');
    await menu('Reading pane options', 'Hide reading pane');
    expect(focused()).toBe('All inboxes, People');
  });

  it('a choice that would do nothing says why', async () => {
    const stored = () => localStorage.getItem('heron.settings');
    store({ layout: { view: 'single' } });
    await render(<App />);
    const before = stored();
    await page.getByRole('button', { name: 'Message list options' }).click();
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((element) => element.textContent!.includes('Hide message list'))!;
    item.click();
    await settle();
    expect(stored()).toBe(before);
    expect(item.textContent).toContain('Three panes only');
    await page.viewport(480, 640);
    store({});
    await render(<App />);
    await page.getByRole('button', { name: 'View', exact: true }).click();
    expect(document.querySelector('[role="menu"]')!.textContent).toContain('Needs a larger window');
  });
});

describe('a very small window', () => {
  it('shows the folders in place of the mail, and goes back with a folder', async () => {
    await page.viewport(320, 640);
    await render(<App />);
    expect(order()).toEqual(['Message list']);
    await page.getByRole('button', { name: 'Folders', exact: true }).click();
    await settle();
    expect(order()).toEqual(['Folders']);
    expect(document.activeElement?.getAttribute('aria-current')).toBe('page');
    await page.getByRole('button', { name: 'All archive' }).click();
    await settle();
    expect(order()).toEqual(['Message list']);
    expect(focused()).toBe('All archive');
    rows()[0]!.click();
    await settle();
    expect(order()).toEqual(['Reading pane']);
  });
});

describe('reading', () => {
  const openInSingle = async () => {
    store({ layout: { view: 'single' } });
    await render(<App />);
    rows()[2]!.click();
    await settle();
  };

  it('focuses a message that opens in place of the list', async () => {
    await openInSingle();
    expect(focused()).toBe('Conversation');
  });

  it('keeps the message open when Escape closes a dialog, and closes it on another tab', async () => {
    await openInSingle();
    await menu('Help', 'Keyboard shortcuts');
    await userEvent.keyboard('{Escape}');
    await settle();
    expect(document.querySelector('dialog')).toBeNull();
    expect(pane('Reading pane')).not.toBeNull();
    await userEvent.keyboard('{Escape}');
    await settle();
    expect(pane('Reading pane')).toBeNull();
    rows()[2]!.click();
    await settle();
    await page.getByRole('button', { name: 'Back to list' }).click();
    await page.getByRole('tab', { name: /Updates/ }).click();
    await page.getByRole('tab', { name: /People/ }).click();
    expect(pane('Reading pane')).toBeNull();
  });

  it('does not reopen a message after a visit to another tab in three panes', async () => {
    await render(<App />);
    rows()[2]!.click();
    await page.getByRole('tab', { name: /Updates/ }).click();
    await page.getByRole('tab', { name: /People/ }).click();
    await page.getByRole('button', { name: 'Gmail-style view' }).click();
    await settle();
    expect(pane('Message list')).not.toBeNull();
  });

  it('keeps every date inside its message', async () => {
    for (const [width, textSize] of [[480, 100], [480, 150], [1280, 150]] as const) {
      store({ textSize, layout: { sizes: { reading: 280 } } });
      await page.viewport(width, 640);
      await render(<App />);
      rows().find((row) => row.querySelector('.row-count'))!.click();
      await settle();
      const heads = [...document.querySelectorAll<HTMLElement>('.message-head')];
      expect(heads.length).toBeGreaterThan(1);
      for (const head of heads) {
        const date = head.querySelector('.message-date')!.getBoundingClientRect();
        expect(date.right).toBeLessThanOrEqual(head.getBoundingClientRect().right);
        expect(date.bottom).toBeLessThanOrEqual(head.getBoundingClientRect().bottom);
      }
    }
  });

  it('shows the day instead of the time once midnight has passed', async () => {
    vi.useFakeTimers({ toFake: ['Date', 'setTimeout', 'clearTimeout'], now: new Date(2026, 5, 10, 23, 50) });
    try {
      await render(<App />);
      const date = () => document.querySelector('.row-date')!.textContent;
      expect(date()).toMatch(/[AP]M$/);
      vi.advanceTimersByTime(20 * 60_000);
      await settle();
      expect(date()).toBe('Jun 10');
    } finally {
      vi.useRealTimers();
    }
  });

  it('opens the newest message at the bottom and collapses read ones', async () => {
    await render(<App />);
    const row = rows().find((r) => !r.classList.contains('unread') && r.querySelector('.row-count'))!;
    row.click();
    await settle();
    const open = [...document.querySelectorAll('.message-head')].map((head) => head.getAttribute('aria-expanded'));
    expect(open.length).toBeGreaterThan(1);
    expect(open.at(-1)).toBe('true');
    expect(open.slice(0, -1)).not.toContain('true');
  });

  it('marks a message read once it shows', async () => {
    await render(<App />);
    const row = rows().find((r) => r.classList.contains('unread'))!;
    row.click();
    await settle();
    expect(rows().find((r) => r.id === row.id)!.classList.contains('unread')).toBe(false);
  });

  it('shows the message in place of the list in Gmail-style view, and goes back to the same row', async () => {
    await render(<App />);
    await page.getByRole('button', { name: 'Gmail-style view' }).click();
    const target = rows()[4]!.id;
    rows()[4]!.click();
    await settle();
    expect(order()).toEqual(['Folders', 'Reading pane']);
    await page.getByRole('button', { name: 'Back to list' }).click();
    await settle();
    expect(order()).toEqual(['Folders', 'Message list']);
    expect(document.activeElement?.getAttribute('role')).toBe('listbox');
    expect(document.querySelector('.message-list [aria-selected="true"]')?.getAttribute('aria-posinset')).toBe('5');
    expect(target).toBeTruthy();
  });

  it('switches folder and tab', async () => {
    await render(<App />);
    await page.getByRole('tab', { name: /Newsletters/ }).click();
    expect(page.getByRole('listbox', { name: 'All inboxes, Newsletters' }).query()).not.toBeNull();
    await page.getByRole('button', { name: 'All archive' }).click();
    expect(page.getByRole('listbox', { name: 'All archive' }).query()).not.toBeNull();
    expect(document.querySelector('[role="tablist"]')).toBeNull();
  });
});

describe('search box', () => {
  it('runs a setting, and goes to a folder', async () => {
    await render(<App />);
    await userEvent.keyboard('{Control>}f{/Control}');
    await userEvent.keyboard('mode dark{Enter}');
    await settle();
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    await userEvent.keyboard('{Control>}f{/Control}');
    await userEvent.keyboard('archive home{Enter}');
    await settle();
    expect(page.getByRole('heading', { name: 'Archive, Home' }).query()).not.toBeNull();
  });

  it('says when nothing matches', async () => {
    await render(<App />);
    await page.getByRole('combobox').fill('zebra');
    expect(document.querySelector('.search-results')!.textContent).toContain('No command, setting, or folder matches.');
    expect(document.querySelector('.search-results')!.textContent).toContain('Message search arrives in Stage 4.');
  });
});

describe('focus and settings', () => {
  it('finds every setting, goes to it, and gives focus back', async () => {
    await render(<App />);
    for (const [words, name] of [['text size', '100%'], ['accent', 'Ink'], ['typeface', 'Easy to read'], ['corners', 'Soft'], ['pattern', 'Solid'], ['sample', '2,000']]) {
      await page.getByRole('combobox').click();
      await userEvent.keyboard(`${words}{Enter}`);
      await settle();
      const at = document.activeElement!;
      expect(at.getAttribute('aria-label') ?? at.closest('label')?.textContent, words).toContain(name);
    }
    await page.getByRole('button', { name: 'Back to mail' }).click();
    await settle();
    expect(document.activeElement).not.toBe(document.body);
    await page.getByRole('combobox').fill('about');
    expect(document.querySelector('.search-results')!.textContent).toContain('About Heron');
  });

  it('gives focus back after Settings and after a command', async () => {
    await render(<App />);
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('button', { name: 'Back to mail' }).click();
    await settle();
    expect(focused()).toBe('Settings');
    list().focus();
    await userEvent.keyboard('{Control>}f{/Control}density roomy{Enter}');
    await settle();
    expect(focused()).toBe('All inboxes, People');
    await userEvent.keyboard('{Control>}f{/Control}archive home{Enter}');
    await settle();
    expect(focused()).toBe('Archive, Home');
  });

  it('keeps focus when a setting is reset', async () => {
    store({ density: 'roomy' });
    await render(<App />);
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('button', { name: 'Reset density' }).click();
    expect(document.activeElement?.closest('label')?.textContent).toBe('Comfortable');
    await page.getByRole('button', { name: 'Reset all settings' }).click();
    expect(focused()).toBe('Keep them');
    await userEvent.keyboard('{Enter}');
    expect(focused()).toBe('Reset all settings');
  });

  it('keeps accounts closed after a visit to Settings, and takes changes from another window', async () => {
    await render(<App />);
    const account = () => document.querySelector('.nav-account button')!;
    (account() as HTMLElement).click();
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('button', { name: 'Back to mail' }).click();
    expect(account().getAttribute('aria-expanded')).toBe('false');
    store({ density: 'roomy' });
    window.dispatchEvent(new StorageEvent('storage', { key: 'heron.settings' }));
    await settle();
    expect(rows()[0]!.offsetHeight).toBe(100);
  });
});

describe('settings', () => {
  const openSettings = () => page.getByRole('button', { name: 'Settings', exact: true }).click();

  it('changes the accent, text size, corners, and an account mark', async () => {
    await render(<App />);
    const root = document.documentElement;
    const before = getComputedStyle(root).getPropertyValue('--accent');
    await openSettings();
    await page.getByRole('button', { name: 'Plum' }).click();
    await page.getByRole('radio', { name: '150%' }).click({ force: true });
    await page.getByRole('radio', { name: 'Square' }).click({ force: true });
    await page.getByRole('group', { name: 'Pattern for Home' }).getByRole('button', { name: 'Thin line' }).click();
    expect(getComputedStyle(root).getPropertyValue('--accent')).not.toBe(before);
    expect(root.getAttribute('data-corners')).toBe('square');
    await page.getByRole('button', { name: 'Back to mail' }).click();
    await settle();
    expect(document.querySelector('.edge.pattern-8')).not.toBeNull();
    expect(parseFloat(getComputedStyle(rows()[0]!).fontSize)).toBe(21);
  });

  it.each([90, 100, 110, 125, 150])('never clips a row at %i percent text', async (textSize) => {
    for (const density of ['compact', 'roomy']) {
      for (const view of ['panes', 'single']) {
        store({ textSize, density, layout: { view } });
        await render(<App />);
        for (const row of rows().slice(0, 6)) {
          const box = row.getBoundingClientRect();
          for (const part of row.querySelectorAll('.cut, .row-date')) {
            const text = part.getBoundingClientRect();
            expect(text.top).toBeGreaterThanOrEqual(box.top);
            expect(text.bottom).toBeLessThanOrEqual(box.bottom);
          }
        }
      }
    }
  });

  it('fits every inbox tab, at each text size and typeface', async () => {
    for (const textSize of [90, 100, 125, 150]) {
      for (const font of ['hyperlegible', 'system', 'serif']) {
        store({ textSize, font });
        await render(<App />);
        await document.fonts.ready;
        for (const width of [1280, 480]) {
          await page.viewport(width, 640);
          await settle();
          const tabs = document.querySelector('.tabs')!;
          expect(tabs.scrollWidth, `${font} ${textSize} ${width}`).toBeLessThanOrEqual(tabs.clientWidth);
          for (const head of document.querySelectorAll('.pane-head')) expect(head.scrollWidth, `${width}`).toBeLessThanOrEqual(head.clientWidth);
          for (const row of rows()) {
            const parts = [...row.querySelectorAll('.row-from, .row-count, .row-marks')].map((part) => part.getBoundingClientRect());
            parts.slice(1).forEach((part, index) => expect(part.left, row.textContent).toBeGreaterThanOrEqual(parts[index]!.right));
          }
        }
      }
    }
  });

  it.each([
    [1280, 800, 100],
    [480, 480, 150],
    [640, 400, 150],
  ])('keeps every open menu inside a window of %i by %i at %i percent text', async (width, height, textSize) => {
    store({ textSize, layout: { sizes: { nav: 180 } } });
    await page.viewport(width, height);
    await render(<App />);
    const buttons = [...document.querySelectorAll<HTMLElement>('[aria-haspopup="menu"]')];
    expect(buttons.length).toBeGreaterThan(4);
    for (const button of buttons) {
      button.click();
      await settle();
      const menu = document.querySelector('[role="menu"]')!;
      const box = menu.getBoundingClientRect();
      expect(box.left, button.title).toBeGreaterThanOrEqual(0);
      expect(box.right, button.title).toBeLessThanOrEqual(innerWidth);
      expect(box.top, button.title).toBeGreaterThanOrEqual(0);
      expect(box.bottom, button.title).toBeLessThanOrEqual(innerHeight);
      expect(menu.scrollWidth, button.title).toBeLessThanOrEqual(menu.clientWidth);
      button.click();
      await settle();
    }
    await page.getByRole('combobox').fill('arch');
    await settle();
    for (const title of document.querySelectorAll('.search-result .cut')) expect(title.scrollWidth).toBeLessThanOrEqual(title.clientWidth);
    expect(document.querySelector('.search-results')!.getBoundingClientRect().right).toBeLessThanOrEqual(innerWidth);
  });

  it('gives focus back after the help dialog, and has one main heading', async () => {
    await render(<App />);
    const help = page.getByRole('button', { name: 'Help', exact: true });
    await help.click();
    await page.getByRole('menuitem', { name: 'About Heron' }).click();
    await page.getByRole('button', { name: 'Close' }).click();
    await settle();
    expect(document.activeElement).toBe(help.element());
    expect(document.querySelectorAll('h1')).toHaveLength(1);
  });

  it('hides a tab, and resets one setting or all of them', async () => {
    await render(<App />);
    await openSettings();
    await page.getByRole('checkbox', { name: 'Updates' }).click();
    await page.getByRole('radio', { name: 'Round' }).click({ force: true });
    await page.getByRole('button', { name: 'Reset corners' }).click();
    expect(JSON.parse(localStorage.getItem('heron.settings')!)).toMatchObject({ corners: 'soft', hiddenTabs: ['updates'] });
    await page.getByRole('button', { name: 'Back to mail' }).click();
    expect(page.getByRole('tab').elements()).toHaveLength(3);
    await openSettings();
    await page.getByRole('button', { name: 'Reset all settings' }).click();
    await page.getByRole('button', { name: 'Reset all settings' }).click();
    await page.getByRole('button', { name: 'Back to mail' }).click();
    expect(page.getByRole('tab').elements()).toHaveLength(4);
  });

  it('applies a change at once and remembers it', async () => {
    await render(<App />);
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('radio', { name: 'Dark' }).click({ force: true });
    await page.getByRole('radio', { name: 'Roomy' }).click({ force: true });
    await settle();
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    expect(JSON.parse(localStorage.getItem('heron.settings')!)).toMatchObject({ mode: 'dark', density: 'roomy' });
    await page.getByRole('button', { name: 'Back to mail' }).click();
    await settle();
    expect(rows()[0]!.offsetHeight).toBe(100);
  });
});
