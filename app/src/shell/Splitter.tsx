import { useEffect, useRef, type KeyboardEvent, type PointerEvent } from 'react';
import type { PaneId } from '../layout/layout';

const STEP = 16;

type Props = {
  label: string;
  /** The pane it sizes. */
  pane: PaneId;
  /** `vertical` sits between two side-by-side panes. */
  orientation: 'vertical' | 'horizontal';
  value: number;
  min: number;
  max: number;
  /** -1 when the pane it sizes is after it, so dragging toward the start makes that pane bigger. */
  direction: 1 | -1;
  onResize(px: number): void;
};

export function Splitter({ label, pane, orientation, value, min, max, direction, onResize }: Props) {
  const vertical = orientation === 'vertical';
  // The window may change size in the middle of a drag, and the limits with it.
  const resize = useRef(onResize);
  useEffect(() => {
    resize.current = onResize;
  });

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0) return;
    const handle = event.currentTarget;
    const start = vertical ? event.clientX : event.clientY;
    handle.setPointerCapture(event.pointerId);
    const move = (e: globalThis.PointerEvent) => resize.current(value + ((vertical ? e.clientX : e.clientY) - start) * direction);
    const stop = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('lostpointercapture', stop);
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('lostpointercapture', stop);
  }

  function onKeyDown(event: KeyboardEvent) {
    const forward = vertical ? 'ArrowRight' : 'ArrowDown';
    const backward = vertical ? 'ArrowLeft' : 'ArrowUp';
    const target =
      event.key === forward ? value + STEP * direction
      : event.key === backward ? value - STEP * direction
      : event.key === 'Home' ? min
      : event.key === 'End' ? max
      : null;
    if (target === null) return;
    event.preventDefault();
    onResize(target);
  }

  return (
    <div
      role="separator"
      tabIndex={0}
      className={`splitter ${orientation}`}
      style={{ gridArea: `${pane}-line` }}
      aria-label={label}
      aria-orientation={orientation}
      aria-valuenow={Math.round(value)}
      aria-valuemin={min}
      aria-valuemax={Math.round(max)}
      onPointerDown={onPointerDown}
      onKeyDown={onKeyDown}
    />
  );
}
