import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cdp, page, userEvent } from 'vitest/browser';
import { App } from './App';
import { sampleMail } from './mail/sample';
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
    ['View', 'Gmail-style view'],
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
    await page.getByRole('button', { name: 'All archived' }).click();
    await settle();
    expect(order()).toEqual(['Message list']);
    expect(focused()).toBe('All archived');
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
    await page.getByRole('button', { name: 'All archived' }).click();
    expect(page.getByRole('listbox', { name: 'All archived' }).query()).not.toBeNull();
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

  it('has no check for new mail in a plain browser, and leaves F5 to it', async () => {
    await render(<App />);
    await page.getByRole('combobox').fill('check for new mail');
    expect(document.querySelector('.search-results')!.textContent).not.toContain('Check for new mail');
    const pressed = new KeyboardEvent('keydown', { key: 'F5', bubbles: true, cancelable: true });
    document.body.dispatchEvent(pressed);
    expect(pressed.defaultPrevented).toBe(false);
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

  it('leaves room for the sender, whatever the time and the account are', async () => {
    await page.viewport(1093, 614);
    await render(<App />);
    const spacing = document.head.appendChild(document.createElement('style'));
    spacing.textContent = '* { letter-spacing: 0.12em !important; word-spacing: 0.16em !important }';
    try {
      for (const [row, date] of rows().flatMap((row) => [[row, '12:58 PM'], [row, 'Dec 28, 2025']] as const)) {
        row.querySelector('.row-date')!.textContent = date;
        const count = row.querySelector('.row-count');
        if (count) count.firstChild!.textContent = '128';
        row.querySelector('.row-account')!.textContent = 'Garden club';
        const sender = row.querySelector<HTMLElement>('.row-from')!;
        expect(sender.offsetWidth, row.textContent!).toBeGreaterThanOrEqual(3 * parseFloat(getComputedStyle(sender).fontSize));
        const marks = row.querySelector('.row-marks')!;
        expect(marks.scrollWidth, row.textContent!).toBeLessThanOrEqual(marks.clientWidth);
        expect(marks.getBoundingClientRect().right).toBeLessThanOrEqual(row.getBoundingClientRect().right);
        if (count) expect(count.getBoundingClientRect().right, row.textContent!).toBeLessThanOrEqual(marks.getBoundingClientRect().left);
      }
    } finally {
      spacing.remove();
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

const row = (words: string) => [...document.querySelectorAll<HTMLElement>('[role="menu"] button')].find((item) => item.textContent!.includes(words))!;
async function search(words: string) {
  await userEvent.keyboard(`{Control>}f{/Control}${words}{Enter}`);
  await settle();
  await settle();
}
/** Checks that no part of a row in Gmail-style view covers another. */
function expectApart(row: HTMLElement) {
  const parts = ['.row-from', '.row-count', '.row-subject', '.row-snippet'].map((at) => row.querySelector(at)).filter((part) => part !== null);
  // The marks can be wider than the box around them, so each is measured.
  const marks = [...row.querySelectorAll('.row-marks > :not(.sr-only)')];
  const boxes = [...parts, ...marks].map((part) => part.getBoundingClientRect());
  const edge = row.getBoundingClientRect().right;
  boxes.forEach((a, index) => {
    expect(a.right).toBeLessThanOrEqual(edge);
    for (const b of boxes.slice(index + 1)) expect(a.right <= b.left + 0.5 || b.right <= a.left + 0.5 || a.bottom <= b.top + 1 || b.bottom <= a.top + 1, row.textContent!).toBe(true);
  });
  expect(row.querySelector<HTMLElement>('.row-subject')!.offsetWidth).toBeGreaterThan(80);
}
async function resize(width: number, height = 800) {
  await page.viewport(width, height);
  await settle();
  await settle();
}
/** Asks the browser itself, for what a page cannot change. */
const browser = (method: string, params: object) => (cdp() as unknown as { send(method: string, params: object): Promise<unknown> }).send(method, params);

describe('room for the panes', () => {
  it('offers each place for the reading pane only where it fits', async () => {
    await page.viewport(650, 800);
    store({ layout: { reading: 'bottom' } });
    await render(<App />);
    expect(order()).toHaveLength(3);
    await page.getByRole('button', { name: 'View', exact: true }).click();
    expect(row('at the right').getAttribute('aria-disabled')).toBe('true');
    expect(row('at the bottom').getAttribute('aria-disabled')).toBeNull();
    store({});
    await render(<App />);
    expect(order()).toHaveLength(2);
    await menu('View', 'Reading pane at the bottom');
    expect(order()).toHaveLength(3);
  });

  it('puts the reading pane after the list when a place is chosen', async () => {
    await render(<App />);
    await menu('Reading pane options', 'Move left');
    await page.getByRole('button', { name: 'View', exact: true }).click();
    expect(row('at the right').getAttribute('aria-checked')).toBe('false');
    row('at the bottom').click();
    await settle();
    expect(order()).toEqual(['Folders', 'Message list', 'Reading pane']);
  });

  it('measures the window while Settings is open', async () => {
    await page.viewport(600, 800);
    await render(<App />);
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    expect(document.querySelector('[aria-label="Gmail-style view"]')!.getAttribute('aria-disabled')).toBe('true');
    await resize(1280);
    expect(document.querySelector('[aria-label="Gmail-style view"]')!.getAttribute('aria-disabled')).toBeNull();
  });

  it('puts the folders away when the window grows', async () => {
    store({ textSize: 150 });
    await page.viewport(480, 800);
    await render(<App />);
    await page.getByRole('button', { name: 'Folders', exact: true }).click();
    await resize(1200);
    await resize(480);
    expect(order()).toEqual(['Message list']);
  });

  it('keeps to the limits of the window when it changes in the middle of a drag', async () => {
    await render(<App />);
    const line = divider('Resize the reading pane');
    line.setPointerCapture = () => {};
    const { x, y } = line.getBoundingClientRect();
    const fire = (type: string, clientX: number) => line.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerId: 1, button: 0, clientX, clientY: y }));
    fire('pointerdown', x);
    fire('pointermove', x - 10);
    await resize(1000);
    fire('pointermove', x - 600);
    fire('lostpointercapture', x - 600);
    await settle();
    expect(JSON.parse(localStorage.getItem('heron.settings')!).layout.sizes.reading).toBe(pane('Reading pane')!.offsetWidth);
  });

  it('stores no more than a divider can show', async () => {
    await render(<App />);
    const line = divider('Resize the reading pane');
    line.focus();
    await userEvent.keyboard('{End}');
    await settle();
    expect(line.getAttribute('aria-valuenow')).toBe(line.getAttribute('aria-valuemax'));
    const width = pane('Reading pane')!.offsetWidth;
    await resize(1920);
    expect(pane('Reading pane')!.offsetWidth).toBe(width);
  });
});

describe('focus is never lost', () => {
  it.each([
    ['.nav [aria-current]', 'show or hide folders'],
    ['.message-list', 'show or hide the message list'],
    ['.reading-scroll', 'gmail'],
  ])('after a command removes %s', async (place, command) => {
    await render(<App />);
    list().focus();
    await userEvent.keyboard('{ArrowDown}');
    document.querySelector<HTMLElement>(place)!.focus();
    // In the reading pane, Ctrl+F looks in the conversation, so the search box is reached by itself.
    if (place === '.reading-scroll') {
      document.getElementById('search')!.focus();
      await userEvent.keyboard(`${command}{Enter}`);
      await settle();
      await settle();
    } else await search(command);
    expect(document.querySelector(place)).toBeNull();
    expect(document.activeElement).not.toBe(document.body);
  });

  it('after a command leaves Settings', async () => {
    await render(<App />);
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    document.querySelector<HTMLElement>('.settings-find')!.focus();
    await search('three panes');
    expect(focused()).toBe('All inboxes, People');
  });

  it.each([
    ['.message-list', true, 100, 1280, 650],
    ['.reading-scroll', false, 100, 1280, 650],
    ['.nav [aria-current]', false, 150, 1000, 600],
  ])('when the window folds %s', async (place, click, textSize, from, to) => {
    store({ textSize });
    await page.viewport(from, 800);
    await render(<App />);
    if (click) rows()[2]!.click();
    list().focus();
    if (!click) await userEvent.keyboard('{ArrowDown}');
    document.querySelector<HTMLElement>(place)!.focus();
    await resize(to);
    expect(document.querySelector(place)).toBeNull();
    expect(document.activeElement).not.toBe(document.body);
  });

  it('but a new window takes no focus', async () => {
    await render(<App />);
    expect(document.activeElement).toBe(document.body);
  });
});

describe('what a row says', () => {
  it('still says unread when the keyboard reaches a message', async () => {
    await render(<App />);
    const at = rows().findIndex((r) => r.classList.contains('unread'));
    list().focus();
    for (let i = 0; i <= at; i++) await userEvent.keyboard('{ArrowDown}');
    await settle();
    const active = () => document.getElementById(list().getAttribute('aria-activedescendant')!)!;
    const id = active().id;
    expect(active().classList.contains('unread')).toBe(false);
    expect(active().textContent).toMatch(/^Unread, /);
    await userEvent.keyboard('{ArrowDown}');
    await settle();
    expect(document.getElementById(id)!.textContent).not.toMatch(/^Unread, /);
  });

  it('stops saying unread once the conversation has left the screen', async () => {
    await render(<App />);
    const words = rows().find((r) => r.classList.contains('unread'))!;
    const id = words.id;
    words.click();
    await settle();
    expect(document.getElementById(id)!.textContent).toMatch(/^Unread, /);
    for (const tab of ['updates', 'people']) {
      document.querySelector<HTMLElement>(`.tab-${tab}`)!.click();
      await settle();
    }
    expect(document.querySelector('.row[aria-selected="true"]')!.id).toBe(id);
    expect(document.getElementById(id)!.textContent).not.toMatch(/^Unread, /);
  });

  it.each([[1280, 800, 100], [1000, 640, 100], [480, 480, 100], [1000, 640, 150]])('shows the account at %i by %i and %i percent', async (width, height, textSize) => {
    store({ textSize });
    await page.viewport(width, height);
    await render(<App />);
    for (const r of rows()) expect(r.querySelector<HTMLElement>('.tile')!.offsetWidth).toBeGreaterThanOrEqual(18);
  });

  it('names the recipient in Sent and Drafts', async () => {
    await render(<App />);
    for (const name of ['All sent', 'All drafts']) {
      await page.getByRole('button', { name }).click();
      await settle();
      const names = rows().map((r) => r.querySelector('.row-from')!.textContent!);
      expect(names.every((n) => /^To /.test(n) && !n.includes('Sam Rivera')), name).toBe(true);
    }
  });

  it('counts unread conversations once each, and one less after reading', async () => {
    await render(<App />);
    const count = (at: string) => parseInt(document.querySelector(`${at} .count, ${at} .nav-count`)!.textContent!.replace(',', ''));
    const inbox = count('.nav-item[aria-current]');
    const tab = count('.tabs [aria-selected="true"]');
    const box = sampleMail(2_000, Date.now()).conversations.filter((c) => c.folder === 'inbox' && c.messages.some((m) => !m.read));
    expect(inbox).toBe(box.length);
    expect(tab).toBe(box.filter((c) => c.tab === 'people').length);
    rows().find((r) => r.classList.contains('unread'))!.click();
    await settle();
    expect(count('.nav-item[aria-current]')).toBe(inbox - 1);
    expect(count('.tabs [aria-selected="true"]')).toBe(tab - 1);
  });
});

describe('small windows', () => {
  it.each([[1000, 640, 150], [480, 480, 100]])('shows the subject and the pane title at %i by %i and %i percent', async (width, height, textSize) => {
    store({ textSize });
    await page.viewport(width, height);
    await render(<App />);
    rows().find((r) => r.textContent!.includes('Lunch on Friday?'))!.click();
    await settle();
    const subject = document.querySelector('.reading-subject')!.getBoundingClientRect();
    expect(subject.top).toBeGreaterThanOrEqual(document.querySelector('.pane-reading .pane-head')!.getBoundingClientRect().bottom);
    expect(subject.bottom).toBeLessThan(document.querySelector('.reading-scroll')!.getBoundingClientRect().top + 1);
    const title = document.querySelector('.pane-reading .pane-title')!;
    expect(title.scrollWidth).toBeLessThanOrEqual(title.clientWidth);
  });

  it.each([
    [840, 640, 150, 'right'],
    [900, 600, 150, 'right'],
    [1280, 800, 100, 'bottom'],
    [1280, 800, 150, 'bottom'],
  ])('leaves room for the message at %i by %i, %i percent, and the pane at the %s', async (width, height, textSize, reading) => {
    store({ textSize, layout: { reading, sizes: { nav: 224, reading: 280, readingHeight: 160 } } });
    await page.viewport(width, height);
    await render(<App />);
    rows().find((r) => r.textContent!.includes('Draft of the annual report'))!.click();
    await settle();
    const all = document.querySelector<HTMLElement>('.reading')!;
    const bottom = pane('Reading pane')!.getBoundingClientRect().bottom;
    const scroll = document.querySelector('.reading-scroll')!.getBoundingClientRect();
    expect(scroll.height).toBeGreaterThanOrEqual((65 * textSize) / 100);
    if (reading === 'bottom') expect(document.querySelector('.message-body p:nth-child(2)')!.getBoundingClientRect().bottom).toBeLessThanOrEqual(scroll.bottom);
    expect(all.getBoundingClientRect().bottom).toBeLessThanOrEqual(bottom + 0.5);
    all.scrollTop = all.scrollHeight;
    expect(document.querySelector('.reading-actions')!.getBoundingClientRect().bottom).toBeLessThanOrEqual(bottom + 0.5);
  });

  it('shows the rest of a long subject with the keyboard', async () => {
    store({ textSize: 150, layout: { sizes: { nav: 224, reading: 1200, readingHeight: 380 } } });
    await page.viewport(900, 600);
    await render(<App />);
    rows().find((r) => r.textContent!.includes('Lunch on Friday?'))!.click();
    await settle();
    expect(document.querySelector('.reading-heading button')).toBeNull();
    rows().find((r) => r.textContent!.includes('Draft of the annual report'))!.click();
    await settle();
    await settle();
    const subject = document.querySelector('.reading-subject')!;
    expect(subject.scrollWidth).toBeGreaterThan(subject.clientWidth);
    document.querySelector<HTMLElement>('.reading-heading button')!.focus();
    await userEvent.keyboard('{Enter}');
    await settle();
    expect(subject.scrollWidth).toBeLessThanOrEqual(subject.clientWidth);
    expect(focused()).toBe('Show less of the subject');
    await userEvent.keyboard('{Enter}');
    await settle();
    expect(focused()).toBe('Show the whole subject');
    // With more room, the button goes away, but focus stays in the message.
    await userEvent.keyboard('{Enter}');
    await resize(1920, 1100);
    await userEvent.keyboard('{Enter}');
    await settle();
    expect(document.querySelector('.reading-heading button')).toBeNull();
    expect(focused()).toBe('Conversation');
  });

  it.each([[1280, 100], [1920, 100], [1920, 150]])('lines up the account with the messages at %i pixels and %i percent', async (width, textSize) => {
    store({ textSize, layout: { reading: 'bottom' } });
    await page.viewport(width, 800);
    await render(<App />);
    rows().find((r) => r.textContent!.includes('Lunch on Friday?'))!.click();
    await settle();
    const right = (at: string) => document.querySelector(at)!.getBoundingClientRect().right;
    expect(Math.abs(right('.reading-account') - right('.message'))).toBeLessThanOrEqual(1);
  });

  it.each([[1000, 150], [1280, 150], [1600, 150], [950, 100], [1000, 100], [1280, 100], [901, 90]])('draws nothing over the text of a row in Gmail-style view at %i pixels and %i percent', async (width, textSize) => {
    store({ textSize, layout: { view: 'single' } });
    await page.viewport(width, 700);
    await render(<App />);
    for (const row of rows()) expectApart(row);
  });

  it('draws nothing over the preview when every mark shows and the date has a year', async () => {
    vi.useFakeTimers({ toFake: ['Date'], now: new Date(2027, 0, 5, 12) });
    try {
      store({ layout: { view: 'single' } });
      await page.viewport(985, 700);
      await render(<App />);
      let full = 0;
      for (let top = 0; top < list().scrollHeight; top += list().clientHeight) {
        list().scrollTop = top;
        await settle();
        for (const row of rows()) {
          expectApart(row);
          if (row.querySelector('.row-star') && /Has attachment.*, 2026/.test(row.textContent!)) full++;
        }
      }
      expect(document.querySelector('.message-list.wide')).not.toBeNull();
      expect(full).toBeGreaterThan(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(['Lunch on Friday?', 'Draft of the annual report'])('shows the subject and the message in the smallest window and pane: %s', async (words) => {
    store({ layout: { reading: 'bottom', sizes: { nav: 224, reading: 550, readingHeight: 240 } } });
    await page.viewport(480, 480);
    await render(<App />);
    rows().find((r) => r.textContent!.includes(words))!.click();
    await settle();
    const box = document.querySelector('.reading')!.getBoundingClientRect();
    const text = document.createRange();
    text.selectNodeContents([...document.querySelectorAll('.message:last-child .message-body p:not(.message-to)')][0]!);
    const line = text.getClientRects()[0]!;
    expect(line.bottom).toBeLessThanOrEqual(Math.min(box.bottom, document.querySelector('.reading-scroll')!.getBoundingClientRect().bottom));
    expect(document.querySelector('.reading-subject')!.getBoundingClientRect().top).toBeGreaterThanOrEqual(box.top);
  });

  it.each(['hyperlegible', 'system', 'serif'].flatMap((font) => [90, 100, 125, 150].map((textSize) => [font, textSize] as const)))('cuts a subject between its lines in %s at %i percent', async (font, textSize) => {
    store({ font, textSize });
    await page.viewport(1280, 1100);
    await render(<App />);
    await document.fonts.ready;
    rows()[0]!.click();
    await settle();
    const subject = document.querySelector<HTMLElement>('.reading-subject')!;
    const style = getComputedStyle(subject);
    const pen = document.createElement('canvas').getContext('2d')!;
    pen.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    const { fontBoundingBoxAscent: up, fontBoundingBoxDescent: down, actualBoundingBoxAscent: tall, actualBoundingBoxDescent: tail } = pen.measureText('Édgjpqy');
    const space = (parseFloat(style.lineHeight) - up - down) / 2;
    // Tails end inside the last line, and the tallest letters of the next line start below the edge.
    expect(space + down).toBeGreaterThanOrEqual(tail);
    expect(space + up - tall).toBeGreaterThanOrEqual(parseFloat(style.paddingBottom));
  });

  it('shows a short subject whole in a narrow, short pane', async () => {
    store({ textSize: 150 });
    await page.viewport(900, 600);
    await render(<App />);
    rows().find((r) => r.textContent!.includes('Lunch on Friday?'))!.click();
    await settle();
    const subject = document.querySelector('.reading-subject')!;
    expect(subject.scrollWidth).toBeLessThanOrEqual(subject.clientWidth);
  });

  it.each([[480, 480], [700, 480]])('opens Keyboard shortcuts at the top at %i by %i', async (width, height) => {
    store({ textSize: 150 });
    await page.viewport(width, height);
    await render(<App />);
    await menu('Help', 'Keyboard shortcuts');
    const dialog = document.querySelector('dialog')!.getBoundingClientRect();
    const [title, close] = ['h2', 'dialog .btn'].map((at) => document.querySelector(at === 'h2' ? 'dialog h2' : at)!.getBoundingClientRect());
    expect(title!.top).toBeGreaterThanOrEqual(dialog.top);
    expect(close!.bottom).toBeLessThanOrEqual(dialog.bottom);
    expect(document.querySelector('.dialog-body')!.scrollTop).toBe(0);
  });

  it.each([[2560, 100], [1920, 100], [1280, 100], [1000, 100], [1280, 150]])('centers the search box at %i pixels and %i percent', async (width, textSize) => {
    store({ textSize });
    await page.viewport(width, 800);
    await render(<App />);
    const box = document.querySelector('.search')!.getBoundingClientRect();
    expect(Math.abs((box.left + box.right) / 2 - width / 2)).toBeLessThanOrEqual(1);
    expect(box.width).toBeGreaterThan(200);
  });
});

describe('the computer changes', () => {
  it('follows the system between light and dark', async () => {
    const set = (value: string) => browser('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value }] });
    try {
      await set('light');
      await render(<App />);
      expect(document.documentElement.getAttribute('data-theme')).toBe('light');
      await set('dark');
      await vi.waitFor(() => expect(document.documentElement.getAttribute('data-theme')).toBe('dark'));
    } finally {
      await set('');
    }
  });

  it('shows times in a new time zone once the window is looked at', async () => {
    const set = (timezoneId: string) => browser('Emulation.setTimezoneOverride', { timezoneId });
    try {
      await set('America/Los_Angeles');
      window.dispatchEvent(new Event('focus'));
      await render(<App />);
      rows()[0]!.click();
      await settle();
      const time = () => document.querySelector('.message:last-child .message-date')!.textContent;
      const before = time();
      await set('Asia/Tokyo');
      window.dispatchEvent(new Event('focus'));
      await settle();
      expect(time()).not.toBe(before);
    } finally {
      await set('');
      window.dispatchEvent(new Event('focus'));
    }
  });
});

describe('details in Settings', () => {
  const openSettings = () => page.getByRole('button', { name: 'Settings', exact: true }).click();

  it('announces that no setting matches', async () => {
    await render(<App />);
    await openSettings();
    const status = document.querySelector('.settings [role="status"]')!;
    expect(status.textContent).toBe('');
    await page.getByRole('textbox', { name: 'Find a setting' }).fill('zzzz');
    expect(status.isConnected).toBe(true);
    expect(status.textContent).toContain('No setting matches');
  });

  it('shows that an accent of your own is in use', async () => {
    store({ accent: '#00ff66' });
    await render(<App />);
    await openSettings();
    expect(document.querySelector('.own-color.chosen')!.textContent).toContain('in use');
    await page.getByRole('button', { name: 'Ink' }).click();
    expect(document.querySelector('.own-color.chosen')).toBeNull();
  });

  it('shows focus on an accent of your own', async () => {
    store({ accent: '#7a0019' });
    await render(<App />);
    await openSettings();
    const input = document.querySelector<HTMLElement>('.own-color input')!;
    const before = getComputedStyle(input).boxShadow;
    [...document.querySelectorAll<HTMLElement>('.colors .color')].at(-1)!.focus();
    await userEvent.keyboard('{Tab}');
    expect(document.activeElement).toBe(input);
    // Wider than the ring of the chosen color, which reaches 5 pixels out.
    expect(getComputedStyle(input).boxShadow).toContain('0px 0px 0px 9px');
    expect(before).not.toContain('9px');
  });

  it('stores hidden tabs in one order', async () => {
    await render(<App />);
    await openSettings();
    await page.getByRole('checkbox', { name: 'Promotions' }).click();
    await page.getByRole('checkbox', { name: 'Updates' }).click();
    expect(JSON.parse(localStorage.getItem('heron.settings')!).hiddenTabs).toEqual(['updates', 'promotions']);
  });

  it('draws each pattern sample like the edge it stands for', async () => {
    await render(<App />);
    const width = document.querySelector<HTMLElement>('.edge')!.offsetWidth;
    await openSettings();
    for (const swatch of document.querySelectorAll<HTMLElement>('.swatch')) expect(swatch.offsetWidth).toBe(width);
  });

  it('resets the accent, account marks, and layout with everything else', async () => {
    store({ accent: '#b3262e', accounts: { home: { color: '#112233', pattern: 4 } }, layout: { order: ['list', 'reading', 'nav'] } });
    await render(<App />);
    expect(order()[0]).toBe('Message list');
    await openSettings();
    await page.getByRole('button', { name: 'Reset all settings' }).click();
    await page.getByRole('button', { name: 'Reset all settings' }).click();
    expect(focused()).toBe('Reset all settings');
    await page.getByRole('button', { name: 'Back to mail' }).click();
    expect(order()[0]).toBe('Folders');
    expect(JSON.parse(localStorage.getItem('heron.settings')!)).toMatchObject({ accent: '#333333', accounts: {} });
  });

  it('keeps the place in the list when another window changes a color', async () => {
    store({ hiddenTabs: ['updates'] });
    await render(<App />);
    list().scrollTop = 20_000;
    await settle();
    store({ hiddenTabs: ['updates'], accent: '#b3262e' });
    window.dispatchEvent(new StorageEvent('storage', { key: 'heron.settings' }));
    await settle();
    expect(list().scrollTop).toBe(20_000);
  });
});

it('lines up the button for quoted text with the message', async () => {
  await render(<App />);
  rows().find((r) => r.textContent!.includes('Lunch on Friday?'))!.click();
  await settle();
  const left = (node: Node) => {
    const range = document.createRange();
    range.selectNodeContents(node);
    return range.getBoundingClientRect().left;
  };
  expect(Math.abs(left(document.querySelector('.message-body p:nth-child(2)')!) - left(document.querySelector('.message-body .btn')!))).toBeLessThan(0.6);
});

it('names each list of folders after its account', async () => {
  await render(<App />);
  expect([...document.querySelectorAll('.nav ul')].map((list) => list.getAttribute('aria-label'))).toEqual(['All accounts', 'Studio', 'Home', 'Garden club']);
});
