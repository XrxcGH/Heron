import axe from 'axe-core';
import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { App } from '../App';
import type { Stored } from '../native';
import { render, settle, unmount } from '../test/render';
import type { Progress } from '../updates/updates';
import { StorageDialog } from './StorageDialog';

const native = vi.hoisted(() => ({
  quit: vi.fn(),
  updates: {
    choose: vi.fn(async (): Promise<Progress> => ({ is: 'unknown' })),
    check: vi.fn(async () => true),
    download: vi.fn(),
    restart: vi.fn(),
    onProgress: vi.fn((_changed: (progress: Progress) => void) => () => {}),
  },
  storage: {
    open: vi.fn<() => Promise<Stored>>(),
    startAgain: vi.fn<(shown: string) => Promise<Stored>>(),
    showAside: vi.fn(async () => {}),
    asideTold: vi.fn(async () => {}),
    onDamage: vi.fn((_tell: (stored: Stored) => void) => () => {}),
  },
}));
vi.mock('../native', () => ({ accounts: null, frames: null, tray: null, startup: null, setUnread: () => {}, setWindowMode: () => {}, ...native }));

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  await page.viewport(1280, 800);
});
afterEach(unmount);

const FOLDER = `C:\\Users\\Public\\AppData\\Local\\${'com.example.heron.'.repeat(8)}\\mail\\Damaged mail 1`;
const aside: Stored = { is: 'aside', folders: [FOLDER], copies: [], older: false };
const COPY = `${FOLDER}\\heron.db.before-upgrade`;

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

it('shows the dialog when the app finds later that the mail cannot be read', async () => {
  await start({ is: 'ready' });
  native.storage.onDamage.mock.lastCall![0]({ is: 'unreadable' });
  await settle();
  expect(open()!.textContent).toContain('Heron cannot read its stored mail');
});

const AGAIN = ['Try again', 'Set aside and start again', 'Quit Heron'];
const STOP = ['Try again', 'Quit Heron'];
/** Where a newer Heron can help, the person can look for one here, because this dialog covers Settings. */
const LOOK = ['Try again', 'Check for updates', 'Quit Heron'];

it.each<[Stored, string, string[]]>([
  [{ is: 'unreadable' }, 'Heron cannot read its stored mail', AGAIN],
  [{ is: 'keyMissing' }, 'The key to your stored mail is missing', AGAIN],
  [{ is: 'keyDamaged' }, 'The key to your stored mail is damaged', STOP],
  [{ is: 'keyRefused' }, 'Windows did not let Heron use its key', STOP],
  [{ is: 'diskUnreadable' }, 'Heron could not read the disk', STOP],
  [aside, 'Your old mail was set aside', ['Continue', 'Open folder']],
  [{ ...aside, copies: [COPY] }, 'Your old mail was set aside', ['Continue', 'Open folder']],
  [{ ...aside, older: true }, 'Heron opened an older copy of your mail', ['Continue', 'Open folder']],
  [{ ...aside, folders: [], older: true }, 'Heron opened an older copy of your mail', ['Continue']],
  [{ is: 'inUse' }, 'Heron is already open somewhere else', STOP],
  [{ is: 'newer' }, 'This mail needs a newer Heron', LOOK],
  [{ is: 'failed', reason: 'Access is denied.' }, 'Heron could not open its stored mail', LOOK],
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

const tell = async (progress: Progress) => {
  await act(async () => native.updates.onProgress.mock.lastCall![0](progress));
  await settle();
};
const button = (name: string) => [...open()!.querySelectorAll('button')].find((each) => each.textContent === name)!;
/** The status bar behind the dialog has a button of the same name. */
const inDialog = (name: string) => page.getByRole('dialog').getByRole('button', { name, exact: true });
const pressInDialog = async (name: string) => {
  await inDialog(name).click();
  await settle();
};

it.each<Stored>([{ is: 'newer' }, { is: 'failed', reason: 'Access is denied.' }])('looks for an update and installs it while $is', async (stored) => {
  await start(stored);
  const said = () => [...open()!.querySelectorAll('[role="status"]')].map((each) => each.textContent).join('');
  expect(said().trim()).toBe('Heron has not looked for updates yet.');
  await press('Check for updates');
  expect(native.updates.check).toHaveBeenCalledOnce();
  const look = button('Check for updates');
  await tell({ is: 'checking' });
  expect(said().trim()).toBe('Looking for a newer Heron.');
  expect(look.getAttribute('aria-disabled')).toBe('true');
  await act(async () => look.click());
  expect(native.updates.check).toHaveBeenCalledOnce();
  await tell({ is: 'offered', version: '1.2.3' });
  expect(said().trim()).toBe('Heron 1.2.3 is available.');
  // The same button, so it keeps focus when its name changes.
  expect(look.textContent).toBe('Download');
  expect(document.activeElement).toBe(look);
  await pressInDialog('Download');
  expect(native.updates.download).toHaveBeenCalledOnce();
  await tell({ is: 'ready', version: '1.2.3' });
  await pressInDialog('Restart to update');
  expect(native.updates.restart).toHaveBeenCalledOnce();
});

it.each<Stored>([{ is: 'newer' }, { is: 'failed', reason: 'Access is denied.' }])('fits $is with an update at large text', async (stored) => {
  localStorage.setItem('heron.settings', JSON.stringify({ textSize: 150 }));
  await page.viewport(480, 480);
  await start(stored);
  await tell({ is: 'ready', version: '10.20.30-beta.40' });
  for (const name of ['Try again', 'Restart to update', 'Quit Heron']) await expect.element(inDialog(name)).toBeInViewport({ ratio: 1 });
});

it('shows nothing about updates where Heron has none', async () => {
  await render(<StorageDialog stored={{ is: 'newer' }} updates={null} onChange={() => {}} />);
  expect([...open()!.querySelectorAll('button')].map((each) => each.textContent)).toEqual(STOP);
  expect(open()!.querySelectorAll('[role="status"]')).toHaveLength(1);
});

it('says to quit the other Heron, because closing its window does not stop it', async () => {
  await start({ is: 'inUse' });
  expect(open()!.textContent).toContain('Quit Heron there, for example with File > Quit or from the tray icon, and then choose Try again.');
});

const PROBLEM = 'The problem is still there.';

it('says each time that trying again did not help', async () => {
  await start({ is: 'inUse' });
  const status = () => open()!.querySelector('.dialog-body [role="status"]')!;
  const heard: string[] = [];
  new MutationObserver(() => heard.push(status().textContent!.trim())).observe(status(), { childList: true, characterData: true, subtree: true });
  expect(status().textContent!.trim()).toBe('');
  for (let i = 0; i < 2; i++) {
    let answer = (_stored: Stored) => {};
    native.storage.open.mockReturnValue(new Promise((done) => (answer = done)));
    await press('Try again');
    await act(async () => answer({ is: 'inUse' }));
  }
  await settle();
  expect(heard).toEqual(['Working', PROBLEM, 'Working', PROBLEM]);
  // Another problem has a title of its own, which says enough.
  native.storage.open.mockResolvedValue({ is: 'newer' });
  await press('Try again');
  expect(open()!.textContent).not.toContain(PROBLEM);
});

it('keeps the buttons in place while it works', async () => {
  await page.viewport(480, 480);
  await start({ is: 'inUse' });
  let answer = (_stored: Stored) => {};
  native.storage.open.mockReturnValue(new Promise((done) => (answer = done)));
  const top = () => button('Try again').getBoundingClientRect().top;
  const before = top();
  await press('Try again');
  expect(top()).toBe(before);
  await act(async () => answer({ is: 'inUse' }));
  expect(top()).toBe(before);
});

it.each<[Stored, string]>([
  [{ is: 'keyRefused' }, 'Choose Try again. If that does not help, restart the computer.'],
  [{ is: 'diskUnreadable' }, 'This can be a sign that the disk is failing.'],
])('gives advice of its own for $is, and none about room on the disk', async (stored, advice) => {
  await start(stored);
  expect(open()!.textContent).toContain(advice);
  expect(open()!.textContent).not.toContain('has room');
});

it('says what to do after a failure', async () => {
  await start({ is: 'failed', reason: 'Access is denied.' });
  expect(open()!.textContent).toContain('Make sure that the disk has room and that no other program is using the stored mail, such as a backup program. Then choose Try again, or restart the computer first.');
});

it('does not promise that a new key loses the old mail for good', async () => {
  await start({ is: 'keyMissing' });
  expect(open()!.textContent).toContain('Heron can then no longer read the old mail, even if the old key comes back.');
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
  expect(open()!.textContent).toContain('Any attachments stay in the folder "attachments" beside it.');
  expect(focused()).toBe('Continue');
  await press('Open folder');
  expect(native.storage.showAside).toHaveBeenCalledOnce();
  expect(native.storage.asideTold).not.toHaveBeenCalled();
  await press('Continue');
  expect(native.storage.asideTold).toHaveBeenCalledOnce();
  expect(open()).toBe(null);
});

it('names a copy that Heron can still read, and says what is missing from an older one', async () => {
  await start({ ...aside, copies: [COPY] });
  // Beside the folder, and not beside the copy.
  expect(open()!.textContent).toMatch(/Damaged mail 1Any attachments stay in the folder "attachments" beside it\..*before-upgrade/);
  expect(open()!.textContent).toContain('so keep it');
  await press('Continue');
  await unmount();
  await start({ is: 'aside', folders: [], copies: [], older: true });
  expect(open()!.textContent).toContain('Anything that Heron stored after that is not in it.');
  expect(open()!.textContent).not.toContain('It is here');
  expect(open()!.querySelector('li')).toBe(null);
  await press('Continue');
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
