import axe from 'axe-core';
import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render, settle, unmount } from '../test/render';
import { AccountsPage } from './AccountsPage';
import { account, details, found, made, server } from './made';
import { draft, toSignIn } from './parts';
import type { CheckError, SignInError } from './source';
import { CHECK, GOOGLE_APP_PASSWORD, NO_SERVERS, NOT_REMOVED, SIGN_IN, TAKEN } from './words';

beforeEach(async () => {
  await page.viewport(1280, 800);
  document.title = 'Heron';
  document.documentElement.lang = 'en';
});
afterEach(() => {
  unmount();
  delete document.documentElement.dataset.theme;
  document.documentElement.style.removeProperty('--text-scale');
});

const dialog = () => document.querySelector('dialog');
const title = () => dialog()?.querySelector('h2')?.textContent;
const text = () => document.querySelector('dialog')?.textContent ?? document.body.textContent!;
const focused = () => document.activeElement!;
const label = () => (focused() as HTMLInputElement).labels?.[0]?.textContent ?? focused().textContent;
const button = (name: string) => page.getByRole('button', { name, exact: true });
async function press(name: string) {
  await button(name).click();
  await settle();
}
async function type(name: string, value: string) {
  await page.getByLabelText(name, { exact: true }).fill(value);
}
async function escape() {
  await userEvent.keyboard('{Escape}');
  await settle();
}
/** A call that answers when the test says so. */
function held<T>() {
  let answer!: (value: T) => void;
  const promise = new Promise<T>((done) => (answer = done));
  return { promise, answer: (value: T) => act(async () => answer(value)) };
}

const closed = vi.fn();
async function start(app = made()) {
  await render(<AccountsPage accounts={app} onClose={closed} />);
  return app;
}
/** To the step after the address. */
async function lookUp(app = made(), address = 'ana@example.com') {
  await start(app);
  await press('Add account');
  await type('Account name', 'Studio');
  await type('Email address', address);
  await press('Find servers');
  return app;
}

it('adds an account with a password, after showing the servers', async () => {
  const app = await lookUp();
  expect(app.findServers).toHaveBeenCalledExactlyOnceWith('ana@example.com');
  expect(title()).toBe('Sign in');
  expect(text()).toContain('imap.example.com, port 993');
  expect(text()).toContain('smtp.example.com, port 465');
  expect(label()).toBe('Password');
  expect(focused().getAttribute('autocomplete')).toBe('current-password');
  expect(app.check).not.toHaveBeenCalled();
  await type('Password', 'made-up');
  app.list.mockResolvedValue([account()]);
  await userEvent.keyboard('{Enter}');
  await settle();
  expect(title()).toBe('Account added');
  const sent = { servers: { imap: server('imap.example.com'), smtp: server('smtp.example.com', 465) }, reading: 'ana@example.com', sending: 'ana@example.com', password: 'made-up', appPassword: false };
  expect(app.check).toHaveBeenCalledExactlyOnceWith(sent);
  expect(app.add).toHaveBeenCalledExactlyOnceWith({ name: 'Studio', address: 'ana@example.com', with: 'password', signIn: sent });
  expect(label()).toBe('Done');
  await press('Done');
  expect(dialog()).toBe(null);
  expect(label()).toBe('Add account');
  await expect.element(button('Edit Studio')).toBeVisible();
});

it('asks for a name and a whole address', async () => {
  const app = await start();
  expect(text()).toContain('No accounts yet');
  await press('Add account');
  expect(label()).toBe('Account name');
  await press('Find servers');
  expect(text()).toContain('Type a name for this account');
  expect(text()).toContain('Type a whole address');
  expect(focused().getAttribute('aria-invalid')).toBe('true');
  expect(document.getElementById(focused().getAttribute('aria-describedby')!)!.textContent).toContain('Type a name');
  await type('Account name', 'Studio');
  await type('Email address', 'ana@example');
  await press('Find servers');
  expect(label()).toBe('Email address');
  expect(app.findServers).not.toHaveBeenCalled();
});

it('stops looking, ignores the late answer, and keeps what was typed', async () => {
  const app = made();
  const wait = held<ReturnType<typeof found>[]>();
  app.findServers.mockReturnValue(wait.promise);
  await lookUp(app);
  expect(title()).toBe('Looking for your servers');
  await press('Stop looking');
  await wait.answer([found()]);
  expect(title()).toBe('Add an account');
  expect((focused() as HTMLInputElement).value).toBe('Studio');
  await escape();
  expect(dialog()).toBe(null);
  expect(label()).toBe('Add account');
});

it('sends no password until servers that need it are confirmed', async () => {
  const app = made();
  app.findServers.mockResolvedValue([found({ confirm: true, source: 'dns' })]);
  await lookUp(app);
  expect(title()).toBe('Check these servers');
  expect(text()).toContain('imap.example.com');
  expect(dialog()!.querySelector('input')).toBe(null);
  expect(focused().className).toBe('dialog-body');
  await userEvent.keyboard('{Enter}');
  expect(title()).toBe('Check these servers');
  await press('Use these servers');
  expect(label()).toBe('Password');
  expect(app.check).not.toHaveBeenCalled();
});

it('changes servers without losing the password, and asks for a name that only the person knows', async () => {
  const app = made();
  await lookUp(app);
  await type('Password', 'made-up');
  await press('Change servers');
  expect((page.getByLabelText('Password', { exact: true }).element() as HTMLInputElement).value).toBe('made-up');
  expect(label()).toBe('Password');
  const hosts = dialog()!.querySelectorAll<HTMLInputElement>('fieldset input');
  await userEvent.fill(hosts[0]!, 'mail.example.net');
  await userEvent.fill(hosts[2]!, 'ana');
  await press('Sign in and add');
  expect(app.check).toHaveBeenCalledWith(expect.objectContaining({ reading: 'ana', servers: expect.objectContaining({ imap: { ...server('mail.example.net'), login: 'name' } }) }));
});

it.each([
  ['both', [], NO_SERVERS.what],
  ['one', [found({ smtp: null })], 'only one of the two servers'],
])('shows a form when %s servers are missing', async (_, answer, words) => {
  const app = made();
  app.findServers.mockResolvedValue(answer);
  await lookUp(app);
  expect(text()).toContain(words);
  await type('Password', 'made-up');
  await press('Sign in and add');
  expect(text()).toContain('Type the name of the server');
  expect(focused().closest('fieldset')).not.toBe(null);
  expect(app.check).not.toHaveBeenCalled();
});

it.each(Object.keys(CHECK) as CheckError[])('says what happened and what to do for %s, below the password', async (error) => {
  const app = made();
  app.check.mockResolvedValue({ side: 'sending', error });
  await lookUp(app);
  await type('Password', 'made-up');
  await press('Sign in and add');
  const alert = page.getByRole('alert').element();
  expect(alert.textContent).toBe(`Sending mail: ${CHECK[error].what}${CHECK[error].todo}`);
  expect(alert.previousElementSibling!.contains(focused())).toBe(true);
  expect(focused().getAttribute('aria-describedby')).toBe(alert.id);
  expect((focused() as HTMLInputElement).value).toBe('made-up');
  expect(app.add).not.toHaveBeenCalled();
});

it('ties a server failure to the server name when the form is open', async () => {
  const app = made();
  app.findServers.mockResolvedValue([]);
  app.check.mockResolvedValue({ side: 'reading', error: 'unreachable' });
  await lookUp(app);
  const inputs = dialog()!.querySelectorAll<HTMLInputElement>('fieldset input');
  await userEvent.fill(inputs[0]!, 'imap.example.org');
  await userEvent.fill(inputs[3]!, 'smtp.example.org');
  await type('Password', 'made-up');
  await press('Sign in and add');
  expect(focused()).toBe(inputs[0]);
  const alert = page.getByRole('alert').filter({ hasText: 'Reading mail' }).element();
  expect(inputs[0]!.getAttribute('aria-describedby')).toBe(alert.id);
  expect(alert.previousElementSibling!.contains(inputs[0]!)).toBe(true);
});

it('shows why a password was refused in a small window', async () => {
  await page.viewport(480, 480);
  const app = made();
  app.findServers.mockResolvedValue([]);
  app.check.mockResolvedValue({ side: 'reading', error: 'refused' });
  await lookUp(app);
  const inputs = dialog()!.querySelectorAll<HTMLInputElement>('fieldset input');
  await userEvent.fill(inputs[0]!, 'imap.example.org');
  await userEvent.fill(inputs[3]!, 'smtp.example.org');
  await type('Password', 'made-up');
  await press('Sign in and add');
  expect(label()).toBe('Password');
  await expect.element(page.getByRole('alert').filter({ hasText: 'Reading mail: The server does not accept' })).toBeInViewport({ ratio: 1 });
  await expect.element(focused() as HTMLElement).toBeInViewport({ ratio: 1 });
});

it.each(Object.keys(SIGN_IN) as SignInError[])('says what happened and what to do for %s from Google', async (error) => {
  const app = made();
  app.findServers.mockResolvedValue([found({ signIn: 'google' })]);
  app.googleSignIn.mockResolvedValue(error);
  await lookUp(app);
  await press('Sign in with Google');
  expect(page.getByRole('alert').element().textContent).toBe(SIGN_IN[error].what + SIGN_IN[error].todo);
  expect(app.add).not.toHaveBeenCalled();
});

it('asks for the client file, then signs in with Google', async () => {
  const app = made();
  app.findServers.mockResolvedValue([found({ signIn: 'google' })]);
  app.hasGoogleClient.mockResolvedValue(false);
  app.readGoogleClient.mockResolvedValueOnce('noSecret');
  await lookUp(app);
  expect(text()).toContain('imap.example.com');
  expect(dialog()!.querySelector('input[type="password"]')).toBe(null);
  const file = page.getByLabelText('Google client file');
  await userEvent.upload(file, new File(['one'], 'client.json'));
  await settle();
  expect(app.readGoogleClient).toHaveBeenLastCalledWith('one');
  expect(text()).toContain(SIGN_IN.noSecret.what);
  await userEvent.upload(file, new File(['two'], 'client.json'));
  await settle();
  await press('Sign in with Google');
  expect(app.add).toHaveBeenCalledExactlyOnceWith({ name: 'Studio', address: 'ana@example.com', with: 'google' });
  expect(title()).toBe('Account added');
});

it('stops waiting for Google, by its button or by Escape', async () => {
  const app = made();
  app.findServers.mockResolvedValue([found({ signIn: 'google' })]);
  const wait = held<null>();
  app.googleSignIn.mockReturnValue(wait.promise);
  await lookUp(app);
  const signIn = button('Sign in with Google').element() as HTMLElement;
  await act(async () => {
    signIn.click();
    signIn.click();
  });
  expect(app.googleSignIn).toHaveBeenCalledOnce();
  await press('Stop waiting');
  expect(label()).toBe('Sign in with Google');
  expect(app.googleSignIn.mock.calls[0]![1].aborted).toBe(true);
  await press('Sign in with Google');
  await escape();
  expect(app.googleSignIn.mock.calls[1]![1].aborted).toBe(true);
  await wait.answer(null);
  expect(app.add).not.toHaveBeenCalled();
});

it('takes an app password for Google instead', async () => {
  const app = made();
  app.findServers.mockResolvedValue([found({ signIn: 'google' })]);
  await lookUp(app);
  await press('Use an app password');
  expect(label()).toBe('App password');
  expect(text()).toContain('App passwords');
  await type('App password', 'made-up');
  await press('Sign in and add');
  expect(app.add).toHaveBeenCalledWith(expect.objectContaining({ with: 'password', signIn: expect.objectContaining({ appPassword: true }) }));
});

it('says what an app password is', async () => {
  const app = made();
  app.findServers.mockResolvedValue([found({ signIn: 'appPassword' })]);
  await lookUp(app);
  expect(label()).toBe('App password');
  expect(text()).toContain('You make it on the site of your provider');
});

it.each(['microsoft', 'browser'] as const)('says that it cannot add a %s account, and asks for no password', async (signIn) => {
  const app = made();
  app.findServers.mockResolvedValue([found({ signIn })]);
  await lookUp(app);
  expect(title()).toBe('Heron cannot add this account yet');
  expect(text()).toContain('You can keep reading this mail');
  expect(dialog()!.querySelector('input')).toBe(null);
  await press('Use another address');
  expect(title()).toBe('Add an account');
});

it('does one call for two quick clicks, and adds nothing once cancelled', async () => {
  const app = made();
  const wait = held<null>();
  app.check.mockReturnValue(wait.promise);
  await lookUp(app);
  await type('Password', 'made-up');
  const add = button('Sign in and add').element() as HTMLElement;
  await act(async () => {
    add.click();
    add.click();
  });
  expect(app.check).toHaveBeenCalledOnce();
  expect(text()).toContain('Checking the sign-in');
  await press('Cancel');
  await wait.answer(null);
  expect(app.add).not.toHaveBeenCalled();
});

it('shows a call that fails without its reason', async () => {
  const app = made();
  app.check.mockRejectedValue('made-up is wrong');
  await lookUp(app);
  await type('Password', 'made-up');
  await press('Sign in and add');
  expect(page.getByRole('alert').element().textContent).toContain('Heron could not do this.');
  expect(text()).not.toContain('made-up is wrong');
});

it('renames without a password, and checks changed servers with one', async () => {
  const app = await start(made([account()]));
  await press('Edit Studio');
  expect(label()).toBe('Account name');
  await type('Account name', 'Home');
  await press('Save changes');
  expect(app.check).not.toHaveBeenCalled();
  expect(app.edit).toHaveBeenLastCalledWith('1', { name: 'Home', signIn: undefined });
  expect(dialog()).toBe(null);
  expect(focused().getAttribute('aria-label')).toBe('Edit Studio');
  await press('Edit Studio');
  await userEvent.fill(dialog()!.querySelector<HTMLInputElement>('fieldset input')!, 'mail.example.net');
  await press('Save changes');
  expect(label()).toBe('Password');
  expect(text()).toContain('so that Heron can check');
  expect(app.check).not.toHaveBeenCalled();
  app.check.mockResolvedValueOnce({ side: 'reading', error: 'refused' });
  await type('Password', 'made-up');
  await press('Save changes');
  expect(text()).toContain(CHECK.refused.what);
  expect(app.edit).toHaveBeenCalledOnce();
  await press('Save changes');
  expect(app.edit).toHaveBeenLastCalledWith('1', expect.objectContaining({ signIn: expect.objectContaining({ password: 'made-up' }) }));
});

it('shows a problem in words, and signs in again', async () => {
  const app = await start(made([account({ problem: { from: 'check', side: 'reading', error: 'refused' } })]));
  expect(text()).toContain(`Reading mail: ${CHECK.refused.what}`);
  expect(text()).toContain(CHECK.refused.todo);
  expect(text()).toContain('Last synced Jan 5, 2026');
  await press('Sign in again to Studio');
  expect(label()).toBe('Password');
  await press('Sign in');
  expect(app.check).not.toHaveBeenCalled();
  await type('Password', 'made-up');
  await press('Sign in');
  expect(app.check).toHaveBeenCalledOnce();
  expect(app.edit).toHaveBeenCalledOnce();
});

it.each([
  ['limit', 'The daily limit of your provider for getting mail is used up.'],
  ['diskFull', 'The disk is full.'],
  ['database', 'Heron cannot read or write its stored mail.'],
  ['held', 'The server does not give Heron all of your mail.'],
] as const)('says what stops the %s sync, and asks for no new sign-in', async (error, words) => {
  await start(made([account({ problem: { from: 'sync', error } })]));
  expect(text()).toContain(words);
  expect(text()).not.toContain('Sign in again');
});

it('signs in to Google again', async () => {
  const app = made([account({ kind: 'gmail', problem: { from: 'signIn', error: 'withdrawn' } })]);
  app.details.mockResolvedValue({ signIn: 'google' });
  await start(app);
  expect(text()).toContain(SIGN_IN.withdrawn.what);
  await press('Sign in again to Studio');
  await press('Sign in with Google');
  expect(app.edit).toHaveBeenCalledExactlyOnceWith('1', { name: 'Studio', google: true });
  expect(dialog()).toBe(null);
});

it('asks before removing, and shows progress that Escape does not stop', async () => {
  const app = made([account()]);
  const wait = held<void>();
  app.remove.mockImplementation((_, progress) => {
    progress(10_000, 50_000);
    return wait.promise;
  });
  await start(app);
  await press('Remove Studio');
  expect(label()).toBe('Keep account');
  expect(text()).toContain('The mail on the server stays.');
  expect(text()).toContain('deletes its copy');
  await escape();
  expect(app.remove).not.toHaveBeenCalled();
  expect(focused().getAttribute('aria-label')).toBe('Remove Studio');
  await press('Remove Studio');
  const remove = button('Remove account').element() as HTMLElement;
  await act(async () => {
    remove.click();
    remove.click();
  });
  expect(app.remove).toHaveBeenCalledOnce();
  expect(dialog()!.querySelector('progress')!.value).toBe(10_000);
  await escape();
  await escape();
  expect(dialog()!.open).toBe(true);
  app.list.mockResolvedValue([]);
  await wait.answer();
  await settle();
  expect(dialog()).toBe(null);
  expect(focused().textContent).toBe('Accounts');
});

it('warns that mail without a server is gone for good', async () => {
  await start(made([account({ kind: 'local', lastSync: null })]));
  await press('Remove Studio');
  expect(text()).toContain('deletes it for good');
});

it('offers to load the list again', async () => {
  const app = made([account()]);
  app.list.mockRejectedValueOnce('no');
  await start(app);
  await press('Try again');
  await expect.element(button('Edit Studio')).toBeVisible();
});

const LONG = `${'averylongname'.repeat(5)}@${'longdomain'.repeat(6)}.example.org`;

it.each(['light', 'dark'])('passes axe and fits a small window with large text in %s', async (theme) => {
  document.documentElement.dataset.theme = theme;
  document.documentElement.style.setProperty('--text-scale', '1.5');
  await page.viewport(480, 480);
  const app = made([account({ name: 'Garden club '.repeat(8), address: LONG, problem: { from: 'check', side: 'reading', error: 'certificate' } })]);
  app.findServers.mockResolvedValue([found({ imap: server(`imap.${'longdomain'.repeat(6)}.example.org`), smtp: null })]);
  app.check.mockResolvedValue({ side: 'sending', error: 'noEncryption' });
  async function good() {
    await new Promise((done) => setTimeout(done, 200));
    const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
    expect(violations.map((v) => `${v.id} ${v.nodes[0]!.target}`)).toEqual([]);
    for (const box of document.querySelectorAll('.settings, .dialog-body')) expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
    for (const one of dialog()?.querySelectorAll<HTMLElement>('.dialog-buttons button') ?? []) await expect.element(one).toBeInViewport({ ratio: 1 });
  }
  await start(app);
  await good();
  await press(`Remove ${'Garden club '.repeat(8).trim()}`);
  await good();
  await escape();
  await press(`Edit ${'Garden club '.repeat(8).trim()}`);
  await good();
  await escape();
  await press('Add account');
  await press('Find servers');
  await good();
  await type('Account name', 'Studio');
  await type('Email address', `x${LONG}`);
  await press('Find servers');
  await type('Password', 'made-up');
  await userEvent.fill(dialog()!.querySelectorAll<HTMLInputElement>('fieldset input')[3]!, 'smtp.example.org');
  await press('Sign in and add');
  await good();
});

it('refuses an address that it already has', async () => {
  const app = await lookUp(made([account()]), 'Ana@Example.com');
  expect(app.findServers).not.toHaveBeenCalled();
  expect(text()).toContain('Heron already has this account.');
  expect(label()).toBe('Email address');
});

it('says so when the app already has the address, before the list has loaded', async () => {
  const app = made([account()]);
  app.list.mockReturnValue(new Promise(() => {}));
  app.add.mockResolvedValue(false);
  await lookUp(app);
  await type('Password', 'made-up');
  await press('Sign in and add');
  expect(page.getByRole('alert').element().textContent).toBe(TAKEN.what + TAKEN.todo);
  await press('Cancel');
  app.findServers.mockResolvedValue([found({ signIn: 'google' })]);
  await press('Add account');
  await type('Account name', 'Studio');
  await type('Email address', 'ana@example.com');
  await press('Find servers');
  await press('Sign in with Google');
  expect(page.getByRole('alert').element().textContent).toBe(TAKEN.what + TAKEN.todo);
});

it('says which server it did not find, and which name is missing', async () => {
  const app = made();
  app.findServers.mockResolvedValue([found({ confirm: true, imap: { ...server('imap.example.com'), login: 'other' }, smtp: null })]);
  await lookUp(app);
  expect(title()).toBe('Check these servers');
  expect(text()).toContain('imap.example.com, port 993, TLS from the start, signing in with a name that you type in the next step');
  expect(text()).toContain('Sending mail: Heron did not find this server. You type it in the next step.');
  expect(text()).not.toContain('465');
  await press('Use these servers');
  expect(dialog()!.querySelectorAll('fieldset')).toHaveLength(2);
});

it('keeps the port when the mouse wheel turns, and takes spaces around what was typed', async () => {
  const app = await lookUp();
  await press('Change servers');
  const inputs = dialog()!.querySelectorAll<HTMLInputElement>('fieldset input');
  expect(inputs[1]!.type).toBe('text');
  await userEvent.fill(inputs[1]!, ' 143 ');
  await userEvent.fill(inputs[2]!, 'ana@example.com ');
  await userEvent.fill(inputs[5]!, ' ana');
  await type('Password', 'made-up');
  await press('Sign in and add');
  const servers = { imap: server('imap.example.com', 143), smtp: { ...server('smtp.example.com', 465), login: 'name' } };
  expect(app.check).toHaveBeenCalledExactlyOnceWith({ servers, reading: 'ana@example.com', sending: 'ana', password: 'made-up', appPassword: false });
});

it('changes a Google account from the browser to an app password', async () => {
  const app = made([account({ kind: 'gmail' })]);
  app.details.mockResolvedValue({ signIn: 'google' });
  await start(app);
  await press('Edit Studio');
  await press('Use an app password');
  expect(label()).toBe('App password');
  await expect.element(page.getByText(GOOGLE_APP_PASSWORD)).toBeInViewport({ ratio: 1 });
  expect(text()).not.toContain('Leave the password empty');
  await press('Save changes');
  expect(text()).toContain('Type the password');
  expect(app.edit).not.toHaveBeenCalled();
  await type('App password', 'made-up');
  await press('Save changes');
  const servers = { imap: server('imap.gmail.com'), smtp: server('smtp.gmail.com', 465) };
  const signIn = { servers, reading: 'ana@example.com', sending: 'ana@example.com', password: 'made-up', appPassword: true };
  expect(app.edit).toHaveBeenCalledExactlyOnceWith('1', { name: 'Studio', signIn });
});

it('changes a Google account from an app password to the browser', async () => {
  const app = await start(made([account({ kind: 'gmail' })]));
  await press('Edit Studio');
  await expect.element(page.getByLabelText('App password', { exact: true })).toBeVisible();
  await press('Sign in with the browser instead');
  expect(dialog()!.querySelector('input[type="password"]')).toBe(null);
  await press('Sign in with Google');
  expect(app.edit).toHaveBeenCalledExactlyOnceWith('1', { name: 'Studio', google: true });
});

it('offers no browser sign-in for other accounts, and asks for the kind of password that they were added with', async () => {
  const app = made([account()]);
  app.details.mockResolvedValue({ ...details, appPassword: true });
  await start(app);
  await press('Edit Studio');
  await expect.element(page.getByLabelText('App password', { exact: true })).toBeVisible();
  expect(text()).not.toContain('browser');
});

it('says that mail can be gone when a removal fails, and finishes it', async () => {
  const app = made([account()]);
  app.remove.mockImplementationOnce(async (_, progress) => {
    app.list.mockResolvedValue([account({ removing: true })]);
    progress(500, 1000);
    throw 'no';
  });
  await start(app);
  await press('Remove Studio');
  await press('Remove account');
  expect(text()).toContain(NOT_REMOVED.what);
  expect(text()).toContain('can already be gone');
  expect(text()).not.toContain('Keep account');
  let fail!: (reason: string) => void;
  app.remove.mockImplementationOnce(() => new Promise<void>((_, refuse) => (fail = refuse)));
  await press('Remove account');
  expect(text()).toContain('Removing the account.');
  expect(text()).toContain('can already be gone');
  expect(text()).not.toContain('Keep account');
  await act(async () => fail('no'));
  await settle();
  await press('Close');
  expect(text()).toContain(NOT_REMOVED.what);
  await expect.element(button('Edit Studio')).not.toBeInTheDocument();
  await press('Finish removing Studio');
  expect(title()).toBe('Finish removing Studio?');
  expect(text()).toContain('can already be gone');
  app.list.mockResolvedValue([]);
  await press('Remove account');
  expect(dialog()).toBe(null);
  expect(text()).toContain('No accounts yet');
});

it('scrolls to what appears after a click in a small window', async () => {
  await page.viewport(480, 320);
  const app = made();
  app.check.mockRejectedValue('no');
  await lookUp(app);
  await type('Password', 'made-up');
  await press('Sign in and add');
  await expect.element(page.getByText('Heron could not do this.')).toBeInViewport({ ratio: 1 });
  await escape();
  app.findServers.mockResolvedValue([found({ signIn: 'google' })]);
  app.googleSignIn.mockReturnValue(new Promise(() => {}));
  await press('Add account');
  await type('Account name', 'Studio');
  await type('Email address', 'ana@example.com');
  await press('Find servers');
  await press('Sign in with Google');
  await expect.element(button('Stop waiting')).toBeInViewport({ ratio: 1 });
});

it('takes the spaces out of an app password for Gmail that was pasted in groups, and out of no other', () => {
  const sent = (host: string, typed: string) => {
    const one = draft(server(host), 'reading', 'ana@example.com');
    return toSignIn({ reading: one, sending: one }, 'ana@example.com', typed, true).password;
  };
  expect(sent('imap.gmail.com', 'abcd efgh ijkl mnop')).toBe('abcdefghijklmnop');
  expect(sent('IMAP.googlemail.com', ' abcd\u00a0efgh\u00a0ijkl\u00a0mnop ')).toBe('abcdefghijklmnop');
  for (const typed of ['abcd efgh ijkl', 'abcd efgh ijkl mno1', 'abc defgh ijkl mnop', 'abcd efgh ijkl mnop qrst']) expect(sent('imap.gmail.com', typed)).toBe(typed);
  expect(sent('imap.example.com', 'abcd efgh ijkl mnop')).toBe('abcd efgh ijkl mnop');
});

it('follows syncing while the page is open', async () => {
  let changed = () => {};
  const app = made([account({ lastSync: null })]);
  await render(<AccountsPage accounts={app} changes={(listener) => ((changed = listener), () => {})} onClose={closed} />);
  await settle();
  expect(text()).toContain('Not synced yet');
  app.list.mockResolvedValue([account({ problem: { from: 'check', side: 'reading', error: 'refused' } })]);
  await act(async () => changed());
  await settle();
  expect(text()).toContain('Last synced Jan 5, 2026');
  expect(text()).toContain(CHECK.refused.todo);
});
