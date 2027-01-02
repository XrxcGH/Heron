// The note about unread mail, in the small windows of the screen audit.
// It must leave the buttons of the reading pane whole.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { page } from 'vitest/browser';
import { App } from '../App';
import { mailAccount, mailConversation, mailRow, storedMessage, type madeMail } from '../mail/made';
import { mail } from '../native';
import { render, settle, unmount } from '../test/render';

vi.mock('../native', async () => {
  const { made } = await import('../accounts/made');
  const { madeMail } = await import('../mail/made');
  return { accounts: made(), mail: madeMail(), frames: null, quit: null, setUnread: () => {}, setWindowMode: () => {}, startup: null, storage: null, tray: null, updates: null };
});
const source = mail as unknown as ReturnType<typeof madeMail>;

beforeEach(() => {
  localStorage.clear();
  source.data.accounts = [mailAccount()];
  source.data.rows = [mailRow(0, { unread: true, subject: 'A rather long subject about the spring plant sale and who brings the tables' })];
  source.conversation.mockImplementation(async () => mailConversation(source.data.rows[0]!, [storedMessage({ read: false, preview: 'Hello and welcome. '.repeat(40) })]));
});
afterEach(unmount);

const box = (element: Element) => element.getBoundingClientRect();
/** Whether all of it shows, with nothing over any of its corners. */
function whole(element: Element) {
  const r = box(element);
  return [
    [r.left + 3, r.top + 3],
    [r.right - 3, r.top + 3],
    [r.left + 3, r.bottom - 3],
    [r.right - 3, r.bottom - 3],
    [r.left + r.width / 2, r.top + r.height / 2],
  ].every(([x, y]) => element.contains(document.elementFromPoint(x!, y!)));
}

// The sizes of these looks in ui-audit/limits.mjs.
it.each([
  ['compact-large', 1000, 640, { textSize: 150, density: 'compact', font: 'serif' }],
  ['laptop-150', 911, 512, { mode: 'dark', textSize: 110 }],
  ['narrow-dark-large', 480, 640, { mode: 'dark', textSize: 150, density: 'roomy' }],
])('leaves the buttons whole and the message in reach: %s', async (_name, width, height, settings) => {
  localStorage.setItem('heron.settings', JSON.stringify(settings));
  await page.viewport(width, height);
  await render(<App />);
  const row = await vi.waitFor(() => {
    const found = document.querySelector<HTMLElement>('.message-list [role="option"]');
    expect(found).not.toBeNull();
    return found!;
  });
  row.click();
  await vi.waitFor(() => expect(document.querySelector('.reading-note button')).not.toBeNull());
  const check = async () => {
    await vi.waitFor(() => {
      const buttons = [...document.querySelectorAll('.reading-actions button, .reading-note button')];
      expect(buttons.filter((button) => !whole(button)).map((button) => button.textContent || button.getAttribute('aria-label'))).toEqual([]);
    });
    const scroller = document.querySelector<HTMLElement>('.reading-scroll')!;
    // Room for at least a line, and the rest can be scrolled to.
    expect(scroller.clientHeight).toBeGreaterThanOrEqual(24);
    expect(getComputedStyle(scroller).overflowY).toBe('auto');
  };
  await check();
  await page.getByRole('button', { name: 'Find in this conversation', exact: true }).click();
  await settle();
  await check();
});
