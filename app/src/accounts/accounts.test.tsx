import axe from 'axe-core';
import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render, settle, unmount } from '../test/render';
import { AccountsPage } from './AccountsPage';
import { account, found, made, server } from './made';
import type { CheckError, SignInError } from './source';
import { CHECK, NO_SERVERS, SIGN_IN } from './words';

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
  const sent = { servers: { imap: server('imap.example.com'), smtp: server('smtp.example.com', 465) }, reading: 'ana@example.com', sending: 'ana@example.com', password: 'made-up' };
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
  expect(app.add).toHaveBeenCalledWith(expect.objectContaining({ with: 'password' }));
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
