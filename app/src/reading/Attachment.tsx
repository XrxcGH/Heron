import { useId, useLayoutEffect, useRef, useState } from 'react';
import { Icon } from '../shell/Icon';
import type { Answer, Files } from './files';

/** The name of a file from a stranger, so that its real ending shows at the end: nothing unseen or from right to left can move it. */
export function FileName({ name }: { name: string }) {
  const shown = name.replace(/[\p{Cc}\p{Cf}\u115f\u1160\u2800\u3164\uffa0]/gu, '').replace(/\s+/g, ' ').replace(/[. ]+$/, '');
  const dot = shown.lastIndexOf('.');
  const [stem, ending] = dot > 0 ? [shown.slice(0, dot), shown.slice(dot)] : [shown, ''];
  return (
    <span className="attachment-name" dir="ltr">
      <bdi>{stem}</bdi>
      {ending && <bdi dir="ltr">{ending}</bdi>}
    </span>
  );
}

export function Chip({ name, size }: { name: string; size: string }) {
  return (
    <p className="attachment">
      <Icon name="clip" />
      <FileName name={name} />
      <span>{size}</span>
    </p>
  );
}

const NOTES = {
  gone: 'Heron no longer keeps this attachment on this computer.',
  noDownload: 'Heron cannot download attachments yet. Open this message on your provider’s website to get the file.',
  failed: 'Heron could not open this attachment. Try again, or save it instead.',
  unsaved: 'Heron could not save this attachment. Try again, or choose another folder.',
  saved: 'Saved.',
};

type Props = {
  files: Files;
  /** The message. */
  id: string;
  file: { name: string; position: number; kept: boolean };
  size: string;
};

/** An attachment with what can be done with it. Nothing opens by itself. */
export function Attachment({ files, id, file: { name, position, kept }, size }: Props) {
  const [note, setNote] = useState<keyof typeof NOTES | null>(kept ? null : 'gone');
  const [risk, setRisk] = useState<Extract<Answer, { kind: string }> | null>(null);
  const gone = note === 'gone' || note === 'noDownload';
  const line = useRef<HTMLDivElement>(null);
  /** Whether the focus was here when the answer came. */
  const focused = useRef(false);
  // Open and Save as turn into Download, and back. The focus must not go away with them.
  useLayoutEffect(() => {
    if (focused.current && document.activeElement === document.body) line.current!.querySelector('button')!.focus();
  }, [gone]);

  function heard(answer: Answer) {
    focused.current = line.current!.contains(document.activeElement);
    if (answer.is === 'ask' || answer.is === 'blocked') setRisk(answer);
    else setNote(answer.is === 'opened' || answer.is === 'canceled' ? null : answer.is);
  }
  const open = (sure: boolean, download = false) => {
    setNote(download ? note : null);
    files.open(id, position, sure, download).then(heard, () => setNote('failed'));
  };
  const save = () => {
    setNote(null);
    files.save(id, position).then(heard, () => setNote('unsaved'));
  };

  return (
    <div ref={line} className="attachment-line">
      <Chip name={name} size={size} />
      {gone ? (
        <button type="button" className="btn" aria-label={`Download ${name}`} onClick={() => open(false, true)}>
          Download
        </button>
      ) : (
        <>
          <button type="button" className="btn" aria-label={`Open ${name}`} onClick={() => open(false)}>
            Open
          </button>
          <button type="button" className="btn" aria-label={`Save as: ${name}`} onClick={save}>
            Save as
          </button>
        </>
      )}
      <p className="attachment-note" role="status">
        {note && NOTES[note]}
      </p>
      {risk && (
        <RiskDialog
          risk={risk}
          onClose={() => setRisk(null)}
          onYes={() => {
            setRisk(null);
            if (risk.is === 'ask') open(true);
            else save();
          }}
        />
      )}
    </div>
  );
}

/** The second of two quick clicks could land on the button before anyone has read the question. */
const READ_TIME = 500;

function RiskDialog({ risk: { is, name, kind }, onYes, onClose }: { risk: Extract<Answer, { kind: string }>; onYes(): void; onClose(): void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const shown = useRef(0);
  const title = useId();
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    shown.current = performance.now();
    cancel.current!.focus();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  return (
    <dialog ref={dialog} aria-labelledby={title} onCancel={onClose}>
      <h2 id={title}>{is === 'ask' ? 'Open this file?' : 'Heron does not open this file'}</h2>
      <div className="dialog-body" role="group" aria-labelledby={title} tabIndex={0}>
        <p data-user-text>
          <FileName name={name} />
        </p>
        <p>
          It is {kind}. {is === 'ask' ? 'Files like this can harm your computer. Open it only if you expected it from this sender.' : 'Opening it could harm your computer, so Heron only saves it. Save it only if you expected it from this sender.'}
        </p>
      </div>
      <div className="dialog-buttons">
        <button ref={cancel} type="button" className="btn" onClick={onClose}>
          Cancel
        </button>
        <button
          type="button"
          className="btn"
          onClick={(event) => {
            if (event.detail > 1 || performance.now() - shown.current < READ_TIME) return;
            onYes();
          }}
        >
          {is === 'ask' ? 'Open file' : 'Save as'}
        </button>
      </div>
    </dialog>
  );
}
