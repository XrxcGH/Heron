import { useLayoutEffect, useRef, useState } from 'react';
import type { LinkQuestion } from './frames';

type Props = { question: LinkQuestion; onOpen(address: string): void; onClose(): void };

/** The site of an address, or the people a mail address names, if any. */
function goesTo(address: string): string {
  const url = new URL(address);
  if (url.protocol !== 'mailto:') return url.host;
  // Not `searchParams`, because a plus sign in a mail address is not a space.
  const more = url.search.slice(1).split('&').map((part) => /^to=(.*)$/i.exec(part)?.[1] ?? '');
  return [url.pathname, ...more].map(decode).filter(Boolean).join(', ');
}

/** The text as people read it. What nobody sees stays a code, so that the address looks like what it is. */
function decode(text: string): string {
  try {
    return decodeURIComponent(text).replace(/[\p{C}\p{Z}\p{Default_Ignorable_Code_Point}\u2800]/gu, encodeURIComponent);
  } catch {
    return text;
  }
}

/** The second of two quick clicks could land on the button before anyone has read the question. */
const READ_TIME = 500;

/** Asks before a link opens that is not what it says, and offers to copy a mail address until Heron can write mail. */
export function LinkDialog({ question: { address, names, unknown }, onOpen, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const shown = useRef(0);
  const [copied, setCopied] = useState<'yes' | 'no' | null>(null);
  const mail = !unknown && address.startsWith('mailto:');
  const site = goesTo(address);
  const title = unknown ? 'Heron cannot open this link' : names ? 'This link is not what it says' : site ? 'Copy this address?' : 'Heron cannot write mail yet';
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
    <dialog ref={dialog} aria-labelledby="link-title" onCancel={onClose}>
      <h2 id="link-title">{title}</h2>
      <div className="dialog-body" role="group" aria-labelledby="link-title" tabIndex={0}>
        {names && (
          <dl className="link-sites">
            <dt>It says</dt>
            <dd data-user-text>{names}</dd>
            <dt>It goes to</dt>
            <dd data-user-text>
              <strong>{site}</strong>
            </dd>
          </dl>
        )}
        {names && !mail && <p>Senders do this to count clicks, but thieves do it to steal passwords. If you did not expect this message, do not open the link.</p>}
        {names && !mail && <p className="link-whole" data-user-text>{address}</p>}
        {mail && !names && site && <p className="link-whole" data-user-text>{site}</p>}
        {mail && <p>{site ? 'Heron cannot write mail yet. You can use the address in another app.' : 'This link starts a new message without an address.'}</p>}
        {unknown && <p>This address is not in the message as Heron checked it. Open the message again and select the link there once more.</p>}
        {unknown && <p className="link-whole" data-user-text>{address}</p>}
        <p role="status">{copied === 'yes' ? 'Copied.' : copied === 'no' ? 'Windows did not allow copying. Select the address and press Ctrl+C.' : ''}</p>
      </div>
      <div className="dialog-buttons">
        <button ref={cancel} type="button" className="btn" onClick={onClose}>
          {copied === 'yes' || unknown || (mail && !site) ? 'Close' : 'Cancel'}
        </button>
        {!unknown && (mail ? site && (
          <button type="button" className="btn" onClick={() => navigator.clipboard.writeText(site).then(() => setCopied('yes'), () => setCopied('no'))}>
            Copy address
          </button>
        ) : (
          <button
            type="button"
            className="btn"
            onClick={(event) => {
              if (event.detail > 1 || performance.now() - shown.current < READ_TIME) return;
              onOpen(address);
              onClose();
            }}
          >
            {/* The dialog says the whole site above. */}
            Open {site.length > 40 ? 'this site' : site}
          </button>
        ))}
      </div>
    </dialog>
  );
}
