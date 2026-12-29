import { afterEach, beforeAll, expect, it } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { useState } from 'react';
import { sampleMail } from '../mail/sample';
import type { Conversation } from '../mail/types';
import type { Density } from '../settings/settings';
import { render, settle, unmount } from '../test/render';
import { MessageList } from './MessageList';

const NOW = Date.UTC(2026, 11, 28, 15);
let mail: Conversation[];
let setDensity: (density: Density) => void;
let setShown: (conversations: Conversation[]) => void;

function Harness({ first = null }: { first?: string | null }) {
  const [selected, setSelected] = useState(first);
  const [density, changeDensity] = useState<Density>('comfortable');
  const [shown, changeShown] = useState(mail);
  setDensity = changeDensity;
  setShown = changeShown;
  return (
    <div style={{ display: 'flex', width: 400, height: 600 }}>
      <MessageList
        label="Test"
        conversations={shown}
        selectedId={selected}
        density={density}
        textSize={100}
        show={{ preview: true, edges: true, accountName: true }}
        wide={false}
        now={NOW}
        accounts={{}}
        isUnread={() => false}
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
