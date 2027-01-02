import { afterEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { App } from '../App';
import { render, unmount } from '../test/render';

const startup = vi.hoisted(() => ({ isOn: vi.fn(async () => true), set: vi.fn(async () => {}) }));
vi.mock('../native', () => ({ accounts: null, startup, frames: null, quit: null, setUnread: () => {}, setWindowMode: () => {}, storage: null, tray: null, updates: null }));

afterEach(unmount);

it('says that a reset leaves Start with Windows as it is, and leaves it', async () => {
  localStorage.setItem('heron.settings', JSON.stringify({ startupOffered: true, density: 'roomy' }));
  await render(<App />);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('button', { name: 'Reset all settings' }).click();
  expect(document.querySelector('.reset-all p')!.textContent).toContain('Start with Windows stays as it is.');
  await page.getByRole('button', { name: 'Reset all settings' }).click();
  expect(startup.set).not.toHaveBeenCalled();
});

it.each([100, 150])('has the same space below every title with text at %i percent', async (textSize) => {
  await page.viewport(1280, 800);
  localStorage.setItem('heron.settings', JSON.stringify({ startupOffered: true, textSize }));
  await render(<App />);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const gaps = [...document.querySelectorAll('.setting-text')].map((text) => text.querySelector('p')!.getBoundingClientRect().top - text.querySelector('h3')!.getBoundingClientRect().top);
  expect(gaps.length).toBeGreaterThan(10);
  expect(Math.max(...gaps) - Math.min(...gaps)).toBeLessThan(0.5);
});
