import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { App } from '../App';
import { render, settle, unmount } from '../test/render';

vi.mock('../native', async () => {
  const { account, made } = await import('./made');
  return { accounts: made([account()]), frames: null, mail: null, quit: null, setUnread: () => {}, setWindowMode: () => {}, startup: null, storage: null, tray: null, updates: null };
});

beforeEach(async () => {
  await page.viewport(1280, 800);
  localStorage.clear();
});
afterEach(unmount);

const button = (name: string) => page.getByRole('button', { name, exact: true });
const pages = () => [...document.querySelectorAll('main')].map((main) => main.getAttribute('aria-label'));
async function press(keys: string) {
  await userEvent.keyboard(keys);
  await settle();
}

it('opens the accounts from Settings, and Escape goes back one step at a time', async () => {
  await render(<App />);
  await button('Settings').click();
  await button('Manage accounts').click();
  await settle();
  expect(pages()).toEqual(['Accounts', 'Mail']);
  expect(document.activeElement!.textContent).toBe('Accounts');
  await button('Remove Studio').click();
  await settle();
  expect(document.querySelector('dialog')).not.toBeNull();
  await press('{Escape}');
  expect(document.querySelector('dialog')).toBeNull();
  expect(pages()).toEqual(['Accounts', 'Mail']);
  await press('{Escape}');
  expect(pages()).toEqual(['Settings', 'Mail']);
  expect(document.activeElement!.textContent).toBe('Manage accounts');
  await press('{Escape}');
  expect(pages()).toEqual(['Mail']);
  expect(document.activeElement).toBe(button('Settings').element());
});

it('finds the accounts by search', async () => {
  await render(<App />);
  await page.getByRole('combobox').fill('password');
  await settle();
  await press('{Enter}');
  expect(pages()).toEqual(['Accounts', 'Mail']);
});
