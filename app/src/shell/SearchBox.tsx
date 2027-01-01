import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { findCommands, type Command } from '../commands/commands';
import { Icon } from './Icon';
import { keepInside } from './keepInside';

const SHOWN = 10;

/** Finds commands, settings, and folders. Ctrl+F focuses it from anywhere but the reading pane. `onLeave` takes focus when nothing had it before. */
export function SearchBox({ commands, onLeave }: { commands: Command[]; onLeave(): void }) {
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const results = useRef<HTMLDivElement>(null);
  /** What had focus before the search box, which gets it back after a command. */
  const before = useRef<HTMLElement | null>(null);
  /** Whether the window lost focus while the box had it, as with Alt+Tab. */
  const away = useRef(false);
  const id = useId();
  const all = findCommands(commands, query);
  const found = all.slice(0, SHOWN);
  // The results can get fewer while one far down is chosen.
  const at = Math.min(active, found.length - 1);
  const showing = open && query.trim() !== '';

  useLayoutEffect(() => {
    if (showing) keepInside(results.current!);
  }, [showing, query]);

  function goBack() {
    if (before.current?.isConnected) before.current.focus();
    else onLeave();
  }

  function run(command: Command) {
    setQuery('');
    setOpen(false);
    goBack();
    command.run();
  }

  function choose(index: number) {
    setActive(index);
    document.getElementById(`${id}-${index}`)?.scrollIntoView({ block: 'nearest' });
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      if (!query) goBack();
      setQuery('');
      setOpen(false);
    } else if (!showing || !found.length) return;
    else if (event.key === 'ArrowDown') choose((at + 1) % found.length);
    else if (event.key === 'ArrowUp') choose((at - 1 + found.length) % found.length);
    else if (event.key === 'Enter') run(found[at]!);
    else return;
    event.preventDefault();
  }

  return (
    <div className="search">
      <Icon name="search" />
      <input
        id="search"
        type="text"
        role="combobox"
        aria-label="Search or run a command"
        aria-expanded={showing}
        aria-controls={`${id}-list`}
        aria-autocomplete="list"
        aria-activedescendant={showing && found[at] ? `${id}-${at}` : undefined}
        placeholder="Search or run a command"
        autoComplete="off"
        spellCheck={false}
        value={query}
        onChange={(event) => {
          setQuery(event.target.value);
          setActive(0);
          setOpen(true);
        }}
        onFocus={(event) => {
          if (!away.current) before.current = event.relatedTarget as HTMLElement | null;
          setOpen(true);
        }}
        onBlur={(event) => {
          away.current = document.activeElement === event.currentTarget;
          setOpen(false);
        }}
        onKeyDown={onKeyDown}
      />
      {showing && (
        <div ref={results} className="search-results" onMouseDown={(event) => event.preventDefault()}>
          <div id={`${id}-list`} role="listbox" aria-label="Results">
            {found.map((command, index) => (
              <div
                key={command.id}
                id={`${id}-${index}`}
                role="option"
                aria-selected={index === at}
                className="search-result"
                onMouseMove={() => setActive(index)}
                onClick={() => run(command)}
              >
                <span className="cut">{command.title}</span>
                <span className="search-group">{command.group}</span>
              </div>
            ))}
          </div>
          <p role="status">
            {found.length ? '' : 'No command, setting, or folder matches. '}
            {all.length > SHOWN && `Showing ${SHOWN} of ${all.length}. Type more to narrow the list. `}
            Message search arrives in Stage 4.
          </p>
        </div>
      )}
    </div>
  );
}
