import { useState } from 'react';
import { Dialog } from './Dialog';
import { Told, useOneAtATime } from './parts';
import type { Account, Accounts } from './source';
import { NOT_REMOVED } from './words';

type Props = {
  accounts: Accounts;
  account: Account;
  /** Also after a removal that failed, because the list shows that. */
  onChanged(): void;
  onClose(): void;
};

export function RemoveAccount({ accounts, account, onChanged, onClose }: Props) {
  const [working, once] = useOneAtATime();
  const [progress, setProgress] = useState<[number, number] | null>(null);
  const [failed, setFailed] = useState(false);
  /** Part of the mail can be gone, so the account can no longer be kept as it was. Stays so while another try runs. */
  const [started, setStarted] = useState(account.removing);

  const remove = () =>
    once(async () => {
      setFailed(false);
      try {
        await accounts.remove(account.id, (done, total) => setProgress([done, total]));
        onChanged();
        onClose();
      } catch {
        setProgress(null);
        setFailed(true);
        setStarted(true);
        onChanged();
      }
    });

  return (
    <Dialog
      title={account.removing ? `Finish removing ${account.name}?` : `Remove ${account.name}?`}
      step="ask"
      locked={working}
      onCancel={onClose}
      buttons={
        <>
          <button type="button" className="btn" aria-disabled={working || undefined} onClick={() => void remove()}>
            Remove account
          </button>
          <button type="button" className="btn primary" data-first aria-disabled={working || undefined} onClick={() => !working && onClose()}>
            {started ? 'Close' : 'Keep account'}
          </button>
        </>
      }
    >
      {started && <p>Part of the mail of this account can already be gone from this computer. You can only remove the rest.</p>}
      <p>
        {account.kind === 'local'
          ? `The mail of ${account.address} is only on this computer. Removing the account deletes it for good.`
          : `Heron deletes its copy of the mail of ${account.address} on this computer. The mail on the server stays.`}
      </p>
      <p role="status">{working && 'Removing the account. Keep Heron open.'}</p>
      {working && <progress aria-label="Removing the account" value={progress?.[0]} max={progress?.[1]} />}
      {failed && <Told late words={NOT_REMOVED} />}
    </Dialog>
  );
}
