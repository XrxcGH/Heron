import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { flushSync } from 'react-dom';
import { defaultLook, PATTERNS, type AccountMarks } from '../mail/marks';
import type { Account, Tab } from '../mail/types';
import { startup } from '../native';
import { Icon } from '../shell/Icon';
import type { UpdateState } from '../updates/updates';
import { ACCENTS } from '../theme/color';
import {
  CORNERS,
  DEFAULT_SETTINGS,
  DENSITIES,
  FONTS,
  HIDEABLE_TABS,
  MODES,
  PICTURES,
  SAMPLE_SIZES,
  TEXT_SIZES,
  UPDATES,
  type AccountLook,
  type Settings,
} from './settings';
import { ROWS, type RowId } from './rows';
import './settings.css';

type Props = {
  settings: Settings;
  accounts: Account[];
  /** Whether the mail is real, which has no tabs and no sample size yet. */
  real: boolean;
  marks: AccountMarks;
  tabNames: Record<Tab, string>;
  updates: UpdateState | null;
  onChange(change: Partial<Settings>): void;
  onClose(): void;
  /** Opens the page of the accounts. `null` where there is no app to hold them. */
  onAccounts: (() => void) | null;
  /** The setting to go to, when the page was opened to find one. */
  goTo: { row: RowId } | null;
};

const capital = (text: string) => text[0]!.toUpperCase() + text.slice(1);
const UPDATE_NAMES: Record<Settings['updates'], string> = { auto: 'Install automatically', ask: 'Tell me first', never: 'Never check' };
const FONT_NAMES: Record<Settings['font'], string> = { hyperlegible: 'Easy to read', system: 'System', serif: 'Serif' };

type Row = { id: RowId; /** More words that find it. */ words?: string; control: ReactNode; stacked?: boolean };

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

export function SettingsPage({ settings, real, accounts, marks, tabNames, updates, onChange, onClose, onAccounts, goTo }: Props) {
  const [query, setQuery] = useState('');
  const [asking, setAsking] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const page = useRef<HTMLElement>(null);
  const keep = useRef<HTMLButtonElement>(null);
  const resetAll = useRef<HTMLButtonElement>(null);
  const ids = useId();

  /** Focuses what sets a setting, or its row when there is nothing to press. */
  function focusRow(id: RowId) {
    const row = page.current!.querySelector<HTMLElement>(`[data-row="${id}"]`);
    const control = ['input:checked', '[aria-pressed="true"]', 'input', 'button:not(.setting-reset)'].map((at) => row?.querySelector<HTMLElement>(at)).find(Boolean);
    (control ?? row)?.focus({ preventScroll: true });
    row?.scrollIntoView({ block: 'nearest' });
  }

  useEffect(() => {
    if (!goTo) return heading.current?.focus();
    setQuery('');
    // Once every setting is drawn again.
    const frame = requestAnimationFrame(() => focusRow(goTo.row));
    return () => cancelAnimationFrame(frame);
  }, [goTo]);

  function ask(next: boolean) {
    flushSync(() => setAsking(next));
    (next ? keep : resetAll).current?.focus();
  }

  const ownAccent = !ACCENTS.some(([, color]) => color === settings.accent);
  const look = (id: string, index: number) => settings.accounts[id] ?? defaultLook(index);
  const setLook = (id: string, next: AccountLook) => onChange({ accounts: { ...settings.accounts, [id]: next } });

  const groups: { name: string; rows: Row[] }[] = [
    {
      name: 'Look',
      rows: [
        {
          id: 'mode',
          control: <Choice label="Mode" options={MODES} value={settings.mode} name={capital} onChange={(mode) => onChange({ mode })} />,
        },
        {
          id: 'accent',
          stacked: true,
          control: (
            <div className="colors" role="group" aria-label="Accent color">
              {ACCENTS.map(([name, color]) => (
                <button
                  key={color}
                  type="button"
                  className="color"
                  aria-label={name}
                  title={name}
                  aria-pressed={settings.accent === color}
                  style={{ backgroundColor: color }}
                  onClick={() => onChange({ accent: color })}
                />
              ))}
              <label className={`own-color${ownAccent ? ' chosen' : ''}`}>
                <input type="color" value={settings.accent} onChange={(event) => onChange({ accent: event.target.value })} />
                Your own
                {ownAccent && <span className="sr-only"> (in use)</span>}
              </label>
            </div>
          ),
        },
        {
          id: 'textSize',
          control: (
            <Choice label="Text size" options={TEXT_SIZES} value={settings.textSize} name={(size) => `${size}%`} onChange={(textSize) => onChange({ textSize })} />
          ),
        },
        {
          id: 'font',
          control: <Choice label="Typeface" options={FONTS} value={settings.font} name={(font) => FONT_NAMES[font]} onChange={(font) => onChange({ font })} />,
        },
        {
          id: 'density',
          control: <Choice label="Density" options={DENSITIES} value={settings.density} name={capital} onChange={(density) => onChange({ density })} />,
        },
        {
          id: 'corners',
          control: <Choice label="Corners" options={CORNERS} value={settings.corners} name={capital} onChange={(corners) => onChange({ corners })} />,
        },
      ],
    },
    {
      name: 'Mail',
      rows: [
        ...(onAccounts
          ? [
              {
                id: 'manage' as const,
                control: (
                  <button type="button" className="btn" onClick={onAccounts}>
                    Manage accounts
                  </button>
                ),
              },
            ]
          : []),
        {
          id: 'accounts',
          words: accounts.map((account) => account.name).join(' '),
          stacked: true,
          control: (
            <ul className="account-looks">
              {accounts.map((account, index) => {
                const current = look(account.id, index);
                return (
                  <li key={account.id} style={marks[account.id]!.style}>
                    <span className="tile" aria-hidden="true">
                      {marks[account.id]!.letter}
                    </span>
                    <span className="account-look-name cut" title={account.name}>{account.name}</span>
                    <input
                      type="color"
                      aria-label={`Color for ${account.name}`}
                      title="Choose a color"
                      value={current.color}
                      onChange={(event) => setLook(account.id, { ...current, color: event.target.value })}
                    />
                    <div className="patterns" role="group" aria-label={`Pattern for ${account.name}`}>
                      {PATTERNS.map((name, at) => (
                        <button
                          key={name}
                          type="button"
                          aria-label={name}
                          title={name}
                          aria-pressed={current.pattern === at + 1}
                          onClick={() => setLook(account.id, { ...current, pattern: at + 1 })}
                        >
                          <span className={`swatch pattern-${at + 1}`} />
                        </button>
                      ))}
                    </div>
                  </li>
                );
              })}
            </ul>
          ),
        },
        {
          id: 'hiddenTabs',
          control: (
            <Checks
              label="Inbox tabs"
              options={HIDEABLE_TABS.map((tab) => ({ id: tab, name: tabNames[tab], on: !settings.hiddenTabs.includes(tab) }))}
              onChange={(tab, on) =>
                onChange({ hiddenTabs: HIDEABLE_TABS.filter((t) => (t === tab ? !on : settings.hiddenTabs.includes(t))) })
              }
            />
          ),
        },
        {
          id: 'list',
          control: (
            <Checks
              label="Message list"
              options={[
                { id: 'preview' as const, name: 'Preview text', on: settings.list.preview },
                { id: 'edges' as const, name: 'Account mark', on: settings.list.edges },
                { id: 'accountName' as const, name: 'Account name', on: settings.list.accountName },
              ]}
              onChange={(id, on) => onChange({ list: { ...settings.list, [id]: on } })}
            />
          ),
        },
        {
          id: 'pictures',
          control: (
            <Choice
              label="Pictures in messages"
              options={PICTURES}
              value={settings.pictures}
              name={(option) => (option === 'show' ? 'Show' : 'Ask each time')}
              onChange={(pictures) => onChange({ pictures })}
            />
          ),
        },
        ...(startup ? [{ id: 'startup' as const, control: <Startup /> }] : []),
        {
          id: 'updates',
          // Beside the words, an offer and its button would squeeze them.
          stacked: true,
          control: (
            <div className="updates">
              <Choice label="Heron updates" options={UPDATES} value={settings.updates} name={(option) => UPDATE_NAMES[option]} onChange={(choice) => onChange({ updates: choice })} />
              {updates && (
                <div className="updates-now">
                  {/* The status bar says it when it shows it. */}
                  <p role={updates.shows ? undefined : 'status'}>{updates.words}</p>
                  <button type="button" className="btn" aria-disabled={updates.busy || undefined} onClick={() => !updates.busy && (updates.action?.run ?? updates.check)()}>
                    {updates.action?.label ?? (updates.busy ? 'Working' : 'Check for updates')}
                  </button>
                </div>
              )}
            </div>
          ),
        },
        {
          id: 'layout',
          control: null,
        },
        {
          id: 'sampleSize',
          control: (
            <Choice
              label="Sample mail"
              options={SAMPLE_SIZES}
              value={settings.sampleSize}
              name={(size) => size.toLocaleString('en-US')}
              onChange={(sampleSize) => onChange({ sampleSize })}
            />
          ),
        },
      ],
    },
  ];

  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (row: Row) => words.every((word) => `${Object.values(ROWS[row.id]).join(' ')} ${row.words ?? ''}`.toLowerCase().includes(word));
  const applies = (row: Row) => !real || (row.id !== 'hiddenTabs' && row.id !== 'sampleSize');
  const shown = groups.map((group) => ({ ...group, rows: group.rows.filter((row) => applies(row) && matches(row)) })).filter((group) => group.rows.length);

  return (
    <main ref={page} className="settings" aria-label="Settings">
      <div className="settings-inner">
        <button type="button" className="btn ghost settings-back" onClick={onClose}>
          <Icon name="back" />
          Back to mail
        </button>
        <h1 ref={heading} tabIndex={-1}>
          Settings
        </h1>
        <input
          type="text"
          className="settings-find"
          aria-label="Find a setting"
          placeholder="Find a setting"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        {shown.map((group) => (
          <section key={group.name} aria-label={group.name}>
            <h2>{group.name}</h2>
            {group.rows.map((row) => {
              const { title } = ROWS[row.id];
              // A build that does not update itself gets nothing from GitHub.
              const about = row.id === 'updates' && !updates?.works ? 'Heron never restarts by itself.' : ROWS[row.id].about;
              // Windows and the mail database hold these, so they have no default to go back to.
              const id = row.id === 'startup' || row.id === 'manage' ? null : row.id;
              const changed = id !== null && !same(settings[id], DEFAULT_SETTINGS[id]);
              return (
                <div
                  key={row.id}
                  data-row={row.id}
                  tabIndex={-1}
                  className={`setting${row.stacked ? ' stacked' : ''}`}
                  // With nothing to press, the row itself takes focus, so it needs a role and a name.
                  {...(row.control === null && { role: 'group', 'aria-labelledby': `${ids}-${row.id}` })}
                >
                  <div className="setting-text">
                    <div className="setting-title">
                      <h3 id={`${ids}-${row.id}`}>{title}</h3>
                      {id && (
                        <button
                          type="button"
                          className="btn ghost setting-reset"
                          // The name of the app keeps its capital.
                          aria-label={`Reset ${title.startsWith('Heron') ? title : title.toLowerCase()}`}
                          // Kept in place, so nothing moves when a setting changes.
                          style={{ visibility: changed ? 'visible' : 'hidden' }}
                          onClick={() => {
                            flushSync(() => onChange({ [id]: DEFAULT_SETTINGS[id] }));
                            focusRow(row.id);
                          }}
                        >
                          Reset
                        </button>
                      )}
                    </div>
                    <p>{about}</p>
                  </div>
                  {row.control}
                </div>
              );
            })}
          </section>
        ))}
        {/* Always here, because a screen reader says only what changes inside it. */}
        <div role="status">{!shown.length && <p>No setting matches. Try a shorter word.</p>}</div>
        <div className="reset-all">
          {asking ? (
            <>
              <p id={`${ids}-reset`}>
                Reset every setting, including the layout and account marks?
                {/* Windows holds that one, so a reset leaves it. */}
                {startup && ' Start with Windows stays as it is.'}
              </p>
              <button
                type="button"
                className="btn"
                onClick={() => {
                  const { trayExplained, startupOffered, readNoticeSeen, closedAccounts } = settings;
                  onChange({ ...DEFAULT_SETTINGS, trayExplained, startupOffered, readNoticeSeen, closedAccounts });
                  ask(false);
                }}
              >
                Reset all settings
              </button>
              <button ref={keep} type="button" className="btn" aria-describedby={`${ids}-reset`} onClick={() => ask(false)}>
                Keep them
              </button>
            </>
          ) : (
            <button ref={resetAll} type="button" className="btn" onClick={() => ask(true)}>
              Reset all settings
            </button>
          )}
        </div>
      </div>
    </main>
  );
}

/** Shows what Windows will do, which Task Manager can change too. */
function Startup() {
  const [on, setOn] = useState<boolean | null>(null);
  const [refused, setRefused] = useState(false);
  const read = () => startup!.isOn().then(setOn, () => setOn(null));
  useEffect(() => {
    void read();
    window.addEventListener('focus', read);
    return () => window.removeEventListener('focus', read);
  }, []);
  const options: string[] = ['On', 'Off'];
  return (
    <div className="updates">
      <Choice
        label="Start with Windows"
        options={options}
        value={on === null ? '' : on ? 'On' : 'Off'}
        name={(option) => option}
        onChange={(option) => {
          setRefused(false);
          void startup!
            .set(option === 'On')
            .catch(() => setRefused(true))
            .then(read);
        }}
      />
      <p role="status">{refused && 'Windows did not let Heron change this.'}</p>
    </div>
  );
}

type ChoiceProps<T> = { label: string; options: readonly T[]; value: T; name(option: NoInfer<T>): string; onChange(option: T): void };

function Choice<T extends string | number>({ label, options, value, name, onChange }: ChoiceProps<T>) {
  const group = useId();
  return (
    <div className="seg" role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <label key={option}>
          <input type="radio" name={group} checked={option === value} onChange={() => onChange(option)} />
          <span>{name(option)}</span>
        </label>
      ))}
    </div>
  );
}

type ChecksProps<T> = { label: string; options: { id: T; name: string; on: boolean }[]; onChange(id: T, on: boolean): void };

function Checks<T extends string>({ label, options, onChange }: ChecksProps<T>) {
  return (
    <div className="checks" role="group" aria-label={label}>
      {options.map(({ id, name, on }) => (
        <label key={id}>
          <input type="checkbox" checked={on} onChange={(event) => onChange(id, event.target.checked)} />
          {name}
        </label>
      ))}
    </div>
  );
}
