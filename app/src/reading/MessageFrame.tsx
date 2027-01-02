import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import { bringIntoView } from './find';
import { readReport, shortAddress, type Frames, type Key, type Look, type Shown } from './frames';

/** What is looked for in a message. */
export type Find = {
  words: string;
  /** The place in this message to show, if the one in use is here. */
  show: number | null;
  /** Changes with each step, so that the same place can be shown again. */
  go: number;
  /** Null when the message could not be searched. */
  onFound(count: number | null): void;
};

/** A key that was pressed in a frame, as if it was pressed here, so that the rest of the app does not need to know about frames. */
const PRESSED: Record<Key, KeyboardEventInit> = {
  back: { key: 'Escape' },
  check: { key: 'F5' },
  find: { key: 'f', ctrlKey: true },
  in: { key: '+', ctrlKey: true },
  out: { key: '-', ctrlKey: true },
  actual: { key: '0', ctrlKey: true },
};

type Props = {
  frames: Frames;
  /** The whole message as it was sent. */
  raw?: string;
  /** Or the id of a stored message. */
  id?: string;
  /** What a screen reader calls the frame. */
  title: string;
  /** Whether pictures from the internet wait for a click. */
  askPictures: boolean;
  /** After the message got taller or shorter. */
  onSize?(): void;
  /** Which attachments show in the text. */
  onInside?(positions: number[]): void;
  /** How large the message is, in percent. */
  zoom?: number;
  find?: Find;
};

/** The look of the app now, as text, so that equal looks are equal. */
function readLook(): string {
  const root = document.documentElement;
  const value = (name: string) => getComputedStyle(root).getPropertyValue(name).trim();
  const look: Look = { dark: root.getAttribute('data-theme') === 'dark', accent: value('--accent'), scale: Number(value('--text-scale')) || 1 };
  return JSON.stringify(look);
}

function watchLook(changed: () => void): () => void {
  const observer = new MutationObserver(changed);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme', 'style'] });
  return () => observer.disconnect();
}

/** Shows a message exactly as tall as it is. Nothing in it can reach the app or the internet. */
export function MessageFrame({ frames, raw, id: stored, title, askPictures, onSize, onInside, zoom = 100, find }: Props) {
  const look = useSyncExternalStore(watchLook, readLook);
  const [allowed, setAllowed] = useState(false);
  const [shown, setShown] = useState<(Shown & { look: string }) | 'failed' | null>(null);
  const [height, setHeight] = useState(0);
  const [link, setLink] = useState<string | null>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  /** Counts the pages that loaded in the frame. Each one has to be told again. */
  const [loaded, setLoaded] = useState(0);
  /** Where the place in use is, from the top of the frame. */
  const [spot, setSpot] = useState<{ at: number } | null>(null);
  const finding = useRef(find);
  useLayoutEffect(() => {
    finding.current = find;
  });
  const pictures = allowed || !askPictures;
  // A message with its own colors stays as it is when the app changes, with its open quotes and its focus.
  const used = shown && shown !== 'failed' && !shown.plain ? shown.look : look;

  useEffect(() => {
    let current = true;
    let id: number | null = null;
    frames.show(raw ?? { id: stored! }, JSON.parse(used) as Look, pictures).then(
      (next) => {
        if (!current) return frames.hide(next.id);
        id = next.id;
        setLink(null);
        setShown({ ...next, look: used });
      },
      () => current && setShown('failed'),
    );
    return () => {
      current = false;
      if (id !== null) frames.hide(id);
    };
  }, [frames, raw, stored, used, pictures]);

  const links = shown && shown !== 'failed' ? shown.links : null;
  useEffect(() => {
    if (!links) return;
    const listen = (event: MessageEvent) => {
      // Other frames can send messages too, so only this one counts.
      if (!frame.current || event.source !== frame.current.contentWindow) return;
      const report = readReport(event.data, links);
      if (report && 'height' in report) setHeight(report.height);
      else if (report && 'link' in report) setLink(report.link);
      else if (report && 'found' in report) finding.current?.onFound(report.found);
      // Only a message that was asked to show a place can scroll the conversation.
      else if (report && 'at' in report) finding.current?.show != null && setSpot({ at: report.at });
      else if (report) frame.current.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, ...PRESSED[report.key] }));
    };
    window.addEventListener('message', listen);
    return () => window.removeEventListener('message', listen);
  }, [links]);

  // The frame has an origin of its own, which cannot be named. Its script hears only this page.
  const tell = (message: object) => frame.current?.contentWindow?.postMessage(message, '*');
  // A message that was never made larger or searched hears nothing.
  const zoomed = useRef(false);
  useEffect(() => {
    zoomed.current ||= zoom !== 100;
    if (loaded && zoomed.current) tell({ zoom: zoom / 100 });
  }, [zoom, loaded]);
  const searched = useRef(false);
  useEffect(() => {
    searched.current ||= !!find?.words;
    if (loaded && searched.current) tell({ find: find?.words ?? '', show: find?.show ?? null });
  }, [find?.words, find?.show, find?.go, loaded]);
  useLayoutEffect(() => {
    if (spot && frame.current) bringIntoView(frame.current, spot.at);
  }, [spot]);
  // A message that cannot be shown cannot be searched.
  useEffect(() => {
    if (shown === 'failed') find?.onFound(null);
  }, [shown, find?.words]);

  useEffect(() => onInside?.(shown && shown !== 'failed' ? shown.inside : []), [shown]);

  const sized = useRef(onSize);
  useEffect(() => {
    sized.current = onSize;
  });
  useLayoutEffect(() => sized.current?.(), [height]);

  if (shown === 'failed') return <p role="alert">Heron could not show this message. Close it, and open it again.</p>;
  return (
    <>
      {shown?.waiting && (
        <div className="message-pictures">
          <p>Pictures from the internet are not shown. Loading them can tell the sender that you opened this message.</p>
          <button
            type="button"
            className="btn"
            onClick={(event) => {
              // The button is about to go away.
              event.currentTarget.closest<HTMLElement>('.reading-scroll')?.focus({ preventScroll: true });
              setAllowed(true);
            }}
          >
            Show pictures
          </button>
        </div>
      )}
      {shown?.simple && (
        <div className="message-pictures">
          <p>This message is shown as plain text, because preparing its design takes too long.</p>
        </div>
      )}
      {shown && <iframe key={shown.address} ref={frame} className="message-frame" title={title} src={shown.address} sandbox="allow-scripts allow-popups" referrerPolicy="no-referrer" style={{ height }} onLoad={() => setLoaded((count) => count + 1)} />}
      {link !== null && (
        // The screen reader says the link itself.
        <div className="link-address" aria-hidden="true">
          {shortAddress(link)}
        </div>
      )}
    </>
  );
}
