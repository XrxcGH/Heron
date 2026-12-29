import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import script from '../../src-tauri/src/frame.js?raw';
import style from '../../src-tauri/src/frame.css?raw';
import tokens from '../theme/tokens.css?raw';
import { render, settle, unmount } from '../test/render';
import '../shell/shell.css';
import { readReport, TALLEST, type Frames, type Shown } from './frames';
import { LinkDialog } from './LinkDialog';
import { MessageFrame } from './MessageFrame';
import { ReadingPane } from './ReadingPane';
import './reading.css';

const LINK = 'https://example.org/a';
/** What the app builds for a message, with the same script and styles. */
const document_ = (html: string) =>
  `data:text/html;charset=utf-8,${encodeURIComponent(`<!doctype html><html data-theme="light"><style>${tokens}${style}</style><body><div style="overflow:auto hidden">${html}</div><script>${script}</script></body></html>`)}`;

function made(html: string, more: Partial<Shown> = {}) {
  let id = 0;
  return {
    show: vi.fn<Frames['show']>(async (_raw, _look, pictures) => ({ id: ++id, address: document_(html), links: [LINK], waiting: !pictures, ...more })),
    hide: vi.fn<Frames['hide']>(),
    open: vi.fn<Frames['open']>(),
    onQuestion: () => () => {},
  } satisfies Frames;
}

const frame = () => document.querySelector('iframe');
const tall = (px: number) => vi.waitFor(() => expect(frame()?.offsetHeight).toBe(px));
const draw = (frames: Frames, askPictures = false, raw = 'x') => render(<MessageFrame frames={frames} raw={raw} title="Message from Ana" askPictures={askPictures} />);

beforeEach(async () => {
  document.documentElement.setAttribute('data-theme', 'light');
  await page.viewport(800, 600);
});
afterEach(unmount);

describe('what a frame may report', () => {
  it('takes a height and a known link, and nothing else', () => {
    expect(readReport({ height: 12.2 }, [])).toEqual({ height: 13 });
    expect(readReport({ height: 1e9 }, [])).toEqual({ height: TALLEST });
    expect(readReport({ link: LINK }, [LINK])).toEqual({ link: LINK });
    expect(readReport({ link: null }, [LINK])).toEqual({ link: null });
    for (const bad of [null, 'x', 5, {}, { height: -1 }, { height: NaN }, { height: Infinity }, { height: '5' }, { link: 'https://example.com/other' }, { link: 5 }])
      expect(readReport(bad, [LINK])).toBe(null);
  });
});

describe('a message in its frame', () => {
  it('is as tall as the message, also after it gets taller and shorter', async () => {
    await draw(made('<div style="height:300px"></div><details><summary style="all:unset;display:block;height:20px;font-size:10px">more</summary><div style="height:400px"></div></details>'));
    await tall(320);
    await userEvent.click(page.frameLocator(page.elementLocator(frame()!)).getByText('more'));
    await tall(720);
    await userEvent.click(page.frameLocator(page.elementLocator(frame()!)).getByText('more'));
    await tall(320);
  });

  it('is as tall as one that is too wide, with its scroll bar', async () => {
    await draw(made('<div style="width:3000px;height:100px"></div>'));
    await vi.waitFor(() => expect(frame()!.offsetHeight).toBeGreaterThanOrEqual(100));
    await settle();
    expect(frame()!.offsetHeight).toBeLessThan(120);
    expect(document.documentElement.scrollWidth).toBe(800);
  });

  it('cannot reach the page', async () => {
    await draw(made('x'));
    await vi.waitFor(() => expect(frame()).not.toBe(null));
    expect(frame()!.getAttribute('sandbox')).toBe('allow-scripts allow-popups');
    expect(frame()!.contentDocument).toBe(null);
  });

  it('believes only its own frame', async () => {
    await draw(made('<div style="height:50px"></div>'));
    await tall(50);
    const other = document.createElement('iframe');
    other.srcdoc = '<script>parent.postMessage({ height: 999 }, "*"); parent.postMessage({ link: "https://example.org/a" }, "*"); parent.postMessage("sent", "*")</script>';
    const sent = new Promise((done) => window.addEventListener('message', (event) => event.data === 'sent' && done(null)));
    document.getElementById('root')!.append(other);
    await sent;
    await settle();
    expect(frame()!.offsetHeight).toBe(50);
    expect(document.querySelector('.link-address')).toBe(null);
    other.remove();
  });

  it('shows where a link goes, for the pointer and the keyboard', async () => {
    await draw(made(`<p>Text</p><a href="${LINK}">Read more</a>`));
    await vi.waitFor(() => expect(frame()?.offsetHeight).toBeGreaterThan(20));
    const inside = page.frameLocator(page.elementLocator(frame()!));
    await inside.getByText('Read more').hover();
    await vi.waitFor(() => expect(document.querySelector('.link-address')?.textContent).toBe(LINK));
    await inside.getByText('Text').hover();
    await vi.waitFor(() => expect(document.querySelector('.link-address')).toBe(null));
    frame()!.focus();
    await userEvent.keyboard('{Tab}');
    await vi.waitFor(() => expect(document.querySelector('.link-address')?.textContent).toBe(LINK));
  });

  it('asks before pictures load, only when it should', async () => {
    const frames = made('x');
    await draw(frames);
    await vi.waitFor(() => expect(frame()).not.toBe(null));
    expect(frames.show.mock.lastCall![2]).toBe(true);
    expect(page.getByRole('button', { name: 'Show pictures' }).query()).toBe(null);

    await draw(frames, true);
    await vi.waitFor(() => expect(frames.show.mock.lastCall![2]).toBe(false));
    await page.getByRole('button', { name: 'Show pictures' }).click();
    await vi.waitFor(() => expect(frames.show.mock.lastCall![2]).toBe(true));
    await vi.waitFor(() => expect(page.getByRole('button', { name: 'Show pictures' }).query()).toBe(null));
  });

  it('follows the look of the app, and lets go of what it no longer shows', async () => {
    const frames = made('x');
    await draw(frames);
    await vi.waitFor(() => expect(frames.show).toHaveBeenCalledTimes(1));
    expect(frames.show.mock.lastCall![1]).toEqual({ dark: false, accent: '#b34700', scale: 1 });
    await vi.waitFor(() => expect(frame()).not.toBe(null));
    document.documentElement.setAttribute('data-theme', 'dark');
    await vi.waitFor(() => expect(frames.show.mock.lastCall![1].dark).toBe(true));
    expect(frames.hide).toHaveBeenCalledWith(1);
    await settle();
    unmount();
    await vi.waitFor(() => expect(frames.hide).toHaveBeenCalledWith(2));
  });

  it('says so when the message cannot be shown', async () => {
    await draw({ ...made('x'), show: () => Promise.reject(new Error('no')) });
    await vi.waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('could not show this message'));
  });
});

describe('a conversation with a message in a frame', () => {
  it('shows it, below an older message', async () => {
    const ana = { name: 'Ana', address: 'ana@example.com' };
    const message = (id: string) => ({ id, from: ana, to: [ana], date: 0, body: ['Hello'], raw: 'x', read: true });
    const conversation = { id: 'c', accountId: 'a', folder: 'inbox', tab: 'people', subject: 'Hello', starred: false } as const;
    const account = { name: 'Home', letter: 'H', className: 'pattern-1', style: {} };
    for (const messages of [[message('1')], [message('1'), message('2')]]) {
      await render(<ReadingPane key={messages.length} account={account} conversation={{ ...conversation, messages }} unreadIds={[]} frames={made('<div style="height:300px"></div>')} askPictures={false} />);
      await tall(300);
    }
  });
});

describe('the question about a link', () => {
  const ask = async (address: string, names: string | null) => {
    const [open, close] = [vi.fn(), vi.fn()];
    await render(<LinkDialog question={{ address, names }} onOpen={open} onClose={close} />);
    return { open, close };
  };

  const said = (text: string) => vi.waitFor(() => expect(document.querySelector('[role="status"]')?.textContent).toContain(text));

  it('names both sites, and opens nothing by default', async () => {
    const { open, close } = await ask('https://bad.example.net/login', 'bank.example.com');
    const text = document.querySelector('dialog')!.textContent;
    for (const part of ['bank.example.com', 'bad.example.net', 'https://bad.example.net/login']) expect(text).toContain(part);
    expect(document.activeElement?.textContent).toBe('Cancel');
    await userEvent.keyboard('{Enter}');
    expect(close).toHaveBeenCalledOnce();
    expect(open).not.toHaveBeenCalled();
    await page.getByRole('button', { name: 'Open bad.example.net' }).click();
    expect(open).toHaveBeenCalledExactlyOnceWith('https://bad.example.net/login');
  });

  it('copies a mail address', async () => {
    const write = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValueOnce().mockRejectedValueOnce(new Error('no'));
    await ask('mailto:ana%2Bnews@example.com?subject=Hi', null);
    await page.getByRole('button', { name: 'Copy address' }).click();
    expect(write).toHaveBeenCalledWith('ana+news@example.com');
    await said('Copied.');
    await page.getByRole('button', { name: 'Copy address' }).click();
    await said('Windows did not allow copying');
    write.mockRestore();
  });
});
