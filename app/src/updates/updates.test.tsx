import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { App } from '../App';
import { render, settle, unmount } from '../test/render';
import type { Progress } from './updates';

const app = vi.hoisted(() => ({
  say: (_: unknown) => {},
  choose: vi.fn(async () => ({ is: 'unknown' })),
  check: vi.fn(),
  download: vi.fn(),
  restart: vi.fn(),
}));
vi.mock('../native', () => ({
  frames: null,
  quit: null,
  setUnread: () => {},
  setWindowMode: () => {},
  updates: {
    ...app,
    onProgress(changed: (progress: unknown) => void) {
      app.say = changed;
      return () => {};
    },
  },
}));

const say = (progress: Progress) => app.say(progress);
const bar = () => page.getByRole('contentinfo');
const barSays = (words: string) => vi.waitFor(() => expect(bar().element().textContent).toContain(words));

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  await page.viewport(1280, 800);
  await render(<App />);
});
afterEach(unmount);

async function ask() {
  await page.getByRole('button', { name: 'Help', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Check for updates' }).click();
}

it('stays quiet until there is something to do', async () => {
  for (const progress of [{ is: 'checking' }, { is: 'newest' }, { is: 'unchecked' }, { is: 'unable' }, { is: 'broken', version: '1.3.0' }] as const) {
    say(progress);
    await settle();
    expect(bar().element().textContent).toContain('Sample mail');
  }
  say({ is: 'offered', version: '1.3.0' });
  await barSays('Heron 1.3.0 is available.');
  await bar().getByRole('button', { name: 'Download' }).click();
  expect(app.download).toHaveBeenCalledOnce();
  // The button that was clicked stays, so that nobody loses their place.
  say({ is: 'downloading', version: '1.3.0' });
  await barSays('Heron 1.3.0 is downloading.');
  expect(document.activeElement?.textContent).toBe('Working');
  say({ is: 'broken', version: '1.3.0' });
  await barSays('Heron 1.3.0 could not be downloaded.');
  await bar().getByRole('button', { name: 'Try again' }).click();
  expect(app.download).toHaveBeenCalledTimes(2);
  say({ is: 'ready', version: '1.3.0' });
  await barSays('Heron 1.3.0 is ready. Restart or quit Heron to install it.');
  expect(app.restart).not.toHaveBeenCalled();
  await bar().getByRole('button', { name: 'Restart to update' }).click();
  expect(app.restart).toHaveBeenCalledOnce();
});

it('answers a person who asked', async () => {
  await ask();
  expect(app.check).toHaveBeenCalledOnce();
  say({ is: 'checking' });
  await barSays('Looking for a newer Heron.');
  say({ is: 'newest' });
  await barSays('This is the newest Heron.');
  say({ is: 'unchecked' });
  await barSays('Heron could not look for updates.');
});

it('believes news over an older answer', async () => {
  let answer = (_: unknown) => {};
  app.choose.mockImplementationOnce(() => new Promise((done) => (answer = done as typeof answer)));
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radiogroup', { name: 'Updates' }).getByRole('radio', { name: 'Never check' }).click();
  await vi.waitFor(() => expect(app.choose.mock.lastCall).toEqual(['never']));
  say({ is: 'unknown' });
  answer({ is: 'downloading', version: '1.3.0' });
  await settle();
  await expect.element(page.getByRole('main').getByText('Not checked yet.')).toBeVisible();
});

it('says that a build cannot update itself', async () => {
  say({ is: 'unable' });
  await ask();
  await barSays('This build of Heron does not update itself.');
});

it('passes the choice in Settings on, and shows there how it went', async () => {
  expect(app.choose.mock.calls).toEqual([['auto']]);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const row = page.getByRole('radiogroup', { name: 'Updates' });
  await row.getByRole('radio', { name: 'Tell me first' }).click();
  await vi.waitFor(() => expect(app.choose.mock.lastCall).toEqual(['ask']));
  await row.getByRole('radio', { name: 'Never check' }).click();
  await vi.waitFor(() => expect(app.choose.mock.lastCall).toEqual(['never']));
  say({ is: 'unchecked' });
  await expect.element(page.getByRole('main').getByText('Heron could not look for updates. Check your connection and try again.')).toBeVisible();
  await barSays('Sample mail');
  await page.getByRole('main').getByRole('button', { name: 'Check now' }).click();
  expect(app.check).toHaveBeenCalledOnce();
});
