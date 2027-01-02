// A made-up source of real mail for the tests. Nothing here reaches a server.
import { vi } from 'vitest';
import type { Change, MailAccount, MailConversation, MailSource, Row, Slice, StoredMessage } from './source';

export const mailAccount = (part: Partial<MailAccount> = {}): MailAccount => ({
  id: '1',
  name: 'Studio',
  address: 'ana@example.com',
  others: [],
  state: { is: 'ready' },
  lastSync: Date.UTC(2026, 0, 5, 12),
  ...part,
});

/** The lower the number, the newer the mail. */
export const mailRow = (number: number, part: Partial<Row> = {}): Row => ({
  id: `m${number}`,
  accountId: '1',
  subject: `Subject ${number}`,
  people: [{ name: 'Lee', address: 'lee@example.net' }],
  preview: 'Hello',
  date: Date.UTC(2026, 0, 5, 12) - number * 60_000,
  count: 1,
  unread: false,
  starred: false,
  attachment: false,
  ...part,
});

export const storedMessage = (part: Partial<StoredMessage> = {}): StoredMessage => ({
  id: '1',
  from: { name: 'Lee', address: 'lee@example.net' },
  to: [{ name: 'Ana', address: 'ana@example.com' }],
  date: Date.UTC(2026, 0, 5, 12),
  read: true,
  preview: 'Hello',
  damaged: false,
  cutOff: false,
  attachments: [],
  ...part,
});

export const mailConversation = (row: Row, messages = [storedMessage({ id: `${row.id}-1`, read: !row.unread })]): MailConversation => ({
  id: row.id,
  accountId: row.accountId,
  subject: row.subject,
  messages,
});

/** The most rows that one read gives. Keep it the same as MOST_ROWS in the app. */
const MOST_ROWS = 1000;

/** Change `data`, and then `tell` the page, as the app does. Every folder holds the same rows. */
export function madeMail(accounts: MailAccount[] = [], rows: Row[] = []) {
  const listeners = new Set<(change: Change) => void>();
  const data = { accounts, rows };
  const slice = (from: number, count: number, keep: string[]): Slice => ({
    total: data.rows.length,
    rows: data.rows.slice(from, from + Math.min(count, MOST_ROWS)),
    at: keep.map((id) => {
      const index = data.rows.findIndex((row) => row.id === id);
      return index < 0 ? null : index;
    }),
  });
  return {
    data,
    slice,
    tell(change: Partial<Change> = {}) {
      for (const listener of listeners) listener({ lists: true, conversations: [], ...change });
    },
    accounts: vi.fn<MailSource['accounts']>(async () => data.accounts),
    unread: vi.fn<MailSource['unread']>(async () => ({})),
    list: vi.fn<MailSource['list']>(async (_folder, _tab, from, count, keep) => slice(from, count, keep)),
    conversation: vi.fn<MailSource['conversation']>(async (id) => {
      const row = data.rows.find((next) => next.id === id);
      return row ? mailConversation(row) : null;
    }),
    check: vi.fn<() => void>(),
    onChange(listener: (change: Change) => void) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
  };
}
