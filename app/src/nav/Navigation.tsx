import type { Account, Folder, FolderRef } from '../mail/types';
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

export function folderTitle({ account, folder }: FolderRef, accounts: Account[]): string {
  if (account === 'all') return COMBINED[folder as keyof typeof COMBINED];
  return `${FOLDER_NAMES[folder]}, ${accounts.find((a) => a.id === account)?.name ?? ''}`;
}

/** The key of a folder in the unread counts. */
export const folderKey = ({ account, folder }: FolderRef) => `${account}/${folder}`;

type Props = {
  accounts: Account[];
  marks: AccountMarks;
  current: FolderRef;
  unread: Map<string, number>;
  /** The ids of the accounts whose folders are put away. */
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
          <Icon name={ref.folder} />
          <span className="cut" title={name}>{name}</span>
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
          return (
            <div key={account.id}>
              <h3 className="nav-account">
                <button
                  type="button"
                  aria-expanded={open}
                  title={account.address}
                  onClick={() => onClosedChange(open ? [...closed, account.id] : closed.filter((id) => id !== account.id))}
                >
                  <Icon name="chevron" />
                  <span className="tile" style={marks[account.id]!.style} aria-hidden="true">
                    {marks[account.id]!.letter}
                  </span>
                  <span className="cut">{account.name}</span>
                </button>
              </h3>
              {open && <ul aria-label={account.name}>{PER_ACCOUNT.map((folder) => item({ account: account.id, folder }, FOLDER_NAMES[folder]))}</ul>}
            </div>
          );
        })}
      </nav>
    </div>
  );
}
