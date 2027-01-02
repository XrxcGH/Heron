import { useEffect, useRef, useState } from 'react';
import { asker } from '../mail/ask';
import '../settings/settings.css';
import { Icon } from '../shell/Icon';
import './accounts.css';
import { AddAccount } from './AddAccount';
import { EditAccount } from './EditAccount';
import { Told } from './parts';
import { RemoveAccount } from './RemoveAccount';
import type { Account, Accounts } from './source';
import { FAILED, NOT_REMOVED, problemWords } from './words';

type Open = { is: 'add' } | { is: 'edit' | 'signIn' | 'remove'; account: Account };

const when = (time: number) => new Date(time).toLocaleString('en-US', { dateStyle: 'medium', timeStyle: 'short' });

type Props = {
  accounts: Accounts;
  /** Calls back after each change of stored mail or an account. Returns how to stop. */
  changes?: ((listener: () => void) => () => void) | undefined;
  onClose(): void;
};

export function AccountsPage({ accounts, changes, onClose }: Props) {
  const [list, setList] = useState<Account[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [open, setOpen] = useState<Open | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);

  const again = useRef(() => {});
  useEffect(() => {
    const asking = asker(
      () => accounts.list(),
      (next) => {
        setList(next);
        setFailed(false);
      },
      () => setFailed(true),
    );
    again.current = asking.ask;
    const stop = changes?.(asking.ask);
    asking.ask();
    return () => {
      stop?.();
      asking.stop();
    };
  }, [accounts, changes]);
  useEffect(() => heading.current!.focus(), []);
  // The button that opened a dialog can be gone when it closes, or go once the list is new.
  useEffect(() => {
    // Without scrolling, or a change while someone reads the page would jump to the top.
    if (!open && document.activeElement === document.body) heading.current!.focus({ preventScroll: true });
  }, [open, list]);

  const close = () => setOpen(null);
  const changed = () => again.current();

  return (
    <main className="settings" aria-label="Accounts">
      <div className="settings-inner">
        <button type="button" className="btn ghost settings-back" onClick={onClose}>
          <Icon name="back" />
          Back to settings
        </button>
        <h1 ref={heading} tabIndex={-1}>
          Accounts
        </h1>
        <button type="button" className="btn primary account-add" onClick={() => setOpen({ is: 'add' })}>
          Add account
        </button>
        {failed && (
          <>
            <Told words={FAILED} />
            <button type="button" className="btn" onClick={changed}>
              Try again
            </button>
          </>
        )}
        <div role="status">
          {!list && !failed && <p>Loading your accounts</p>}
          {list?.length === 0 && <p>No accounts yet. Choose Add account, and type your email address.</p>}
        </div>
        {!!list?.length && (
          <section aria-label="Your accounts">
            {list.map((account) => {
              const problem = account.removing ? { what: NOT_REMOVED.what, todo: 'Part of its mail can already be gone from this computer.' } : account.problem && problemWords(account.problem);
              return (
                <div
                  key={account.id}
                  className="setting stacked"
                  // The status bar sends focus to an account with a problem.
                  {...(account.problem && !account.removing && { tabIndex: -1, 'data-problem': true, role: 'group', 'aria-labelledby': `account-${account.id}` })}
                >
                  <div className="setting-text">
                    <h2 id={`account-${account.id}`}>{account.name}</h2>
                    <p>{account.address}</p>
                    <p>{account.kind === 'local' ? 'Only on this computer' : account.lastSync === null ? 'Not synced yet' : `Last synced ${when(account.lastSync)}`}</p>
                    {problem && (
                      <div className="account-failure">
                        <p>{problem.what}</p>
                        <p>{problem.todo}</p>
                      </div>
                    )}
                  </div>
                  <div className="account-actions">
                    {problem && !account.removing && account.kind !== 'local' && account.problem?.from !== 'sync' && (
                      <button type="button" className="btn" aria-label={`Sign in again to ${account.name}`} onClick={() => setOpen({ is: 'signIn', account })}>
                        Sign in again
                      </button>
                    )}
                    {!account.removing && (
                      <button type="button" className="btn" aria-label={`Edit ${account.name}`} onClick={() => setOpen({ is: 'edit', account })}>
                        Edit
                      </button>
                    )}
                    <button type="button" className="btn" aria-label={`${account.removing ? 'Finish removing' : 'Remove'} ${account.name}`} onClick={() => setOpen({ is: 'remove', account })}>
                      {account.removing ? 'Finish removing' : 'Remove'}
                    </button>
                  </div>
                </div>
              );
            })}
          </section>
        )}
      </div>
      {open?.is === 'add' && <AddAccount accounts={accounts} taken={list?.map((account) => account.address) ?? []} onAdded={changed} onClose={close} />}
      {(open?.is === 'edit' || open?.is === 'signIn') && (
        <EditAccount accounts={accounts} account={open.account} signInAgain={open.is === 'signIn'} onSaved={changed} onClose={close} />
      )}
      {open?.is === 'remove' && <RemoveAccount accounts={accounts} account={open.account} onChanged={changed} onClose={close} />}
    </main>
  );
}
