import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { useState } from 'react';
import type { Command } from '../commands/commands';
import { render, settle, unmount } from '../test/render';
import { SearchBox } from './SearchBox';
import './shell.css';

const run = vi.fn();
const commands = (count: number): Command[] => Array.from({ length: count }, (_, i) => ({ id: `c${i}`, title: `Thing ${i}`, group: 'Command', run: () => run(i) }));

let setCount: (count: number) => void;
function Harness({ first }: { first: number }) {
  const [count, change] = useState(first);
  setCount = change;
  return (
    <div className="app">
      <button type="button">Before</button>
      <SearchBox commands={commands(count)} onLeave={() => {}} />
    </div>
  );
}
const input = () => document.querySelector<HTMLInputElement>('#search')!;
const before = () => document.querySelector('button')!;

async function type(keys: string) {
  input().focus();
  await userEvent.keyboard(keys);
  await settle();
}

beforeEach(async () => {
  run.mockClear();
  await page.viewport(1280, 800);
});
afterEach(unmount);

it('says when there are more results than it shows', async () => {
  await render(<Harness first={23} />);
  await type('thing');
  expect(document.querySelector('[role="status"]')!.textContent).toContain('Showing 10 of 23. Type more to narrow the list.');
  setCount(10);
  await settle();
  expect(document.querySelector('[role="status"]')!.textContent).not.toContain('Showing');
});

it('runs the last result when the results got fewer than the one that was chosen', async () => {
  await render(<Harness first={8} />);
  await type('thing{ArrowUp}');
  setCount(3);
  await settle();
  expect(document.querySelector('[aria-selected="true"]')?.textContent).toContain('Thing 2');
  await userEvent.keyboard('{Enter}');
  expect(run).toHaveBeenCalledWith(2);
});

it('remembers where focus came from after the window was left and came back to', async () => {
  await render(<Harness first={3} />);
  before().focus();
  input().focus();
  // What Alt+Tab does: the box hears that it lost focus and then got it, from nowhere, and stays the active element.
  input().dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
  input().dispatchEvent(new FocusEvent('focusin', { bubbles: true }));
  await settle();
  await userEvent.keyboard('thing{Enter}');
  expect(document.activeElement).toBe(before());
});

it('keeps the chosen result in view', async () => {
  await page.viewport(640, 300);
  await render(<Harness first={10} />);
  await type('thing{ArrowUp}');
  const box = document.querySelector('.search-results')!.getBoundingClientRect();
  const chosen = document.querySelector('[aria-selected="true"]')!.getBoundingClientRect();
  expect(chosen.bottom).toBeLessThanOrEqual(box.bottom);
  expect(chosen.top).toBeGreaterThanOrEqual(box.top);
});
