import { useCallback, useEffect, useLayoutEffect, useRef, useState, type UIEvent } from 'react';
import { fullDate } from '../list/dates';
import type { AccountMark } from '../mail/marks';
import type { MailConversation, StoredMessage } from '../mail/source';
import type { Message } from '../mail/types';
import { Icon } from '../shell/Icon';
import type { Frames } from './frames';
import { MessageFrame } from './MessageFrame';
import './reading.css';

const ACTIONS = ['Reply', 'Reply all', 'Forward', 'Archive'];

type Props = {
  account: AccountMark;
  conversation: MailConversation;
  /** The messages to open, decided when the conversation was opened. */
  unreadIds: string[];
  /** Shows messages that have their own look. Without it, only their text shows. */
  frames: Frames | null;
  askPictures: boolean;
};

/** The start of a message, for when it is closed. */
const peek = (message: Message | StoredMessage) => ('body' in message ? message.body.join(' ') : message.preview);

function fileSize(bytes: number): string {
  if (bytes < 1024) return bytes === 1 ? '1 byte' : `${bytes} bytes`;
  const [size, unit] = bytes < 1024 * 1024 ? [bytes / 1024, 'KB'] : [bytes / 1024 / 1024, 'MB'];
  return `${size.toLocaleString('en-US', { maximumFractionDigits: size < 10 ? 1 : 0 })} ${unit}`;
}

/** One conversation, newest at the bottom. Give it a `key` of the conversation id. */
export function ReadingPane({ account, conversation, unreadIds, frames, askPictures }: Props) {
  const { subject, messages } = conversation;
  const [open, setOpen] = useState(() => new Set([messages.at(-1)!.id, ...unreadIds]));
  const newest = useRef<HTMLElement>(null);

  /** Whether the person has started to read. After that, nothing scrolls by itself. */
  const started = useRef(false);
  /** Where the messages were scrolled to last. */
  const place = useRef(0);
  const goToNewest = useCallback(() => {
    // A message can ask before the page has this element. The effect below then does it.
    if (started.current || !newest.current) return;
    // Only the messages scroll. `scrollIntoView` would also scroll the subject away in a very short pane.
    const scroller = newest.current.parentElement!;
    const [box, message] = [scroller.getBoundingClientRect(), newest.current.getBoundingClientRect()];
    if (messages.length > 1) scroller.scrollTop += Math.max(0, Math.min(message.top - box.top, message.bottom - box.bottom));
    place.current = scroller.scrollTop;
  }, [messages.length]);
  useLayoutEffect(goToNewest, [goToNewest]);
  const start = () => {
    started.current = true;
  };
  // The wheel and clicks inside the frame of a message are not heard here. What they do is seen: the messages move up, or the frame
  // takes the focus.
  const onScroll = (event: UIEvent<HTMLElement>) => {
    const { scrollTop } = event.currentTarget;
    if (scrollTop < place.current - 1) start();
    place.current = scrollTop;
  };
  useEffect(() => {
    const leave = () => {
      if (document.activeElement?.matches('.message-frame')) start();
    };
    window.addEventListener('blur', leave);
    return () => window.removeEventListener('blur', leave);
  }, []);

  function toggle(id: string) {
    const next = new Set(open);
    if (!next.delete(id)) next.add(id);
    setOpen(next);
  }

  return (
    <div className="reading">
      <div className="reading-title">
        <Subject subject={subject || 'No subject'} />
        <p className="reading-account">
          <span className="tile" style={account.style} aria-hidden="true">
            {account.letter}
          </span>
          <span className="reading-account-name cut" title={account.name}>{account.name}</span>
        </p>
      </div>
      <div className="reading-scroll" tabIndex={0} role="region" aria-label="Conversation" data-ui-ok="scroll-in-scroll: in a very short pane, the subject and buttons scroll away too" onScroll={onScroll} onWheel={start} onKeyDown={start} onPointerDown={start}>
        {messages.map((message, index) => (
          <article key={message.id} ref={index === messages.length - 1 ? newest : null} className="message">
            <h4>
              <button type="button" className="message-head" aria-expanded={open.has(message.id)} onClick={() => toggle(message.id)}>
                <span className="message-from cut" dir="auto" title={message.from.name || message.from.address}>{message.from.name || message.from.address}</span>
                {!open.has(message.id) && <span className="message-peek cut" dir="auto" title={peek(message)}>{peek(message)}</span>}
                <time className="message-date" dateTime={new Date(message.date).toISOString()}>
                  {fullDate(message.date)}
                </time>
              </button>
            </h4>
            {open.has(message.id) && <Body message={message} frames={frames} askPictures={askPictures} onSize={goToNewest} />}
          </article>
        ))}
      </div>
      <div className="reading-actions" role="group" aria-label="Message actions">
        {ACTIONS.map((action) => (
          <button key={action} type="button" className="btn" aria-disabled="true" title="Arrives in Stage 3">
            {action}
          </button>
        ))}
      </div>
    </div>
  );
}

/** The subject, with a button to show the rest when it does not all fit. */
function Subject({ subject }: { subject: string }) {
  const [cut, setCut] = useState(false);
  const [whole, setWhole] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    if (whole) return;
    const element = heading.current!;
    const measure = () => {
      const now = element.scrollWidth > element.clientWidth || element.scrollHeight > element.clientHeight + 1;
      // The button is about to go away, so its focus moves to the messages.
      if (!now && element.nextElementSibling === document.activeElement) element.closest('.reading')!.querySelector<HTMLElement>('.reading-scroll')!.focus();
      setCut(now);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [whole]);
  const label = whole ? 'Show less of the subject' : 'Show the whole subject';
  return (
    <div className="reading-heading">
      <h3 ref={heading} dir="auto" className={`reading-subject${whole ? ' whole' : ''}`} title={cut && !whole ? subject : undefined}>
        {subject}
      </h3>
      {(cut || whole) && (
        <button type="button" className="btn ghost icon-only" aria-expanded={whole} aria-label={label} title={label} onClick={() => setWhole(!whole)}>
          <Icon name={whole ? 'up' : 'down'} />
        </button>
      )}
    </div>
  );
}

type BodyProps = Pick<Props, 'frames' | 'askPictures'> & { message: Message | StoredMessage; onSize(): void };

function Body({ message, frames, askPictures, onSize }: BodyProps) {
  const [quoted, setQuoted] = useState(false);
  const title = `Message from ${message.from.name || message.from.address}`;
  const sample = 'body' in message ? message : null;
  const files = 'body' in message ? (message.attachment ? [message.attachment] : []) : message.attachments.map(({ name, size }) => ({ name, size: fileSize(size) }));
  return (
    <div className="message-body">
      <p className="message-to">
        {message.from.address} to {message.to.map((person) => person.name || person.address).join(', ')}
      </p>
      {!sample && (message as StoredMessage).damaged ? (
        <p>This message is damaged on this computer. Heron is getting it from the server again. Open it again in a few minutes.</p>
      ) : frames && (!sample || sample.raw) ? (
        <MessageFrame frames={frames} {...(sample ? { raw: sample.raw } : { id: message.id })} title={title} askPictures={askPictures} onSize={onSize} />
      ) : (
        (sample?.body ?? [peek(message)]).map((paragraph) => (
          <p key={paragraph} dir="auto">
            {paragraph}
          </p>
        ))
      )}
      {files.map((file, index) => (
        <p key={index} className="attachment">
          <Icon name="clip" />
          <span className="attachment-name" dir="auto">
            {file.name}
          </span>
          <span>{file.size}</span>
        </p>
      ))}
      {sample?.quoted && (
        <>
          <button type="button" className="btn ghost" aria-expanded={quoted} onClick={() => setQuoted(!quoted)}>
            {quoted ? 'Hide quoted text' : 'Show quoted text'}
          </button>
          {quoted && (
            <blockquote>
              {sample.quoted.map((paragraph) => (
                <p key={paragraph} dir="auto">
                  {paragraph}
                </p>
              ))}
            </blockquote>
          )}
        </>
      )}
    </div>
  );
}
