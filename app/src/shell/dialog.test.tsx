// What the styles of every dialog must keep, whatever it says.
import { afterEach, beforeEach, expect, it } from 'vitest';
import { page } from 'vitest/browser';
import { LinkDialog } from '../reading/LinkDialog';
import { render, settle, unmount } from '../test/render';
import '../reading/reading.css';
import './shell.css';

const SITE = 'accounts.example-bank-security.example';
const dialog = () => document.querySelector('dialog')!;
const link = (names: string | null, unknown = false) => <LinkDialog question={{ address: `https://${SITE}/in`, names, unknown }} onOpen={() => {}} onClose={() => {}} />;

beforeEach(async () => {
  await page.viewport(1280, 800);
});
afterEach(() => {
  unmount();
  document.documentElement.style.removeProperty('--text-scale');
});

it('says which thing not to open, and what to do about a link that cannot open', async () => {
  await render(link('example.com'));
  expect(dialog().textContent).toContain('do not open the link.');
  await render(link(null, true));
  expect(dialog().textContent).toContain('Open the message again and select the link there once more.');
});

it('shows the whole button that opens a long site', async () => {
  document.documentElement.style.setProperty('--text-scale', '1.5');
  await page.viewport(320, 640);
  await render(link('example.com'));
  const open = [...dialog().querySelectorAll('button')].at(-1)!;
  expect(open.scrollWidth).toBeLessThanOrEqual(open.clientWidth);
  expect(open.getBoundingClientRect().right).toBeLessThanOrEqual(dialog().getBoundingClientRect().right - 8);
});

it('keeps some of its words in view in the smallest window', async () => {
  document.documentElement.style.setProperty('--text-scale', '1.5');
  await page.viewport(320, 320);
  await render(link('example.com'));
  await settle();
  const words = dialog().querySelector<HTMLElement>('.dialog-body')!;
  const [box, around] = [words.getBoundingClientRect(), dialog().getBoundingClientRect()];
  // What is seen of the words is at least two lines.
  expect(Math.min(box.bottom, around.bottom) - Math.max(box.top, around.top)).toBeGreaterThanOrEqual(2 * 1.45 * parseFloat(getComputedStyle(words).fontSize));
});

it('breaks a long path in a paragraph', async () => {
  await page.viewport(480, 480);
  await render(
    <dialog open>
      <p>{`C:\\${'AnExtremelyLongFolderNameWithoutAnySpace'.repeat(4)}`}</p>
    </dialog>,
  );
  const words = dialog().querySelector('p')!;
  expect(words.scrollWidth).toBeLessThanOrEqual(words.clientWidth);
});

it('lets a click through the box that shows the address of a link', async () => {
  await render(
    <>
      <a href="#there" style={{ position: 'fixed', bottom: 0, left: 0 }}>
        A link
      </a>
      <div className="link-address">https://example.com</div>
    </>,
  );
  const link = document.querySelector('a')!;
  const { left, top, width, height } = link.getBoundingClientRect();
  expect(document.elementFromPoint(left + width / 2, top + height / 2)).toBe(link);
});
