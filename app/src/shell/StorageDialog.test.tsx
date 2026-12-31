import axe from 'axe-core';
import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { App } from '../App';
import type { Stored } from '../native';
import { render, settle, unmount } from '../test/render';

const native = vi.hoisted(() => ({
  quit: vi.fn(),
  storage: {
    open: vi.fn<() => Promise<Stored>>(),
    startAgain: vi.fn<(shown: string) => Promise<Stored>>(),
    showAside: vi.fn(async () => {}),
    asideTold: vi.fn(async () => {}),
  },
}));
vi.mock('../native', () => ({ frames: null, updates: null, tray: null, startup: null, setUnread: () => {}, setWindowMode: () => {}, ...native }));

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  await page.viewport(1280, 800);
});
afterEach(unmount);

const FOLDER = `C:\\Users\\Public\\AppData\\Local\\${'com.example.heron.'.repeat(8)}\\mail\\Damaged mail 1`;
const aside: Stored = { is: 'aside', folders: [FOLDER] };

async function start(stored: Stored) {
  native.storage.open.mockResolvedValue(stored);
  await render(<App />);
  await settle();
}
const open = () => document.querySelector('dialog');
const focused = () => document.activeElement?.textContent;
const press = async (name: string) => {
  await page.getByRole('button', { name, exact: true }).click();
  await settle();
};
async function escape() {
  await userEvent.keyboard('{Escape}');
  await settle();
}

it('shows nothing when the mail is ready', async () => {
  await start({ is: 'ready' });
  expect(native.storage.open).toHaveBeenCalled();
  expect(open()).toBe(null);
});

const AGAIN = ['Try again', 'Set aside and start again', 'Quit Heron'];
const STOP = ['Try again', 'Quit Heron'];

it.each<[Stored, string, string[]]>([
  [{ is: 'unreadable' }, 'Heron cannot read its stored mail', AGAIN],
  [{ is: 'keyMissing' }, 'The key to your stored mail is missing', AGAIN],
  [{ is: 'keyDamaged' }, 'The key to your stored mail is damaged', STOP],
  [aside, 'Your old mail was set aside', ['Continue', 'Open folder']],
  [{ is: 'inUse' }, 'Heron is already open somewhere else', STOP],
  [{ is: 'newer' }, 'This mail needs a newer Heron', STOP],
  [{ is: 'failed', reason: 'Access is denied.' }, 'Heron could not open its stored mail', STOP],
])('shows $is in a small window', async (stored, title, buttons) => {
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await page.viewport(480, 480);
  await start(stored);
  await expect.element(page.getByRole('dialog', { name: title })).toBeVisible();
  expect([...open()!.querySelectorAll('button')].map((button) => button.textContent)).toEqual(buttons);
  expect(focused()).toBe(buttons[0]);
  if (stored.is === 'failed') expect(open()!.textContent).toContain('Access is denied.');
  const body = open()!.querySelector('.dialog-body')!;
  expect(body.scrollWidth).toBeLessThanOrEqual(body.clientWidth);
  for (const name of buttons) await expect.element(page.getByRole('button', { name, exact: true })).toBeInViewport({ ratio: 1 });
  await new Promise((done) => setTimeout(done, 200));
  const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
  expect(violations.map((v) => v.id)).toEqual([]);
});

it('starts again only by its button, and then says where the old mail is', async () => {
  await start({ is: 'unreadable' });
  await escape();
  await escape();
  expect(open()!.open).toBe(true);
  expect(native.storage.startAgain).not.toHaveBeenCalled();
  native.storage.startAgain.mockResolvedValue(aside);
  await press('Set aside and start again');
  expect(native.storage.startAgain).toHaveBeenCalledExactlyOnceWith('unreadable');
  expect(open()!.textContent).toContain(FOLDER);
  expect(focused()).toBe('Continue');
  await press('Open folder');
  expect(native.storage.showAside).toHaveBeenCalledOnce();
  expect(native.storage.asideTold).not.toHaveBeenCalled();
  await press('Continue');
  expect(native.storage.asideTold).toHaveBeenCalledOnce();
  expect(open()).toBe(null);
});

it('sends the problem it showed, and shows the one that is there by then', async () => {
  await start({ is: 'keyMissing' });
  native.storage.startAgain.mockResolvedValue({ is: 'unreadable' });
  await press('Set aside and start again');
  expect(native.storage.startAgain).toHaveBeenCalledExactlyOnceWith('keyMissing');
  await expect.element(page.getByRole('dialog', { name: 'Heron cannot read its stored mail' })).toBeVisible();
  expect(focused()).toBe('Try again');
});

it('takes Escape as Continue once the old mail is set aside', async () => {
  await start(aside);
  await escape();
  expect(native.storage.asideTold).toHaveBeenCalledOnce();
  expect(open()).toBe(null);
});

it('does nothing more while a call runs', async () => {
  await start({ is: 'keyMissing' });
  let answer = (_stored: Stored) => {};
  native.storage.startAgain.mockReturnValue(new Promise((done) => (answer = done)));
  const button = [...open()!.querySelectorAll('button')][1]!;
  // Twice when React runs each effect twice.
  const opened = native.storage.open.mock.calls.length;
  await act(async () => {
    button.click();
    button.click();
  });
  // A real click, which Playwright refuses on a button that says it is disabled.
  await act(async () => open()!.querySelectorAll('button').forEach((each) => each.click()));
  expect(native.storage.startAgain).toHaveBeenCalledOnce();
  expect(native.storage.open.mock.calls.length).toBe(opened);
  expect(native.quit).not.toHaveBeenCalled();
  expect(button.getAttribute('aria-disabled')).toBe('true');
  await expect.element(page.getByRole('status').filter({ hasText: 'Working' })).toBeVisible();
  await act(async () => answer({ is: 'newer' }));
  expect(focused()).toBe('Try again');
  await press('Quit Heron');
  expect(native.quit).toHaveBeenCalledOnce();
});

it('shows a rejected call as a failure', async () => {
  native.storage.open.mockRejectedValue('The app did not answer.');
  await render(<App />);
  await settle();
  await expect.element(page.getByRole('dialog', { name: 'Heron could not open its stored mail' })).toBeVisible();
  expect(open()!.textContent).toContain('The app did not answer.');
  native.storage.open.mockResolvedValue({ is: 'ready' });
  await press('Try again');
  expect(open()).toBe(null);
});
