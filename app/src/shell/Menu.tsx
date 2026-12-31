import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { keepInside } from './keepInside';

type Entry = {
  label: string;
  onSelect?(): void;
  /** Set for an item that is on or off. */
  checked?: boolean;
  /** One of a group where a single item is on. */
  radio?: boolean;
  /** Why the item cannot be used yet. */
  unavailable?: string;
  hint?: string;
};

/** A `group` is the name that a screen reader says for its items. `named` shows it above them too. */
export type MenuItem = 'line' | Entry | { group: string; named?: boolean; items: Entry[] };

type Props = {
  label: string;
  /** Shown on the button. The label is used when it is left out. */
  children?: ReactNode;
  className?: string;
  items: MenuItem[];
  align?: 'start' | 'end';
};

/** A button that opens a menu. Arrow keys, Home, End, and Escape work inside it. */
export function Menu({ label, children, className = 'btn ghost', items, align = 'start' }: Props) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (open) keepInside(list.current!);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    entries()[0]?.focus();
    const close = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    // A click on a message is not heard here, but it takes the focus.
    const leave = () => setOpen(false);
    document.addEventListener('pointerdown', close);
    window.addEventListener('blur', leave);
    return () => {
      document.removeEventListener('pointerdown', close);
      window.removeEventListener('blur', leave);
    };
  }, [open]);

  function entries(): HTMLElement[] {
    return [...(root.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]') ?? [])];
  }

  function onKeyDown(event: KeyboardEvent) {
    if (!open) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setOpen(true);
      }
      return;
    }
    const all = entries();
    const index = all.indexOf(document.activeElement as HTMLElement);
    if (event.key === 'Escape') {
      event.stopPropagation();
      setOpen(false);
      button.current?.focus();
    } else if (event.key === 'Tab') setOpen(false);
    else if (event.key === 'ArrowDown') all[(index + 1) % all.length]?.focus();
    else if (event.key === 'ArrowUp') all[(index - 1 + all.length) % all.length]?.focus();
    else if (event.key === 'Home') all[0]?.focus();
    else if (event.key === 'End') all.at(-1)?.focus();
    else return;
    if (event.key !== 'Tab') event.preventDefault();
  }

  const entry = (item: Entry) => (
    <button
      key={item.label}
      type="button"
      tabIndex={-1}
      role={item.checked === undefined ? 'menuitem' : item.radio ? 'menuitemradio' : 'menuitemcheckbox'}
      aria-checked={item.checked}
      aria-disabled={item.unavailable ? true : undefined}
      onClick={() => {
        if (item.unavailable) return;
        setOpen(false);
        button.current?.focus();
        item.onSelect?.();
      }}
    >
      <span className="menu-check" aria-hidden="true">
        {item.checked ? '\u2713' : ''}
      </span>
      <span>{item.label}</span>
      {(item.unavailable ?? item.hint) && <span className="menu-hint">{item.unavailable ?? item.hint}</span>}
    </button>
  );

  return (
    <div
      className="menu"
      ref={root}
      onKeyDown={onKeyDown}
      // Ctrl+F, for one, takes focus elsewhere, and it must stay there.
      onBlur={(event) => {
        if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget as Node)) setOpen(false);
      }}
    >
      <button
        ref={button}
        type="button"
        className={className}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-label={children ? label : undefined}
        title={children ? label : undefined}
        onClick={() => setOpen(!open)}
      >
        {children ?? label}
      </button>
      {open && (
        <div ref={list} id={id} role="menu" aria-label={label} className={`menu-list ${align}`}>
          {items.map((item, index) =>
            item === 'line' ? (
              <div key={index} role="separator" className="menu-line" />
            ) : 'group' in item ? (
              <div key={index} role="group" aria-label={item.group}>
                {item.named && (
                  <div className="menu-name label" aria-hidden="true">
                    <span className="menu-check" />
                    {item.group}
                  </div>
                )}
                {item.items.map(entry)}
              </div>
            ) : (
              entry(item)
            ),
          )}
        </div>
      )}
    </div>
  );
}
