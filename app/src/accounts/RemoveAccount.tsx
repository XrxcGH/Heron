import { useState } from 'react';
import { Dialog } from './Dialog';
import { Told, useOneAtATime } from './parts';
import type { Account, Accounts } from './source';
import { FAILED } from './words';

type Props = {
  accounts: Accounts;
  account: Account;
  onRemoved(): void;
  onClose(): void;
};

export function RemoveAccount({ accounts, account, onRemoved, onClose }: Props) {
  const [working, once] = useOneAtATime();
  const [progress, setProgress] = useState<[number, number] | null>(null);
  const [failed, setFailed] = useState(false);

  const remove = () =>
    once(async () => {
      setFailed(false);
      try {
        await accounts.remove(account.id, (done, total) => setProgress([done, total]));
        onRemoved();
        onClose();
      } catch {
        setProgress(null);
        setFailed(true);
      }
    });

  return (
    <Dialog
      title={`Remove ${account.name}?`}
      step="ask"
      locked={working}
      onCancel={onClose}
      buttons={
        <>
          <button type="button" className="btn" aria-disabled={working || undefined} onClick={() => void remove()}>
            Remove account
          </button>
          <button type="button" className="btn primary" data-first aria-disabled={working || undefined} onClick={() => !working && onClose()}>
            Keep account
          </button>
        </>
      }
    >
      <p>
        {account.kind === 'local'
          ? `The mail of ${account.address} is only on this computer. Removing the account deletes it for good.`
          : `Heron deletes its copy of the mail of ${account.address} on this computer. The mail on the server stays.`}
      </p>
      <p role="status">{working && 'Removing the account. Keep Heron open.'}</p>
      {working && <progress aria-label="Removing the account" value={progress?.[0]} max={progress?.[1]} />}
      {failed && <Told words={FAILED} />}
    </Dialog>
  );
}
