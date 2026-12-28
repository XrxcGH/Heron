// Every mark sits level with the text beside it: its middle is between the middles of a capital and a lowercase letter.
import { afterEach, beforeEach, expect, it } from 'vitest';
import { page } from 'vitest/browser';
import { App } from './App';
import { render, settle, unmount } from './test/render';

const MARKS = '.icon, .tile, input[type="checkbox"], input[type="color"]';
const pen = document.createElement('canvas').getContext('2d')!;

/** The middle of a capital and of a lowercase letter, on the first line of the text. */
function middles(text: Text): [number, number] {
  const style = getComputedStyle(text.parentElement!);
  pen.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const range = document.createRange();
  range.selectNodeContents(text);
  const line = range.getClientRects()[0]!;
  const { fontBoundingBoxAscent: ascent, fontBoundingBoxDescent: descent } = pen.measureText('x');
  const baseline = line.top + (line.height - ascent - descent) / 2 + ascent;
  return [baseline - pen.measureText('H').actualBoundingBoxAscent / 2, baseline - pen.measureText('x').actualBoundingBoxAscent / 2];
}

/** The nearest visible text in the same row of controls. */
function textBeside(mark: Element): Text | null {
  const at = mark.getBoundingClientRect();
  for (let box = mark.parentElement, up = 0; box && up < 3; box = box.parentElement, up++) {
    const walker = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
    const beside: { text: Text; gap: number }[] = [];
    while (walker.nextNode()) {
      const text = walker.currentNode as Text;
      if (!text.data.trim() || mark.contains(text) || text.parentElement!.closest('.sr-only, .tile')) continue;
      const range = document.createRange();
      range.selectNodeContents(text);
      const line = range.getClientRects()[0];
      if (!line || line.width < 2 || text.parentElement!.clientWidth === 1 || line.bottom < at.top || line.top > at.bottom) continue;
      const gap = Math.max(line.left - at.right, at.left - line.right);
      if (gap < 40) beside.push({ text, gap });
    }
    if (beside.length) return beside.sort((a, b) => a.gap - b.gap)[0]!.text;
  }
  return null;
}

function uneven(): string[] {
  const found = new Set<string>();
  for (const mark of document.querySelectorAll(MARKS)) {
    const box = mark.getBoundingClientRect();
    if (!box.width || !mark.checkVisibility()) continue;
    const text = textBeside(mark);
    if (!text) continue;
    const [capital, lower] = middles(text);
    const middle = (box.top + box.bottom) / 2;
    const off = middle < capital ? middle - capital : middle > lower ? middle - lower : 0;
    if (Math.abs(off) > 1) found.add(`${mark.getAttribute('class') ?? mark.tagName} beside "${text.data}": ${off.toFixed(1)}`);
  }
  return [...found];
}

beforeEach(async () => {
  localStorage.clear();
  await page.viewport(1280, 800);
});
afterEach(unmount);

it.each(['hyperlegible', 'system', 'serif'].flatMap((font) => [90, 100, 125, 150].map((textSize) => [font, textSize] as const)))(
  'keeps marks level with %s text at %i percent',
  async (font, textSize) => {
    const problems: string[] = [];
    for (const density of ['compact', 'roomy']) {
      localStorage.setItem('heron.settings', JSON.stringify({ font, textSize, density }));
      await render(<App />);
      await document.fonts.ready;
      const attached = [...document.querySelectorAll<HTMLElement>('.message-list [role="option"]')].find((row) => row.textContent!.includes('Has attachment'));
      attached?.click();
      await settle();
      problems.push(...uneven());
      document.querySelector<HTMLElement>('[aria-haspopup="menu"]:nth-child(1)')!.click();
      await settle();
      problems.push(...uneven());
    }
    document.querySelector<HTMLElement>('.topbar-end [aria-label="Settings"]')!.click();
    await settle();
    problems.push(...uneven());
    expect([...new Set(problems)]).toEqual([]);
  },
);
