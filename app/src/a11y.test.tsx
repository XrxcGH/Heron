import axe from 'axe-core';
import { afterEach, beforeEach, expect, it } from 'vitest';
import { page } from 'vitest/browser';
import { App } from './App';
import { render, settle, unmount } from './test/render';

async function problems() {
  // Colors fade in, so wait for them.
  await new Promise((done) => setTimeout(done, 200));
  const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
  return violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(' ')).slice(0, 3).join(' | ')}`);
}

beforeEach(async () => {
  localStorage.clear();
  await page.viewport(1280, 800);
});
afterEach(unmount);

const LOOKS = [
  { mode: 'light' },
  { mode: 'dark' },
  { mode: 'light', accent: '#fffbcc', textSize: 150 },
  { mode: 'dark', accent: '#000000', textSize: 125, corners: 'round' },
];

it.each(LOOKS)('has no accessibility violations with %j', async (look) => {
  localStorage.setItem('heron.settings', JSON.stringify(look));
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await render(<App />);
  document.querySelectorAll<HTMLElement>('.message-list [role="option"]')[1]!.click();
  await settle();
  expect(await problems()).toEqual([]);
  await page.getByRole('button', { name: 'View', exact: true }).click();
  expect(await problems()).toEqual([]);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await settle();
  expect(await problems()).toEqual([]);
});
