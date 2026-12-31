import { useLayoutEffect, useRef, useState } from 'react';
import { quit, storage, type Stored } from '../native';

type Problem = Exclude<Stored, { is: 'ready' }>;

type Props = {
  stored: Problem;
  onChange(next: Stored): void;
};

/** A call that the app rejects is shown like any other failure. */
export const answered = (call: Promise<Stored>) => call.catch((error): Stored => ({ is: 'failed', reason: String(error) }));

const TITLES: Record<Problem['is'], string> = {
  unreadable: 'Heron cannot read its stored mail',
  keyMissing: 'The key to your stored mail is missing',
  keyDamaged: 'The key to your stored mail is damaged',
  aside: 'Your old mail was set aside',
  inUse: 'Heron is already open somewhere else',
  newer: 'This mail needs a newer Heron',
  failed: 'Heron could not open its stored mail',
};

function words(stored: Problem) {
  switch (stored.is) {
    case 'unreadable':
      return (
        <>
          <p>The mail on this computer is damaged, or its key in Windows has changed. Heron cannot tell which one it is.</p>
          <p>If you start again, Heron moves the old mail into a folder of its own and makes a new, empty place for mail. Nothing is deleted, and the mail on your servers stays as it is.</p>
        </>
      );
    case 'keyMissing':
      return (
        <>
          <p>Windows no longer has the key that opens the mail on this computer. If you can bring it back, for example from a backup of Windows, do that and then choose Try again.</p>
          <p>If you start again, Heron moves the old mail into a folder of its own and makes a new key. The old mail can then never be read again, even if the old key comes back. The mail on your servers stays as it is.</p>
        </>
      );
    case 'keyDamaged':
      return (
        <>
          <p>The key that Windows keeps for the mail on this computer is damaged. Nothing was changed. If you can bring the key back, for example from a backup of Windows, do that and then choose Try again.</p>
          <p>If you cannot, open Credential Manager in Windows, choose Windows Credentials, and under Generic Credentials remove "Heron: Database key". Then choose Try again. Heron says that the key is missing and lets you start again. The mail on your servers stays as it is.</p>
        </>
      );
    case 'aside':
      return (
        <>
          <p>Heron could not read it, and started with a new, empty place for mail. Nothing was deleted. The old mail is here:</p>
          <ul>
            {stored.folders.map((folder) => (
              <li key={folder}>{folder}</li>
            ))}
          </ul>
        </>
      );
    case 'inUse':
      return <p>Another copy of Heron is using the mail on this computer, for example in another Windows session. Close it there, and then choose Try again.</p>;
    case 'newer':
      return <p>A newer version of Heron has used the mail on this computer, and this version cannot open it. Nothing was changed. Install the newest version of Heron.</p>;
    case 'failed':
      return <p>Nothing was deleted. Windows or the database says: {stored.reason}</p>;
  }
}

/** Says why the stored mail did not open. Nothing is moved until the person asks for it. */
export function StorageDialog({ stored, onChange }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [working, setWorking] = useState(false);
  /** Also known before the page draws again, for two quick clicks. */
  const busy = useRef(false);
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  // The buttons of the last state are gone, and focus with them.
  useLayoutEffect(() => dialog.current!.querySelector('button')!.focus(), [stored.is]);

  async function run(call: () => Promise<Stored>) {
    if (busy.current) return;
    busy.current = true;
    setWorking(true);
    const next = await answered(call());
    busy.current = false;
    setWorking(false);
    onChange(next);
  }
  const goOn = () =>
    run(async () => {
      await storage!.asideTold();
      return { is: 'ready' };
    });
  const openFolder = () =>
    run(async () => {
      await storage!.showAside();
      return stored;
    });
  const tryAgain = () => run(() => storage!.open());
  const startAgain = (shown: 'unreadable' | 'keyMissing') => run(() => storage!.startAgain(shown));

  const { is } = stored;
  const buttons: [string, () => unknown][] =
    stored.is === 'aside'
      ? [
          ['Continue', goOn],
          ['Open folder', openFolder],
        ]
      : [
          ['Try again', tryAgain],
          ...(is === 'unreadable' || is === 'keyMissing' ? [['Set aside and start again', () => startAgain(is)] as [string, () => unknown]] : []),
          ['Quit Heron', () => busy.current || quit!()],
        ];
  return (
    // Escape would leave Heron without its mail and without a word, so only the message about mail that was set aside takes it.
    <dialog
      ref={dialog}
      aria-labelledby="storage-title"
      closedby={stored.is === 'aside' ? undefined : 'none'}
      onCancel={(event) => {
        event.preventDefault();
        if (stored.is === 'aside') void goOn();
      }}
    >
      <h2 id="storage-title">{TITLES[stored.is]}</h2>
      <div className="dialog-body" role="group" aria-labelledby="storage-title" tabIndex={0}>
        {words(stored)}
        <p role="status">{working && 'Working'}</p>
      </div>
      <div className="dialog-buttons" key={stored.is}>
        {buttons.map(([name, press]) => (
          <button key={name} type="button" className="btn" aria-disabled={working || undefined} onClick={() => void press()}>
            {name}
          </button>
        ))}
      </div>
    </dialog>
  );
}
