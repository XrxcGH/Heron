import { describe, expect, it } from 'vitest';
import { conversationsIn, sampleMail } from './sample';
import { TABS } from './types';

const NOW = Date.UTC(2026, 11, 28, 15);
const box = sampleMail(5_000, NOW);
const newest = (c: (typeof box.conversations)[number]) => c.messages.at(-1)!.date;

describe('sampleMail', () => {
  it('makes 100,000 conversations in under a second', () => {
    const start = performance.now();
    expect(sampleMail(100_000, NOW).conversations).toHaveLength(100_000);
    expect(performance.now() - start).toBeLessThan(1_000);
  });
  it('is the same each time', () => {
    expect(sampleMail(500, NOW)).toEqual(sampleMail(500, NOW));
  });
  it('uses only example domains', () => {
    const addresses = [
      ...box.accounts.map((a) => a.address),
      ...box.conversations.flatMap((c) => c.messages.flatMap((m) => [m.from.address, ...m.to.map((p) => p.address)])),
    ];
    for (const address of new Set(addresses)) expect(address).toMatch(/^[a-z.]+@example\.(com|net|org)$/);
  });
  it('orders conversations newest first and their messages oldest first', () => {
    for (let i = 1; i < box.conversations.length; i++) {
      expect(newest(box.conversations[i]!)).toBeLessThanOrEqual(newest(box.conversations[i - 1]!));
    }
    for (const c of box.conversations) {
      expect(c.messages.map((m) => m.date)).toEqual(c.messages.map((m) => m.date).sort((a, b) => a - b));
    }
  });
});

describe('conversationsIn', () => {
  it('combines the account inboxes in All inboxes', () => {
    const all = conversationsIn(box, { account: 'all', folder: 'inbox' }, null);
    const each = box.accounts.flatMap((a) => conversationsIn(box, { account: a.id, folder: 'inbox' }, null));
    expect(new Set(each)).toEqual(new Set(all));
    expect(each).toHaveLength(all.length);
  });
  it('puts each inbox conversation in exactly one tab', () => {
    const inbox = { account: 'all', folder: 'inbox' } as const;
    const total = TABS.reduce((sum, tab) => sum + conversationsIn(box, inbox, tab).length, 0);
    expect(total).toBe(conversationsIn(box, inbox, null).length);
  });
  it('puts mail from a hidden tab in People', () => {
    const inbox = { account: 'all', folder: 'inbox' } as const;
    const people = conversationsIn(box, inbox, 'people').length + conversationsIn(box, inbox, 'updates').length;
    expect(conversationsIn(box, inbox, 'people', ['updates'])).toHaveLength(people);
  });
  it('keeps archived mail with its own account', () => {
    const archived = conversationsIn(box, { account: 'home', folder: 'archive' }, null);
    expect(archived.length).toBeGreaterThan(0);
    expect(archived.every((c) => c.accountId === 'home')).toBe(true);
  });
});
