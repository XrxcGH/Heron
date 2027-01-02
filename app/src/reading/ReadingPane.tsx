import { Fragment, useCallback, useEffect, useLayoutEffect, useRef, useState, type UIEvent } from 'react';
import { flushSync } from 'react-dom';
import { fullDate, isoDate } from '../list/dates';
import type { AccountMark } from '../mail/marks';
import type { MailConversation, StoredMessage } from '../mail/source';
import type { Message } from '../mail/types';
import { Icon } from '../shell/Icon';
import { Menu } from '../shell/Menu';
import { Attachment, Chip } from './Attachment';
import type { Files, Source } from './files';
import { letterOf } from '../keys';
import { bringIntoView, mark, matches } from './find';
import { FindBar } from './FindBar';
import type { Frames } from './frames';
import { MessageFrame, type Find } from './MessageFrame';
import { SourceDialog } from './SourceDialog';
import './reading.css';

const ACTIONS = ['Reply', 'Reply all', 'Forward', 'Archive'];

/** The sizes of a message, in percent. */
const ZOOMS = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];
/**
 * Find opens this many of the newest messages, beside those that are open, because each one is loaded with a frame of its own.
 * shortcut: older closed messages are not searched, and Find says so. Search their stored text when Heron can.
 */
const MOST_SEARCHED = 50;
const ZOOM_KEYS: Record<string, 1 | -1 | 0> = { '+': 1, '=': 1, '-': -1, _: -1, '0': 0 };
/** Larger or smaller by one step, or back to the ordinary size with 0. */
const zoomed = (zoom: number, by: 1 | -1 | 0) => (by === 0 ? 100 : (ZOOMS[ZOOMS.indexOf(zoom) + by] ?? zoom));
/**
 * The size is kept for every message until Heron closes, which is what people expect of Ctrl and plus. It is not saved, because
 * Text size in Settings is the choice that lasts.
 */
let remembered = 100;
/** This long after the last answer, Find stops waiting for a message that does not answer. */
const LATE = 3000;

/** One match: the message, and which of its matches. */
type Spot = { id: string; nth: number };

type Props = {
  account: AccountMark;
  /** The other accounts that have a copy of the message. */
  also?: AccountMark[];
  conversation: MailConversation;
  /** The messages to open, decided when the conversation was opened. */
  unreadIds: string[];
  /** Shows messages that have their own look. Without it, only their text shows. */
  frames: Frames | null;
  askPictures: boolean;
  /** Gives the original of stored mail and its attachments. Sample mail has neither. */
  files?: Files | null;
};

/** The start of a message, for when it is closed. */
const peek = (message: Message | StoredMessage) => ('body' in message ? message.body.join(' ') : message.preview);

function fileSize(bytes: number): string {
  if (bytes < 1024) return bytes === 1 ? '1 byte' : `${bytes} bytes`;
  const [size, unit] = bytes < 1024 * 1024 ? [bytes / 1024, 'KB'] : [bytes / 1024 / 1024, 'MB'];
  return `${size.toLocaleString('en-US', { maximumFractionDigits: size < 10 ? 1 : 0 })} ${unit}`;
}

/** One conversation, newest at the bottom. Give it a `key` of the conversation id. */
export function ReadingPane({ account, also = [], conversation, unreadIds, frames, askPictures, files = null }: Props) {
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

  const root = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const [zoom, setZoom] = useState(remembered);
  useEffect(() => {
    remembered = zoom;
  }, [zoom]);
  // A screen reader hears the size after it changes, and not when a conversation opens.
  const [first] = useState(zoom);
  const resized = useRef(false);
  resized.current ||= zoom !== first;

  // Find

  /**
   * What is looked for. `go` counts the steps the person took. `at` is the match in use, kept by its message, so that
   * the view does not jump when another message answers late. `late` is set when Find stops waiting.
   */
  const [find, setFind] = useState<{ words: string; go: number; at: Spot | null; late: boolean } | null>(null);
  /** The messages that stayed open when Find closed. Nothing loads because of Find, so their pictures still wait. */
  const [quiet, setQuiet] = useState(() => new Set<string>());
  const [asked, setAsked] = useState(0);
  const [counts, setCounts] = useState<Record<string, number | null>>({});
  /** What gets the focus back. */
  const opener = useRef<Element | null>(null);
  const openFind = () => {
    if (!document.activeElement?.closest('.find-bar')) opener.current = document.activeElement;
    // Nothing scrolls by itself while the person looks for something.
    started.current = true;
    setFind((old) => old ?? { words: '', go: 0, at: null, late: false });
    setAsked((count) => count + 1);
  };
  function closeFind() {
    // The message with the current match stays open, and where it was on screen.
    const kept = spot?.id;
    const article = kept === undefined ? null : scroller.current!.children[messages.findIndex((message) => message.id === kept)]!;
    const top = article?.getBoundingClientRect().top;
    const back = opener.current;
    // What closes has to be gone before the focus can be given to something that stays.
    flushSync(() => {
      setFind(null);
      setCounts({});
      setShut(new Set());
      if (kept !== undefined && !open.has(kept)) {
        setOpen(new Set([...open, kept]));
        setQuiet(new Set([...quiet, kept]));
      }
    });
    if (article) scroller.current!.scrollTop += article.getBoundingClientRect().top - top!;
    if (back instanceof HTMLElement && back.isConnected && back !== document.body) back.focus({ preventScroll: true });
    if (document.activeElement !== back) scroller.current!.focus({ preventScroll: true });
  }
  // While something is looked for, closed messages open too, without a change to `open`, so they close again when it ends.
  /** The messages that the person closed during this search. */
  const [shut, setShut] = useState(() => new Set<string>());
  const opened = new Set(open);
  if (find?.words.trim()) for (const { id } of messages.slice(-MOST_SEARCHED)) if (!shut.has(id)) opened.add(id);
  const searched = messages.filter((message) => opened.has(message.id));
  const total = searched.reduce((sum, message) => sum + (counts[message.id] ?? 0), 0);
  /** Whether every open message has answered. */
  const counted = searched.every((message) => message.id in counts);
  const wanted = !!find?.words.trim();
  /** Whether the count can show. */
  const ready = wanted && (counted || find!.late);
  const waiting = wanted && !ready;
  useEffect(() => {
    if (!waiting) return;
    const timer = setTimeout(() => setFind((old) => old && { ...old, late: true }), LATE);
    return () => clearTimeout(timer);
  }, [waiting, find?.words, counts]);
  /** How many matches the messages before this one have. */
  const countBefore = (id: string) => {
    const end = messages.findIndex((message) => message.id === id);
    return searched.reduce((sum, message) => sum + (messages.indexOf(message) < end ? (counts[message.id] ?? 0) : 0), 0);
  };
  /** The match with this number, counted from the oldest message. */
  function spotOf(number: number): Spot | null {
    for (const { id } of searched) {
      const count = counts[id] ?? 0;
      if (number < count) return { id, nth: number };
      number -= count;
    }
    return null;
  }
  let spot = find?.at ?? null;
  /** The number of the match in use, among those found so far. */
  let current = 0;
  if (spot && searched.some((message) => message.id === spot!.id) && spot.nth < (counts[spot.id] ?? 0)) {
    current = countBefore(spot.id) + spot.nth;
  } else if (find) {
    // The first match, or the next one after a match that is gone.
    current = spot && total ? countBefore(spot.id) % total : 0;
    spot = wanted && (spot || ready) ? spotOf(current) : null;
    if (spot !== find.at) setFind({ ...find, at: spot });
  }
  // A message that is damaged, cut off, not answering, or could not be shown has text that was not looked at.
  const partly = searched.some((message) => counts[message.id] == null || ('damaged' in message && (message.damaged || message.cutOff)));
  const shutNewest = messages.slice(-MOST_SEARCHED).some((message) => !opened.has(message.id));
  const none = shutNewest ? 'No matches in the open messages' : partly ? 'No matches in the text shown' : 'No matches';
  const older = messages.slice(0, -MOST_SEARCHED);
  const beyond = !older.some((message) => !opened.has(message.id))
    ? ''
    : older.some((message) => opened.has(message.id))
      ? `. Only the newest ${MOST_SEARCHED} and the open messages were searched`
      : `. Only the newest ${MOST_SEARCHED} messages were searched`;
  const finds = new Map<string, Find | undefined>(
    searched.map((message) => {
      const show = spot?.id === message.id ? spot.nth : null;
      const onFound = (found: number | null) => setCounts((old) => (old[message.id] === found ? old : { ...old, [message.id]: found }));
      return [message.id, find ? { words: find.words, go: find.go, show, onFound } : undefined];
    }),
  );

  // Ctrl+F in this pane, its header too, looks in the conversation. Everywhere else, it goes to the search box as before.
  useEffect(() => {
    const pane = root.current!.closest<HTMLElement>('.pane-reading') ?? root.current!;
    const onFind = (event: KeyboardEvent) => {
      if (!event.ctrlKey || event.altKey || letterOf(event) !== 'f') return;
      event.preventDefault();
      event.stopPropagation();
      if (!(event.target as Element).closest('dialog')) openFind();
    };
    // Zoom works with the focus in the pane, and with the pointer over the messages.
    const onZoom = (event: KeyboardEvent) => {
      // The key of 0 needs Shift on some keyboards, such as a French one, so its place counts too.
      const by = ZOOM_KEYS[event.key] ?? (event.code === 'Digit0' ? 0 : undefined);
      if (!event.ctrlKey || event.altKey || by === undefined || document.querySelector('dialog[open]')) return;
      if (!pane.contains(event.target as Node) && !scroller.current!.matches(':hover')) return;
      event.preventDefault();
      setZoom((old) => zoomed(old, by));
    };
    let turned = 0;
    const onWheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
      // A wheel turns about 100 for each notch, and a touchpad only a few at a time.
      turned += event.deltaY;
      if (Math.abs(turned) < 50) return;
      const by = turned < 0 ? 1 : -1;
      turned = 0;
      setZoom((old) => zoomed(old, by));
    };
    const messagesBox = scroller.current!;
    pane.addEventListener('keydown', onFind);
    window.addEventListener('keydown', onZoom);
    messagesBox.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      pane.removeEventListener('keydown', onFind);
      window.removeEventListener('keydown', onZoom);
      messagesBox.removeEventListener('wheel', onWheel);
    };
  }, []);

  /** Whose source shows. */
  const [source, setSource] = useState<{ load(): Promise<Source> } | null>(null);
  /** Nothing for a sample message that is only a few paragraphs, which has no original to show. */
  function sourceOf(message: Message | StoredMessage): (() => Promise<Source>) | null {
    if ('body' in message) {
      const { raw } = message;
      return raw ? () => Promise.resolve({ text: raw, cut: false, missing: false }) : null;
    }
    return files && (() => files.source(message.id));
  }

  function toggle(id: string) {
    const [next, closed] = [new Set(open), new Set(shut)];
    if (opened.has(id)) {
      next.delete(id);
      closed.add(id);
      // Closed and opened again by the person, its pictures follow the setting.
      setQuiet((old) => new Set([...old].filter((other) => other !== id)));
    } else {
      next.add(id);
      closed.delete(id);
    }
    setOpen(next);
    setShut(find ? closed : new Set());
  }

  return (
    <div
      className="reading"
      ref={root}
      onKeyDown={(event) => {
        if (event.key !== 'Escape') return;
        // A dialog here closes by itself, and the app behind it stays as it is.
        if ((event.target as Element).closest('dialog')) return event.stopPropagation();
        if (!find || event.defaultPrevented) return;
        event.preventDefault();
        event.stopPropagation();
        closeFind();
      }}
    >
      <div className="reading-title">
        <Subject subject={subject || 'No subject'} />
        <p className="reading-account">
          {[account, ...also].map((mark, index) => (
            <Fragment key={index}>
              <span className="tile" style={mark.style} aria-hidden="true">
                {mark.letter}
              </span>
              <span className="reading-account-name cut" title={mark.name}>{mark.name}</span>
            </Fragment>
          ))}
        </p>
      </div>
      {find && (
        <FindBar
          words={find.words}
          asked={asked}
          count={!ready ? '' : `${total ? `${current + 1} of ${total}` : none}${beyond}`}
          onWords={(words) => {
            setCounts({});
            setFind({ words, go: 0, at: null, late: false });
          }}
          onStep={(by) => {
            if (spot) setFind({ ...find, go: find.go + 1, at: spotOf((current + by + total) % total) });
          }}
          onClose={closeFind}
        />
      )}
      <div ref={scroller} className="reading-scroll" tabIndex={0} role="region" aria-label="Conversation" data-ui-ok="scroll-in-scroll: in a very short pane, the subject and buttons scroll away too" onScroll={onScroll} onWheel={start} onKeyDown={start} onPointerDown={start}>
        {messages.map((message, index) => (
          <article key={message.id} ref={index === messages.length - 1 ? newest : null} className="message">
            <div className="message-top">
              <h4>
                <button type="button" className="message-head" aria-expanded={opened.has(message.id)} onClick={() => toggle(message.id)}>
                  <span className="message-from cut" dir="auto" title={message.from.name || message.from.address}>{message.from.name || message.from.address}</span>
                  {!opened.has(message.id) && <span className="message-peek cut" dir="auto" title={peek(message)}>{peek(message)}</span>}
                  <time className="message-date" dateTime={isoDate(message.date)}>
                    {fullDate(message.date)}
                  </time>
                </button>
              </h4>
              {sourceOf(message) && (
                <Menu label={`More for the message from ${message.from.name || message.from.address}`} className="btn ghost icon-only" items={[{ label: 'View source and headers', onSelect: () => setSource({ load: sourceOf(message)! }) }]} align="end">
                  <Icon name="more" />
                </Menu>
              )}
            </div>
            {opened.has(message.id) && <Body message={message} frames={frames} files={files} askPictures={askPictures || !open.has(message.id) || quiet.has(message.id)} onSize={goToNewest} zoom={zoom} find={finds.get(message.id)} />}
          </article>
        ))}
      </div>
      <div className="reading-actions">
        <div className="reading-group" role="group" aria-label="Message actions">
          {ACTIONS.map((action) => (
            <button key={action} type="button" className="btn" aria-disabled="true" title="Arrives in Stage 3">
              {action}
            </button>
          ))}
        </div>
        <div className="reading-group reading-tools" role="group" aria-label="Reading tools">
          <button type="button" className="btn ghost icon-only" aria-label="Find in this conversation" title="Find in this conversation" onClick={openFind}>
            <Icon name="search" />
          </button>
          <Menu
            label={`Zoom, ${zoom}%`}
            align="end"
            items={[
              { label: 'Zoom in', hint: 'Ctrl+Plus', onSelect: () => setZoom(zoomed(zoom, 1)), ...(zoom === ZOOMS.at(-1) ? { unavailable: 'Largest size' } : {}) },
              { label: 'Zoom out', hint: 'Ctrl+Minus', onSelect: () => setZoom(zoomed(zoom, -1)), ...(zoom === ZOOMS[0] ? { unavailable: 'Smallest size' } : {}) },
              { label: 'Reset zoom', hint: 'Ctrl+0', onSelect: () => setZoom(100) },
            ]}
          >
            {zoom}%
          </Menu>
          <span className="sr-only" role="status">
            {resized.current ? `Zoom ${zoom}%` : ''}
          </span>
        </div>
      </div>
      {source && <SourceDialog load={source.load} onClose={() => setSource(null)} />}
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

type BodyProps = Pick<Props, 'frames' | 'askPictures'> & { files: Files | null; message: Message | StoredMessage; onSize(): void; zoom: number; find: Find | undefined };

function Body({ message, frames, files: originals, askPictures, onSize, zoom, find }: BodyProps) {
  const [quoted, setQuoted] = useState(false);
  const title = `Message from ${message.from.name || message.from.address}`;
  const sample = 'body' in message ? message : null;
  const damaged = !sample && (message as StoredMessage).damaged;
  const framed = !damaged && !!frames && (!sample || !!sample.raw);
  const size = zoom === 100 ? undefined : { zoom: zoom / 100 };
  // The pictures that the frame draws are not listed a second time.
  const [inside, setInside] = useState<number[]>([]);

  // Find in the text that the page draws itself. A frame does it alone.
  const body = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (framed || !find) return;
    const all = matches(body.current!, find.words);
    find.onFound(all.length);
    const place = find.show === null ? undefined : all[find.show];
    const stop = [mark('heron-find', all), mark('heron-current', place ? [place] : [])];
    const element = place?.startContainer.parentElement;
    if (element?.closest('blockquote[hidden]')) setQuoted(true);
    else if (element) bringIntoView(element, place!.getBoundingClientRect().top - element.getBoundingClientRect().top);
    return () => stop.forEach((end) => end());
  }, [framed, find?.words, find?.show, find?.go, quoted]);

  return (
    <div className="message-body" ref={body}>
      <p className="message-to">
        {message.from.address} to {message.to.map((person) => person.name || person.address).join(', ')}
      </p>
      {!sample && !damaged && (message as StoredMessage).cutOff && <p>This message has more than 500 parts. Heron shows only the first 500.</p>}
      {damaged ? (
        <p>This message is damaged on this computer. Heron is getting it from the server again. Open it again in a few minutes.</p>
      ) : framed ? (
        <MessageFrame frames={frames!} {...(sample ? { raw: sample.raw } : { id: message.id })} title={title} askPictures={askPictures} onSize={onSize} onInside={setInside} zoom={zoom} find={find} />
      ) : (
        (sample?.body ?? [peek(message)]).map((paragraph) => (
          <p key={paragraph} dir="auto" style={size} data-find>
            {paragraph}
          </p>
        ))
      )}
      {'body' in message
        ? message.attachment && <Chip {...message.attachment} />
        : message.attachments
            .filter((file) => !framed || !inside.includes(file.position))
            .map((file) =>
              originals ? <Attachment key={file.position} files={originals} id={message.id} file={file} size={fileSize(file.size)} /> : <Chip key={file.position} name={file.name} size={fileSize(file.size)} />,
            )}
      {sample?.quoted && (
        <>
          <button type="button" className="btn ghost" aria-expanded={quoted} onClick={() => setQuoted(!quoted)}>
            {quoted ? 'Hide quoted text' : 'Show quoted text'}
          </button>
          {/* While something is looked for, it is there to be found. */}
          {(quoted || !!find?.words) && (
            <blockquote hidden={!quoted}>
              {sample.quoted.map((paragraph) => (
                <p key={paragraph} dir="auto" style={size} data-find={framed ? undefined : true}>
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
