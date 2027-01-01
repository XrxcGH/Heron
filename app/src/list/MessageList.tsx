import { useVirtualizer, defaultRangeExtractor } from '@tanstack/react-virtual';
import { memo, useEffect, useId, useLayoutEffect, useRef, type KeyboardEvent } from 'react';
import type { AccountMarks } from '../mail/marks';
import type { Row as Conversation } from '../mail/source';
import type { Density, Settings } from '../settings/settings';
import { Icon, type IconName } from '../shell/Icon';
import { shortDate } from './dates';
import './list.css';
import type { Rows } from './rows';

const LINE = 21;
/** Space above and below the text of a row. */
const SPACE: Record<Density, number> = { compact: 11, comfortable: 21, roomy: 37 };

/** Every row has the same height, so any of 100,000 can be found at once. It grows with the text. */
export function rowHeight(density: Density, lines: number, textSize: number): number {
  return Math.round((lines * LINE * textSize) / 100 + SPACE[density]);
}

type Props = {
  label: string;
  /** The conversations, newest first, of which only a part is here. */
  list: Rows;
  /** In Sent and Drafts, rows name whom the mail is to. */
  outgoing: boolean;
  selectedId: string | null;
  density: Density;
  textSize: number;
  /** Gmail-style view puts each conversation on one line. */
  wide: boolean;
  show: Settings['list'];
  now: number;
  /** Shows which account each row belongs to, by account id. Null in a single account's folder. */
  accounts: AccountMarks | null;
  /** The conversation on screen, when it was unread until it was opened. A screen reader still says so. */
  justRead: string | null;
  onSelect(id: string): void;
  onOpen(id: string): void;
};

export function MessageList(props: Props) {
  const { label, list, outgoing, selectedId, density, textSize, wide, show, now, accounts, justRead, onSelect, onOpen } = props;
  const total = list.total ?? 0;
  /** A row that the keyboard went to before it was here. */
  const wanted = useRef<number | null>(null);
  const listId = useId();
  const scroller = useRef<HTMLDivElement>(null);
  const height = rowHeight(density, wide ? 1 : show.preview ? 3 : 2, textSize);
  const selected = selectedId === null ? -1 : list.indexOf(selectedId);

  /** Where the selected row was last. When it goes, the arrow keys go on to its neighbors and not to the top. */
  const place = useRef({ list, id: selectedId, at: selected });
  if (selected >= 0) place.current = { list, id: selectedId, at: selected };

  const virtual = useVirtualizer({
    count: total,
    getScrollElement: () => scroller.current,
    estimateSize: () => height,
    getItemKey: (index) => list.at(index)?.id ?? index,
    overscan: 8,
    // The selected row stays in the page, so a screen reader can always find it.
    rangeExtractor: (range) => {
      const rows = defaultRangeExtractor(range);
      return selected < 0 || rows.includes(selected) ? rows : [...rows, selected].sort((a, b) => a - b);
    },
  });

  // Another folder or tab starts at the top, unless the selected conversation is in it.
  useLayoutEffect(() => {
    if (list.total === null) return;
    if (selected >= 0) virtual.scrollToIndex(selected, { align: 'auto' });
    else scroller.current?.scrollTo({ top: 0 });
    // Selecting a row scrolls on its own, below.
  }, [list, list.total === null]);

  const lastHeight = useRef(height);
  useLayoutEffect(() => {
    const first = Math.floor((virtual.scrollOffset ?? 0) / lastHeight.current);
    const changed = lastHeight.current !== height;
    lastHeight.current = height;
    virtual.measure();
    if (selected >= 0) virtual.scrollToIndex(selected, { align: 'center' });
    // The row that was first in view stays first.
    else if (changed) scroller.current?.scrollTo({ top: first * height });
  }, [height]);

  useEffect(() => {
    wanted.current = null;
    if (selected >= 0) virtual.scrollToIndex(selected, { align: 'auto' });
  }, [selectedId]);

  useEffect(() => {
    const row = wanted.current === null ? undefined : list.at(wanted.current);
    if (row) onSelect(row.id);
  });

  // After the effects above, which can scroll. Mail that arrived above the rows on screen moves them down, and the list
  // follows, so that nothing on screen moves.
  useLayoutEffect(() => {
    const element = scroller.current!;
    list.anchored = () => element.scrollTop > 0 || element.matches(':hover');
    if (list.shift) {
      element.scrollTop += list.shift * height;
      list.shift = 0;
    }
    if (element.clientHeight) list.need(Math.floor(element.scrollTop / height), Math.ceil((element.scrollTop + element.clientHeight) / height) - 1);
  });

  function onKeyDown(event: KeyboardEvent) {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const last = total - 1;
    if (last < 0) return;
    if (event.key === 'Enter') {
      if (selected >= 0) onOpen(selectedId!);
      event.preventDefault();
      return;
    }
    const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? height) / height) - 1);
    const from = wanted.current ?? selected;
    const lost = from < 0 && place.current.list === list && place.current.id === selectedId ? place.current.at : -1;
    const target = {
      // The row that moved into its place is the next one.
      ArrowDown: lost < 0 ? from + 1 : lost,
      ArrowUp: from < 0 ? Math.max(lost - 1, 0) : from - 1,
      PageDown: Math.max(from, 0) + page,
      PageUp: from - page,
      Home: 0,
      End: last,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    const index = Math.min(Math.max(target, 0), last);
    virtual.scrollToIndex(index, { align: 'auto' });
    list.need(index, index);
    const row = list.at(index);
    wanted.current = row ? null : index;
    if (row) onSelect(row.id);
  }

  return (
    <div
      ref={scroller}
      className={`message-list${wide ? ' wide' : ''}${show.preview ? '' : ' no-preview'}`}
      role="listbox"
      aria-label={label}
      tabIndex={0}
      aria-activedescendant={selected >= 0 ? `${listId}-${selectedId}` : undefined}
      aria-busy={list.total === null || undefined}
      onKeyDown={onKeyDown}
    >
      <div role="presentation" className="message-list-space" style={{ height: virtual.getTotalSize() }}>
        {virtual.getVirtualItems().map((item) => {
          const conversation = list.at(item.index);
          if (!conversation) return <Waiting key={item.key} position={item.index + 1} total={total} top={item.start} height={height} />;
          return (
            <Row
              key={item.key}
              id={`${listId}-${conversation.id}`}
              conversation={conversation}
              position={item.index + 1}
              total={total}
              top={item.start}
              height={height}
              now={now}
              selected={item.index === selected}
              outgoing={outgoing}
              justRead={conversation.id === justRead}
              accounts={accounts}
              show={show}
              onSelect={onSelect}
              onOpen={onOpen}
            />
          );
        })}
      </div>
    </div>
  );
}

type RowProps = {
  id: string;
  conversation: Conversation;
  position: number;
  total: number;
  top: number;
  height: number;
  now: number;
  selected: boolean;
  outgoing: boolean;
  justRead: boolean;
  accounts: AccountMarks | null;
  show: Settings['list'];
  onSelect(id: string): void;
  onOpen(id: string): void;
};

/** A row that is not here yet. It has its height and its place, so nothing moves when it arrives. */
function Waiting({ position, total, top, height }: Pick<RowProps, 'position' | 'total' | 'top' | 'height'>) {
  return (
    <div role="option" aria-selected={false} aria-setsize={total} aria-posinset={position} className="row" style={{ height, transform: `translateY(${top}px)` }}>
      <span className="sr-only">Not loaded yet</span>
      <span className="row-waiting" aria-hidden="true" />
      <span className="row-waiting" aria-hidden="true" />
    </div>
  );
}

const Row = memo(function Row(props: RowProps) {
  const { id, conversation, position, total, top, height, now, selected, outgoing, justRead, accounts, show, onSelect, onOpen } = props;
  const { subject, starred, unread, count, people } = conversation;
  const names = people.map((person) => person.name || person.address).join(', ');
  const who = outgoing ? `To ${names}` : names;
  const account = accounts?.[conversation.accountId];
  /** The row's own account first, then the others that have a copy. */
  const marks = account ? [account, ...(conversation.also ?? []).flatMap((other) => accounts![other] ?? [])] : [];
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      aria-setsize={total}
      aria-posinset={position}
      className={`row${unread ? ' unread' : ''}`}
      style={{ height, transform: `translateY(${top}px)` }}
      onClick={() => {
        onSelect(conversation.id);
        onOpen(conversation.id);
      }}
    >
      {account && show.edges && <span className={`edge ${account.className}`} style={account.style} aria-hidden="true" />}
      {/* A screen reader reads the row's own text, so marks that are only drawn also have words. */}
      {(unread || justRead) && <span className="sr-only">Unread, </span>}
      <span className="row-top">
        <span className="row-from cut" dir="auto">{who}</span>
        {count > 1 && (
          <span className="row-count">
            {count}
            <span className="sr-only"> messages, </span>
          </span>
        )}
        <span className="row-marks">
          {starred && (
            <span className="row-star">
              <Mark icon="star" words="Starred, " />
            </span>
          )}
          {conversation.attachment && <Mark icon="clip" words="Has attachment, " />}
          {show.edges &&
            marks.map((mark, index) => (
              <span key={index} className="tile" style={mark.style} aria-hidden="true">
                {mark.letter}
              </span>
            ))}
          {account && <span className={show.accountName ? 'row-account cut' : 'sr-only'}>{marks.map((mark) => mark.name).join(', ')} </span>}
        </span>
        <span className="row-date">{shortDate(conversation.date, now)}</span>
      </span>
      <span className="row-subject cut" dir="auto">{subject || 'No subject'}</span>
      <span className="row-snippet cut" dir="auto">{conversation.preview}</span>
    </div>
  );
});

function Mark({ icon, words }: { icon: IconName; words: string }) {
  return (
    <>
      <Icon name={icon} />
      <span className="sr-only">{words}</span>
    </>
  );
}
