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
  updates: {
    choose: vi.fn<() => Promise<{ is: 'unknown' | 'unable' }>>(),
    check: vi.fn(async () => true),
    download: () => {},
    restart: () => {},
    onProgress: () => () => {},
  },
  startup: { isOn: vi.fn<() => Promise<boolean>>(), set: vi.fn<(on: boolean) => Promise<void>>() },
  storage: {
    open: vi.fn<() => Promise<Stored>>(),
    startAgain: vi.fn<() => Promise<Stored>>(),
    showAside: vi.fn(async () => {}),
    asideTold: vi.fn(async () => {}),
    onDamage: () => () => {},
  },
}));
vi.mock('../native', () => ({ accounts: null, frames: null, tray: null, setUnread: () => {}, setWindowMode: () => {}, ...native }));

/** What Windows holds. */
let on = false;

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  on = false;
  native.startup.isOn.mockImplementation(async () => on);
  native.startup.set.mockImplementation(async (next) => void (on = next));
  native.storage.open.mockResolvedValue({ is: 'ready' });
  native.updates.choose.mockResolvedValue({ is: 'unknown' });
  await page.viewport(1280, 800);
});
afterEach(unmount);

const TITLE = 'Start Heron with Windows?';
const offer = () => page.getByRole('dialog', { name: TITLE });
const dialogs = () => [...document.querySelectorAll('dialog h2')].map((title) => title.textContent);
async function start() {
  await render(<App />);
  await settle();
}
const press = async (name: string) => {
  await page.getByRole('button', { name, exact: true }).click();
  await settle();
};
async function accessible() {
  await new Promise((done) => setTimeout(done, 200));
  const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
  expect(violations.map((v) => v.id)).toEqual([]);
}

it('offers once, with yes as the default', async () => {
  await start();
  await expect.element(offer()).toBeVisible();
  expect(document.activeElement?.textContent).toBe('Start with Windows');
  expect(document.querySelector('dialog')!.textContent).toContain('Heron gets new mail only while it is running.');
  expect(document.querySelector('dialog')!.textContent).not.toMatch(/send|remind|rules/i);
  expect(native.startup.set).not.toHaveBeenCalled();
  await userEvent.keyboard('{Enter}');
  await settle();
  expect(native.startup.set).toHaveBeenCalledExactlyOnceWith(true);
  expect(dialogs()).toEqual([]);
  expect(loadSettings().startupOffered).toBe(true);
  on = false;
  await start();
  expect(dialogs()).toEqual([]);
});

const words = () => document.querySelector('dialog')!.textContent;

it('says that Heron keeps itself up to date, and says once where to change that', async () => {
  await start();
  expect(words()).toContain('opens no window.Heron also keeps itself up to date from its page on GitHub. You can change both in Settings.');
  expect(words()).not.toContain('You can change this in Settings.');
});

it.each([
  ['the person chose never', 'never', 'unknown'],
  ['the person chose to be asked', 'ask', 'unknown'],
  ['this build does not update itself', 'auto', 'unable'],
] as const)('says nothing about updates when %s', async (_when, updates, is) => {
  localStorage.setItem('heron.settings', JSON.stringify({ updates }));
  native.updates.choose.mockResolvedValue({ is });
  await start();
  expect(words()).toContain('opens no window. You can change this in Settings.');
  expect(words()).not.toContain('GitHub');
});

it.each(['Not now', 'Escape'])('writes nothing after %s, and does not ask again', async (answer) => {
  await start();
  if (answer === 'Escape') await userEvent.keyboard('{Escape}');
  else await press(answer);
  await settle();
  expect(dialogs()).toEqual([]);
  expect(native.startup.set).not.toHaveBeenCalled();
  await start();
  expect(dialogs()).toEqual([]);
});

it('stays open and says so when Windows refuses', async () => {
  native.startup.set.mockRejectedValue('Access is denied.');
  await start();
  await press('Start with Windows');
  await expect.element(page.getByRole('status').filter({ hasText: 'Windows did not let Heron change this.' })).toBeVisible();
  expect(dialogs()).toEqual([TITLE]);
  expect(loadSettings().startupOffered).toBe(false);
});

it.each(['Not now', 'Escape'])('waits for Windows before %s counts, so that a refusal is seen', async (answer) => {
  let refuse = (_why: string) => {};
  native.startup.set.mockReturnValue(new Promise((_, fail) => (refuse = fail)));
  await start();
  await press('Start with Windows');
  // Twice, because the browser lets a second Escape through more easily.
  for (let i = 0; i < 2; i++) {
    if (answer === 'Escape') await userEvent.keyboard('{Escape}');
    else await press(answer);
    await settle();
    expect(dialogs()).toEqual([TITLE]);
    expect(document.querySelector('dialog')!.open).toBe(true);
  }
  expect(loadSettings().startupOffered).toBe(false);
  await act(async () => refuse('Access is denied.'));
  await expect.element(page.getByRole('status').filter({ hasText: 'Windows did not let Heron change this.' })).toBeVisible();
  await press('Not now');
  expect(dialogs()).toEqual([]);
});

it('is not shown when Windows starts Heron already', async () => {
  on = true;
  await start();
  expect(native.startup.isOn).toHaveBeenCalled();
  expect(dialogs()).toEqual([]);
});

it('waits for the stored mail', async () => {
  native.storage.open.mockResolvedValue({ is: 'inUse' });
  await start();
  expect(dialogs()).toEqual(['Heron is already open somewhere else']);
  native.storage.open.mockResolvedValue({ is: 'ready' });
  await press('Try again');
  expect(dialogs()).toEqual([TITLE]);
  expect(document.activeElement?.textContent).toBe('Start with Windows');
});

it.each([{ mode: 'light' }, { mode: 'dark', textSize: 150 }])('fits a small window with %j', async (look) => {
  localStorage.setItem('heron.settings', JSON.stringify(look));
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await page.viewport(480, 480);
  await start();
  const body = document.querySelector('dialog .dialog-body')!;
  expect(body.scrollWidth).toBeLessThanOrEqual(body.clientWidth);
  for (const name of ['Start with Windows', 'Not now']) await expect.element(page.getByRole('button', { name, exact: true })).toBeInViewport({ ratio: 1 });
  await accessible();
});

it('shows and changes what Windows holds in Settings, and Reset all leaves it', async () => {
  localStorage.setItem('heron.settings', JSON.stringify({ startupOffered: true }));
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await start();
  await press('Settings');
  const radio = (name: string) => page.getByRole('radiogroup', { name: 'Start with Windows' }).getByRole('radio', { name });
  await expect.element(radio('Off')).toBeChecked();
  await radio('On').click();
  await expect.element(radio('On')).toBeChecked();
  expect(native.startup.set).toHaveBeenLastCalledWith(true);
  expect(page.getByRole('button', { name: 'Reset start with windows' }).query()).toBe(null);
  await press('Reset all settings');
  await press('Reset all settings');
  expect(native.startup.set).toHaveBeenCalledOnce();
  expect(loadSettings().startupOffered).toBe(true);
  // Task Manager changed it while the person was away.
  on = false;
  await act(async () => void window.dispatchEvent(new Event('focus')));
  await expect.element(radio('Off')).toBeChecked();
  native.startup.set.mockRejectedValue('Access is denied.');
  await radio('On').click();
  await expect.element(page.getByRole('status').filter({ hasText: 'Windows did not let Heron change this.' })).toBeVisible();
  await expect.element(radio('Off')).toBeChecked();
  await accessible();
});
