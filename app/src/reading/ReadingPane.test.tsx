import { afterEach, expect, it, vi } from 'vitest';
import type { Conversation } from '../mail/types';
import { page } from 'vitest/browser';
import { render, unmount } from '../test/render';
import { storedMessage } from '../mail/made';
import type { Frames } from './frames';
import { ReadingPane } from './ReadingPane';

afterEach(unmount);

const account = { name: 'Home', letter: 'H', className: 'pattern-1', style: {} };
const from = { name: '', address: 'ana@example.com' };
const conversation = (subject: string, body: string): Conversation => ({
  id: '1',
  accountId: 'home',
  folder: 'inbox',
  tab: 'people',
  subject,
  starred: false,
  messages: [{ id: '1', from, to: [from], date: 0, body: [body], quoted: [body], read: true }],
});
const draw = (mail: Conversation) => render(<ReadingPane account={account} conversation={mail} unreadIds={[]} frames={null} askPictures={false} />);
const direction = (at: string) => getComputedStyle(document.querySelector(at)!).direction;

it('reads right to left text from the right', async () => {
  const words = '\u05E9\u05DC\u05D5\u05DD';
  await draw(conversation(words, words));
  expect(direction('.reading-subject')).toBe('rtl');
  expect(direction('.message-body p:nth-child(2)')).toBe('rtl');
});

it('shows the whole name of a sender while there is room', async () => {
  await page.viewport(420, 640);
  const mail = conversation('Plants', 'Hello');
  await draw({ ...mail, messages: [{ ...mail.messages[0]!, from: { ...from, name: 'Maker Digest of the garden club' } }] });
  const name = document.querySelector('.message-from')!;
  expect(document.querySelector('.message-peek')).toBeNull();
  expect(name.scrollWidth).toBeLessThanOrEqual(name.clientWidth);
});

it('shows words for a missing subject, and the address for a missing name', async () => {
  await draw(conversation('', 'Hello'));
  expect(document.querySelector('.reading-subject')!.textContent).toBe('No subject');
  expect(document.querySelector('.message-from')!.textContent).toBe('ana@example.com');
  expect(document.querySelector('.message-to')!.textContent).toContain('to ana@example.com');
});

it('asks for a stored message by its id', async () => {
  const show = vi.fn<Frames['show']>(() => new Promise(() => {}));
  const frames: Frames = { show, hide: () => {}, open: () => {}, onQuestion: () => () => {} };
  const stored = { id: '1', accountId: '1', subject: 'Hello', messages: [storedMessage({ id: '7' })] };
  await render(<ReadingPane account={account} conversation={stored} unreadIds={[]} frames={frames} askPictures={false} />);
  expect(show.mock.lastCall![0]).toEqual({ id: '7' });
});
