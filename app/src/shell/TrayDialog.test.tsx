import axe from 'axe-core';
import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { App } from '../App';
import type { Stored } from '../native';
import { loadSettings } from '../settings/settings';
import { render, settle, unmount } from '../test/render';

const native = vi.hoisted(() => ({
  quit: vi.fn(),
  storage: { open: vi.fn(async (): Promise<Stored> => ({ is: 'ready' })), onDamage: () => () => {} },
  tray: { explains: vi.fn(), explained: vi.fn(), close: vi.fn(), onClosing: vi.fn((_ask: () => void) => () => {}) },
}));
vi.mock('../native', () => ({ accounts: null, frames: null, updates: null, setUnread: () => {}, setWindowMode: () => {}, startup: null, ...native }));

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  await page.viewport(1280, 800);
});
afterEach(() => {
  unmount();
  vi.restoreAllMocks();
});

const dialog = () => page.getByRole('dialog', { name: 'Heron keeps running' });
async function close() {
  await act(async () => native.tray.onClosing.mock.lastCall![0]());
  await settle();
}
const wait = (ms: number) => act(() => new Promise<void>((done) => setTimeout(done, ms)));
/** As when the window closes or comes back. */
async function hide(hidden: boolean) {
  vi.spyOn(document, 'hidden', 'get').mockReturnValue(hidden);
  await act(async () => void document.dispatchEvent(new Event('visibilitychange')));
}

it('tells a new person once that Heron keeps running', async () => {
  await render(<App />);
  expect(native.tray.explains).toHaveBeenLastCalledWith(true);
  expect(native.tray.explained).not.toHaveBeenCalled();
  document.querySelector<HTMLElement>('[role="listbox"]')!.focus();
  await close();
  expect(native.tray.explained).toHaveBeenCalled();
  expect(document.activeElement?.textContent).toBe('Close window');
  await userEvent.keyboard('{Enter}');
  expect(loadSettings().trayExplained).toBe(true);
  expect(native.tray.explains).toHaveBeenLastCalledWith(false);
  expect(native.tray.close).toHaveBeenCalledOnce();
  expect(native.quit).not.toHaveBeenCalled();
  expect(document.querySelector('dialog')).toBe(null);
  expect(document.activeElement?.getAttribute('role')).toBe('listbox');
  // At the next start too.
  await render(<App />);
  expect(native.tray.explains).toHaveBeenLastCalledWith(false);
});

const PROMISE = 'so that mail from your accounts can keep arriving';

it.each<[Stored, boolean]>([
  [{ is: 'ready' }, true],
  [{ is: 'aside', folders: [], copies: [], older: false }, true],
  [{ is: 'inUse' }, false],
  [{ is: 'failed', reason: 'Access is denied.' }, false],
])('promises arriving mail only while the stored mail is open: %j', async (stored, promises) => {
  native.storage.open.mockResolvedValueOnce(stored);
  await render(<App />);
  await close();
  const words = dialog().element().textContent!;
  expect(words.includes(PROMISE)).toBe(promises);
  expect(words).toContain(promises ? `beside the clock, ${PROMISE}.` : 'beside the clock. ');
});

it('offers to quit instead, and Escape or Cancel keeps the window open', async () => {
  await render(<App />);
  await close();
  await userEvent.keyboard('{Escape}');
  await settle();
  expect(document.querySelector('dialog')).toBe(null);
  expect(native.tray.close).not.toHaveBeenCalled();
  expect(loadSettings().trayExplained).toBe(true);
  await close();
  await page.getByRole('button', { name: 'Cancel' }).click();
  expect(document.querySelector('dialog')).toBe(null);
  expect(native.tray.close).not.toHaveBeenCalled();
  expect(native.quit).not.toHaveBeenCalled();
  await close();
  await userEvent.keyboard('{Tab}');
  expect(document.activeElement?.textContent).toBe('Quit Heron');
  await userEvent.keyboard('{Enter}');
  expect(native.quit).toHaveBeenCalledOnce();
  expect(native.tray.close).not.toHaveBeenCalled();
});

it('goes away when the window closes without an answer', async () => {
  await render(<App />);
  await close();
  await wait(600);
  await hide(true);
  expect(document.querySelector('dialog')).toBe(null);
  expect(loadSettings().trayExplained).toBe(true);
  expect(native.tray.explains).toHaveBeenLastCalledWith(false);
});

it('tells the person at the next close when a second click hid the words at once', async () => {
  await render(<App />);
  await close();
  native.tray.explains.mockClear();
  await hide(true);
  await wait(600);
  expect(document.querySelector('dialog')).toBe(null);
  expect(loadSettings().trayExplained).toBe(false);
  expect(native.tray.explains.mock.calls).toEqual([[true]]);
  // Words that come while nobody sees the page wait for the person.
  await close();
  await wait(600);
  expect(loadSettings().trayExplained).toBe(false);
  await hide(false);
  expect(document.querySelector('dialog')).not.toBe(null);
  await wait(600);
  expect(loadSettings().trayExplained).toBe(true);
});

it('is not told again after every setting is reset', async () => {
  localStorage.setItem('heron.settings', JSON.stringify({ trayExplained: true, density: 'roomy' }));
  await render(<App />);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('button', { name: 'Reset all settings' }).click();
  await page.getByRole('button', { name: 'Reset all settings' }).click();
  expect(loadSettings()).toMatchObject({ trayExplained: true, density: 'comfortable' });
});

it.each([{ mode: 'light' }, { mode: 'dark' }, { mode: 'dark', textSize: 150 }])('fits a small window with %j', async (look) => {
  localStorage.setItem('heron.settings', JSON.stringify(look));
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await page.viewport(480, 480);
  await render(<App />);
  await close();
  const box = dialog().element().getBoundingClientRect();
  expect(box.left).toBeGreaterThanOrEqual(0);
  expect(box.right).toBeLessThanOrEqual(480);
  expect(box.bottom).toBeLessThanOrEqual(480);
  for (const name of ['Close window', 'Quit Heron', 'Cancel']) await expect.element(page.getByRole('button', { name })).toBeInViewport({ ratio: 1 });
  await new Promise((done) => setTimeout(done, 200));
  const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
  expect(violations.map((v) => v.id)).toEqual([]);
});
