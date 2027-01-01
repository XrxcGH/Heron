import { useLayoutEffect, useRef, useState } from 'react';
import { startup } from '../native';

/** Offers once to start Heron with Windows. `onDone` once the person answered. `updates` is whether Heron installs new versions by itself. */
export function StartupDialog({ updates, onDone }: { updates: boolean; onDone(): void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const yes = useRef<HTMLButtonElement>(null);
  const [refused, setRefused] = useState(false);
  /** Known before the page draws again, for two quick clicks. */
  const busy = useRef(false);
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    yes.current!.focus();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  async function turnOn() {
    if (busy.current) return;
    busy.current = true;
    setRefused(false);
    try {
      await startup!.set(true);
      onDone();
    } catch {
      setRefused(true);
    }
    busy.current = false;
  }
  // Not while Windows is asked, so that a refusal is seen.
  const notNow = () => busy.current || onDone();
  return (
    <dialog
      ref={dialog}
      aria-labelledby="startup-title"
      // The browser closes on a second Escape even when the first cancel was prevented.
      onKeyDown={(event) => busy.current && event.key === 'Escape' && event.preventDefault()}
      onCancel={(event) => {
        event.preventDefault();
        notNow();
      }}
    >
      <h2 id="startup-title">Start Heron with Windows?</h2>
      <div className="dialog-body" role="group" aria-labelledby="startup-title" tabIndex={0}>
        <p>Heron gets new mail only while it is running.</p>
        <p>When Windows starts Heron, it stays in the tray beside the clock and opens no window.{!updates && ' You can change this in Settings.'}</p>
        {updates && <p>Heron also keeps itself up to date from its page on GitHub. You can change both in Settings.</p>}
        <p role="status">{refused && 'Windows did not let Heron change this. Try again, or choose Not now.'}</p>
      </div>
      <div className="dialog-buttons">
        <button ref={yes} type="button" className="btn" onClick={() => void turnOn()}>
          Start with Windows
        </button>
        <button type="button" className="btn" onClick={notNow}>
          Not now
        </button>
      </div>
    </dialog>
  );
}
