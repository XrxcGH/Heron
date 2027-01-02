import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import script from '../../src-tauri/src/frame.js?raw';
import rust from '../../src-tauri/src/frame.rs?raw';
import style from '../../src-tauri/src/frame.css?raw';
import tokens from '../theme/tokens.css?raw';
import addresses from './addresses.txt?raw';
import { mailConversation, mailRow, storedMessage } from '../mail/made';
import { render, settle, unmount } from '../test/render';
import { Menu } from '../shell/Menu';
import '../shell/shell.css';
import { readReport, shortAddress, TALLEST, type Frames, type Shown } from './frames';
import { LinkDialog } from './LinkDialog';
import { MessageFrame } from './MessageFrame';
import { ReadingPane } from './ReadingPane';
import './reading.css';

const LINK = 'https://example.org/a';
const styleOf = (name: string) => new RegExp(`const ${name}: &str =\\s*"([^"]+)";`).exec(rust)![1]!;
const [guard, box] = [styleOf('GUARD'), styleOf('BOX')];
/** What the app builds for a message, with the same script and styles. */
const document_ = (html: string, css = '', body = '') =>
  `data:text/html;charset=utf-8,${encodeURIComponent(`<!doctype html><html data-theme="light" style="${guard}"><style>${tokens}${style}</style><style>${css}</style><body class="b" style="${body};${guard}"><heron-box style="${box}">${html}</heron-box><script>${script}</script></body></html>`)}`;

function made(html: string, more: Partial<Shown> = {}) {
  let id = 0;
  return {
    show: vi.fn<Frames['show']>(async (_raw, _look, pictures) => ({ id: ++id, address: document_(html), links: [LINK], waiting: !pictures, plain: true, simple: false, inside: [], ...more })),
    hide: vi.fn<Frames['hide']>(),
    open: vi.fn<Frames['open']>(),
    onQuestion: () => () => {},
  } satisfies Frames;
}

/** A frame can take more than a second on a slow computer, where Vitest would give up. */
const waitFor = <T,>(ready: () => T | Promise<T>) => vi.waitFor(ready, 5000);
const frame = () => document.querySelector('iframe');
const tall = (px: number) => waitFor(() => expect(frame()?.offsetHeight).toBe(px));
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
    expect(readReport({ key: 'find' }, [])).toEqual({ key: 'find' });
    expect(readReport({ key: 'in' }, [])).toEqual({ key: 'in' });
    expect(readReport({ key: 'check' }, [])).toEqual({ key: 'check' });
    expect(readReport({ found: 3 }, [])).toEqual({ found: 3 });
    expect(readReport({ at: 10.5 }, [])).toEqual({ at: 10.5 });
    for (const bad of [{ found: -1 }, { found: 1.5 }, { found: 1001 }, { found: '2' }, { at: -1 }, { at: 1e9 }, { at: NaN }]) expect(readReport(bad, [])).toBe(null);
    for (const bad of [null, 'x', 5, {}, { height: -1 }, { height: NaN }, { height: Infinity }, { height: '5' }, { link: 'https://example.com/other' }, { link: 5 }, { key: 'Enter' }])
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
    await waitFor(() => expect(frame()!.offsetHeight).toBeGreaterThanOrEqual(100));
    await settle();
    expect(frame()!.offsetHeight).toBeLessThan(120);
    expect(document.documentElement.scrollWidth).toBe(800);
  });

  it('is as tall as a picture that is all there is, and that arrives late', async () => {
    await draw(made('<img id="late" style="display:block"><script>setTimeout(() => (late.src = URL.createObjectURL(new Blob([`<svg xmlns="http://www.w3.org/2000/svg" width="80" height="60"/>`], { type: "image/svg+xml" }))), 300)</script>'));
    await tall(60);
  });

  it('counts the space around the message, whatever its styles say', async () => {
    await draw(made('<style>body{padding:20px 0;overflow:hidden}div{margin:16px 0;height:100px}</style><div></div>'));
    await tall(172);
    await draw(made('<style>body{width:3000px}</style><div style="height:100px"></div>'));
    await waitFor(() => expect(frame()!.offsetHeight).toBeLessThan(120));
    await settle();
    expect(frame()!.offsetHeight).toBeGreaterThanOrEqual(100);
  });

  it('passes on Escape and Ctrl+F, and no other key', async () => {
    await draw(made('<button>Text</button>'));
    await waitFor(() => expect(frame()?.offsetHeight).toBeGreaterThan(10));
    const keys: string[] = [];
    const listen = (event: KeyboardEvent) => keys.push(`${event.ctrlKey ? 'Ctrl+' : ''}${event.key}`);
    window.addEventListener('keydown', listen);
    await userEvent.click(page.frameLocator(page.elementLocator(frame()!)).getByText('Text'));
    await userEvent.keyboard('a{Escape}{Control>}f{/Control}');
    await waitFor(() => expect(keys).toEqual(['Escape', 'Ctrl+f']));
    window.removeEventListener('keydown', listen);
  });

  it('passes on Ctrl+F from a keyboard for another alphabet', async () => {
    const keys: string[] = [];
    const listen = (event: KeyboardEvent) => keys.push(`${event.ctrlKey ? 'Ctrl+' : ''}${event.key}`);
    window.addEventListener('keydown', listen);
    // The browser of the test cannot change its keyboard, so the message itself makes the key, after our script listens.
    await draw(made('<script>addEventListener("load", () => dispatchEvent(new KeyboardEvent("keydown", { key: "\\u0430", code: "KeyF", ctrlKey: true })))</script>'));
    await waitFor(() => expect(keys).toEqual(['Ctrl+f']));
    window.removeEventListener('keydown', listen);
  });

  it('takes the key of 0 on a French keyboard as 0, and a zoom key in its place as what it is', async () => {
    const keys: string[] = [];
    const listen = (event: KeyboardEvent) => event.ctrlKey && keys.push(event.key);
    window.addEventListener('keydown', listen);
    const press = (key: string) => `dispatchEvent(new KeyboardEvent("keydown", { key: "${key}", code: "Digit0", ctrlKey: true }));`;
    await draw(made(`<script>addEventListener("load", () => { ${press('\\u00e0')} ${press('=')} })</script>`));
    await waitFor(() => expect(keys).toEqual(['0', '+']));
    window.removeEventListener('keydown', listen);
  });

  it('passes on the keys of zoom', async () => {
    await draw(made('<button>Text</button>'));
    await waitFor(() => expect(frame()?.offsetHeight).toBeGreaterThan(10));
    const keys: string[] = [];
    const listen = (event: KeyboardEvent) => event.ctrlKey && keys.push(event.key);
    window.addEventListener('keydown', listen);
    await userEvent.click(page.frameLocator(page.elementLocator(frame()!)).getByText('Text'));
    await userEvent.keyboard('{Control>}={/Control}{Control>}-{/Control}{Control>}0{/Control}');
    await waitFor(() => expect(keys.filter((key) => key !== 'Control')).toEqual(['+', '-', '0']));
    window.removeEventListener('keydown', listen);
  });

  it('makes the message larger, and the frame with it', async () => {
    await render(<MessageFrame frames={made('<div style="height:100px"></div>')} raw="x" title="Message" askPictures={false} zoom={200} />);
    await tall(200);
  });

  /** One place in sight, one in folded text, across two elements, and one that a style hides. */
  const PLANS = '<div style="height:100px">Plan one</div><div style="display:none">plan</div><details><summary style="all:unset;display:block;height:20px;font-size:10px">more</summary><div style="height:300px">the old <b>pl</b>an</div></details>';

  it.each([
    [0, 120],
    [1, 420],
  ])('finds words in the message, and unfolds the quoted text for place %i', async (show, height) => {
    const onFound = vi.fn();
    await render(<MessageFrame frames={made(PLANS)} raw="x" title="Message" askPictures={false} find={{ words: 'plan', show, go: show, onFound }} />);
    await waitFor(() => expect(onFound).toHaveBeenLastCalledWith(2));
    await tall(height);
  });

  it('shows the whole site of a long address', async () => {
    const site = `https://accounts.example.com.${'a'.repeat(60)}.${'b'.repeat(60)}.${'c'.repeat(60)}.example.net`;
    expect(shortAddress(`${site}/${'d'.repeat(5000)}`)).toBe(`${site}/${'d'.repeat(99)}\u2026`);
    expect(shortAddress(LINK)).toBe(LINK);
    await page.viewport(400, 600);
    await draw(made(`<a href="${site}/">Sign in</a>`, { links: [`${site}/`] }));
    await waitFor(() => expect(frame()?.offsetHeight).toBeGreaterThan(10));
    await page.frameLocator(page.elementLocator(frame()!)).getByText('Sign in').hover();
    await waitFor(() => expect(document.querySelector('.link-address')?.textContent).toBe(`${site}/`));
    const box = document.querySelector('.link-address')!;
    expect(box.scrollWidth).toBeLessThanOrEqual(box.clientWidth);
    expect(box.getBoundingClientRect().bottom).toBeLessThanOrEqual(600);
  });

  it('cannot reach the page', async () => {
    await draw(made('x'));
    await waitFor(() => expect(frame()).not.toBe(null));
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
    await waitFor(() => expect(frame()?.offsetHeight).toBeGreaterThan(20));
    const inside = page.frameLocator(page.elementLocator(frame()!));
    await inside.getByText('Read more').hover();
    await waitFor(() => expect(document.querySelector('.link-address')?.textContent).toBe(LINK));
    await inside.getByText('Text').hover();
    await waitFor(() => expect(document.querySelector('.link-address')).toBe(null));
    frame()!.focus();
    await userEvent.keyboard('{Tab}');
    await waitFor(() => expect(document.querySelector('.link-address')?.textContent).toBe(LINK));
  });

  it('asks before pictures load, only when it should', async () => {
    const frames = made('x');
    await draw(frames);
    await waitFor(() => expect(frame()).not.toBe(null));
    expect(frames.show.mock.lastCall![2]).toBe(true);
    expect(page.getByRole('button', { name: 'Show pictures' }).query()).toBe(null);

    await draw(frames, true);
    await waitFor(() => expect(frames.show.mock.lastCall![2]).toBe(false));
    await page.getByRole('button', { name: 'Show pictures' }).click();
    await waitFor(() => expect(frames.show.mock.lastCall![2]).toBe(true));
    await waitFor(() => expect(page.getByRole('button', { name: 'Show pictures' }).query()).toBe(null));
  });

  it('says when a message is shown without its design', async () => {
    const words = 'This message is shown as plain text, because preparing its design takes too long.';
    await draw(made('x'));
    await waitFor(() => expect(frame()).not.toBe(null));
    expect(page.getByText(words).query()).toBe(null);
    await draw(made('x', { simple: true }));
    await expect.element(page.getByText(words)).toBeVisible();
  });

  it('follows the look of the app, and lets go of what it no longer shows', async () => {
    const frames = made('x');
    await draw(frames);
    await waitFor(() => expect(frames.show).toHaveBeenCalledTimes(1));
    expect(frames.show.mock.lastCall![1]).toEqual({ dark: false, accent: '#b34700', scale: 1 });
    await waitFor(() => expect(frame()).not.toBe(null));
    document.documentElement.setAttribute('data-theme', 'dark');
    await waitFor(() => expect(frames.show.mock.lastCall![1].dark).toBe(true));
    expect(frames.hide).toHaveBeenCalledWith(1);
    await settle();
    unmount();
    await waitFor(() => expect(frames.hide).toHaveBeenCalledWith(2));
  });

  it('leaves a message with its own colors alone when the app gets dark', async () => {
    const frames = made('x', { plain: false });
    await draw(frames);
    await waitFor(() => expect(frame()).not.toBe(null));
    const before = frame();
    document.documentElement.setAttribute('data-theme', 'dark');
    await settle();
    await settle();
    expect(frames.show).toHaveBeenCalledTimes(1);
    expect(frame()).toBe(before);
    // Another message is still shown.
    await draw(frames, false, 'y');
    await waitFor(() => expect(frames.show.mock.lastCall![0]).toBe('y'));
  });

  it('shows all of the text that flows out of a part with a height', async () => {
    await draw(made('<div style="height:100px"><div style="height:700px"></div></div>'));
    await tall(700);
    await draw(made('<div style="height:100px"><details><summary style="all:unset;display:block;height:20px;font-size:10px">more</summary><div style="height:400px"></div></details></div>'));
    await tall(100);
    await userEvent.click(page.frameLocator(page.elementLocator(frame()!)).getByText('more'));
    await tall(420);
  });

  it.each([
    ['.b{height:200px!important;overflow:hidden!important}'],
    ['.b{display:none!important}'],
    ['.b{aspect-ratio:4/1}'],
    [':root{aspect-ratio:4/1!important}'],
    ['.b{margin-bottom:-500px!important}'],
    ['*{aspect-ratio:4/1!important}'],
    ['*{min-height:0!important}'],
    ['*{max-height:200px!important}', 'max-height:none!important;'],
    ['*{transition:all .3s}'],
    ['*{transition:all .3s!important}'],
    ['', '', 'height:300px!important;aspect-ratio:4/1!important'],
  ])('has the height of its content with %s', async (css, own = '', body = '') => {
    // The inner part flows out of the outer one.
    const html = `<div style="height:100px;${own}"><div style="height:900px;width:50px;${own}"></div></div>`;
    await draw(made('', { address: document_(html, css, body) }));
    await tall(900);
    // And it comes to rest there.
    const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
    await wait(400);
    const more = vi.fn();
    window.addEventListener('message', more);
    await wait(150);
    window.removeEventListener('message', more);
    expect(more).not.toHaveBeenCalled();
    expect(frame()!.offsetHeight).toBe(900);
  });

  it('stays where the person scrolled to inside a very tall message', async () => {
    const report = `<script>setTimeout(() => { scrollTo(0, 40000); document.querySelector('details').open = true; setTimeout(() => parent.postMessage({ at: scrollY }, '*'), 300); }, 300)</script>`;
    const heard: { at?: number }[] = [];
    const listen = (event: MessageEvent) => heard.push(event.data as { at?: number });
    window.addEventListener('message', listen);
    await draw(made(`<div style="height:50px"><div style="height:100000px"></div><details><summary>more</summary>text</details></div>${report}`));
    const at = await waitFor(() => heard.find((one) => one.at !== undefined)?.at ?? Promise.reject(new Error('no place yet')));
    window.removeEventListener('message', listen);
    expect(at).toBe(40000);
  });

  /** Says how large these are when the message has loaded and is laid out. On a slow computer that can be after `load`, even when the frame has its width. */
  const saySizes = (what: string) =>
    `<script>const ready = setInterval(() => { if (!innerWidth || !document.documentElement.getClientRects().length || document.readyState !== 'complete') return; clearInterval(ready); parent.postMessage({ sizes: [...document.querySelectorAll('${what}')].map((one) => [Math.round(one.getBoundingClientRect().width), Math.round(one.getBoundingClientRect().height)]) }, '*'); }, 20)</script>`;

  it('keeps the shape of tables and pictures', async () => {
    const picture = (width: number, height: number, own = [width, height]) => `<img width="${width}" height="${height}" src="data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${own[0]}" height="${own[1]}"/>`)}">`;
    const styled = (style: string, ...size: Parameters<typeof picture>) => picture(...size).replace('<img', `<img style="display:block;${style}"`);
    const more = [styled('width:100%', 1, 20, [1, 1]), styled('width:600px', 1, 10, [1, 1]), styled('min-width:300px', 1, 20, [1, 1]), styled('', 600, 0, [1, 1]), styled('', 0, 20, [1, 1]), styled('line-height:0', 1600, 800, [1600, 800]), styled('width:100%', 400, 200, [400, 200])].join('');
    const sizes = saySizes('img, td');
    const heard: { sizes?: number[][] }[] = [];
    const listen = (event: MessageEvent) => heard.push(event.data as { sizes?: number[][] });
    window.addEventListener('message', listen);
    await draw(made(`${picture(1600, 400)}<table cellpadding="0" cellspacing="0"><tr><td>${picture(600, 60)}</td><td>${'word '.repeat(200)}</td></tr></table>${picture(600, 1, [1, 1])}${picture(1, 30, [1, 1])}${picture(600, 1, [600, 300]).replace('<img', '<img style="height:auto"')}${picture(1600, 800, [1600, 400])}${more}${sizes}`));
    const found = await waitFor(() => heard.find((one) => one.sizes)?.sizes ?? Promise.reject(new Error('no sizes yet')));
    window.removeEventListener('message', listen);
    expect(found[0]).toEqual([800, 200]);
    expect(found[2]).toEqual([600, 60]);
    // A dot that is drawn as a line or a space.
    expect(found.slice(4)).toEqual([
      [600, 1],
      [1, 30],
      // A wrong height that the style of the message sets right, and one that nothing sets right.
      [600, 300],
      [800, 400],
      // Spaces that a style makes wider, and spaces in one direction.
      [800, 20],
      [600, 10],
      [300, 20],
      [600, 0],
      [0, 20],
      [800, 400],
      [800, 400],
    ]);
  });

  it('keeps the shape of a picture with its size in a style too, when it becomes narrower', async () => {
    await page.viewport(420, 600);
    const picture = (width: number, height: number, style: string, own = [width, height]) =>
      `<img width="${width}" height="${height}" style="display:block;${style}" src="data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${own[0]}" height="${own[1]}"/>`)}">`;
    const cases: [string, number[]][] = [
      [picture(1200, 800, 'width:1200px;height:800px'), [420, 280]],
      [picture(1200, 800, 'width:12.5in; height:8.3333in'), [420, 280]],
      [picture(1200, 800, 'height:800px;width:100%'), [420, 280]],
      // One that fits, and one that a style makes smaller.
      [picture(300, 200, 'width:300px;height:250px'), [300, 250]],
      [picture(1200, 800, 'width:300px;height:200px'), [300, 200]],
      // Spaces, and a line with a wrong height that the style sets right.
      [picture(12, 40, 'width:100%', [1, 1]), [420, 40]],
      [picture(1, 40, 'width:100%;height:40px', [1, 1]), [420, 40]],
      [picture(600, 1, 'width:100%;height:20px', [1, 1]), [420, 20]],
      [picture(600, 60, 'height:auto', [600, 300]), [420, 210]],
      [picture(600, 60, 'height: auto', [600, 300]), [420, 210]],
      [picture(600, 60, 'height : auto', [600, 300]), [420, 210]],
      [picture(600, 60, 'height:fit-content', [600, 300]), [420, 210]],
      [picture(600, 60, 'width:600px;height:300px', [600, 300]), [420, 210]],
      // A style sheet that sets a wrong height right on a narrow screen.
      [picture(600, 100, 'width:600px;height:100px', [600, 300]).replace('<img', '<img class="fluid"'), [420, 210]],
      // Icons that a style makes larger, and a picture that is cut on purpose.
      [picture(48, 48, 'width:96px'), [96, 96]],
      [picture(40, 200, 'width:100%;max-width:120px'), [120, 600]],
      [picture(1200, 400, 'width:100%;height:300px;object-fit:cover'), [420, 300]],
      // Not loaded.
      [picture(1200, 800, 'width:1200px;height:800px').replace(/src="[^"]*"/, 'src="data:image/png,"'), [420, 280]],
    ];
    const heard: { sizes?: number[][] }[] = [];
    const listen = (event: MessageEvent) => heard.push(event.data as { sizes?: number[][] });
    window.addEventListener('message', listen);
    await draw(made(`<style>@media (max-width: 600px) { .fluid { width: 100% !important; height: auto !important } }</style>${cases.map(([html]) => html).join('')}${saySizes('img')}`));
    const found = await waitFor(() => heard.find((one) => one.sizes)?.sizes ?? Promise.reject(new Error('no sizes yet')));
    window.removeEventListener('message', listen);
    expect(found).toEqual(cases.map(([, size]) => size));
  });

  it('writes addresses as the cleaner does, so that every link is found again', () => {
    const link = document.createElement('a');
    const all = addresses.trim().split('\n');
    expect(all.length).toBeGreaterThan(500);
    for (const address of all) {
      link.href = address;
      expect(link.href).toBe(address);
    }
  });

  it('says so when the message cannot be shown', async () => {
    await draw({ ...made('x'), show: () => Promise.reject(new Error('no')) });
    await waitFor(() => expect(document.querySelector('[role="alert"]')?.textContent).toContain('could not show this message'));
  });
});

describe('a conversation with a message in a frame', () => {
  const ana = { name: 'Ana', address: 'ana@example.com' };
  const message = (id: string) => ({ id, from: ana, to: [ana], date: 0, body: ['Hello'], raw: 'x', read: true });
  const conversation = { id: 'c', accountId: 'a', folder: 'inbox', tab: 'people', subject: 'Hello', starred: false } as const;
  const account = { name: 'Home', letter: 'H', className: 'pattern-1', style: {} };
  const scroller = () => document.querySelector<HTMLElement>('.reading-scroll')!;
  /** A message that takes the height it is told, like one whose pictures arrive late. */
  const LATE = '<div id="late" style="height:300px"></div><script>addEventListener("message", (event) => { late.style.height = `${event.data}px`; late.dispatchEvent(new Event("load")); })</script>';
  const grow = async (frame: HTMLIFrameElement, height: number) => {
    frame.contentWindow!.postMessage(height, '*');
    await waitFor(() => expect(frame.offsetHeight).toBe(height));
    await settle();
  };
  /** Two messages in a low pane, with both open. */
  const two = async (askPictures = false) => {
    await render(<div style={{ height: 300, display: 'grid' }}><ReadingPane account={account} conversation={{ ...conversation, messages: [message('1'), message('2')] }} unreadIds={['1']} frames={made(LATE)} askPictures={askPictures} /></div>);
    await waitFor(() => expect([...document.querySelectorAll('iframe')].map((one) => one.offsetHeight)).toEqual([300, 300]));
    await settle();
  };

  it('stays where the person scrolled to over a message, when a message gets taller', async () => {
    await two();
    expect(scroller().scrollTop).toBeGreaterThan(100);
    // What a wheel over a frame does: the page sees only that the messages moved.
    scroller().scrollTop = 40;
    await settle();
    await grow(document.querySelectorAll('iframe')[1]!, 900);
    expect(scroller().scrollTop).toBe(40);
  });

  it('stays where it is when the person opens the quoted text', async () => {
    await two();
    const last = document.querySelectorAll('iframe')[1]!;
    await grow(last, 50);
    const before = scroller().scrollTop;
    last.focus();
    await grow(last, 900);
    expect(scroller().scrollTop).toBe(before);
  });

  it('still goes to the newest message when a message gets shorter or taller by itself', async () => {
    await two();
    const [first, last] = document.querySelectorAll('iframe');
    await grow(first!, 20);
    await grow(last!, 50);
    await grow(last!, 900);
    const article = last!.closest('article')!;
    expect(Math.abs(article.getBoundingClientRect().top - scroller().getBoundingClientRect().top)).toBeLessThanOrEqual(2);
  });

  it('keeps the focus in the conversation after Show pictures', async () => {
    await two(true);
    page.getByRole('button', { name: 'Show pictures' }).first().element().focus();
    await userEvent.keyboard('{Enter}');
    await waitFor(() => expect(page.getByRole('button', { name: 'Show pictures' }).elements()).toHaveLength(1));
    expect(document.activeElement).toBe(scroller());
  });

  it('lets a menu close when the person clicks on it', async () => {
    await render(<><Menu label="View" items={[{ label: 'One' }]} /><MessageFrame frames={made('<div style="height:300px">Text</div>')} raw="x" title="Message" askPictures={false} /></>);
    await tall(300);
    await page.getByRole('button', { name: 'View' }).click();
    expect(document.querySelector('[role="menu"]')).not.toBe(null);
    await userEvent.click(page.frameLocator(page.elementLocator(frame()!)).getByText('Text'), { position: { x: 200, y: 200 } });
    await waitFor(() => expect(document.querySelector('[role="menu"]')).toBe(null));
  });

  it('scrolls to what is found far down in a message', async () => {
    await render(<div style={{ height: 500, display: 'grid' }}><ReadingPane account={account} conversation={{ ...conversation, messages: [message('1')] }} unreadIds={[]} frames={made('<div style="height:900px"></div><div style="height:40px">needle</div>')} askPictures={false} /></div>);
    await tall(940);
    await page.getByRole('button', { name: 'Find in this conversation' }).click();
    await page.getByRole('textbox', { name: 'Find in this conversation' }).fill('needle');
    await waitFor(() => expect(document.querySelector('.find-count')!.textContent).toBe('1 of 1'));
    await waitFor(() => expect(scroller().scrollTop).toBeGreaterThan(500));
  });

  it('loads no pictures because of Find, and loads them once the person closes and opens the message', async () => {
    const frames = made('<p>needle</p>');
    await render(<div style={{ height: 500, display: 'grid' }}><ReadingPane account={account} conversation={{ ...conversation, messages: [{ ...message('1'), raw: 'older' }, message('2')] }} unreadIds={[]} frames={frames} askPictures={false} /></div>);
    const asked = () => frames.show.mock.calls.filter(([raw]) => raw === 'older').map(([, , pictures]) => pictures);
    await page.getByRole('button', { name: 'Find in this conversation' }).click();
    await page.getByRole('textbox', { name: 'Find in this conversation' }).fill('needle');
    await waitFor(() => expect(document.querySelector('.find-count')!.textContent).toBe('1 of 2'));
    expect(asked()).toEqual([false]);
    await userEvent.keyboard('{Escape}');
    await settle();
    const head = document.querySelector<HTMLElement>('.message-head')!;
    expect(head.getAttribute('aria-expanded')).toBe('true');
    expect(asked()).toEqual([false]);
    await expect.element(page.getByRole('button', { name: 'Show pictures' })).toBeVisible();
    head.click();
    await settle();
    head.click();
    await waitFor(() => expect(asked()).toEqual([false, true]));
  });

  it('does not list a picture that shows in the text', async () => {
    const file = (name: string, position: number) => ({ name, size: 3, position, kept: true });
    const conversation = mailConversation(mailRow(1), [storedMessage({ attachments: [file('in-text.png', 1), file('beside.png', 2)] })]);
    await render(<ReadingPane account={account} conversation={conversation} unreadIds={[]} frames={made('<div style="height:100px"></div>', { inside: [1] })} askPictures={false} />);
    const said = () => document.querySelector('.message-body')!.textContent;
    await waitFor(() => expect(said()).not.toContain('in-text.png'));
    expect(said()).toContain('beside.png');
  });

  it('shows it, below an older message', async () => {
    for (const messages of [[message('1')], [message('1'), message('2')]]) {
      await render(<ReadingPane key={messages.length} account={account} conversation={{ ...conversation, messages }} unreadIds={[]} frames={made('<div style="height:300px"></div>')} askPictures={false} />);
      await tall(300);
    }
  });
});

describe('the question about a link', () => {
  const ask = async (address: string, names: string | null, unknown = false) => {
    const [open, close] = [vi.fn(), vi.fn()];
    await render(<LinkDialog question={{ address, names, unknown }} onOpen={open} onClose={close} />);
    return { open, close };
  };

  const said = (text: string) => waitFor(() => expect(document.querySelector('[role="status"]')?.textContent).toContain(text));

  it('names both sites, and opens nothing by default', async () => {
    const { open, close } = await ask('https://bad.example.net/login', 'bank.example.com');
    const text = document.querySelector('dialog')!.textContent;
    for (const part of ['bank.example.com', 'bad.example.net', 'https://bad.example.net/login']) expect(text).toContain(part);
    expect([...document.querySelectorAll('dd')].map((one) => one.textContent)).toEqual(['bank.example.com', 'bad.example.net']);
    expect(document.activeElement?.textContent).toBe('Cancel');
    await userEvent.keyboard('{Enter}');
    expect(close).toHaveBeenCalledOnce();
    expect(open).not.toHaveBeenCalled();
    const button = page.getByRole('button', { name: 'Open bad.example.net' });
    await new Promise((done) => setTimeout(done, 600));
    await button.click();
    expect(open).toHaveBeenCalledExactlyOnceWith('https://bad.example.net/login');
  });

  it('does not open with the second click of a double click', async () => {
    const { open } = await ask('https://bad.example.net/', 'bank.example.com');
    const button = page.getByRole('button', { name: 'Open bad.example.net' }).element() as HTMLButtonElement;
    const click = (detail: number) => button.dispatchEvent(new MouseEvent('click', { bubbles: true, detail }));
    click(1);
    await new Promise((done) => setTimeout(done, 600));
    click(2);
    expect(open).not.toHaveBeenCalled();
    click(1);
    expect(open).toHaveBeenCalledOnce();
  });

  it('fits in the dialog with a long site', async () => {
    await page.viewport(400, 600);
    const site = `${'a'.repeat(60)}.${'b'.repeat(60)}.example.net`;
    await ask(`https://${site}/`, 'bank.example.com');
    expect(document.querySelector('dialog')!.textContent).toContain(site);
    const body = document.querySelector('dialog')!;
    expect(body.scrollWidth).toBeLessThanOrEqual(body.clientWidth);
    expect(page.getByRole('button', { name: 'Open this site' }).query()).not.toBe(null);
  });

  it('reads who a mail link is for, and offers nothing to copy when that is nobody', async () => {
    await ask('mailto:?to=ana@example.com&subject=Hi', null);
    expect(document.querySelector('.link-whole')!.textContent).toBe('ana@example.com');
    await ask('mailto:?subject=Look&body=https://example.org', null);
    expect(document.querySelector('dialog')!.textContent).toContain('without an address');
    expect(page.getByRole('button', { name: 'Copy address' }).query()).toBe(null);
    expect(document.activeElement?.textContent).toBe('Close');
  });

  it('shows hidden marks and plus signs in a mail address as they are', async () => {
    for (const [address, text] of [
      ['mailto:?to=ana+news@example.com', 'ana+news@example.com'],
      ['mailto:ana%E2%80%AE@example.com', 'ana%E2%80%AE@example.com'],
      ['mailto:ana%E2%80%8B%C2%A0b%C3%A9@example.com', 'ana%E2%80%8B%C2%A0b\u00e9@example.com'],
    ]) {
      await ask(address!, null);
      expect(document.querySelector('.link-whole')!.textContent).toBe(text);
    }
  });

  it('says when a link cannot open', async () => {
    await ask('https://odd.example.net/', null, true);
    const dialog = document.querySelector('dialog')!;
    expect(dialog.textContent).toContain('Heron cannot open this link');
    expect(dialog.textContent).toContain('https://odd.example.net/');
    expect([...dialog.querySelectorAll('button')].map((button) => button.textContent)).toEqual(['Close']);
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
