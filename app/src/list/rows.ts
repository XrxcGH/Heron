// The part of one list that is kept: the rows around the ones on screen, and the selected row.
import { useLayoutEffect, useMemo, useReducer } from 'react';
import { when } from '../mail/ask';
import type { Row, Slice } from '../mail/source';

/** How many rows are kept. More than a very tall window shows. */
export const KEPT = 200;
/** This many rows beyond each edge of the view also have to be there. */
const AROUND = 8;

export type Load = (from: number, count: number, keep: string[]) => Slice | Promise<Slice>;

/** Where to read from, so that scrolling a little either way needs nothing new. */
const startFor = (first: number) => Math.max(0, Math.floor(first / 50) * 50 - 50);
/** How many to read from `from`, so that also a very tall window gets its last row. */
const sizeFor = (from: number, last: number) => Math.max(KEPT, last + AROUND + 1 - from);

export class Rows {
  /** `null` until the first answer. */
  total: number | null = null;
  failed = false;
  /** By how many places the rows on screen moved. The list scrolls that far, and sets it back to 0. */
  shift = 0;
  /** Where the selected row was last, also after it went, so that the arrow keys can go on from there. */
  place: { id: string; at: number } | null = null;
  /** The most rows that one read gives, once the app gave fewer than were asked for. */
  private limit = Infinity;
  /** Whether the rows on screen keep their place when others arrive above. At the very top, new rows show instead. */
  anchored: () => boolean = () => true;
  private from = 0;
  private rows: Row[] = [];
  /** The selected row. It stays when its neighbors are dropped. */
  private pinned: { at: number; row: Row } | null = null;
  private chosen: string | null = null;
  private first = 0;
  private last = 0;
  private busy = false;
  private stale = false;
  private closed = false;
  private load: Load;
  private changed: () => void;

  constructor(load: Load, changed: () => void) {
    this.load = load;
    this.changed = changed;
  }

  at(index: number): Row | undefined {
    return this.rows[index - this.from] ?? (this.pinned?.at === index ? this.pinned.row : undefined);
  }

  /** -1 when it is not among what is kept. */
  indexOf(id: string): number {
    const index = this.rows.findIndex((row) => row.id === id);
    const at = index >= 0 ? this.from + index : this.pinned?.row.id === id ? this.pinned.at : -1;
    if (at >= 0 && id === this.chosen) this.place = { id, at };
    return at;
  }

  choose(id: string | null): void {
    if (id === this.chosen) return;
    this.chosen = id;
    const at = id === null ? -1 : this.indexOf(id);
    this.pinned = at < 0 ? null : { at, row: this.at(at)! };
  }

  open(): void {
    this.closed = false;
    if (this.total === null) this.read();
  }

  /** Answers that arrive after this are dropped. */
  close(): void {
    this.closed = true;
  }

  /** Says which rows are on screen. Reads only when some of them are not kept. */
  need(first: number, last: number): void {
    this.first = first;
    this.last = last;
    if (this.busy || this.failed || this.total === null) return;
    const held = Math.max(0, first - AROUND) >= this.from && Math.min(last + AROUND, this.total - 1) < this.from + this.rows.length;
    // The same place with no more rows than before would give the same rows.
    const short = this.rows.length < Math.min(sizeFor(this.from, last), this.total - this.from, this.limit);
    if (!held && (startFor(first) !== this.from || short)) this.read();
  }

  /** Reads the rows on screen. Only one read runs at a time, and the next waits for its answer. */
  read(): void {
    if (this.busy) {
      this.stale = true;
      return;
    }
    this.busy = true;
    this.stale = false;
    this.failed = false;
    const first = this.first;
    const span = this.last - first;
    // A few of the rows on screen, to see later how far they moved, even if one of them is gone.
    const anchors = this.anchored() ? [0, 1, 2].flatMap((offset) => (this.at(first + offset) ? [{ offset, id: this.at(first + offset)!.id }] : [])) : [];
    const chosen = this.chosen;
    const keep = [...anchors.map((anchor) => anchor.id), ...(chosen === null ? [] : [chosen])];
    const ask = (from: number, then: (slice: Slice) => void) =>
      when(this.load(from, sizeFor(from, first + span), keep), then, () => {
        this.busy = false;
        this.failed = true;
        this.changed();
      });
    const from = startFor(first);
    ask(from, (slice) => {
      const moved = anchors.findIndex((_, index) => slice.at[index] != null);
      const shift = moved < 0 ? 0 : slice.at[moved]! - (first + anchors[moved]!.offset);
      const position = chosen === null ? null : (slice.at[anchors.length] ?? null);
      // The first read shows the selected row, and later ones the rows that were on screen.
      const top = Math.max(0, Math.min(this.total === null ? (position ?? 0) : first + shift, slice.total - 1));
      const covered = top >= from && Math.min(top + span, slice.total - 1) < from + slice.rows.length;
      const next = startFor(top);
      const opening = this.total === null;
      const done = (start: number, answer: Slice) => this.take(start, answer, { chosen, position, shift, opening, top, span, last: first + span });
      if (covered || next === from) done(from, slice);
      else ask(next, (answer) => done(next, answer));
    });
  }

  private take(from: number, slice: Slice, read: { chosen: string | null; position: number | null; shift: number; opening: boolean; top: number; span: number; last: number }): void {
    this.busy = false;
    if (this.closed) return;
    const before = this.chosen === null ? -1 : this.indexOf(this.chosen);
    const row = before < 0 ? undefined : this.at(before);
    const index = slice.rows.findIndex((next) => next.id === this.chosen);
    // Another row can have been selected while this one was read.
    const at = this.chosen === read.chosen ? read.position : before;
    if (index >= 0) this.pinned = { at: from + index, row: slice.rows[index]! };
    else this.pinned = row && at !== null && (at < from || at >= from + slice.rows.length) ? { at, row } : null;
    this.from = from;
    this.rows = slice.rows;
    this.total = slice.total;
    if (slice.rows.length < Math.min(sizeFor(from, read.last), slice.total - from)) this.limit = slice.rows.length;
    this.shift += read.shift;
    // The first read can go to the selected row. Later, what is on screen moves with its rows.
    this.first = read.opening ? read.top : Math.max(0, this.first + read.shift);
    this.last = read.opening ? read.top + read.span : this.last + read.shift;
    this.changed();
    if (this.stale) this.read();
    else this.need(this.first, this.last);
  }
}

/** The rows of one list. Another `view` is another list, which starts empty. */
export function useRows(load: Load, view: unknown[], chosen: string | null): Rows {
  const [, draw] = useReducer((drawn: number) => drawn + 1, 0);
  const rows = useMemo(() => new Rows(load, draw), view);
  rows.choose(chosen);
  useLayoutEffect(() => {
    rows.open();
    return () => rows.close();
  }, [rows]);
  return rows;
}
