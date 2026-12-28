import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { findCommands, type Command } from '../commands/commands';
import { Icon } from './Icon';
import { keepInside } from './keepInside';

const SHOWN = 10;

/** Finds commands, settings, and folders. Ctrl+F focuses it from anywhere. `onLeave` takes focus when nothing had it before. */
export function SearchBox({ commands, onLeave }: { commands: Command[]; onLeave(): void }) {
  const [query, setQuery] = useState('');
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const results = useRef<HTMLDivElement>(null);
  /** What had focus before the search box, which gets it back after a command. */
  const before = useRef<HTMLElement | null>(null);
  const id = useId();
  const found = findCommands(commands, query).slice(0, SHOWN);
  const showing = open && query.trim() !== '';

  useLayoutEffect(() => {
    if (showing) keepInside(results.current!);
  }, [showing, query]);

  function run(command: Command) {
    setQuery('');
    setOpen(false);
    if (before.current?.isConnected) before.current.focus();
    else onLeave();
    command.run();
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      setQuery('');
      setOpen(false);
    } else if (!showing || !found.length) return;
    else if (event.key === 'ArrowDown') setActive((active + 1) % found.length);
    else if (event.key === 'ArrowUp') setActive((active - 1 + found.length) % found.length);
    else if (event.key === 'Enter') run(found[active]!);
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
        aria-activedescendant={showing && found[active] ? `${id}-${active}` : undefined}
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
          before.current = event.relatedTarget as HTMLElement | null;
          setOpen(true);
        }}
        onBlur={() => setOpen(false)}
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
                aria-selected={index === active}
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
            Message search arrives in Stage 4.
          </p>
        </div>
      )}
    </div>
  );
}
