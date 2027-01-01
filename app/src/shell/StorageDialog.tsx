import { useLayoutEffect, useRef, useState } from 'react';
import { quit, storage, type Stored } from '../native';
import type { UpdateState } from '../updates/updates';

type Problem = Exclude<Stored, { is: 'ready' }>;

type Props = {
  stored: Problem;
  updates: UpdateState | null;
  onChange(next: Stored): void;
};

/** A call that the app rejects is shown like any other failure. */
export const answered = (call: Promise<Stored>) => call.catch((error): Stored => ({ is: 'failed', reason: String(error) }));

const TITLES: Record<Problem['is'], string> = {
  unreadable: 'Heron cannot read its stored mail',
  keyMissing: 'The key to your stored mail is missing',
  keyDamaged: 'The key to your stored mail is damaged',
  keyRefused: 'Windows did not let Heron use its key',
  diskUnreadable: 'Heron could not read the disk',
  aside: 'Your old mail was set aside',
  inUse: 'Heron is already open somewhere else',
  newer: 'This mail needs a newer Heron',
  failed: 'Heron could not open its stored mail',
};

const Paths = ({ paths }: { paths: string[] }) =>
  paths.length > 0 && (
    <ul>
      {paths.map((path) => (
        <li key={path}>{path}</li>
      ))}
    </ul>
  );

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
          <p>If you start again, Heron moves the old mail into a folder of its own and makes a new key. Heron can then no longer read the old mail, even if the old key comes back. The mail on your servers stays as it is.</p>
        </>
      );
    case 'keyDamaged':
      return (
        <>
          <p>The key that Windows keeps for the mail on this computer is damaged. Nothing was changed. If you can bring the key back, for example from a backup of Windows, do that and then choose Try again.</p>
          <p>If you cannot, open Credential Manager in Windows, choose Windows Credentials, and under Generic Credentials remove "Heron: Database key". Then choose Try again. Heron says that the key is missing and lets you start again. The mail on your servers stays as it is.</p>
        </>
      );
    case 'keyRefused':
      return (
        <>
          <p>Windows Credential Manager keeps the key to your stored mail, and Windows did not let Heron use it. Nothing was changed, and the mail on your servers stays as it is.</p>
          <p>Choose Try again. If that does not help, restart the computer. On a work or school computer, you can also ask the people who manage it.</p>
        </>
      );
    case 'diskUnreadable':
      return (
        <>
          <p>The disk did not let Heron read its stored mail. Nothing was changed. This can be a sign that the disk is failing.</p>
          <p>Copy the files that you cannot lose to another disk. Then check this one: in File Explorer, open the Properties of the drive, choose Tools, and then Check. After that, choose Try again. The mail on your servers stays as it is.</p>
        </>
      );
    case 'aside':
      return (
        <>
          {stored.older ? (
            <>
              <p>The mail on this computer was gone, so Heron opened the copy that it made before its last upgrade. Anything that Heron stored after that is not in it. The mail on your servers stays as it is.</p>
              {stored.folders.length > 0 && <p>Heron kept what it could not use. Nothing was deleted. It is here:</p>}
            </>
          ) : (
            <p>Heron could not read it, and started with a new, empty place for mail. Nothing was deleted. The old mail is here:</p>
          )}
          <Paths paths={stored.folders} />
          {!stored.older && <p>Any attachments stay in the folder "attachments" beside it.</p>}
          {stored.copies.length > 0 && <p>Heron can still read this copy from before an upgrade, so keep it:</p>}
          <Paths paths={stored.copies} />
        </>
      );
    case 'inUse':
      return <p>Another copy of Heron is using the mail on this computer, for example in another Windows session. Quit Heron there, for example with File &gt; Quit or from the tray icon, and then choose Try again.</p>;
    case 'newer':
      return <p>A newer version of Heron has used the mail on this computer, and this version cannot open it. Nothing was changed. Install the newest version of Heron.</p>;
    case 'failed':
      return (
        <>
          <p>Nothing was deleted. Windows or the database says: {stored.reason}</p>
          <p>Make sure that the disk has room and that no other program is using the stored mail, such as a backup program. Then choose Try again, or restart the computer first.</p>
        </>
      );
  }
}

/** Says why the stored mail did not open. Nothing is moved until the person asks for it. */
export function StorageDialog({ stored, updates, onChange }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [working, setWorking] = useState(false);
  /** What the last try has to say, when the title stays as it was. */
  const [said, setSaid] = useState('');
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

  async function run(call: () => Promise<Stored>, tries = false) {
    if (busy.current) return;
    busy.current = true;
    setWorking(true);
    setSaid('');
    const next = await answered(call());
    busy.current = false;
    setWorking(false);
    if (tries && next.is === stored.is) setSaid('The problem is still there.');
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
  const tryAgain = () => run(() => storage!.open(), true);
  const startAgain = (shown: 'unreadable' | 'keyMissing') => run(() => storage!.startAgain(shown), true);

  const { is } = stored;
  // A newer Heron can help here, and this dialog covers the other places that look for one.
  const update = is === 'newer' || is === 'failed' ? updates : null;
  /** A third entry is for a button that is busy for a reason of its own. It keeps its place, and focus, when its name changes. */
  const buttons: [string, () => unknown, boolean?][] =
    stored.is === 'aside'
      ? [
          ['Continue', goOn],
          ...(stored.folders.length ? [['Open folder', openFolder] as [string, () => unknown]] : []),
        ]
      : [
          ['Try again', tryAgain],
          ...(is === 'unreadable' || is === 'keyMissing' ? [['Set aside and start again', () => startAgain(is)] as [string, () => unknown]] : []),
          ...(update
            ? [[update.action?.label ?? 'Check for updates', () => busy.current || update.busy || (update.action?.run ?? update.check)(), update.busy] as [string, () => unknown, boolean]]
            : []),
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
      <h2 id="storage-title">{stored.is === 'aside' && stored.older ? 'Heron opened an older copy of your mail' : TITLES[stored.is]}</h2>
      <div className="dialog-body" role="group" aria-labelledby="storage-title" tabIndex={0}>
        {words(stored)}
        {update && <p role="status">{update.words}</p>}
        {/* A space when there is nothing to say, so that the line keeps its height and the buttons stay in place. */}
        <p role="status">{working ? 'Working' : said || '\u00a0'}</p>
      </div>
      <div className="dialog-buttons" key={stored.is}>
        {buttons.map(([name, press, waits]) => (
          <button key={waits === undefined ? name : 'update'} type="button" className="btn" aria-disabled={working || waits || undefined} onClick={() => void press()}>
            {name}
          </button>
        ))}
      </div>
    </dialog>
  );
}
