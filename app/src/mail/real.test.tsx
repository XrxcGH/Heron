// The app with real accounts, from a made-up source.
import axe from 'axe-core';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { account, type made } from '../accounts/made';
import { App } from '../App';
import { accounts, mail } from '../native';
import { render, settle, unmount } from '../test/render';
import { mailAccount, mailConversation, mailRow, storedMessage, type madeMail } from './made';
import { realMail, type Slice } from './source';

vi.mock('../native', async () => {
  const { made } = await import('../accounts/made');
  const { madeMail } = await import('./made');
  return { accounts: made(), mail: madeMail(), frames: null, quit: null, setUnread: () => {}, setWindowMode: () => {}, startup: null, storage: null, tray: null, updates: null };
});
const source = mail as unknown as ReturnType<typeof madeMail>;

const many = (count: number) => Array.from({ length: count }, (_, number) => mailRow(number));

beforeEach(async () => {
  localStorage.clear();
  for (const call of [source.accounts, source.unread, source.list, source.conversation]) call.mockReset();
  source.check.mockClear();
  source.data.accounts = [mailAccount()];
  source.data.rows = many(3);
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await page.viewport(1280, 800);
});
afterEach(unmount);

const list = () => document.querySelector<HTMLElement>('.message-list')!;
const rows = () => [...document.querySelectorAll<HTMLElement>('.message-list [role="option"]')];
const subjects = () => rows().map((row) => row.querySelector('.row-subject')?.textContent);
const row = (subject: string) => rows().find((next) => next.querySelector('.row-subject')?.textContent === subject)!;
const folders = () => [...document.querySelectorAll('.nav ul')].map((next) => next.getAttribute('aria-label'));
const status = () => document.querySelector('.statusbar')!.textContent!;
/** Only what a screen reader says by itself. */
const announced = () => [...document.querySelectorAll('.statusbar [role="status"]')].map((next) => next.textContent).join('');
const reading = () => document.querySelector('.pane-reading')!.textContent!;
const button = (name: string) => page.getByRole('button', { name, exact: true });

async function start() {
  await render(<App />);
  await vi.waitFor(() => expect(row('Subject 0')).toBeDefined());
}
async function scrollTo(top: number) {
  list().scrollTop = top;
  await settle();
}

it('shows sample mail without an account, real mail with one, and sample mail again after the last one', async () => {
  source.data.accounts = [];
  await render(<App />);
  await vi.waitFor(() => expect(status()).toContain('Sample mail. Heron is not connected to any account.'));
  expect(folders()).toEqual(['All accounts', 'Studio', 'Home', 'Garden club']);
  expect(source.list).not.toHaveBeenCalled();

  source.data.accounts = [mailAccount({ name: 'Work', state: { is: 'syncing', done: 200, total: 5000 } })];
  source.tell();
  await vi.waitFor(() => expect(subjects()).toEqual(['Subject 0', 'Subject 1', 'Subject 2']));
  expect(folders()).toEqual(['All accounts', 'Work']);
  expect(document.querySelector('[role="tablist"]')).toBeNull();
  expect(status()).not.toContain('Sample mail');
  expect(status()).toContain('Getting mail, 200 of 5,000 messages');
  expect(status()).toContain('3 conversations');
  expect(announced()).toBe('Getting mail');

  source.data.accounts = [mailAccount({ name: 'Work', state: { is: 'syncing', done: 400, total: 5000 } })];
  source.tell({ lists: false });
  await vi.waitFor(() => expect(status()).toContain('400 of 5,000'));
  expect(announced()).toBe('Getting mail');
  source.data.accounts = [mailAccount({ name: 'Work' })];
  source.tell();
  await vi.waitFor(() => expect(status()).toMatch(CHECKED));

  source.data.accounts = [];
  source.tell();
  await vi.waitFor(() => expect(status()).toContain('Sample mail.'));
  await settle();
  expect(folders()).toEqual(['All accounts', 'Studio', 'Home', 'Garden club']);
  expect(row('Subject 0')).toBeUndefined();
  expect(rows().length).toBeGreaterThan(2);
});

/** The made-up time of the last check. A run in a later year also names that year. */
const CHECKED = /Mail was last checked on Jan 5(, 2026)? at \d{1,2}:\d{2}\s[AP]M\./;

it('says when mail was last checked by the oldest account, with no day for today', async () => {
  source.data.accounts = [mailAccount({ lastSync: Date.now() }), mailAccount({ id: '2', name: 'Home' })];
  await start();
  await vi.waitFor(() => expect(status()).toMatch(CHECKED));
  source.data.accounts = [mailAccount({ lastSync: Date.now() })];
  source.tell({ lists: false });
  await vi.waitFor(() => expect(status()).toMatch(/Mail was last checked at \d{1,2}:\d{2}\s[AP]M\./));
  // A screen reader does not hear it after every check.
  expect(announced()).toBe('');
});

it('never says that mail is complete before the first look at every folder is done', async () => {
  source.data.accounts = [mailAccount({ lastSync: null })];
  source.data.rows = [];
  await render(<App />);
  await vi.waitFor(() => expect(announced()).toBe('Getting your mail for the first time'));
  await vi.waitFor(() => expect(document.querySelector('.pane-list .pane-empty')?.textContent).toBe('Nothing here yet. Heron is getting your mail.'));
  source.data.accounts = [mailAccount({ lastSync: null, state: { is: 'problem', problem: { from: 'check', side: 'reading', error: 'unreachable' } } })];
  source.tell();
  await vi.waitFor(() => expect(document.querySelector('.pane-list .pane-empty')?.textContent).toContain('Heron cannot get your mail.'));
  source.data.accounts = [mailAccount()];
  source.tell();
  await vi.waitFor(() => expect(document.querySelector('.pane-list .pane-empty')?.textContent).toBe('Nothing here.'));
});

it('says one message as one', async () => {
  source.data.accounts = [mailAccount({ name: 'Work', state: { is: 'syncing', done: 0, total: 1 } })];
  await start();
  expect(status()).toContain('Getting mail, 0 of 1 message');
  expect(status()).not.toContain('1 messages');
});

it('shows no mail before it knows whether there is an account', async () => {
  source.accounts.mockImplementation(() => new Promise(() => {}));
  await render(<App />);
  expect(rows()).toHaveLength(0);
  expect(status()).not.toContain('Sample mail');
});

it('shows no mail when the accounts cannot be read, and tries again', async () => {
  source.accounts.mockRejectedValue(new Error('made up'));
  await render(<App />);
  const words = () => document.querySelector('.pane-list .pane-empty')?.textContent;
  await vi.waitFor(() => expect(words()).toContain('Heron could not read your accounts.'));
  expect(rows()).toHaveLength(0);
  expect(folders()).not.toContain('Studio');
  expect(status()).not.toContain('Sample mail');
  await button('Help').click();
  await page.getByRole('menu').getByText('About Heron', { exact: true }).click();
  await settle();
  expect(document.querySelector('dialog[open]')!.textContent).toContain('Heron could not read your accounts.');
  expect(document.querySelector('dialog[open]')!.textContent).not.toContain('not connected');
  await button('Close').click();
  source.accounts.mockReset();
  await page.elementLocator(document.querySelector('.pane-list')!).getByRole('button', { name: 'Try again' }).click();
  await vi.waitFor(() => expect(row('Subject 0')).toBeDefined());
});

it('says when the unread mail cannot be counted, and tries again', async () => {
  source.unread.mockRejectedValue(new Error('made up'));
  await start();
  await vi.waitFor(() => expect(announced()).toContain('Heron could not count your unread mail.'));
  source.unread.mockReset();
  await button('Try again').click();
  await vi.waitFor(() => expect(status()).toMatch(CHECKED));
});

it('tells each listener to read again once the app listens', () => {
  let listening: (() => void) | undefined;
  const onEvent = (_name: string, _heard: unknown, then?: () => void) => {
    listening = then;
    return () => {};
  };
  const listener = vi.fn();
  realMail(vi.fn(), onEvent).onChange(listener);
  expect(listener).not.toHaveBeenCalled();
  listening!();
  expect(listener).toHaveBeenCalledExactlyOnceWith({ lists: true, conversations: [] });
});

it('reads the open conversation again after a change that names none', async () => {
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(reading()).toContain('Lee'));
  source.data.rows = source.data.rows.slice(1);
  source.tell();
  await vi.waitFor(() => expect(reading()).toContain('This conversation is no longer here.'));
});

it('goes on to the neighbor of a selected row that went, and opens nothing by itself', async () => {
  await start();
  row('Subject 1').click();
  await vi.waitFor(() => expect(document.querySelector('.reading-subject')?.textContent).toBe('Subject 1'));
  source.data.rows = source.data.rows.filter((next) => next.id !== 'm1');
  source.tell({ conversations: ['m1'] });
  await vi.waitFor(() => expect(reading()).toContain('This conversation is no longer here.'));
  expect(subjects()).toEqual(['Subject 0', 'Subject 2']);
  expect(document.querySelector('.message-list [aria-selected="true"]')).toBeNull();
  list().focus();
  await userEvent.keyboard('{ArrowDown}');
  await vi.waitFor(() => expect(row('Subject 2').getAttribute('aria-selected')).toBe('true'));
});

it.each([
  ['{ArrowDown}', 13, 13],
  ['{ArrowUp}', 11, 11],
  // A screen further than the first one, which is where it would go from the top.
  ['{PageDown}', 21, 39],
])('keeps the place of a conversation that went while it showed in place of the list, for %s', async (key, least, most) => {
  source.data.rows = many(40);
  await start();
  await button('Gmail-style view').click();
  row('Subject 12').click();
  await vi.waitFor(() => expect(document.querySelector('.reading-subject')?.textContent).toBe('Subject 12'));
  expect(list()).toBeNull();
  source.data.rows = source.data.rows.filter((one) => one.id !== 'm12');
  source.tell({ conversations: ['m12'] });
  await vi.waitFor(() => expect(reading()).toContain('This conversation is no longer here.'));
  await page.getByRole('button', { name: /^Back/ }).click();
  await vi.waitFor(() => expect(document.activeElement).toBe(list()));
  await userEvent.keyboard(key);
  await vi.waitFor(() => {
    const number = Number(document.querySelector('.message-list [aria-selected="true"] .row-subject')?.textContent?.split(' ')[1]);
    expect(number).toBeGreaterThanOrEqual(least);
    expect(number).toBeLessThanOrEqual(most);
  });
});

it('tells a screen reader that mail is being fetched once, and not at each round', async () => {
  const round = (state: 'ready' | 'syncing') => {
    source.data.accounts = [mailAccount({ state: state === 'ready' ? { is: 'ready' } : { is: 'syncing', done: 0, total: 5 } })];
    source.tell({ lists: false });
  };
  await start();
  round('syncing');
  await vi.waitFor(() => expect(announced()).toBe('Getting mail'));
  round('ready');
  await vi.waitFor(() => expect(status()).toMatch(CHECKED));
  round('syncing');
  await vi.waitFor(() => expect(status()).toContain('Getting mail, 0 of 5 messages'));
  expect(announced()).toBe('');
});

it('does not say in About that it shows sample mail while it opens its mail', async () => {
  source.accounts.mockImplementation(() => new Promise(() => {}));
  await render(<App />);
  await button('Help').click();
  await page.getByRole('menu').getByText('About Heron', { exact: true }).click();
  await settle();
  expect(document.querySelector('dialog[open]')!.textContent).toContain('Heron is opening your mail.');
  expect(document.querySelector('dialog[open]')!.textContent).not.toContain('Sample mail');
});

it('offers no setting that does nothing with real mail', async () => {
  await start();
  await button('Settings').click();
  await settle();
  const titles = [...document.querySelectorAll('.setting h3')].map((next) => next.textContent);
  expect(titles).toContain('Message list');
  expect(titles).not.toContain('Inbox tabs');
  expect(titles).not.toContain('Sample mail');
});

it('goes to the account with the problem from the status bar when the accounts already show', async () => {
  const app = accounts as unknown as ReturnType<typeof made>;
  app.list.mockResolvedValue([account({ problem: { from: 'check', side: 'reading', error: 'refused' } })]);
  source.data.accounts = [mailAccount({ state: { is: 'problem', problem: { from: 'check', side: 'reading', error: 'refused' } } })];
  await start();
  await button('Manage accounts').click();
  await vi.waitFor(() => expect(document.querySelector('[data-problem]')).not.toBeNull());
  await button('Manage accounts').click();
  expect(document.activeElement).toBe(document.querySelector('[data-problem]'));
  app.list.mockResolvedValue([]);
});

it('lines up the words about real mail with the edge of the status bar', async () => {
  await start();
  const bar = document.querySelector<HTMLElement>('.statusbar')!;
  await vi.waitFor(() => expect(status()).toMatch(CHECKED));
  const words = bar.querySelector('.blank + span')!.getBoundingClientRect().left;
  expect(words - bar.getBoundingClientRect().left).toBeCloseTo(parseFloat(getComputedStyle(bar).paddingLeft), 0);
});

it('says that a folder loads in the middle of the list', async () => {
  source.list.mockImplementation(() => new Promise(() => {}));
  await render(<App />);
  await vi.waitFor(() => expect(document.querySelector('.list-body > .pane-empty')).not.toBeNull());
  const middle = (selector: string) => {
    const box = document.querySelector(selector)!.getBoundingClientRect();
    return box.top + box.height / 2;
  };
  expect(middle('.list-body > .pane-empty')).toBeCloseTo(middle('.list-body'), 0);
});

it('does not say that no mail arrives when the server only keeps some back', async () => {
  const held = { is: 'problem', problem: { from: 'sync', error: 'held' } } as const;
  source.data.accounts = [mailAccount({ name: 'Work', state: held })];
  await start();
  expect(announced()).toBe('Heron cannot get all mail for Work.');
});

it('names an account without mail apart from one whose server keeps some back', async () => {
  const held = { is: 'problem', problem: { from: 'sync', error: 'held' } } as const;
  const broken = { is: 'problem', problem: { from: 'check', side: 'reading', error: 'unreachable' } } as const;
  source.data.accounts = [mailAccount({ name: 'Work', state: held }), mailAccount({ id: '2', name: 'Home', state: broken }), mailAccount({ id: '3', name: 'Club', state: held })];
  await start();
  expect(announced()).toBe('Heron cannot get mail for Home. Heron cannot get all mail for Work and Club.');
});

it('names the account that has a problem, with a way to the accounts', async () => {
  const problem = { from: 'check', side: 'reading', error: 'refused' } as const;
  source.data.accounts = [mailAccount({ name: 'Work', state: { is: 'problem', problem } }), mailAccount({ id: '2', name: 'Home' })];
  await start();
  expect(announced()).toBe('Heron cannot get mail for Work.');
  await button('Manage accounts').click();
  await settle();
  expect(document.querySelector('main[aria-label="Accounts"]')).not.toBeNull();
});

it('reads rows as they are scrolled to, and asks once for each place', async () => {
  source.data.rows = many(10_000);
  await start();
  expect(rows()[0]!.getAttribute('aria-setsize')).toBe('10000');
  expect(source.list).toHaveBeenCalledTimes(1);
  await scrollTo(500_000);
  await vi.waitFor(() => expect(row('Subject 5952')).toBeDefined());
  expect(source.list).toHaveBeenCalledTimes(2);
  expect(source.list.mock.lastCall!.slice(2, 4)).toEqual([5900, 200]);
  await scrollTo(500_100);
  expect(source.list).toHaveBeenCalledTimes(2);
});

it('holds the place of rows that are not here yet', async () => {
  source.data.rows = many(10_000);
  await start();
  source.list.mockImplementation(() => new Promise(() => {}));
  await scrollTo(500_000);
  const waiting = rows().find((next) => next.getAttribute('aria-posinset') === '5953')!;
  expect(waiting.textContent).toBe('Not loaded yet');
  expect(waiting.getAttribute('aria-setsize')).toBe('10000');
  expect(waiting.offsetHeight).toBe(84);
});

it('goes to the last conversation with the keyboard', async () => {
  source.data.rows = many(10_000);
  await start();
  list().focus();
  await userEvent.keyboard('{End}');
  await vi.waitFor(() => expect(document.querySelector('[role="option"][aria-selected="true"]')?.getAttribute('aria-posinset')).toBe('10000'));
});

it('drops an answer for a folder that was left', async () => {
  let answer!: (slice: Slice) => void;
  source.list.mockImplementation((folder) =>
    folder.folder === 'inbox' ? new Promise<Slice>((done) => (answer = done)) : Promise.resolve({ total: 1, rows: [mailRow(7)], at: [] }),
  );
  await render(<App />);
  await vi.waitFor(() => expect(answer).toBeDefined());
  await button('All sent').click();
  await vi.waitFor(() => expect(subjects()).toEqual(['Subject 7']));
  answer({ total: 1, rows: [mailRow(1)], at: [] });
  await settle();
  expect(subjects()).toEqual(['Subject 7']);
});

it('keeps its place and its selection when mail arrives above', async () => {
  source.data.rows = many(1000);
  await start();
  await scrollTo(84 * 300);
  await vi.waitFor(() => expect(row('Subject 302')).toBeDefined());
  row('Subject 302').click();
  await settle();
  const top = row('Subject 300').getBoundingClientRect().top;
  source.data.rows = [mailRow(-3), mailRow(-2), mailRow(-1), ...source.data.rows];
  source.tell();
  await vi.waitFor(() => expect(row('Subject 302').getAttribute('aria-posinset')).toBe('306'));
  await settle();
  expect(list().scrollTop).toBe(84 * 303);
  expect(row('Subject 300').getBoundingClientRect().top).toBe(top);
  expect(row('Subject 302').getAttribute('aria-selected')).toBe('true');
});

it('shows new mail at once when the list is at the top', async () => {
  source.data.rows = many(100);
  await start();
  await button('Settings').hover();
  source.data.rows = [mailRow(-1), ...source.data.rows];
  source.tell();
  await vi.waitFor(() => expect(subjects()[0]).toBe('Subject -1'));
  await settle();
  expect(list().scrollTop).toBe(0);
});

it('says when the open conversation is gone', async () => {
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(reading()).toContain('Lee'));
  source.data.rows = source.data.rows.slice(1);
  source.tell({ conversations: ['m0'] });
  await vi.waitFor(() => expect(reading()).toContain('This conversation is no longer here.'));
  expect(reading()).toContain('Choose another conversation.');
});

it('says when a folder or a conversation cannot be read, and tries again', async () => {
  source.list.mockRejectedValue(new Error('made up'));
  await render(<App />);
  await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('Heron could not read this folder.'));
  source.list.mockReset();
  await button('Try again').click();
  await vi.waitFor(() => expect(row('Subject 0')).toBeDefined());
  source.conversation.mockRejectedValue(new Error('made up'));
  row('Subject 0').click();
  await vi.waitFor(() => expect(reading()).toContain('Heron could not read this conversation.'));
  source.conversation.mockReset();
  await button('Try again').click();
  await vi.waitFor(() => expect(reading()).toContain('Lee'));
});

it('leaves mail unread when it is opened, and says so once', async () => {
  source.data.rows = [mailRow(0, { unread: true }), mailRow(1, { unread: true })];
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(reading()).toContain('Heron does not mark mail as read when you open it.'));
  expect(row('Subject 0').classList.contains('unread')).toBe(true);
  expect(JSON.parse(localStorage.getItem('heron.settings')!).readNoticeSeen).toBe(true);
  await button('Close this note').click();
  expect(reading()).not.toContain('does not mark mail');
  row('Subject 1').click();
  await vi.waitFor(() => expect(document.querySelector('.reading-subject')?.textContent).toBe('Subject 1'));
  expect(reading()).not.toContain('does not mark mail');
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(document.querySelector('.reading-subject')?.textContent).toBe('Subject 0'));
  expect(reading()).not.toContain('does not mark mail');
});

it('shows a damaged message, and the name and size of an attachment', async () => {
  source.conversation.mockImplementation(async () =>
    mailConversation(mailRow(0), [
      storedMessage({ id: '1', read: false, damaged: true }),
      storedMessage({ id: '2', attachments: [{ name: 'plan.pdf', size: 12_288, position: 1, kept: true }] }),
    ]),
  );
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(document.querySelector('.attachment')?.textContent).toBe('plan.pdf12 KB'));
  expect(document.querySelector('.attachment button')).toBeNull();
  expect(reading()).toContain('This message is damaged on this computer. Heron is getting it from the server again.');
});

it('says when a message has too many parts to show them all', async () => {
  const said = 'This message has more than 500 parts.';
  source.conversation.mockImplementation(async () => mailConversation(mailRow(0), [storedMessage({ read: false, cutOff: true })]));
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(reading()).toContain(said));
  // The text of a damaged one does not show at all.
  source.conversation.mockImplementation(async () => mailConversation(mailRow(1), [storedMessage({ read: false, cutOff: true, damaged: true })]));
  row('Subject 1').click();
  await vi.waitFor(() => expect(reading()).toContain('This message is damaged'));
  expect(reading()).not.toContain(said);
});

it('lists the other folders of an account, in a part that can be closed', async () => {
  const long = 'x'.repeat(200);
  const others = [{ id: 'long', name: long }, ...Array.from({ length: 300 }, (_, number) => ({ id: `f${number}`, name: `Folder ${number}` }))];
  source.data.accounts = [mailAccount({ others })];
  await start();
  const nav = document.querySelector<HTMLElement>('.nav')!;
  expect(folders()).toEqual(['All accounts', 'Studio', 'Other folders, Studio']);
  expect(nav.scrollWidth).toBe(nav.clientWidth);
  expect(nav.querySelector(`[title="${long}"]`)).not.toBeNull();
  await button('Folder 7').click();
  await vi.waitFor(() => expect(source.list.mock.lastCall![0]).toEqual({ account: '1', folder: 'other', id: 'f7', name: 'Folder 7' }));
  expect(document.querySelector('.pane-list .pane-title')!.textContent).toBe('Folder 7, Studio');
  await button('Other folders').click();
  expect(folders()).toEqual(['All accounts', 'Studio']);
});

it('has no accessibility violations with real mail', async () => {
  source.data.accounts = [mailAccount({ others: [{ id: 'a', name: 'Receipts' }], state: { is: 'syncing', done: 1, total: 2 } })];
  await start();
  row('Subject 0').click();
  await vi.waitFor(() => expect(reading()).toContain('does not mark mail'));
  // Colors fade in, so wait for them.
  await new Promise((done) => setTimeout(done, 200));
  const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
  expect(violations.map((next) => `${next.id}: ${next.nodes.map((node) => node.target.join(' ')).slice(0, 3).join(' | ')}`)).toEqual([]);
});

/** Presses F5, and says whether the page kept the key, so that nothing loads again. */
function f5() {
  const pressed = new KeyboardEvent('keydown', { key: 'F5', bubbles: true, cancelable: true });
  document.body.dispatchEvent(pressed);
  return pressed.defaultPrevented;
}

it('checks for new mail from the search box and with F5, and says so in the keyboard shortcuts', async () => {
  await start();
  await userEvent.keyboard('{Control>}f{/Control}check for new mail{Enter}');
  expect(source.check).toHaveBeenCalledTimes(1);
  expect(f5()).toBe(true);
  expect(source.check).toHaveBeenCalledTimes(2);
  await button('Help').click();
  await page.getByRole('menu').getByText('Keyboard shortcuts', { exact: true }).click();
  await settle();
  expect(document.querySelector('dialog[open]')!.textContent).toContain('F5Check for new mail');
});

it('has nothing to check with sample mail only, and F5 still loads nothing again', async () => {
  source.data.accounts = [];
  await render(<App />);
  await vi.waitFor(() => expect(status()).toContain('Sample mail.'));
  await page.getByRole('combobox').fill('check for new mail');
  expect(document.querySelector('.search-results')!.textContent).not.toContain('Check for new mail');
  expect(f5()).toBe(true);
  expect(source.check).not.toHaveBeenCalled();
});
