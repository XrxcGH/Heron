import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { useState } from 'react';
import { mailRow } from '../mail/made';
import { sampleMail } from '../mail/sample';
import type { AccountMarks } from '../mail/marks';
import type { Conversation } from '../mail/types';
import { rowOf } from '../mail/source';
import type { Density } from '../settings/settings';
import { render, settle, unmount } from '../test/render';
import { MessageList } from './MessageList';
import { Rows, useRows } from './rows';

const NOW = Date.UTC(2026, 11, 28, 15);
let mail: Conversation[];
let setDensity: (density: Density) => void;
let setShown: (conversations: Conversation[]) => void;

type HarnessProps = { first?: string | null; width?: number; textSize?: number; accounts?: AccountMarks; edges?: boolean; also?: string[] };

function Harness({ first = null, width = 400, textSize = 100, accounts = {}, edges = true, also }: HarnessProps) {
  const [selected, setSelected] = useState(first);
  const [density, changeDensity] = useState<Density>('comfortable');
  const [shown, changeShown] = useState(mail);
  setDensity = changeDensity;
  setShown = changeShown;
  const rows = useRows(
    (from, count, keep) => ({
      total: shown.length,
      rows: shown.slice(from, from + count).map((conversation) => ({ ...rowOf(conversation, false), also })),
      at: keep.map((id) => {
        const index = shown.findIndex((conversation) => conversation.id === id);
        return index < 0 ? null : index;
      }),
    }),
    [shown],
    selected,
  );
  return (
    <div style={{ display: 'flex', width, height: 600 }}>
      <MessageList
        label="Test"
        list={rows}
        outgoing={false}
        selectedId={selected}
        density={density}
        textSize={textSize}
        show={{ preview: true, edges, accountName: true }}
        wide={false}
        now={NOW}
        accounts={accounts}
        justRead={null}
        onSelect={setSelected}
        onOpen={() => {}}
      />
    </div>
  );
}

const list = () => document.querySelector<HTMLElement>('[role="listbox"]')!;
const rows = () => [...document.querySelectorAll<HTMLElement>('[role="option"]')];
const selected = () => document.querySelector<HTMLElement>('[aria-selected="true"]');
const position = () => Number(selected()?.getAttribute('aria-posinset'));

function inView(row: HTMLElement) {
  const a = row.getBoundingClientRect();
  const b = list().getBoundingClientRect();
  return a.top >= b.top - 1 && a.bottom <= b.bottom + 1;
}

async function press(keys: string) {
  await userEvent.keyboard(keys);
  await settle();
}

beforeAll(async () => {
  await page.viewport(1280, 800);
  mail = sampleMail(100_000, NOW).conversations;
});
afterEach(unmount);

it('draws only the rows in view, and tells screen readers the full count', async () => {
  await render(<Harness />);
  expect(rows().length).toBeGreaterThan(5);
  expect(rows().length).toBeLessThan(100);
  expect(rows()[0]!.getAttribute('aria-setsize')).toBe('100000');
});

it('moves with the keyboard', async () => {
  await render(<Harness />);
  list().focus();
  await press('{ArrowDown}{ArrowDown}');
  expect(position()).toBe(2);
  await press('{PageDown}');
  expect(position()).toBe(8);
  await press('{PageUp}{ArrowUp}{ArrowUp}{ArrowUp}');
  expect(position()).toBe(1);
  await press('{End}');
  expect(position()).toBe(100_000);
  expect(inView(selected()!)).toBe(true);
  expect(list().getAttribute('aria-activedescendant')).toBe(selected()!.id);
  await press('{Home}');
  expect(position()).toBe(1);
  expect(inView(selected()!)).toBe(true);
});

it('keeps the selected row in the page after scrolling away', async () => {
  await render(<Harness first="3" />);
  list().scrollTop = 500_000;
  await settle();
  expect(position()).toBe(4);
  expect(document.getElementById(list().getAttribute('aria-activedescendant')!)).not.toBeNull();
});

it.each([
  ['compact', 74],
  ['comfortable', 84],
  ['roomy', 100],
] as const)('%s keeps the selected row in view at %i pixels', async (density, height) => {
  await render(<Harness first="50000" />);
  setDensity(density === 'comfortable' ? 'roomy' : 'comfortable');
  await settle();
  setDensity(density);
  await settle();
  expect(selected()!.getBoundingClientRect().height).toBe(height);
  expect(inView(selected()!)).toBe(true);
});

it('cuts long text instead of widening the row', async () => {
  const long = 'x'.repeat(400);
  mail = [{ ...mail[0]!, id: 'long', subject: long, messages: [{ ...mail[0]!.messages[0]!, from: { name: long, address: 'x@example.com' } }] }, ...mail.slice(1)];
  await render(<Harness />);
  expect(list().scrollWidth).toBe(list().clientWidth);
  const date = rows()[0]!.querySelector('.row-date')!.getBoundingClientRect();
  expect(date.right).toBeLessThanOrEqual(list().getBoundingClientRect().right);
  expect(date.width).toBeGreaterThan(20);
});

it('keeps the first row in view when the row height changes and nothing is selected', async () => {
  await render(<Harness />);
  const first = () => rows().find((row) => row.getBoundingClientRect().bottom > list().getBoundingClientRect().top + 1)!.getAttribute('aria-posinset');
  list().scrollTop = 1_000_000;
  await settle();
  const before = first();
  for (const density of ['compact', 'roomy', 'comfortable'] as const) {
    setDensity(density);
    await settle();
    expect(first(), density).toBe(before);
  }
});

it('starts another folder at the top', async () => {
  await render(<Harness />);
  list().scrollTop = 500_000;
  await settle();
  setShown(mail.slice(200, 900));
  await settle();
  expect(list().scrollTop).toBe(0);
});

describe('the top line of a row', () => {
  const root = document.documentElement;
  const spacing = document.createElement('style');
  spacing.textContent = '* { letter-spacing: 0.12em !important; word-spacing: 0.16em !important }';
  afterEach(() => {
    spacing.remove();
    root.style.removeProperty('--text-scale');
    root.removeAttribute('data-font');
  });

  /** Rows with a star, a clip, an account, a count, and the longest date, in a list this wide for the default text size. */
  async function drawFull(width: number, textSize = 100, count = 28) {
    const [first] = sampleMail(1, NOW).conversations;
    const message = { ...first!.messages[0]!, from: { name: 'Margaret Featherstonehaugh', address: 'm@example.com' }, date: new Date(2025, 11, 28, 12).getTime(), attachment: { name: 'plan.pdf', size: '1 MB' } };
    mail = [{ ...first!, starred: true, folder: 'inbox', messages: Array.from({ length: count }, () => message) }];
    root.style.setProperty('--text-scale', String(textSize / 100));
    await render(<Harness width={(width * textSize) / 100} textSize={textSize} accounts={{ [first!.accountId]: { name: 'Garden club', letter: 'G', className: 'pattern-1', style: {} } }} />);
    return rows()[0]!;
  }
  const box = (row: HTMLElement, part: string) => row.querySelector(part)!.getBoundingClientRect();

  // The narrowest list is 238 px wide, and 11 less with a scroll bar.
  it.each([90, 100, 110, 125, 150].flatMap((textSize) => [[textSize, 'usual'], [textSize, 'wide']] as const))('covers nothing at any width, at %i percent text with %s spacing', async (textSize, letters) => {
    if (letters === 'wide') document.head.append(spacing);
    for (const font of ['hyperlegible', 'system', 'serif']) {
      root.setAttribute('data-font', font);
      for (const width of [227, 238, 270, 290, 300, 302, 307, 310, 317, 321, 323, 330, 400]) {
        const row = await drawFull(width, textSize, letters === 'wide' ? 128 : 28);
        const name = `${font}, ${width}`;
        const parts = ['.row-from', '.row-count', '.row-star', '.row-star ~ .icon', '.tile', '.row-date'].map((part) => box(row, part));
        for (const [i, a] of parts.entries()) {
          expect(a.width, name).toBeGreaterThan(0);
          expect(a.right, name).toBeLessThanOrEqual(row.getBoundingClientRect().right - 15.9);
          for (const b of parts.slice(i + 1)) expect(a.right <= b.left + 0.1 || b.right <= a.left + 0.1 || a.bottom <= b.top + 0.1 || b.bottom <= a.top + 0.1, name).toBe(true);
        }
        const subject = box(row, '.row-subject');
        const star = box(row, '.row-star');
        expect(subject.right <= star.left || star.bottom <= subject.top + 0.1, name).toBe(true);
        // With wide spacing in the narrowest list, the sender gives way before the date leaves the row.
        expect(parts[0]!.width, name).toBeGreaterThanOrEqual((letters === 'wide' && width < 300 ? 0.28 : 0.64) * textSize - 0.1);
        expect(row.textContent).toContain('Garden club');
      }
    }
  });

  it('takes no space for parts that are missing in a narrow list', async () => {
    const row = await drawFull(238, 100, 1);
    row.querySelector('.row-marks')!.replaceChildren();
    const edge = row.getBoundingClientRect().right - 16;
    expect(box(row, '.row-subject').right).toBeCloseTo(edge, 0);
    expect(box(row, '.row-date').right).toBeCloseTo(edge, 0);
    expect(box(row, '.row-date').left - box(row, '.row-from').right).toBeCloseTo(8, 0);
  });

  it('shortens the name of the account when the sender has no more to give', async () => {
    const whole = box(await drawFull(500), '.row-account').width;
    const row = await drawFull(330);
    expect(box(row, '.row-from').width).toBeCloseTo(64, 0);
    expect(box(row, '.row-account').width).toBeGreaterThan(0);
    expect(box(row, '.row-account').width).toBeLessThan(whole - 10);
    expect(box(row, '.row-count').right).toBeLessThanOrEqual(box(row, '.row-star').left);
  });
});

describe('what a row shows', () => {
  const [first] = sampleMail(1, NOW).conversations;
  const home = { [first!.accountId]: { name: 'Home', letter: 'H', className: 'pattern-1', style: {} } };
  const one = (subject: string, name: string) => {
    mail = [{ ...first!, subject, folder: 'inbox', messages: [{ ...first!.messages[0]!, from: { name, address: 'ana@example.com' } }] }];
    return mail;
  };
  afterEach(() => {
    mail = sampleMail(100_000, NOW).conversations;
  });

  it('puts the count right after a short name', async () => {
    one('Hello', 'Al');
    mail = [{ ...mail[0]!, messages: [mail[0]!.messages[0]!, mail[0]!.messages[0]!] }];
    await render(<Harness />);
    const from = rows()[0]!.querySelector('.row-from')!;
    const text = document.createRange();
    text.selectNodeContents(from);
    expect(rows()[0]!.querySelector('.row-count')!.getBoundingClientRect().left - text.getBoundingClientRect().right).toBeLessThanOrEqual(9);
  });

  it('hides the letter of the account together with its mark', async () => {
    one('Hello', 'Ana');
    await render(<Harness accounts={home} edges={false} />);
    expect(rows()[0]!.querySelector('.tile')).toBeNull();
    expect(rows()[0]!.textContent).toContain('Home');
  });

  it('marks a row with every account that has its message', async () => {
    one('Hello', 'Ana');
    const both = { ...home, work: { name: 'Work', letter: 'W', className: 'pattern-2', style: {} } };
    await render(<Harness accounts={both} also={['work']} />);
    expect([...rows()[0]!.querySelectorAll('.tile')].map((tile) => tile.textContent)).toEqual(['H', 'W']);
    expect(rows()[0]!.textContent).toContain('Home, Work');
  });

  it('cuts right to left text at its end', async () => {
    const words = '\u05E9\u05DC\u05D5\u05DD '.repeat(30);
    one(words, words);
    await render(<Harness />);
    for (const part of ['.row-from', '.row-subject', '.row-snippet']) expect(rows()[0]!.querySelector(part)!.getAttribute('dir'), part).toBe('auto');
    expect(getComputedStyle(rows()[0]!.querySelector('.row-subject')!).direction).toBe('rtl');
  });

  it('shows words for a missing subject, and the address for a missing name', async () => {
    one('', '');
    await render(<Harness />);
    expect(rows()[0]!.querySelector('.row-subject')!.textContent).toBe('No subject');
    expect(rows()[0]!.querySelector('.row-from')!.textContent).toBe('ana@example.com');
  });
});

it('reads enough rows for a window that shows more than are usually kept', () => {
  const all = Array.from({ length: 1000 }, (_, number) => mailRow(number));
  const rows = new Rows((from, count) => ({ total: all.length, rows: all.slice(from, from + count), at: [] }), () => {});
  rows.open();
  for (const [first, last] of [[0, 250], [120, 370]] as const) {
    rows.need(first, last);
    for (let index = first; index <= last; index++) expect(rows.at(index)?.id).toBe(`m${index}`);
  }
});

it('does not read the same place again and again when the app gives fewer rows than asked', () => {
  const all = Array.from({ length: 1000 }, (_, number) => mailRow(number));
  const load = vi.fn((from: number, count: number) => ({ total: all.length, rows: all.slice(from, from + Math.min(count, 200)), at: [] }));
  const rows = new Rows(load, () => {});
  rows.open();
  rows.need(0, 250);
  rows.need(0, 250);
  expect(load.mock.calls.length).toBeLessThan(4);
  expect(rows.at(199)?.id).toBe('m199');
});
