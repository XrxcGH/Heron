import { useLayoutEffect, useRef, useState } from 'react';
import type { LinkQuestion } from './frames';

type Props = { question: LinkQuestion; onOpen(address: string): void; onClose(): void };

/** The site of an address, or the people a mail address names, if any. */
function goesTo(address: string): string {
  const url = new URL(address);
  if (url.protocol !== 'mailto:') return url.host;
  const more = [...url.searchParams].filter(([name]) => name.toLowerCase() === 'to').map(([, to]) => to);
  return [decode(url.pathname), ...more].filter(Boolean).join(', ');
}

function decode(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/** Asks before a link opens that is not what it says, and offers to copy a mail address until Heron can write mail. */
export function LinkDialog({ question: { address, names }, onOpen, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const [copied, setCopied] = useState<'yes' | 'no' | null>(null);
  const mail = address.startsWith('mailto:');
  const site = goesTo(address);
  const title = names ? 'This link is not what it says' : site ? 'Copy this address?' : 'Heron cannot write mail yet';
  useLayoutEffect(() => {
    const element = dialog.current!;
    const before = document.activeElement as HTMLElement | null;
    element.showModal();
    cancel.current!.focus();
    return () => {
      element.close();
      before?.focus();
    };
  }, []);
  return (
    <dialog ref={dialog} aria-labelledby="link-title" onCancel={onClose}>
      <h2 id="link-title">{title}</h2>
      <div className="dialog-body" role="group" aria-labelledby="link-title" tabIndex={0}>
        {names && (
          <dl className="link-sites">
            <dt>It says</dt>
            <dd>{names}</dd>
            <dt>It goes to</dt>
            <dd>
              <strong>{site}</strong>
            </dd>
          </dl>
        )}
        {names && !mail && <p>Senders do this to count clicks, but thieves do it to steal passwords. If you did not expect this message, do not open it.</p>}
        {names && !mail && <p className="link-whole">{address}</p>}
        {mail && !names && site && <p className="link-whole">{site}</p>}
        {mail && <p>{site ? 'Heron cannot write mail yet. You can use the address in another app.' : 'This link starts a new message without an address.'}</p>}
        <p role="status">{copied === 'yes' ? 'Copied.' : copied === 'no' ? 'Windows did not allow copying. Select the address and press Ctrl+C.' : ''}</p>
      </div>
      <div className="dialog-buttons">
        <button ref={cancel} type="button" className="btn" onClick={onClose}>
          {copied === 'yes' || (mail && !site) ? 'Close' : 'Cancel'}
        </button>
        {mail ? site && (
          <button type="button" className="btn" onClick={() => navigator.clipboard.writeText(site).then(() => setCopied('yes'), () => setCopied('no'))}>
            Copy address
          </button>
        ) : (
          <button
            type="button"
            className="btn"
            onClick={() => {
              onOpen(address);
              onClose();
            }}
          >
            {/* The dialog says the whole site above. */}
            Open {site.length > 40 ? 'this site' : site}
          </button>
        )}
      </div>
    </dialog>
  );
}
