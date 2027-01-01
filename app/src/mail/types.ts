export const TABS = ['people', 'updates', 'newsletters', 'promotions'] as const;
export type Tab = (typeof TABS)[number];

export const FOLDERS = ['inbox', 'drafts', 'sent', 'archive', 'spam', 'trash'] as const;
export type Folder = (typeof FOLDERS)[number];

/** A folder of one account, the same folder of every account together, or another folder or label of one account. */
export type FolderRef = { account: string | 'all'; folder: Folder } | { account: string; folder: 'other'; id: string; name: string };

/** The key of a folder in the unread counts. */
export const folderKey = (ref: FolderRef) => (ref.folder === 'other' ? `${ref.account}/other/${ref.id}` : `${ref.account}/${ref.folder}`);

export type Account = { id: string; name: string; address: string };
export type Person = { name: string; address: string };

export type Message = {
  id: string;
  from: Person;
  to: Person[];
  date: number;
  body: string[];
  /** The whole message as it was sent, when it has its own look. */
  raw?: string;
  quoted?: string[];
  read: boolean;
  attachment?: { name: string; size: string };
};

export type Conversation = {
  id: string;
  accountId: string;
  folder: Folder;
  tab: Tab;
  subject: string;
  starred: boolean;
  /** Oldest first. There is always at least one. */
  messages: Message[];
};

/** Conversations are newest first. */
export type Mailbox = { accounts: Account[]; conversations: Conversation[] };
