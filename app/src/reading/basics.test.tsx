// Find, zoom, the source, and attachments, in the reading pane. Finding and zoom in a frame are in MessageFrame.test.tsx.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { storedMessage } from '../mail/made';
import type { MailConversation } from '../mail/source';
import { render, settle, unmount } from '../test/render';
import '../shell/shell.css';
import type { Files } from './files';
import type { Frames } from './frames';
import { ReadingPane } from './ReadingPane';

const account = { name: 'Home', letter: 'H', className: 'pattern-1', style: {} };
const ana = { name: 'Ana', address: 'ana@example.com' };
const sample = (id: string, body: string, quoted?: string) => ({ id, from: ana, to: [ana], date: 0, body: [body], quoted: quoted ? [quoted] : undefined, read: true });
const plans: MailConversation = { id: 'c', accountId: 'a', subject: 'Plans', messages: [sample('1', 'The plan is ready. Plan well.', 'The old plan.'), sample('2', 'No other plan.')] };

/** In a pane with a height, because the reading pane has none of its own. */
const draw = (conversation: MailConversation, files: Files | null = null, unreadIds = conversation.messages.map((m) => m.id), frames: Frames | null = null) =>
  render(
    <div style={{ height: 600, display: 'grid' }}>
      <ReadingPane key={conversation.id} account={account} conversation={conversation} unreadIds={unreadIds} frames={frames} askPictures={false} files={files} />
    </div>,
  );
const button = (name: string) => page.getByRole('button', { name, exact: true });
const scroller = () => document.querySelector<HTMLElement>('.reading-scroll')!;
const field = () => page.getByRole('textbox', { name: 'Find in this conversation' });
const count = (words: string) => vi.waitFor(() => expect(document.querySelector('.find-count')!.textContent).toBe(words));

beforeEach(() => page.viewport(800, 700));
afterEach(unmount);

it('finds in every open message, also in folded quoted text, and gives focus back', async () => {
  await draw(plans);
  await button('Find in this conversation').click();
  expect(document.activeElement).toBe(field().element());
  await field().fill('plan');
  await count('1 of 4');
  expect(CSS.highlights.get('heron-find')!.size).toBe(4);
  expect(document.querySelector('blockquote')!.hidden).toBe(true);
  await userEvent.keyboard('{Enter}');
  await count('2 of 4');
  await button('Next').click();
  await count('3 of 4');
  await vi.waitFor(() => expect(document.querySelector('blockquote')!.hidden).toBe(false));
  await button('Previous').click();
  await count('2 of 4');
  (field().element() as HTMLElement).focus();
  await userEvent.keyboard('{Shift>}{Enter}{Enter}{/Shift}');
  await count('4 of 4');
  await field().fill('zebra');
  await count('No matches');
  await userEvent.keyboard('{Escape}');
  await settle();
  expect(document.querySelector('.find-bar')).toBeNull();
  expect(document.activeElement).toBe(button('Find in this conversation').element());
  expect(CSS.highlights.get('heron-find')!.size).toBe(0);
});

const expanded = () => [...document.querySelectorAll('.message-head')].map((head) => head.getAttribute('aria-expanded'));
const find = async (words: string) => {
  await button('Find in this conversation').click();
  await field().fill(words);
};

it('opens closed messages while something is looked for, and closes them again', async () => {
  await draw(plans, null, []);
  expect(expanded()).toEqual(['false', 'true']);
  await find('plan');
  await count('1 of 4');
  expect(expanded()).toEqual(['true', 'true']);
  await field().fill('');
  await count('');
  expect(expanded()).toEqual(['false', 'true']);
  await field().fill('other');
  await count('1 of 1');
  await button('Close find').click();
  await vi.waitFor(() => expect(expanded()).toEqual(['false', 'true']));
});

it('keeps the message with the current match open and in view when Find closes', async () => {
  const messages = Array.from({ length: 40 }, (_, number) => sample(`${number}`, number === 20 ? 'needle' : 'Hello'));
  await draw({ ...plans, messages }, null, []);
  await find('needle');
  await count('1 of 1');
  await button('Close find').click();
  await settle();
  expect(expanded().flatMap((value, index) => (value === 'true' ? [index] : []))).toEqual([20, 39]);
  const [box, kept] = [scroller().getBoundingClientRect(), document.querySelectorAll('.message')[20]!.getBoundingClientRect()];
  expect(kept.top).toBeGreaterThanOrEqual(box.top - 1);
  expect(kept.top).toBeLessThan(box.bottom);
});

it('keeps the focus in sight when Find closes a message that had it', async () => {
  await draw(plans, null, []);
  await find('other');
  await count('1 of 1');
  (button('Show quoted text').element() as HTMLElement).focus();
  await userEvent.keyboard('{Control>}f{/Control}');
  await settle();
  await userEvent.keyboard('{Escape}');
  await settle();
  expect(document.activeElement).toBe(scroller());
});

it('goes to the first match with Enter before the count is there, and does not move before that', async () => {
  let fail!: () => void;
  const frames: Frames = { show: () => new Promise((_, reject) => (fail = () => reject(new Error('no')))), hide: () => {}, open: () => {}, onQuestion: () => () => {} };
  await draw({ ...plans, messages: [storedMessage({ id: '0' }), ...plans.messages] }, null, ['0', '1', '2'], frames);
  await find('plan');
  await userEvent.keyboard('{Enter}');
  await settle();
  expect(CSS.highlights.get('heron-current')?.size ?? 0).toBe(0);
  fail();
  await count('1 of 4');
  expect(CSS.highlights.get('heron-current')!.size).toBe(1);
});

it('leaves a message closed that the person closes during a search', async () => {
  await draw(plans, null, []);
  await find('ready');
  await count('1 of 1');
  document.querySelector<HTMLElement>('.message-head')!.click();
  await count('No matches in the open messages');
  expect(expanded()).toEqual(['false', 'true']);
});

it('opens only the newest 50 of a very long conversation, and says so', async () => {
  const messages = Array.from({ length: 52 }, (_, number) => sample(`${number}`, number === 0 ? 'oldest' : number === 2 ? 'fiftieth' : 'Hello'));
  await draw({ ...plans, messages }, null, []);
  await find('fiftieth');
  await count('1 of 1. Only the newest 50 messages were searched');
  expect(expanded().filter((value) => value === 'true')).toHaveLength(50);
  await field().fill('oldest');
  await count('No matches. Only the newest 50 messages were searched');
});

it('says when it could not search all of the text of a message', async () => {
  for (const [id, more] of [['damaged', { damaged: true }], ['cut', { cutOff: true }]] as const) {
    await draw({ ...plans, id, messages: [storedMessage(more)] });
    await find('zebra');
    await count('No matches in the text shown');
  }
  const frames: Frames = { show: () => Promise.reject(new Error('no')), hide: () => {}, open: () => {}, onQuestion: () => () => {} };
  await draw({ ...plans, id: 'failed', messages: [storedMessage()] }, null, [], frames);
  await find('zebra');
  await count('No matches in the text shown');
});

it('does not wait for a message that never answers, and does not move when it answers late', async () => {
  const shown = { id: 1, address: 'about:blank', links: [], waiting: false, plain: true, simple: false, inside: [] };
  const frames: Frames = { show: () => Promise.resolve(shown), hide: () => {}, open: () => {}, onQuestion: () => () => {} };
  await draw({ ...plans, messages: [storedMessage({ id: '0' }), ...plans.messages] }, null, ['0', '1', '2'], frames);
  await find('plan');
  await vi.waitFor(() => expect(document.querySelector('.find-count')!.textContent).toBe('1 of 4'), 8000);
  await userEvent.keyboard('{Enter}');
  await count('2 of 4');
  const current = () => {
    const [range] = [...CSS.highlights.get('heron-current')!] as Range[];
    return [range!.startContainer, range!.startOffset, scroller().scrollTop];
  };
  const before = current();
  const source = document.querySelector('iframe')!.contentWindow;
  window.dispatchEvent(new MessageEvent('message', { data: { found: 2 }, source }));
  await count('4 of 6');
  expect(current()).toEqual(before);
});

it('cuts off and covers nothing in a narrow pane with the longest count', async () => {
  const messages = Array.from({ length: 52 }, (_, number) => sample(`${number}`, 'Hello'));
  await render(
    <div style={{ width: 280, height: 600, display: 'grid' }}>
      <ReadingPane account={account} conversation={{ ...plans, messages }} unreadIds={['0']} frames={null} askPictures={false} />
    </div>,
  );
  await find('Hello');
  await count('1 of 51. Only the newest 50 and the open messages were searched');
  const bar = document.querySelector('.find-bar')!;
  const box = bar.getBoundingClientRect();
  expect(box.width).toBeLessThanOrEqual(280);
  const parts = [...bar.children].map((part) => [part, part.getBoundingClientRect()] as const);
  for (const [part, a] of parts) {
    expect(a.left, part.outerHTML).toBeGreaterThanOrEqual(box.left);
    expect(a.right, part.outerHTML).toBeLessThanOrEqual(box.right);
    expect(a.top, part.outerHTML).toBeGreaterThanOrEqual(box.top);
    expect(a.bottom, part.outerHTML).toBeLessThanOrEqual(box.bottom);
    if (part.tagName !== 'INPUT') expect(part.scrollWidth, part.outerHTML).toBeLessThanOrEqual(Math.ceil(a.width));
    for (const [other, b] of parts) {
      if (other !== part) expect(a.right <= b.left + 0.5 || b.right <= a.left + 0.5, part.outerHTML + other.outerHTML).toBe(true);
    }
  }
});

it('takes Ctrl+F only while the focus is in the reading pane', async () => {
  await draw(plans);
  const heard = vi.fn();
  const listen = (event: KeyboardEvent) => event.key === 'f' && heard();
  window.addEventListener('keydown', listen);
  await userEvent.keyboard('{Control>}f{/Control}');
  expect(document.querySelector('.find-bar')).toBeNull();
  expect(heard).toHaveBeenCalledOnce();
  scroller().focus();
  await userEvent.keyboard('{Control>}f{/Control}');
  await settle();
  expect(document.activeElement).toBe(field().element());
  expect(heard).toHaveBeenCalledOnce();
  await userEvent.keyboard('{Escape}');
  await settle();
  expect(document.activeElement).toBe(scroller());
  window.removeEventListener('keydown', listen);
});

it('makes the message larger and smaller with keys and the wheel, and keeps the size', async () => {
  await draw(plans);
  const size = () => document.querySelector<HTMLElement>('.message-body [data-find]')!.style.getPropertyValue('zoom');
  const shows = (percent: number) => vi.waitFor(() => expect(button(`Zoom, ${percent}%`).query()).not.toBeNull());
  scroller().focus();
  await userEvent.keyboard('{Control>}={/Control}');
  await shows(110);
  expect(size()).toBe('1.1');
  await userEvent.keyboard('{Control>}-{/Control}{Control>}-{/Control}');
  await shows(90);
  scroller().dispatchEvent(new WheelEvent('wheel', { ctrlKey: true, deltaY: -100, bubbles: true, cancelable: true }));
  await shows(100);
  await button('Zoom, 100%').click();
  await page.getByRole('menuitem', { name: /^Zoom in/ }).click();
  await shows(110);
  await draw({ ...plans, id: 'other' });
  await shows(110);
  scroller().focus();
  await userEvent.keyboard('{Control>}0{/Control}');
  await shows(100);
  expect(size()).toBe('');
});

it('resets the zoom with the key of 0 on a French keyboard, and tells a screen reader the size', async () => {
  await draw(plans);
  const said = () => document.querySelector('.reading-tools [role="status"]')!.textContent;
  // The size is kept between tests, so this one starts with the ordinary size from the test before.
  expect(said()).toBe('');
  scroller().focus();
  await userEvent.keyboard('{Control>}={/Control}');
  await vi.waitFor(() => expect(said()).toBe('Zoom 110%'));
  scroller().dispatchEvent(new KeyboardEvent('keydown', { key: '\u00E0', code: 'Digit0', ctrlKey: true, bubbles: true, cancelable: true }));
  await vi.waitFor(() => expect(said()).toBe('Zoom 100%'));
});

const made = (more: Partial<Files> = {}) => ({
  source: vi.fn<Files['source']>(async () => ({ text: 'Subject: Plan\r\n\r\n<b>Hello</b>', cut: false, missing: false })),
  open: vi.fn<Files['open']>(async () => ({ is: 'opened' })),
  save: vi.fn<Files['save']>(async () => ({ is: 'saved' })),
  ...more,
});
const stored = (name = 'plan.pdf', kept = true): MailConversation => ({
  id: 's',
  accountId: '1',
  subject: 'Plan',
  messages: [storedMessage({ id: '7', attachments: [{ name, size: 12_288, position: 2, kept }] })],
});
const note = (words: string) => vi.waitFor(() => expect(document.querySelector('.attachment-note')!.textContent).toBe(words));
const viewSource = async () => {
  await button('More for the message from Lee').click();
  await page.getByRole('menuitem', { name: 'View source and headers' }).click();
};

it('shows the source as plain text, copies it, and gives focus back', async () => {
  const write = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
  const files = made();
  await draw(stored(), files);
  await viewSource();
  await vi.waitFor(() => expect(document.querySelector('pre')?.textContent).toBe('Subject: Plan\r\n\r\n<b>Hello</b>'));
  expect(files.source).toHaveBeenCalledWith('7');
  expect(document.querySelector('pre b')).toBeNull();
  await button('Copy').click();
  expect(write).toHaveBeenCalledWith('Subject: Plan\r\n\r\n<b>Hello</b>');
  await userEvent.keyboard('{Escape}');
  await settle();
  expect(document.querySelector('dialog')).toBeNull();
  expect(document.activeElement).toBe(button('More for the message from Lee').element());
  write.mockRestore();
});

it('says when the source is not whole, or cannot be read', async () => {
  await draw(stored(), made({ source: async () => ({ text: 'Subject: Plan', cut: true, missing: true }) }));
  await viewSource();
  await vi.waitFor(() => expect(document.querySelector('dialog')?.textContent).toContain('This is only the first part of it.'));
  expect(document.querySelector('dialog')!.textContent).toContain('so this is not the whole original');
  await button('Close').click();
  await draw({ ...stored(), id: 'failed' }, made({ source: () => Promise.reject(new Error('no')) }));
  await viewSource();
  await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('could not read the source'));
});

it('offers no source for a sample message that has none', async () => {
  await draw(plans);
  expect(document.querySelector('[aria-label^="More for"]')).toBeNull();
});

it('opens and saves an attachment by its message and position', async () => {
  const open = vi.fn<Files['open']>(async () => ({ is: 'opened' }));
  const files = made({ open });
  await draw(stored(), files);
  expect(files.open).not.toHaveBeenCalled();
  await button('Open plan.pdf').click();
  expect(files.open).toHaveBeenCalledExactlyOnceWith('7', 2, false, false);
  await button('Save as: plan.pdf').click();
  expect(files.save).toHaveBeenCalledExactlyOnceWith('7', 2);
  await note('Saved.');
  open.mockRejectedValueOnce(new Error('no'));
  await button('Open plan.pdf').click();
  await note('Heron could not open this attachment. Try again, or save it instead.');
});

it('asks before a risky file, with Cancel first', async () => {
  const ask = { is: 'ask', name: 'page.html', kind: 'a web page or drawing that can run scripts' } as const;
  const files = made({ open: vi.fn<Files['open']>(async (_id, _position, sure) => (sure ? { is: 'opened' } : ask)) });
  await draw(stored('page.html'), files);
  await button('Open page.html').click();
  await vi.waitFor(() => expect(document.querySelector('dialog')?.textContent).toContain('page.htmlIt is a web page or drawing that can run scripts.'));
  expect(document.activeElement?.textContent).toBe('Cancel');
  await userEvent.keyboard('{Enter}');
  await settle();
  expect(document.querySelector('dialog')).toBeNull();
  expect(files.open).toHaveBeenCalledOnce();
  await button('Open page.html').click();
  await vi.waitFor(() => expect(document.querySelector('dialog')).not.toBeNull());
  await new Promise((done) => setTimeout(done, 600));
  await button('Open file').click();
  expect(files.open).toHaveBeenLastCalledWith('7', 2, true, false);
});

it('only saves a program', async () => {
  const files = made({ open: async () => ({ is: 'blocked', name: 'run.exe', kind: 'a program' }) });
  await draw(stored('run.exe'), files);
  await button('Open run.exe').click();
  await vi.waitFor(() => expect(document.querySelector('dialog h2')?.textContent).toBe('Heron does not open this file'));
  expect(button('Open file').query()).toBeNull();
  await new Promise((done) => setTimeout(done, 600));
  await button('Save as').click();
  expect(files.save).toHaveBeenCalledExactlyOnceWith('7', 2);
});

it('says when an attachment is not kept, and offers to download it', async () => {
  const files = made({ open: vi.fn<Files['open']>(async () => ({ is: 'noDownload' })) });
  await draw(stored('plan.pdf', false), files);
  await note('Heron no longer keeps this attachment on this computer.');
  expect(button('Open plan.pdf').query()).toBeNull();
  await button('Download plan.pdf').click();
  expect(files.open).toHaveBeenCalledExactlyOnceWith('7', 2, false, true);
  await note('Heron cannot download attachments yet. Open this message on your provider’s website to get the file.');
});

it('keeps the focus when Open turns into Download, and back', async () => {
  const open = vi.fn<Files['open']>(async (_id, _position, _sure, download) => ({ is: download ? 'opened' : 'gone' }));
  await draw(stored(), made({ open }));
  await button('Open plan.pdf').click();
  await vi.waitFor(() => expect(document.activeElement).toBe(button('Download plan.pdf').query()));
  await userEvent.keyboard('{Enter}');
  await vi.waitFor(() => expect(document.activeElement).toBe(button('Open plan.pdf').query()));
});

it('shows the real ending of a file name, whatever is in it', async () => {
  await draw(stored('invoice\u202Efdp.exe. '));
  expect(document.querySelector('.attachment')!.textContent).toBe('invoicefdp.exe12 KB');
  expect(document.querySelector('.attachment button')).toBeNull();
});
