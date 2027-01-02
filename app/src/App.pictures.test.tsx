import { act } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import type { Frames, LinkQuestion } from './reading/frames';
import { App } from './App';
import { render, unmount } from './test/render';

const frames = vi.hoisted(() => ({
  show: vi.fn(async () => ({ id: 1, address: 'about:blank', links: [], waiting: false, plain: false, simple: false, inside: [] })),
  hide: () => {},
  open: vi.fn(),
  onQuestion: vi.fn((_ask: (question: LinkQuestion) => void) => () => {}),
}));
const native = vi.hoisted(() => ({ quit: vi.fn(), setUnread: vi.fn() }));
vi.mock('./native', () => ({ accounts: null, mail: null, frames, updates: null, ...native, setWindowMode: () => {}, storage: null, startup: null, tray: null }));
// Every message has a look of its own.
vi.mock('./mail/sample', async (original) => {
  const real = await original<typeof import('./mail/sample')>();
  const sampleMail: typeof real.sampleMail = (...from) => {
    const box = real.sampleMail(...from);
    for (const message of box.conversations.flatMap((conversation) => conversation.messages)) message.raw = 'Hello';
    return box;
  };
  return { ...real, sampleMail };
});

beforeEach(async () => {
  localStorage.clear();
  frames.show.mockClear();
  await page.viewport(1280, 800);
});
afterEach(unmount);

/** Opens a message of its own look in a folder, and says whether its pictures load at once. */
async function load(folder: 'Inbox' | 'Spam', pictures: 'show' | 'ask') {
  localStorage.setItem('heron.settings', JSON.stringify({ pictures }));
  await render(<App />);
  await page.getByRole('navigation').getByText(folder, { exact: true }).first().click();
  await page.getByRole('option').first().click();
  await vi.waitFor(() => expect(frames.show).toHaveBeenCalled());
  return (frames.show.mock.lastCall as unknown as Parameters<Frames['show']>)[2];
}

it('loads pictures at once, except in Spam and when the person wants to be asked', async () => {
  expect(await load('Inbox', 'show')).toBe(true);
  expect(await load('Inbox', 'ask')).toBe(false);
  expect(await load('Spam', 'show')).toBe(false);
});

it('tells the tray how many conversations are unread, and quits from the File menu', async () => {
  await render(<App />);
  const count = () => native.setUnread.mock.lastCall![0] as number;
  const before = count();
  expect(before).toBeGreaterThan(1);
  await expect.element(page.getByRole('navigation').getByRole('button', { name: `All inboxes ${before} unread` })).toBeVisible();
  await page.getByRole('option', { name: /unread/i }).first().click();
  await vi.waitFor(() => expect(count()).toBe(before - 1));
  expect(native.quit).not.toHaveBeenCalled();
  await page.getByRole('button', { name: 'File' }).click();
  await page.getByRole('menuitem', { name: 'Quit' }).click();
  expect(native.quit).toHaveBeenCalledOnce();
});

it('opens a link after the question, and only then', async () => {
  await render(<App />);
  const ask = frames.onQuestion.mock.lastCall![0];
  await act(async () => ask({ address: 'https://bad.example.net/login', names: 'bank.example.com', unknown: false }));
  expect(frames.open).not.toHaveBeenCalled();
  const button = page.getByRole('button', { name: 'Open bad.example.net' });
  await new Promise((done) => setTimeout(done, 600));
  await button.click();
  expect(frames.open).toHaveBeenCalledExactlyOnceWith('https://bad.example.net/login');
  expect(document.querySelector('dialog')).toBe(null);
});
