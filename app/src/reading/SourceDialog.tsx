import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { Source } from './files';

/** The original of a message, as plain text and never as HTML. */
export function SourceDialog({ load, onClose }: { load(): Promise<Source>; onClose(): void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const [source, setSource] = useState<Source | 'failed' | null>(null);
  const [copied, setCopied] = useState<'yes' | 'no' | null>(null);
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    close.current!.focus();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  // Once, when the dialog opens.
  useEffect(() => void load().then(setSource, () => setSource('failed')), []);
  const shown = source !== null && source !== 'failed' ? source : null;
  return (
    <dialog ref={dialog} className="source-dialog" aria-labelledby="source-title" onCancel={onClose}>
      <h2 id="source-title">Source and headers</h2>
      {source === null && <p role="status">Reading the message</p>}
      {source === 'failed' && <p role="alert">Heron could not read the source of this message. Close this, and try again.</p>}
      {shown?.missing && <p>Heron no longer keeps all the attachments of this message, so this is not the whole original. It has the headers and the text.</p>}
      {shown?.cut && <p>This message is very large. This is only the first part of it.</p>}
      {shown && (
        <pre className="dialog-body source-text" role="region" aria-label="Source of the message" tabIndex={0} data-user-text>
          {shown.text}
        </pre>
      )}
      <p role="status">{copied === 'yes' ? 'Copied.' : copied === 'no' ? 'Windows did not allow copying. Select the text and press Ctrl+C.' : ''}</p>
      <div className="dialog-buttons">
        <button ref={close} type="button" className="btn" onClick={onClose}>
          Close
        </button>
        {shown && (
          <button type="button" className="btn" onClick={() => navigator.clipboard.writeText(shown.text).then(() => setCopied('yes'), () => setCopied('no'))}>
            Copy
          </button>
        )}
      </div>
    </dialog>
  );
}
