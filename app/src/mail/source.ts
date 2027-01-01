// Where the page gets its mail: the sample mail, or the mail that the app keeps. The two never mix.
import type { Problem } from '../accounts/source';
import type { Files } from '../reading/files';
import { conversationsIn, tabOf } from './sample';
import { folderKey, type Account, type Conversation, type FolderRef, type Mailbox, type Message, type Person, type Tab } from './types';

export type MailAccount = Account & {
  /** The folders or labels that are not one of the six, in the order to show them. */
  others: { id: string; name: string }[];
  state: { is: 'ready' } | { is: 'syncing'; done: number; total: number } | { is: 'problem'; problem: Problem };
  /** Milliseconds since 1970. */
  lastSync: number | null;
};

/** One row of the message list. */
export type Row = {
  id: string;
  accountId: string;
  /** In All inboxes and other combined views, the other accounts that have a copy of the message. */
  also?: string[];
  subject: string;
  /** Whom the row names: who the newest message is from, or in Sent and Drafts whom it is to. */
  people: Person[];
  preview: string;
  date: number;
  count: number;
  unread: boolean;
  starred: boolean;
  attachment: boolean;
};

export type Slice = {
  total: number;
  rows: Row[];
  /** Where each conversation of `keep` is now, counted from the newest, or `null` when the folder no longer has it. */
  at: (number | null)[];
};

/** What to read again. The accounts are read again after every change. */
export type Change = { lists: boolean; conversations: string[] };

/** A message of real mail. Its text is not here, because it is shown by id. */
export type StoredMessage = Omit<Message, 'body' | 'raw' | 'quoted' | 'attachment'> & {
  /** The start of its text. */
  preview: string;
  /** It is damaged on this computer, and will be fetched again. */
  damaged: boolean;
  /** It has more parts than Heron reads, so some of it does not show. */
  cutOff: boolean;
  /** `position` is where it is in the message, and `kept` whether it is still on this computer. */
  attachments: { name: string; size: number; position: number; kept: boolean }[];
};

export type MailConversation = {
  id: string;
  accountId: string;
  subject: string;
  /** Pictures in Spam wait for a click. */
  spam?: boolean;
  /** Oldest first. There is always at least one. */
  messages: (Message | StoredMessage)[];
};

/** An answer that is there at once, as for sample mail, is shown in the same frame. */
type Answer<T> = T | Promise<T>;

export type MailSource = {
  accounts(): Answer<MailAccount[]>;
  /** By `folderKey`. */
  unread(): Answer<Record<string, number>>;
  list(folder: FolderRef, tab: Tab | null, from: number, count: number, keep: string[]): Answer<Slice>;
  /** As seen from `folder`, because mail in Spam and Trash shows only there. `null` when it is gone. */
  conversation(id: string, folder: FolderRef): Answer<MailConversation | null>;
  /** Returns how to stop. */
  onChange(listener: (change: Change) => void): () => void;
  /** Only sample mail is marked read when it is opened, until real mail can be changed. */
  markRead?(id: string): void;
  /** Looks for new mail now. Sample mail has nowhere to look. */
  check?(): void;
  /** The originals of stored mail and their attachments. Sample mail has neither. */
  files?: Files;
};

const isUnread = (conversation: Conversation) => conversation.messages.some((message) => !message.read);

export function rowOf(conversation: Conversation, unread = isUnread(conversation)): Row {
  const { id, accountId, folder, subject, starred, messages } = conversation;
  const latest = messages.at(-1)!;
  return {
    id,
    accountId,
    subject,
    people: folder === 'sent' || folder === 'drafts' ? latest.to : [latest.from],
    preview: latest.body.join(' '),
    date: latest.date,
    count: messages.length,
    unread,
    starred,
    attachment: messages.some((message) => message.attachment),
  };
}

/** The sample mail. `read` holds what was opened, and `hidden` the tabs that are put away. */
export function sampleSource(box: Mailbox, read: Set<string>, hidden: Tab[]): MailSource {
  const listeners = new Set<(change: Change) => void>();
  const folders = new Map<string, Conversation[]>();
  const unread = (conversation: Conversation) => !read.has(conversation.id) && isUnread(conversation);
  const find = (id: string) => box.conversations.find((conversation) => conversation.id === id);
  return {
    accounts: () => box.accounts.map((account) => ({ ...account, others: [], state: { is: 'ready' }, lastSync: null })),
    unread() {
      const counts: Record<string, number> = {};
      const add = (key: string) => (counts[key] = (counts[key] ?? 0) + 1);
      for (const c of box.conversations) {
        if (!unread(c)) continue;
        add(folderKey({ account: 'all', folder: c.folder }));
        add(folderKey({ account: c.accountId, folder: c.folder }));
        if (c.folder === 'inbox') {
          const shown = tabOf(c, hidden);
          add(`all:${shown}`);
          add(`${c.accountId}:${shown}`);
        }
      }
      return counts;
    },
    list(folder, tab, from, count, keep) {
      const key = `${folderKey(folder)} ${tab}`;
      let all = folders.get(key);
      if (!all) folders.set(key, (all = conversationsIn(box, folder, tab, hidden)));
      return {
        total: all.length,
        rows: all.slice(from, from + count).map((c) => rowOf(c, unread(c))),
        at: keep.map((id) => {
          const index = all.findIndex((c) => c.id === id);
          return index < 0 ? null : index;
        }),
      };
    },
    conversation(id) {
      const found = find(id);
      if (!found) return null;
      const { accountId, subject, folder, messages } = found;
      return { id, accountId, subject, spam: folder === 'spam', messages: read.has(id) ? messages.map((message) => ({ ...message, read: true })) : messages };
    },
    onChange(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    markRead(id) {
      const found = find(id);
      if (!found || !unread(found)) return;
      read.add(id);
      for (const listener of listeners) listener({ lists: true, conversations: [] });
    },
  };
}

/** The mail that the app keeps. */
export function realMail(
  invoke: <T>(command: string, values: Record<string, unknown>) => Promise<T>,
  onEvent: <T>(name: string, heard: (value: T) => void, listening?: () => void) => () => void,
): MailSource {
  return {
    accounts: () => invoke('mail_accounts', {}),
    unread: () => invoke('mail_unread', {}),
    list: (folder, tab, from, count, keep) => invoke('list_mail', { folder, tab, from, count, keep }),
    conversation: (id, folder) => invoke('read_conversation', { id, folder }),
    // The app takes a moment to listen. What changed until then is told as a change of everything.
    onChange: (listener) => onEvent<Change>('mail', listener, () => listener({ lists: true, conversations: [] })),
    check: () => void invoke('check_mail', {}),
    files: {
      source: (uid) => invoke('message_source', { uid }),
      open: (uid, position, sure, download) => invoke('open_attachment', { uid, position, sure, download }),
      save: (uid, position) => invoke('save_attachment', { uid, position }),
    },
  };
}
