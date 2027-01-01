import { useEffect, useLayoutEffect, useRef } from 'react';

type Props = {
  /** Whether the stored mail is open, or can still turn out to be. */
  mailOpen: boolean;
  /** Once the words are on screen. */
  onShown(): void;
  /** The person answered, or had time to read. */
  onRead(): void;
  /** The window closed or was minimized without an answer. */
  onHidden(): void;
  onCloseWindow(): void;
  onQuit(): void;
  /** The person wants to stay in Heron after all. */
  onCancel(): void;
};

/** The second of two quick clicks on the close button closes the window before anyone has read the words. */
const READ_TIME = 500;

/** Says where Heron goes when its window closes for the first time. */
export function TrayDialog({ mailOpen, onShown, onRead, onHidden, onCloseWindow, onQuit, onCancel }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const tell = useRef({ onShown, onRead, onHidden });
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    close.current!.focus();
    tell.current.onShown();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  // A second click on the close button closes the window, and the question is not there when it comes back.
  useEffect(() => {
    const { onRead, onHidden } = tell.current;
    let timer = 0;
    // Words that came after the window closed wait until it is back.
    const read = () => void (document.hidden || (timer = window.setTimeout(onRead, READ_TIME)));
    const changed = () => {
      clearTimeout(timer);
      if (document.hidden) onHidden();
      else read();
    };
    read();
    document.addEventListener('visibilitychange', changed);
    return () => {
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', changed);
    };
  }, []);
  const answer = (then: () => void) => () => {
    onRead();
    then();
  };
  return (
    <dialog ref={dialog} aria-labelledby="tray-title" onCancel={answer(onCancel)}>
      <h2 id="tray-title">Heron keeps running</h2>
      <div className="dialog-body" role="group" aria-labelledby="tray-title" tabIndex={0}>
        <p>When you close the window, Heron stays in the tray beside the clock{mailOpen && ', so that mail from your accounts can keep arriving'}. Windows may keep its icon behind the small arrow there.</p>
        <p>Click the icon to open the window again. To stop Heron, right-click the icon and choose Quit, or use the File menu.</p>
      </div>
      <div className="dialog-buttons">
        <button ref={close} type="button" className="btn" onClick={answer(onCloseWindow)}>
          Close window
        </button>
        <button type="button" className="btn" onClick={answer(onQuit)}>
          Quit Heron
        </button>
        <button type="button" className="btn" onClick={answer(onCancel)}>
          Cancel
        </button>
      </div>
    </dialog>
  );
}
