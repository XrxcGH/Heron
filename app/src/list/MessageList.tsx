import { useVirtualizer, defaultRangeExtractor } from '@tanstack/react-virtual';
import { memo, useEffect, useId, useLayoutEffect, useRef, type KeyboardEvent } from 'react';
import type { AccountMark, AccountMarks } from '../mail/marks';
import type { Conversation } from '../mail/types';
import type { Density, Settings } from '../settings/settings';
import { Icon, type IconName } from '../shell/Icon';
import { shortDate } from './dates';
import './list.css';

const LINE = 21;
/** Space above and below the text of a row. */
const SPACE: Record<Density, number> = { compact: 11, comfortable: 21, roomy: 37 };

/** Every row has the same height, so any of 100,000 can be found at once. It grows with the text. */
export function rowHeight(density: Density, lines: number, textSize: number): number {
  return Math.round((lines * LINE * textSize) / 100 + SPACE[density]);
}

type Props = {
  label: string;
  conversations: Conversation[];
  selectedId: string | null;
  density: Density;
  textSize: number;
  /** Gmail-style view puts each conversation on one line. */
  wide: boolean;
  show: Settings['list'];
  now: number;
  /** Shows which account each row belongs to, by account id. Null in a single account's folder. */
  accounts: AccountMarks | null;
  isUnread(conversation: Conversation): boolean;
  /** The conversation on screen, when it was unread until it was opened. A screen reader still says so. */
  justRead: string | null;
  onSelect(id: string): void;
  onOpen(id: string): void;
};

export function MessageList(props: Props) {
  const { label, conversations, selectedId, density, textSize, wide, show, now, accounts, isUnread, justRead, onSelect, onOpen } = props;
  const listId = useId();
  const scroller = useRef<HTMLDivElement>(null);
  const height = rowHeight(density, wide ? 1 : show.preview ? 3 : 2, textSize);
  const selected = selectedId === null ? -1 : conversations.findIndex((c) => c.id === selectedId);

  const virtual = useVirtualizer({
    count: conversations.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => height,
    getItemKey: (index) => conversations[index]!.id,
    overscan: 8,
    // The selected row stays in the page, so a screen reader can always find it.
    rangeExtractor: (range) => {
      const rows = defaultRangeExtractor(range);
      return selected < 0 || rows.includes(selected) ? rows : [...rows, selected].sort((a, b) => a - b);
    },
  });

  // Another folder or tab starts at the top, unless the selected conversation is in it.
  useLayoutEffect(() => {
    if (selected >= 0) virtual.scrollToIndex(selected, { align: 'auto' });
    else scroller.current?.scrollTo({ top: 0 });
    // Selecting a row scrolls on its own, below.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [conversations]);

  const lastHeight = useRef(height);
  useLayoutEffect(() => {
    const first = Math.floor((virtual.scrollOffset ?? 0) / lastHeight.current);
    const changed = lastHeight.current !== height;
    lastHeight.current = height;
    virtual.measure();
    if (selected >= 0) virtual.scrollToIndex(selected, { align: 'center' });
    // The row that was first in view stays first.
    else if (changed) scroller.current?.scrollTo({ top: first * height });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [height]);

  useEffect(() => {
    if (selected >= 0) virtual.scrollToIndex(selected, { align: 'auto' });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selectedId]);

  function onKeyDown(event: KeyboardEvent) {
    if (event.ctrlKey || event.altKey || event.metaKey) return;
    const last = conversations.length - 1;
    if (last < 0) return;
    if (event.key === 'Enter') {
      if (selected >= 0) onOpen(conversations[selected]!.id);
      event.preventDefault();
      return;
    }
    const page = Math.max(1, Math.floor((scroller.current?.clientHeight ?? height) / height) - 1);
    const target = {
      ArrowDown: selected + 1,
      ArrowUp: selected < 0 ? 0 : selected - 1,
      PageDown: Math.max(selected, 0) + page,
      PageUp: selected - page,
      Home: 0,
      End: last,
    }[event.key];
    if (target === undefined) return;
    event.preventDefault();
    onSelect(conversations[Math.min(Math.max(target, 0), last)]!.id);
  }

  return (
    <div
      ref={scroller}
      className={`message-list${wide ? ' wide' : ''}${show.preview ? '' : ' no-preview'}`}
      role="listbox"
      aria-label={label}
      tabIndex={0}
      aria-activedescendant={selected >= 0 ? `${listId}-${conversations[selected]!.id}` : undefined}
      onKeyDown={onKeyDown}
    >
      <div role="presentation" className="message-list-space" style={{ height: virtual.getTotalSize() }}>
        {virtual.getVirtualItems().map((item) => {
          const conversation = conversations[item.index]!;
          return (
            <Row
              key={item.key}
              id={`${listId}-${conversation.id}`}
              conversation={conversation}
              position={item.index + 1}
              total={conversations.length}
              top={item.start}
              height={height}
              now={now}
              selected={item.index === selected}
              unread={isUnread(conversation)}
              justRead={conversation.id === justRead}
              account={accounts?.[conversation.accountId] ?? null}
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
  unread: boolean;
  justRead: boolean;
  account: AccountMark | null;
  show: Settings['list'];
  onSelect(id: string): void;
  onOpen(id: string): void;
};

const Row = memo(function Row(props: RowProps) {
  const { id, conversation, position, total, top, height, now, selected, unread, justRead, account, show, onSelect, onOpen } = props;
  const { messages, subject, starred, folder } = conversation;
  const latest = messages.at(-1)!;
  // In Sent and Drafts, every message is from the same person: whoever is reading.
  const outgoing = folder === 'sent' || folder === 'drafts';
  const who = outgoing ? `To ${latest.to.map((person) => person.name).join(', ')}` : latest.from.name;
  const attached = messages.some((message) => message.attachment);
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
      <span className="row-from cut">{who}</span>
      {messages.length > 1 && (
        <span className="row-count">
          {messages.length}
          <span className="sr-only"> messages, </span>
        </span>
      )}
      <span className="row-marks">
        {starred && (
          <span className="row-star">
            <Mark icon="star" words="Starred, " />
          </span>
        )}
        {attached && <Mark icon="clip" words="Has attachment, " />}
        {account && (show.edges || show.accountName) && (
          <span className="tile" style={account.style} aria-hidden="true">
            {account.letter}
          </span>
        )}
        {account && <span className={show.accountName ? 'row-account cut' : 'sr-only'}>{account.name} </span>}
        <span className="row-date">{shortDate(latest.date, now)}</span>
      </span>
      <span className="row-subject cut">{subject}</span>
      <span className="row-snippet cut">{latest.body.join(' ')}</span>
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
