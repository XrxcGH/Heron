import axe from 'axe-core';
import { afterEach, expect, it, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { DEFAULT_SETTINGS } from '../settings/settings';
import { render, settle, unmount } from '../test/render';
import { applyTheme } from '../theme/applyTheme';
import { ErrorScreen } from './ErrorScreen';

afterEach(unmount);

function Broken(): never {
  throw new Error('made up');
}

const focused = () => document.activeElement?.textContent;
const buttons = () => [...document.querySelectorAll('button')].map((button) => button.textContent);

it('shows what is inside while nothing fails', async () => {
  await render(<ErrorScreen>Mail</ErrorScreen>);
  expect(document.getElementById('root')!.textContent).toBe('Mail');
});

it('says what happened, and reloads or quits only when asked, also by keyboard', async () => {
  const reload = vi.fn();
  const quit = vi.fn();
  await render(
    <ErrorScreen reload={reload} quit={quit}>
      <Broken />
    </ErrorScreen>,
  );
  await expect.element(page.getByRole('alertdialog', { name: 'Heron ran into a problem' })).toBeVisible();
  expect(document.body.textContent).toContain('Heron has not changed any mail on your mail server.');
  expect(document.body.textContent).not.toContain('Nothing was deleted');
  expect(buttons()).toEqual(['Reload', 'Quit Heron']);
  expect(focused()).toBe('Reload');
  expect(reload).not.toHaveBeenCalled();
  await userEvent.keyboard('{Enter}');
  expect(reload).toHaveBeenCalledOnce();
  await userEvent.keyboard('{Tab}');
  expect(focused()).toBe('Quit Heron');
  await userEvent.keyboard('{Enter}');
  expect(quit).toHaveBeenCalledOnce();
});

it('has no Quit in a browser', async () => {
  await render(
    <ErrorScreen quit={null}>
      <Broken />
    </ErrorScreen>,
  );
  expect(buttons()).toEqual(['Reload']);
  expect(document.body.textContent).toContain('close this page and open it again');
});

it.each(['light', 'dark'] as const)('fits a small window with large %s text', async (mode) => {
  applyTheme({ ...DEFAULT_SETTINGS, mode, textSize: 150 }, false);
  document.title = 'Heron';
  document.documentElement.lang = 'en';
  await page.viewport(480, 480);
  await render(
    <ErrorScreen quit={() => {}}>
      <Broken />
    </ErrorScreen>,
  );
  await settle();
  for (const name of ['Reload', 'Quit Heron']) await expect.element(page.getByRole('button', { name })).toBeInViewport({ ratio: 1 });
  const { violations } = await axe.run(document, { runOnly: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'] });
  expect(violations.map((v) => v.id)).toEqual([]);
});
