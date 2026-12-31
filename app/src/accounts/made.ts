// A made-up app for the tests. Nothing here reaches a server.
import { vi } from 'vitest';
import type { Account, Accounts, Details, Found, Server } from './source';

export const server = (host: string, port = 993): Server => ({ host, port, security: 'tls', login: 'address' });

export const found = (part: Partial<Found> = {}): Found => ({
  imap: server('imap.example.com'),
  smtp: server('smtp.example.com', 465),
  signIn: 'password',
  source: 'published',
  confirm: false,
  ...part,
});

export const account = (part: Partial<Account> = {}): Account => ({
  id: '1',
  name: 'Studio',
  address: 'ana@example.com',
  kind: 'imap',
  lastSync: Date.UTC(2026, 0, 5, 12),
  problem: null,
  removing: false,
  ...part,
});

export const details: Extract<Details, { signIn: 'password' }> = {
  signIn: 'password',
  servers: { imap: server('imap.example.com'), smtp: server('smtp.example.com', 465) },
  reading: 'ana@example.com',
  sending: 'ana@example.com',
  appPassword: false,
};

export function made(list: Account[] = []) {
  return {
    list: vi.fn<Accounts['list']>(async () => list),
    details: vi.fn<Accounts['details']>(async () => details),
    findServers: vi.fn<Accounts['findServers']>(async () => [found()]),
    check: vi.fn<Accounts['check']>(async () => null),
    hasGoogleClient: vi.fn<Accounts['hasGoogleClient']>(async () => true),
    readGoogleClient: vi.fn<Accounts['readGoogleClient']>(async () => null),
    googleSignIn: vi.fn<Accounts['googleSignIn']>(async () => null),
    add: vi.fn<Accounts['add']>(async () => true),
    edit: vi.fn<Accounts['edit']>(async () => {}),
    remove: vi.fn<Accounts['remove']>(async () => {}),
  };
}
