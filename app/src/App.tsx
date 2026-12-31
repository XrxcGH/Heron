import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from 'react';
import { flushSync } from 'react-dom';
import { AccountsPage } from './accounts/AccountsPage';
import type { Command } from './commands/commands';
import {
  arrangePanes,
  DEFAULT_LAYOUT,
  fitLayout,
  gridTemplate,
  growDirection,
  movePane,
  placeReading,
  readingPlace,
  resizePane,
  swapPanes,
  togglePane,
  type Layout,
  type PaneId,
} from './layout/layout';
import { readTimeZone } from './list/dates';
import { MessageList } from './list/MessageList';
import { accountMarks } from './mail/marks';
import { conversationsIn, sampleMail, tabOf } from './mail/sample';
import { FOLDERS, TABS, type Conversation, type FolderRef, type Tab } from './mail/types';
import { folderKey, folderTitle, Navigation } from './nav/Navigation';
import type { LinkQuestion } from './reading/frames';
import { LinkDialog } from './reading/LinkDialog';
import { ReadingPane } from './reading/ReadingPane';
import { useUpdates } from './updates/updates';
import { accounts, frames, quit, setUnread, setWindowMode, startup, storage, tray, type Stored } from './native';
import { ROWS, type RowId } from './settings/rows';
import { DENSITIES, keepSame, loadSettings, MODES, saveSettings, watchSettings, type Settings } from './settings/settings';
import { SettingsPage } from './settings/SettingsPage';
import { HelpDialog, type HelpTopic } from './shell/HelpDialog';
import { Icon } from './shell/Icon';
import { Menu, type MenuItem } from './shell/Menu';
import { PANE_NAMES, PaneFrame } from './shell/PaneFrame';
import { SearchBox } from './shell/SearchBox';
import { Splitter } from './shell/Splitter';
import { StartupDialog } from './shell/StartupDialog';
import { answered, StorageDialog } from './shell/StorageDialog';
import { TrayDialog } from './shell/TrayDialog';
import { applyTheme, MODE_COLORS, modeOf } from './theme/applyTheme';
import './shell/shell.css';

const TAB_NAMES: Record<Tab, string> = { people: 'People', updates: 'Updates', newsletters: 'Newsletters', promotions: 'Promotions' };
const LATER = 'Stage 3';
const capital = (text: string) => text[0]!.toUpperCase() + text.slice(1);
/** Hiding the reading pane is the Gmail-style view, and every way into it brings the list back. */
const singleView = (layout: Layout) => (layout.view === 'single' ? layout : togglePane(layout, 'reading'));

const darkQuery = matchMedia('(prefers-color-scheme: dark)');

function useSystemDark(): boolean {
  return useSyncExternalStore(
    (changed) => {
      darkQuery.addEventListener('change', changed);
      return () => darkQuery.removeEventListener('change', changed);
    },
    () => darkQuery.matches,
  );
}

/** The size of an element, kept current. */
function useSize() {
  const [size, setSize] = useState({ width: window.innerWidth, height: window.innerHeight });
  const [element, setElement] = useState<HTMLElement | null>(null);
  useEffect(() => {
    if (!element) return;
    const observer = new ResizeObserver(() => setSize({ width: element.clientWidth, height: element.clientHeight }));
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return [size, setElement] as const;
}

/** The time, and the time zone, read again at midnight and when the window is looked at, so that dates in the list stay right. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    let timer = 0;
    const read = () => {
      clearTimeout(timer);
      readTimeZone();
      setNow(Date.now());
      timer = window.setTimeout(read, new Date().setHours(24, 0, 0, 0) - Date.now());
    };
    read();
    document.addEventListener('visibilitychange', read);
    window.addEventListener('focus', read);
    return () => {
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', read);
      window.removeEventListener('focus', read);
    };
  }, []);
  return now;
}

/** Focuses the message list, or what shows in its place, once it is drawn. */
function focusContent() {
  requestAnimationFrame(() => {
    const places = ['.pane-list [role="listbox"]', '.reading-scroll', '.pane-empty button', '.pane-list .pane-head button', '.pane-head button'];
    // Without scrolling, or a short window would lose the subject of the message that just opened.
    places.map((place) => document.querySelector<HTMLElement>(place)).find(Boolean)?.focus({ preventScroll: true });
  });
}

export function App() {
  const [settings, setSettings] = useState(loadSettings);
  const [folder, setFolder] = useState<FolderRef>({ account: 'all', folder: 'inbox' });
  const [chosenTab, setTab] = useState<Tab>('people');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  /** In Gmail-style view, whether the message is showing in place of the list. */
  const [messageOpen, setMessageOpen] = useState(false);
  const [readIds, setReadIds] = useState<ReadonlySet<string>>(new Set());
  const [page, setPage] = useState<'mail' | 'settings' | 'accounts'>('mail');
  const [help, setHelp] = useState<HelpTopic | null>(null);
  const [question, setQuestion] = useState<LinkQuestion | null>(null);
  useEffect(() => frames?.onQuestion(setQuestion), []);
  /** `null` until the app has answered. */
  const [stored, setStored] = useState<Stored | null>(null);
  useEffect(() => void (storage && answered(storage.open()).then(setStored)), []);
  /** Whether the window waits to close until the person knows about the tray. */
  const [closing, setClosing] = useState(false);
  useEffect(() => tray?.onClosing(() => setClosing(true)), []);
  useEffect(() => tray?.explains(!settings.trayExplained), [settings.trayExplained]);
  /** Whether Windows does not start Heron, as far as the offer to do that has to know. */
  const [startsNot, setStartsNot] = useState(false);
  useEffect(() => void (startup && !settings.startupOffered && startup.isOn().then((on) => setStartsNot(!on), () => {})), []);
  /** Never on top of another dialog. */
  const offers = startsNot && !settings.startupOffered && stored?.is === 'ready' && !closing && help === null && question === null;
  const updates = useUpdates(settings.updates);
  const [size, pageRef] = useSize();
  /** The setting that Settings opens at. */
  const [row, setRow] = useState<{ row: RowId } | null>(null);
  /** In a very small window, whether the folders show in place of the mail. */
  const [navOpen, setNavOpen] = useState(false);
  /** Whether Escape closed the words below the view button. They come back with the next focus. */
  const [whyClosed, setWhyClosed] = useState(false);
  const [started] = useState(() => Date.now());
  const now = useNow();
  /** What opened Settings, which gets focus back. */
  const opener = useRef<HTMLElement | null>(null);

  const change = useCallback((next: Partial<Settings>) => setSettings((old) => ({ ...old, ...next })), []);
  const setLayout = useCallback((edit: (layout: Layout) => Layout) => setSettings((old) => ({ ...old, layout: edit(old.layout) })), []);

  const saved = useRef(settings);
  useEffect(() => {
    saveSettings(saved.current, settings);
    saved.current = settings;
  }, [settings]);
  useEffect(
    () =>
      watchSettings((stored) => {
        const next = keepSame(saved.current, stored);
        saved.current = next;
        setSettings(next);
      }),
    [],
  );
  const systemDark = useSystemDark();
  useLayoutEffect(() => applyTheme(settings, systemDark), [settings, systemDark]);
  useEffect(() => setWindowMode(settings.mode), [settings.mode]);

  // Mail

  const box = useMemo(() => sampleMail(settings.sampleSize, started), [settings.sampleSize, started]);
  const { hiddenTabs } = settings;
  const tabs = TABS.filter((id) => !hiddenTabs.includes(id));
  const tab = hiddenTabs.includes(chosenTab) ? 'people' : chosenTab;
  const tabbed = folder.folder === 'inbox';
  const conversations = useMemo(() => conversationsIn(box, folder, tabbed ? tab : null, hiddenTabs), [box, folder, tab, tabbed, hiddenTabs]);
  const isUnread = useCallback((c: Conversation) => !readIds.has(c.id) && c.messages.some((m) => !m.read), [readIds]);
  const counts = useMemo(() => {
    const found = new Map<string, number>();
    const add = (key: string) => found.set(key, (found.get(key) ?? 0) + 1);
    for (const c of box.conversations) {
      if (!isUnread(c)) continue;
      add(folderKey({ account: 'all', folder: c.folder }));
      add(folderKey({ account: c.accountId, folder: c.folder }));
      if (c.folder === 'inbox') {
        const shown = tabOf(c, hiddenTabs);
        add(`all:${shown}`);
        add(`${c.accountId}:${shown}`);
      }
    }
    return found;
  }, [box, isUnread, hiddenTabs]);
  const unreadCount = counts.get(folderKey({ account: 'all', folder: 'inbox' })) ?? 0;
  useEffect(() => setUnread(unreadCount), [unreadCount]);
  const marks = useMemo(
    () => accountMarks(box.accounts, settings.accounts, MODE_COLORS[modeOf(settings.mode, systemDark)]),
    [box, settings.accounts, settings.mode, systemDark],
  );
  const selected = conversations.find((c) => c.id === selectedId) ?? null;

  // Panes

  const { layout } = settings;
  const textScale = settings.textSize / 100;
  const fit = fitLayout(layout, size.width, size.height, textScale);
  // The folders open over the mail only while there is no room beside it.
  if (navOpen && !fit.tight) setNavOpen(false);
  // What is on screen, not what is stored. The top bar button and the View menu both show this.
  const single = fit.view === 'single';
  const reading = single && messageOpen && selected !== null;
  const drawn = arrangePanes(layout, fit.view, reading, fit.tight, navOpen);
  /** Whether three panes have room with the reading pane there. */
  const hasRoom = (reading: Layout['reading']) => fitLayout({ ...layout, view: 'panes', reading }, size.width, size.height, textScale).view === 'panes';
  const room = { right: hasRoom('right'), bottom: hasRoom('bottom') };
  const cramped = !room[layout.reading];

  const goTo = useCallback((next: FolderRef) => {
    setFolder(next);
    setNavOpen(false);
    setMessageOpen(false);
    setPage('mail');
  }, []);
  const openSettings = useCallback((at: RowId | null) => {
    setRow(at && { row: at });
    setPage((old) => {
      if (old === 'mail') opener.current = document.activeElement as HTMLElement | null;
      return 'settings';
    });
  }, []);
  const openAccounts = useCallback(() => {
    setPage((old) => {
      if (old === 'mail') opener.current = document.activeElement as HTMLElement | null;
      return 'accounts';
    });
  }, []);
  function closeSettings() {
    // The mail has to show again before anything in it can take focus.
    flushSync(() => setPage('mail'));
    if (opener.current !== document.body) opener.current?.focus();
    if (document.activeElement === document.body) focusContent();
  }
  // Reading a message marks it read, whichever way it was reached.
  const visible = page === 'mail' && selected !== null && (!single || messageOpen) ? selected.id : null;
  const [opened, setOpened] = useState<{ id: string; unreadIds: string[]; justRead: boolean } | null>(null);
  if (visible !== null && opened?.id !== visible) {
    const unread = readIds.has(visible) ? [] : selected!.messages.filter((m) => !m.read).map((m) => m.id);
    setOpened({ id: visible, unreadIds: unread, justRead: unread.length > 0 });
    if (unread.length) setReadIds(new Set(readIds).add(visible));
  } else if (visible === null && opened?.justRead) setOpened({ ...opened, justRead: false });

  function backToList() {
    setMessageOpen(false);
    focusContent();
  }

  function escape(from: EventTarget) {
    if (page === 'settings') closeSettings();
    else if (page === 'accounts') {
      // A dialog of that page closes by itself, right after this.
      if (!document.querySelector('dialog[open]')) openSettings('manage');
    } else if (navOpen) {
      setNavOpen(false);
      focusContent();
    } else if (reading) backToList();
    else if (from instanceof Element && from.closest('.pane-reading')) focusContent();
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.ctrlKey && event.key.toLowerCase() === 'f') {
      event.preventDefault();
      document.getElementById('search')?.focus();
    } else if (event.key === 'Escape' && !event.defaultPrevented && help === null && question === null && !closing && !offers && (stored === null || stored.is === 'ready')) escape(event.target);
  }

  // Keys work even when nothing in the page has focus.
  const keys = useRef(onKeyDown);
  useEffect(() => {
    keys.current = onKeyDown;
  });
  useEffect(() => {
    const listen = (event: globalThis.KeyboardEvent) => keys.current(event as unknown as KeyboardEvent);
    window.addEventListener('keydown', listen);
    return () => window.removeEventListener('keydown', listen);
  }, []);

  // A pane that goes away takes focus with it, so focus moves to what is left.
  const hadFocus = document.activeElement;
  useLayoutEffect(() => {
    if (!hadFocus || hadFocus.isConnected) return;
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) focusContent();
    });
  });

  const noRoom = (fits: boolean) => (fits ? {} : { unavailable: 'Needs a larger window' });

  const viewItems: MenuItem[] = [
    {
      group: 'Layout',
      items: [
        { label: 'Three panes', radio: true, checked: !single, onSelect: () => setLayout((l) => ({ ...l, view: 'panes' })), ...noRoom(!cramped) },
        { label: 'Gmail-style view', radio: true, checked: single, onSelect: () => setLayout(singleView) },
      ],
    },
    'line',
    {
      group: 'Panes',
      items: (['nav', 'list'] as const).map((id) => ({
        label: PANE_NAMES[id],
        // The Gmail-style view always has the list.
        checked: !layout.hidden.includes(id) || (id === 'list' && single),
        onSelect: () => setLayout((l) => togglePane(l, id)),
        ...(id === 'list' && single ? { unavailable: 'Three panes only' } : id === 'nav' && fit.tight ? { unavailable: 'Needs a larger window' } : {}),
      })),
    },
    'line',
    {
      group: 'Reading pane',
      items: (['right', 'bottom', 'off'] as const).map((place) => ({
        label: place === 'off' ? 'Reading pane off' : `Reading pane at the ${place}`,
        radio: true,
        checked: (single ? 'off' : readingPlace(layout)) === place,
        onSelect: () => setLayout((l) => (place === 'off' ? singleView(l) : placeReading(l, place))),
        ...(place === 'off' ? {} : noRoom(room[place])),
      })),
    },
    'line',
    {
      group: 'Density',
      named: true,
      items: DENSITIES.map((density) => ({
        label: capital(density),
        radio: true,
        checked: settings.density === density,
        onSelect: () => change({ density }),
      })),
    },
    'line',
    { label: 'Reset layout', onSelect: () => setLayout(() => DEFAULT_LAYOUT) },
  ];

  const { right: roomRight, bottom: roomBottom } = room;
  // Any earlier `check` does the same as the newest, so the commands do not wait for a new one.
  const check = updates?.check;
  const commands = useMemo<Command[]>(() => {
    // From Settings, these go back to the mail, where the change shows.
    const arrange = (edit: (layout: Layout) => Layout) => () => {
      setPage('mail');
      setLayout(edit);
    };
    const places = (['right', 'bottom'] as const).filter((place) => (place === 'right' ? roomRight : roomBottom));
    return [
      { id: 'reset', title: 'Reset layout', group: 'Command', keywords: 'panes default view', run: arrange(() => DEFAULT_LAYOUT) },
      ...(cramped ? [] : [{ id: 'three', title: 'Three panes', group: 'Command', keywords: 'view layout', run: arrange((l) => ({ ...l, view: 'panes' })) } satisfies Command]),
      ...places.map((place): Command => ({
        id: `reading-${place}`,
        title: `Reading pane at the ${place}`,
        group: 'Command',
        keywords: 'preview layout',
        run: arrange((l) => placeReading(l, place)),
      })),
      { id: 'single', title: 'Gmail-style view', group: 'Command', keywords: 'single full width layout reading pane off hide', run: arrange(singleView) },
      ...(fit.tight ? [] : [{ id: 'nav', title: 'Show or hide folders', group: 'Command', keywords: 'pane navigation sidebar', run: arrange((l) => togglePane(l, 'nav')) } satisfies Command]),
      ...(single ? [] : [{ id: 'list', title: 'Show or hide the message list', group: 'Command', keywords: 'pane', run: arrange((l) => togglePane(l, 'list')) } satisfies Command]),
      { id: 'settings', title: 'Settings', group: 'Command', keywords: 'options preferences', run: () => openSettings(null) },
      { id: 'keys', title: 'Keyboard shortcuts', group: 'Command', keywords: 'help keys', run: () => setHelp('keys') },
      { id: 'about', title: 'About Heron', group: 'Command', keywords: 'help version license', run: () => setHelp('about') },
      ...(check ? [{ id: 'check', title: 'Check for updates', group: 'Command', keywords: 'upgrade new version', run: check } satisfies Command] : []),
      ...(quit ? [{ id: 'quit', title: 'Quit', group: 'Command', keywords: 'exit close stop', run: quit } satisfies Command] : []),
      ...(Object.keys(ROWS) as RowId[]).filter((id) => (startup || id !== 'startup') && (accounts || id !== 'manage')).map((id): Command => ({ id: `row-${id}`, title: ROWS[id].title, group: 'Setting', keywords: ROWS[id].words, run: () => (id === 'manage' ? openAccounts() : openSettings(id)) })),
      ...MODES.map((mode): Command => ({ id: mode, title: `Mode: ${capital(mode)}`, group: 'Setting', keywords: 'theme appearance', run: () => change({ mode }) })),
      ...DENSITIES.map((density): Command => ({ id: density, title: `Density: ${capital(density)}`, group: 'Setting', keywords: 'spacing rows', run: () => change({ density }) })),
      ...['all', ...box.accounts.map((a) => a.id)].flatMap((account) =>
        FOLDERS.filter((f) => account !== 'all' || (f !== 'spam' && f !== 'trash')).map((f): Command => {
          const ref = { account, folder: f };
          return {
            id: folderKey(ref),
            title: folderTitle(ref, box.accounts),
            group: 'Folder',
            run: () => {
              goTo(ref);
              focusContent();
            },
          };
        }),
      ),
    ];
  }, [box, change, cramped, fit.tight, goTo, openAccounts, openSettings, roomRight, roomBottom, setLayout, single]);

  function paneMenu(id: PaneId): MenuItem[] {
    const [before, after] = drawn.stacked && id !== 'nav' ? ['Move up', 'Move down'] : ['Move left', 'Move right'];
    const move = (label: string, direction: -1 | 1): MenuItem => ({
      label,
      onSelect: () => setLayout((l) => movePane(l, id, direction, drawn)),
      ...(movePane(layout, id, direction, drawn) === layout ? { unavailable: 'At the edge' } : {}),
    });
    return [
      move(before, -1),
      move(after, 1),
      'line',
      {
        label: `Hide ${PANE_NAMES[id].toLowerCase()}`,
        onSelect: () => {
          if (fit.tight) setNavOpen(false);
          else setLayout((l) => togglePane(l, id));
          focusContent();
        },
        ...(single && id !== 'nav' ? { unavailable: 'Three panes only' } : {}),
      },
    ];
  }

  function pane(id: PaneId, title: string, children: ReactNode, actions?: ReactNode) {
    return (
      <PaneFrame key={id} id={id} title={title} menu={paneMenu(id)} onDropPane={(dragged) => setLayout((l) => swapPanes(l, dragged, id, drawn))} actions={actions}>
        {children}
      </PaneFrame>
    );
  }

  const nav = () =>
    pane(
      'nav',
      'Folders',
      <Navigation accounts={box.accounts} marks={marks} current={folder} unread={counts} closed={settings.closedAccounts} onClosedChange={(closedAccounts) => change({ closedAccounts })} onSelect={chooseFolder} />,
    );

  function chooseFolder(next: FolderRef) {
    goTo(next);
    // The folder's button goes away with the folders.
    if (fit.tight) focusContent();
  }

  const showFolders = fit.tight && (
    <button
      type="button"
      className="btn ghost"
      onClick={() => {
        setNavOpen(true);
        requestAnimationFrame(() => document.querySelector<HTMLElement>('.nav [aria-current]')?.focus());
      }}
    >
      Folders
    </button>
  );

  const scope = folder.account;
  // One line per conversation needs room for the names, the marks, and enough of the subject.
  const wide = single && size.width - (drawn.panes.includes('nav') ? fit.sizes.nav : 0) >= 760 * textScale;
  const list = () => pane(
    'list',
    folderTitle(folder, box.accounts),
    <div className="column">
      {tabbed && (
        <div className="tabs" role="tablist" aria-label="Inbox tabs" onKeyDown={onTabKeys}>
          {tabs.map((id) => (
            <button key={id} type="button" role="tab" aria-selected={id === tab} tabIndex={id === tab ? 0 : -1} title={TAB_NAMES[id]} className={`tab-${id}`} onClick={() => chooseTab(id)}>
              <Icon name={id} />
              <span className="tab-name cut">{TAB_NAMES[id]}</span>
              {counts.get(`${scope}:${id}`) ? (
                <span className="count">
                  {counts.get(`${scope}:${id}`)!.toLocaleString('en-US')}
                  <span className="sr-only"> unread</span>
                </span>
              ) : null}
            </button>
          ))}
        </div>
      )}
      {conversations.length ? (
        <MessageList
          label={tabbed ? `${folderTitle(folder, box.accounts)}, ${TAB_NAMES[tab]}` : folderTitle(folder, box.accounts)}
          conversations={conversations}
          selectedId={selectedId}
          density={settings.density}
          textSize={settings.textSize}
          show={settings.list}
          wide={wide}
          now={now}
          accounts={folder.account === 'all' ? marks : null}
          isUnread={isUnread}
          justRead={opened?.justRead ? opened.id : null}
          onSelect={setSelectedId}
          onOpen={openMessage}
        />
      ) : (
        <p className="pane-empty">Nothing here.</p>
      )}
    </div>,
    showFolders,
  );

  function openMessage() {
    setMessageOpen(true);
    if (single) focusContent();
  }

  function chooseTab(next: Tab) {
    setTab(next);
    setMessageOpen(false);
  }

  function onTabKeys(event: KeyboardEvent<HTMLElement>) {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const next = (tabs.indexOf(tab) + step + tabs.length) % tabs.length;
    chooseTab(tabs[next]!);
    event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')[next]?.focus();
  }

  const message = () =>
    pane(
      'reading',
      'Reading pane',
      selected ? (
        <ReadingPane key={selected.id} account={marks[selected.accountId]!} conversation={selected} unreadIds={opened?.id === selected.id ? opened.unreadIds : []} frames={frames} askPictures={settings.pictures === 'ask' || selected.folder === 'spam'} />
      ) : (
        <div className="pane-empty">
          <p>Choose a conversation to read it here.</p>
          {layout.hidden.includes('list') && (
            <button
              type="button"
              className="btn"
              onClick={() => {
                setLayout((l) => togglePane(l, 'list'));
                focusContent();
              }}
            >
              Show message list
            </button>
          )}
        </div>
      ),
      single && (
        <button type="button" className="btn ghost" onClick={backToList}>
          <Icon name="back" />
          <span>
            Back<span className="back-where"> to list</span>
          </span>
        </button>
      ),
    );

  function divider(id: 'nav' | 'reading') {
    const below = drawn.stacked && id === 'reading';
    const key = below ? 'readingHeight' : id;
    const px = fit.sizes[key];
    return (
      <Splitter
        key={`${id}-line`}
        label={id === 'nav' ? 'Resize the folders' : 'Resize the reading pane'}
        pane={id}
        orientation={below ? 'horizontal' : 'vertical'}
        value={px}
        min={fit.least[key]}
        max={fit.most[key]}
        direction={growDirection(drawn, id)}
        onResize={(next) => setLayout((l) => resizePane(l, key, Math.min(Math.max(next, fit.least[key]), fit.most[key])))}
      />
    );
  }

  // Always in this order, and placed by the grid. A pane that moved in the page would lose its scroll position and focus.
  const shows = (id: PaneId) => drawn.panes.includes(id);
  const parts = [
    shows('nav') && nav(),
    shows('nav') && divider('nav'),
    shows('list') && list(),
    shows('list') && shows('reading') && divider('reading'),
    shows('reading') && message(),
  ];

  return (
    <div className="app">
      <header className="topbar">
        <div className="menus">
          <Menu
            label="File"
            items={[
              { label: 'Compose', unavailable: LATER },
              { label: 'Settings', onSelect: () => openSettings(null) },
              ...(quit ? (['line', { label: 'Quit', onSelect: quit }] satisfies MenuItem[]) : []),
            ]}
          />
          <Menu label="View" items={viewItems} />
          <Menu label="Message" items={['Reply', 'Reply all', 'Forward', 'Archive', 'Delete'].map((label) => ({ label, unavailable: LATER }))} />
          <Menu
            label="Help"
            items={[
              { label: 'Keyboard shortcuts', onSelect: () => setHelp('keys') },
              ...(updates ? [{ label: 'Check for updates', onSelect: updates.check }] : []),
              { label: 'About Heron', onSelect: () => setHelp('about') },
            ]}
          />
        </div>
        <SearchBox commands={commands} onLeave={focusContent} />
        <div className="topbar-end">
          <button
            type="button"
            className="btn ghost icon-only"
            aria-pressed={single}
            aria-disabled={cramped || undefined}
            aria-label="Gmail-style view"
            aria-describedby={cramped ? 'view-why' : undefined}
            title={cramped ? 'Three panes need a larger window' : single ? 'Switch to three panes' : 'Switch to Gmail-style view'}
            onClick={() => {
              if (!cramped) setLayout((l) => togglePane(l, 'reading'));
            }}
            // A click shows no words, so the next Escape is not for them.
            onPointerDown={() => setWhyClosed(true)}
            onKeyDown={(event) => {
              if (event.key !== 'Escape' || !cramped || whyClosed) return;
              event.preventDefault();
              setWhyClosed(true);
            }}
            onBlur={() => setWhyClosed(false)}
          >
            <Icon name={single ? 'single' : 'panes'} />
          </button>
          {/* The tooltip says it to a pointer only. */}
          {cramped && (
            <span id="view-why" className={`button-why${whyClosed ? ' closed' : ''}`}>
              Three panes need a larger window
            </span>
          )}
          <button type="button" className="btn ghost icon-only" aria-label="Settings" title="Settings" onClick={() => openSettings(null)}>
            <Icon name="settings" />
          </button>
        </div>
      </header>
      <div className="column" ref={pageRef}>
        {page === 'settings' && (
          <SettingsPage settings={settings} accounts={box.accounts} marks={marks} tabNames={TAB_NAMES} updates={updates} onChange={change} onClose={closeSettings} onAccounts={accounts && openAccounts} goTo={row} />
        )}
        {page === 'accounts' && accounts && <AccountsPage accounts={accounts} onClose={() => openSettings('manage')} />}
        {/* Stays behind the other pages, so the list keeps its place and the messages stay open. */}
        <main className={`panes${page !== 'mail' ? ' behind' : ''}`} aria-label="Mail" style={{ gridTemplate: gridTemplate(drawn, fit.sizes) }}>
          <h1 className="sr-only">Mail</h1>
          {parts}
        </main>
      </div>
      <footer className="statusbar">
        <span>
          {/* Only updates are read aloud, and not the ordinary text that comes back after them. */}
          <span role="status">{updates?.shows && updates.words}</span>
          {!updates?.shows && 'Sample mail. Heron is not connected to any account.'}
        </span>
        {updates?.shows && (updates.action || updates.busy) && (
          <button type="button" className="btn ghost" aria-disabled={updates.busy || undefined} onClick={updates.action?.run}>
            {updates.action?.label ?? 'Working'}
          </button>
        )}
        <span>{conversations.length.toLocaleString('en-US')} conversations</span>
      </footer>
      {question && frames && <LinkDialog question={question} onOpen={frames.open} onClose={() => setQuestion(null)} />}
      {stored && stored.is !== 'ready' && <StorageDialog stored={stored} updates={updates} onChange={setStored} />}
      {offers && <StartupDialog onDone={() => change({ startupOffered: true })} />}
      {closing && tray && quit && (
        <TrayDialog
          mailOpen={stored === null || stored.is === 'ready' || stored.is === 'aside'}
          onShown={tray.explained}
          onRead={() => change({ trayExplained: true })}
          onHidden={() => {
            setClosing(false);
            // Nobody could read words that were there only for a moment, so the next close shows them again.
            tray?.explains(!saved.current.trayExplained);
          }}
          onCloseWindow={() => {
            setClosing(false);
            tray?.close();
          }}
          onQuit={quit}
          onCancel={() => setClosing(false)}
        />
      )}
      {help && <HelpDialog topic={help} onClose={() => setHelp(null)} />}
    </div>
  );
}
