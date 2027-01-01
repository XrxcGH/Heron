import type { MailAccount } from '../mail/source';
import { folderKey, type Account, type Folder, type FolderRef } from '../mail/types';
import type { AccountMarks } from '../mail/marks';
import { Icon, type IconName } from '../shell/Icon';
import './nav.css';

export const FOLDER_NAMES: Record<Folder, string> = {
  inbox: 'Inbox',
  drafts: 'Drafts',
  sent: 'Sent',
  archive: 'Archive',
  spam: 'Spam',
  trash: 'Trash',
};
/** The folders that every account has together. */
const COMBINED = { inbox: 'All inboxes', drafts: 'All drafts', sent: 'All sent', archive: 'All archived' };
const PER_ACCOUNT: Folder[] = ['inbox', 'drafts', 'sent', 'archive', 'spam', 'trash'];

export function folderTitle(ref: FolderRef, accounts: Account[]): string {
  if (ref.account === 'all') return COMBINED[ref.folder as keyof typeof COMBINED];
  return `${ref.folder === 'other' ? ref.name : FOLDER_NAMES[ref.folder]}, ${accounts.find((a) => a.id === ref.account)?.name ?? ''}`;
}

type Props = {
  accounts: MailAccount[];
  marks: AccountMarks;
  current: FolderRef;
  unread: Map<string, number>;
  /** The ids of the accounts whose folders are put away, and `id/other` for their other folders. */
  closed: string[];
  onClosedChange(closed: string[]): void;
  onSelect(folder: FolderRef): void;
};

export function Navigation({ accounts, marks, current, unread, closed, onClosedChange, onSelect }: Props) {
  const item = (ref: FolderRef, name: string) => {
    const count = unread.get(folderKey(ref)) ?? 0;
    const here = folderKey(ref) === folderKey(current);
    return (
      <li key={folderKey(ref)}>
        <button type="button" className="nav-item" aria-current={here ? 'page' : undefined} onClick={() => onSelect(ref)}>
          <Icon name={ref.folder === 'other' ? 'archive' : ref.folder} />
          <span className="cut" dir="auto" title={name}>{name}</span>
          {count > 0 && (
            <span className="nav-count">
              {count.toLocaleString('en-US')}
              <span className="sr-only"> unread</span>
            </span>
          )}
        </button>
      </li>
    );
  };

  const later = (name: string, icon: IconName) => (
    <li>
      <button type="button" className="nav-item" aria-disabled="true" title="Arrives in Stage 5">
        <Icon name={icon} />
        <span className="cut" title={name}>{name}</span>
      </button>
    </li>
  );

  return (
    <div className="nav">
      <button type="button" className="btn compose" aria-disabled="true" title="Arrives in Stage 3">
        <Icon name="compose" />
        Compose
      </button>
      <nav aria-label="Folders">
        <h3 className="label nav-label">All accounts</h3>
        <ul aria-label="All accounts">
          {(Object.keys(COMBINED) as (keyof typeof COMBINED)[]).map((folder) => item({ account: 'all', folder }, COMBINED[folder]))}
          {later('Reminders', 'reminders')}
          {later('Scheduled', 'scheduled')}
        </ul>
        {accounts.map((account) => {
          const open = !closed.includes(account.id);
          const others = `${account.id}/other`;
          const toggle = (key: string) => onClosedChange(closed.includes(key) ? closed.filter((id) => id !== key) : [...closed, key]);
          return (
            <div key={account.id}>
              <h3 className="nav-account">
                <button
                  type="button"
                  aria-expanded={open}
                  title={account.address}
                  onClick={() => toggle(account.id)}
                >
                  <Icon name="chevron" />
                  <span className="tile" style={marks[account.id]!.style} aria-hidden="true">
                    {marks[account.id]!.letter}
                  </span>
                  <span className="cut">{account.name}</span>
                </button>
              </h3>
              {open && <ul aria-label={account.name}>{PER_ACCOUNT.map((folder) => item({ account: account.id, folder }, FOLDER_NAMES[folder]))}</ul>}
              {open && account.others.length > 0 && (
                <div className="nav-others">
                  <button type="button" className="nav-item" aria-expanded={!closed.includes(others)} onClick={() => toggle(others)}>
                    <Icon name="chevron" />
                    <span className="cut">Other folders</span>
                  </button>
                  {!closed.includes(others) && (
                    <ul aria-label={`Other folders, ${account.name}`}>{account.others.map(({ id, name }) => item({ account: account.id, folder: 'other', id, name }, name))}</ul>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </nav>
    </div>
  );
}
