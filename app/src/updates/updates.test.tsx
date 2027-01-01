import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { App } from '../App';
import { render, settle, unmount } from '../test/render';
import type { Progress } from './updates';

const app = vi.hoisted(() => ({
  say: (_: unknown) => {},
  choose: vi.fn(async () => ({ is: 'unknown' })),
  check: vi.fn(async () => true),
  download: vi.fn(),
  restart: vi.fn(),
  quit: vi.fn(),
}));
vi.mock('../native', () => ({
  accounts: null,
  startup: null,
  frames: null,
  quit: app.quit,
  setUnread: () => {},
  setWindowMode: () => {},
  storage: null,
  tray: null,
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

/** The same without the clicks of the browser, which wait for a clock that a test may have stopped. */
async function askNow() {
  (page.getByRole('button', { name: 'Help', exact: true }).element() as HTMLElement).click();
  await settle();
  (page.getByRole('menuitem', { name: 'Check for updates' }).element() as HTMLElement).click();
}

it('stays quiet until there is something to do', async () => {
  for (const progress of [{ is: 'checking' }, { is: 'newest' }, { is: 'unchecked' }, { is: 'unable' }, { is: 'broken', version: '1.3.0' }, { is: 'refused', version: '1.3.0' }] as const) {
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
  await bar().getByRole('button', { name: 'Download again' }).click();
  expect(app.download).toHaveBeenCalledTimes(2);
  // A wrong signature has nothing to do with the connection.
  say({ is: 'refused', version: '1.3.0' });
  await barSays('Heron 1.3.0 did not pass its safety check, so it was not installed.');
  expect(bar().element().textContent).not.toContain('connection');
  await bar().getByRole('button', { name: 'Download again' }).click();
  expect(app.download).toHaveBeenCalledTimes(3);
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

it('says that a look failed, although an offer stays', async () => {
  say({ is: 'offered', version: '1.3.0' });
  await barSays('Heron 1.3.0 is available.');
  app.check.mockResolvedValueOnce(false);
  await ask();
  await barSays('Heron could not look for a newer version. Heron 1.3.0 is available.');
  await expect.element(bar().getByRole('button', { name: 'Download' })).toBeVisible();
  // With nothing to offer, once is enough.
  say({ is: 'unchecked' });
  app.check.mockResolvedValueOnce(false);
  await ask();
  await settle();
  expect(bar().getByRole('status').element().textContent).toBe('Heron could not look for updates. Check your connection and try again.');
  // News is the better answer.
  say({ is: 'ready', version: '1.3.0' });
  await barSays('Heron 1.3.0 is ready.');
  expect(bar().element().textContent).not.toContain('could not');
});

it('takes an answer away after a while, and reads nothing aloud then', async () => {
  const region = bar().getByRole('status').element();
  expect(region.textContent).toBe('');
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  try {
    await askNow();
    say({ is: 'newest' });
    await settle();
    expect(region.textContent).toBe('This is the newest Heron.');
    expect(bar().element().textContent).not.toContain('Sample mail');
    vi.advanceTimersByTime(29_000);
    await settle();
    expect(region.textContent).toBe('This is the newest Heron.');
    vi.advanceTimersByTime(1000);
    await settle();
    expect(bar().getByRole('status').element()).toBe(region);
    expect(region.textContent).toBe('');
    expect(bar().element().textContent).toContain('Sample mail');
    // A failed look goes away too, and the offer stays.
    say({ is: 'offered', version: '1.3.0' });
    app.check.mockResolvedValueOnce(false);
    await askNow();
    await settle();
    expect(region.textContent).toContain('could not look');
    vi.advanceTimersByTime(30_000);
    await settle();
    expect(region.textContent).toBe('Heron 1.3.0 is available.');
  } finally {
    vi.useRealTimers();
  }
});

it('shows the whole focus ring in the status bar', async () => {
  for (const width of [1280, 480]) {
    await page.viewport(width, 480);
    say({ is: 'offered', version: '1.3.0' });
    await barSays('available');
    await userEvent.keyboard('{Tab}');
    const button = bar().getByRole('button').element() as HTMLElement;
    button.focus();
    expect(button.matches(':focus-visible')).toBe(true);
    const { outlineWidth, outlineOffset, outlineColor, boxShadow } = getComputedStyle(button);
    expect(outlineColor).not.toBe('rgba(0, 0, 0, 0)');
    const outside = parseFloat(outlineWidth) + parseFloat(outlineOffset);
    expect(boxShadow).toBe('none');
    expect(button.getBoundingClientRect().bottom + outside).toBeLessThanOrEqual(innerHeight);
  }
});

it('keeps the choice in place when the words are long', async () => {
  for (const width of [1280, 480]) {
    await page.viewport(width, 800);
    if (width === 1280) await page.getByRole('button', { name: 'Settings', exact: true }).click();
    const left = () => page.getByRole('radiogroup', { name: 'Heron updates' }).element().getBoundingClientRect().left;
    say({ is: 'unknown' });
    await settle();
    const before = left();
    for (const is of ['ready', 'broken', 'refused'] as const) {
      say({ is, version: '10.20.30-beta.40' });
      await settle();
      expect(left(), `${width} ${is}`).toBe(before);
      // Below the choice, the words and the button start where it starts.
      if (width === 480) for (const part of document.querySelectorAll('.updates-now > *')) expect(part.getBoundingClientRect().left).toBe(before);
    }
  }
});

it('does nothing twice while Heron is busy', async () => {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  say({ is: 'offered', version: '1.3.0' });
  await page.getByRole('main').getByRole('button', { name: 'Download' }).click();
  expect(app.download).toHaveBeenCalledOnce();
  for (const progress of [{ is: 'checking' }, { is: 'downloading', version: '1.3.0' }] as const) {
    say(progress);
    await settle();
    const button = page.getByRole('main').getByRole('button', { name: 'Working' });
    expect(button.element().getAttribute('aria-disabled')).toBe('true');
    (button.element() as HTMLElement).click();
    expect(bar().getByRole('button').element().getAttribute('aria-disabled')).toBe('true');
  }
  expect(app.check).not.toHaveBeenCalled();
  expect(app.download).toHaveBeenCalledOnce();
});

it('says by itself that an installer did not start, and offers another try', async () => {
  say({ is: 'unstarted', version: '1.3.0' });
  await barSays('Heron 1.3.0 was not installed, because its installer did not start.');
  await bar().getByRole('button', { name: 'Try again' }).click();
  expect(app.download).toHaveBeenCalledOnce();
});

it('believes news over an older answer', async () => {
  let answer = (_: unknown) => {};
  app.choose.mockImplementationOnce(() => new Promise((done) => (answer = done as typeof answer)));
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('radiogroup', { name: 'Heron updates' }).getByRole('radio', { name: 'Never check' }).click();
  await vi.waitFor(() => expect(app.choose.mock.lastCall).toEqual(['never']));
  say({ is: 'unknown' });
  answer({ is: 'downloading', version: '1.3.0' });
  await settle();
  await expect.element(page.getByRole('main').getByText('Heron does not check for updates unless you ask.')).toBeVisible();
});

it('says that a build cannot update itself', async () => {
  say({ is: 'unable' });
  await ask();
  await barSays('This build of Heron does not update itself.');
});

it('says that Heron looks for updates only where it does', async () => {
  const about = async () => {
    await page.getByRole('button', { name: 'Help', exact: true }).click();
    await page.getByRole('menuitem', { name: 'About Heron' }).click();
    const words = document.querySelector('dialog')!.textContent;
    await page.getByRole('dialog').getByRole('button', { name: 'Close' }).click();
    return words;
  };
  say({ is: 'unable' });
  await settle();
  expect(await about()).not.toContain('looks for updates');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect.element(page.getByRole('main').getByText('This build of Heron does not update itself.')).toBeVisible();
  expect(page.getByRole('main').element().textContent).not.toContain('releases on GitHub');
  say({ is: 'newest' });
  await vi.waitFor(() => expect(page.getByRole('main').element().textContent).toContain('releases on GitHub'));
  expect(await about()).toContain('looks for updates');
});

it('passes the choice in Settings on, and shows there how it went', async () => {
  expect(app.choose.mock.calls).toEqual([['auto']]);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const row = page.getByRole('radiogroup', { name: 'Heron updates' });
  await row.getByRole('radio', { name: 'Tell me first' }).click();
  await vi.waitFor(() => expect(app.choose.mock.lastCall).toEqual(['ask']));
  await row.getByRole('radio', { name: 'Never check' }).click();
  await vi.waitFor(() => expect(app.choose.mock.lastCall).toEqual(['never']));
  say({ is: 'unchecked' });
  await expect.element(page.getByRole('main').getByText('Heron could not look for updates. Check your connection and try again.')).toBeVisible();
  await barSays('Sample mail');
  await page.getByRole('main').getByRole('button', { name: 'Check for updates' }).click();
  expect(app.check).toHaveBeenCalledOnce();
});

it('says that Heron does not look once the person chose never', async () => {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  say({ is: 'offered', version: '1.3.0' });
  app.choose.mockResolvedValueOnce({ is: 'unknown' });
  await page.getByRole('radiogroup', { name: 'Heron updates' }).getByRole('radio', { name: 'Never check' }).click();
  await expect.element(page.getByRole('main').getByText('Heron does not check for updates unless you ask.')).toBeVisible();
});

it.each([['quit', 'Quit', () => app.quit], ['check for updates', 'Check for updates', () => app.check]] as const)('finds %s in the search box', async (words, title, called) => {
  await page.getByRole('combobox').fill(words);
  await expect.element(page.getByRole('option').getByText(title)).toBeVisible();
  await userEvent.keyboard('{Enter}');
  expect(called()).toHaveBeenCalledOnce();
});

it('keeps the size of the button in Settings when its words change', async () => {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const width = () => document.querySelector<HTMLElement>('.updates-now .btn')!.offsetWidth;
  const first = width();
  for (const is of ['checking', 'offered', 'broken', 'ready'] as const) {
    say({ is, version: '1.3.0' });
    await settle();
    expect(width(), is).toBe(first);
  }
});

it.each([100, 150])('gives the words about updates the whole width at %i percent', async (textSize) => {
  localStorage.setItem('heron.settings', JSON.stringify({ textSize }));
  await render(<App />);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  for (const is of ['ready', 'broken'] as const) {
    say({ is, version: '10.20.30-beta.40' });
    await settle();
    const row = document.querySelector('[data-row="updates"]')!;
    const words = row.querySelector('.setting-text')!.getBoundingClientRect();
    expect(words.width, is).toBeGreaterThan(600);
    for (const part of row.querySelectorAll('.seg, .updates-now > *')) expect(part.getBoundingClientRect().top, is).toBeGreaterThanOrEqual(words.bottom);
    for (const part of row.querySelectorAll('.seg, .updates-now')) expect(part.getBoundingClientRect().left, is).toBeCloseTo(words.left, 0);
  }
});
