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
import { checkedAt, readTimeZone } from './list/dates';
import { MessageList } from './list/MessageList';
import { useRows, type Load } from './list/rows';
import { asker } from './mail/ask';
import { accountMarks, type AccountMark } from './mail/marks';
import { sampleMail } from './mail/sample';
import { sampleSource, type MailAccount, type MailConversation, type MailSource, type Row } from './mail/source';
import { FOLDERS, folderKey, TABS, type FolderRef, type Tab } from './mail/types';
import { folderTitle, Navigation } from './nav/Navigation';
import type { LinkQuestion } from './reading/frames';
import { LinkDialog } from './reading/LinkDialog';
import { ReadingPane } from './reading/ReadingPane';
import { useUpdates } from './updates/updates';
import { letterOf } from './keys';
import { accounts, frames, mail, quit, setUnread, setWindowMode, startup, storage, tray, type Stored } from './native';
import { ROWS, type RowId } from './settings/rows';
import { DENSITIES, keepSame, loadSettings, MODES, saveSettings, watchSettings, type Settings } from './settings/settings';
import { SettingsPage } from './settings/SettingsPage';
import { HelpDialog, type HelpTopic } from './shell/HelpDialog';
import { Icon } from './shell/Icon';
import { Later } from './shell/Later';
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
const ALL_INBOXES: FolderRef = { account: 'all', folder: 'inbox' };
/** For a conversation whose account is not in the list yet. */
const NO_MARK: AccountMark = { name: '', letter: '?', className: 'pattern-1', style: {} };
const allOf = new Intl.ListFormat('en-US');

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

/**
 * The accounts of real mail. `accounts` is `null` until the app has answered once, so that sample mail does not flash
 * before real mail. Without an app to ask, there are none.
 */
function useAccounts(source: MailSource | null, stored: Stored['is'] | undefined) {
  const [accounts, setAccounts] = useState<MailAccount[] | null>(source ? null : []);
  const [failed, setFailed] = useState(false);
  const again = useRef(() => {});
  // Also after the stored mail opens, because there are no accounts to read before that.
  useEffect(() => {
    if (!source) return;
    const asking = asker(
      () => source.accounts(),
      (next) => {
        setAccounts(next);
        setFailed(false);
      },
      () => setFailed(true),
    );
    again.current = asking.ask;
    const stop = source.onChange(asking.ask);
    asking.ask();
    return () => {
      stop();
      asking.stop();
    };
  }, [source, stored]);
  return { accounts, failed, retry: () => again.current() };
}

/** The unread counts by folder. Empty until they are read. */
function useUnread(source: MailSource | null) {
  const [read, setRead] = useState<{ source: MailSource; counts: Map<string, number> } | null>(null);
  const [failed, setFailed] = useState(false);
  const again = useRef(() => {});
  useLayoutEffect(() => {
    if (!source) return;
    const asking = asker(
      () => source.unread(),
      (counts) => {
        setRead({ source, counts: new Map(Object.entries(counts)) });
        setFailed(false);
      },
      // The counts stay as they were until the next change.
      () => setFailed(true),
    );
    again.current = asking.ask;
    const stop = source.onChange((change) => change.lists && asking.ask());
    asking.ask();
    return () => {
      stop();
      asking.stop();
    };
  }, [source]);
  const known = read !== null && read.source === source;
  // Only a count that never arrived is worth a word.
  return { counts: known ? read.counts : new Map<string, number>(), known, failed: failed && !known, retry: () => again.current() };
}

/** One conversation, read again when it changes. `value` is `undefined` while it is read, and `null` when it is gone. */
function useConversation(source: MailSource, id: string | null, folder: FolderRef) {
  // Only Spam and Trash show other messages than the rest, so only they make it another reading.
  const junk = folder.folder === 'spam' || folder.folder === 'trash' ? folder.folder : '';
  const [read, setRead] = useState<{ source: MailSource; id: string; junk: string; value?: MailConversation | null } | null>(null);
  const [attempt, setAttempt] = useState(0);
  useLayoutEffect(() => {
    if (id === null) return;
    const asking = asker(
      () => source.conversation(id, folder),
      (value) => setRead({ source, id, junk, value }),
      // What is on screen stays, if it was read before.
      () => setRead((old) => (old?.source === source && old.id === id && old.junk === junk && old.value !== undefined ? old : { source, id, junk })),
    );
    // A change of real mail that names no conversation can be about any, such as when an account is removed.
    const stop = source.onChange((change) => (change.conversations.includes(id) || (source === mail && change.lists && !change.conversations.length)) && asking.ask());
    asking.ask();
    return () => {
      stop();
      asking.stop();
    };
  }, [source, id, junk, attempt]);
  const here = read !== null && read.source === source && read.id === id && read.junk === junk ? read : null;
  return {
    value: here?.value,
    failed: here !== null && here.value === undefined,
    retry: () => {
      setRead(null);
      setAttempt(attempt + 1);
    },
  };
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
  const [folder, setFolder] = useState<FolderRef>(ALL_INBOXES);
  const [chosenTab, setTab] = useState<Tab>('people');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  /** In Gmail-style view, whether the message is showing in place of the list. */
  const [messageOpen, setMessageOpen] = useState(false);
  /** The sample conversations that were opened. */
  const [readIds] = useState(() => new Set<string>());
  const [page, setPage] = useState<'mail' | 'settings' | 'accounts'>('mail');
  const [help, setHelp] = useState<HelpTopic | null>(null);
  const [question, setQuestion] = useState<LinkQuestion | null>(null);
  useEffect(() => frames?.onQuestion(setQuestion), []);
  /** `null` until the app has answered. */
  const [stored, setStored] = useState<Stored | null>(null);
  useEffect(() => void (storage && answered(storage.open()).then(setStored)), []);
  useEffect(() => storage?.onDamage(setStored), []);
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
  const sample = useMemo(() => sampleSource(box, readIds, hiddenTabs), [box, readIds, hiddenTabs]);
  const real = useAccounts(mail, stored?.is);
  /** With an account, there is real mail only. Without one, there is the sample mail only. */
  const isReal = mail !== null && real.accounts !== null && real.accounts.length > 0;
  /** Before the app has answered, and when it cannot say whether there is an account, neither shows. */
  const pending = !isReal && (real.accounts === null || real.failed);
  const unreadable = pending && real.failed;
  const source: MailSource = isReal ? mail! : sample;
  const checkMail = isReal ? mail!.check : undefined;
  const sampleAccounts = useMemo(() => box.accounts.map((a) => ({ ...a, others: [], state: { is: 'ready' }, lastSync: null }) satisfies MailAccount), [box]);
  const mailAccounts = isReal ? real.accounts! : pending ? [] : sampleAccounts;
  const tabs = TABS.filter((id) => !hiddenTabs.includes(id));
  const tab = hiddenTabs.includes(chosenTab) ? 'people' : chosenTab;
  // Real mail is not sorted into tabs yet.
  const tabbed = folder.folder === 'inbox' && !isReal && !pending;
  const { counts, known, failed: uncounted, retry: recount } = useUnread(pending ? null : source);
  const unreadCount = counts.get(folderKey(ALL_INBOXES)) ?? 0;
  useEffect(() => {
    if (known) setUnread(unreadCount);
  }, [known, unreadCount]);
  const marks = useMemo(
    () => accountMarks(mailAccounts, settings.accounts, MODE_COLORS[modeOf(settings.mode, systemDark)]),
    [mailAccounts, settings.accounts, settings.mode, systemDark],
  );

  // Another source, or an account that is gone, starts again at All inboxes.
  const [shownReal, setShownReal] = useState(isReal);
  const gone = isReal && folder.account !== 'all' && !mailAccounts.some((a) => a.id === folder.account);
  if (shownReal !== isReal || gone) {
    setShownReal(isReal);
    setFolder(ALL_INBOXES);
    setMessageOpen(false);
    if (shownReal !== isReal) setSelectedId(null);
  }

  const viewTab = tabbed ? tab : null;
  const view = `${folderKey(folder)} ${viewTab}`;
  const load: Load = (from, count, keep) => (pending ? new Promise<never>(() => {}) : source.list(folder, viewTab, from, count, keep));
  const rows = useRows(load, [source, pending, view], selectedId);
  useLayoutEffect(() => source.onChange((change) => change.lists && rows.read()), [source, rows]);

  // The selected conversation shows in the views that have it. Where it was selected, it also stays after it leaves the
  // list, so that the reading pane can say what became of it.
  const index = selectedId === null ? -1 : rows.indexOf(selectedId);
  const held = useRef<{ row: Row; view: string; source: MailSource } | null>(null);
  if (index >= 0) held.current = { row: rows.at(index)!, view, source };
  const kept = held.current;
  const selected = index >= 0 ? rows.at(index)! : kept && kept.row.id === selectedId && kept.view === view && kept.source === source && rows.total !== null ? kept.row : null;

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
  const visible = page === 'mail' && selected !== null && (!single || messageOpen) ? selected.id : null;
  const conversation = useConversation(source, selected !== null && (!single || messageOpen) ? selected.id : null, folder);
  /** Reading a message marks it read, whichever way it was reached. */
  const [opened, setOpened] = useState<{ source: MailSource; id: string; unreadIds: string[]; justRead: boolean } | null>(null);
  if (visible !== null && (opened?.id !== visible || opened.source !== source) && conversation.value) {
    const unread = conversation.value.messages.filter((m) => !m.read).map((m) => m.id);
    setOpened({ source, id: visible, unreadIds: unread, justRead: !isReal && unread.length > 0 });
  } else if (visible === null && opened?.justRead) setOpened({ ...opened, justRead: false });
  useEffect(() => {
    if (opened?.justRead) source.markRead?.(opened.id);
  }, [opened?.id]);

  // Real mail stays unread when it is opened. Heron says so once, and remembers that it did.
  const [telling, setTelling] = useState(false);
  if (isReal && visible !== null && conversation.value && !settings.readNoticeSeen && !telling) setTelling(true);
  useEffect(() => {
    if (telling) change({ readNoticeSeen: true });
  }, [telling]);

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
    // In the app, this key never loads the page again.
    if (event.key === 'F5' && mail) {
      event.preventDefault();
      checkMail?.();
    } else if (event.ctrlKey && letterOf(event) === 'f') {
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
      ...(checkMail ? [{ id: 'check-mail', title: 'Check for new mail', group: 'Command', keywords: 'get sync refresh f5', run: checkMail } satisfies Command] : []),
      ...(check ? [{ id: 'check', title: 'Check for updates', group: 'Command', keywords: 'upgrade new version', run: check } satisfies Command] : []),
      ...(quit ? [{ id: 'quit', title: 'Quit', group: 'Command', keywords: 'exit close stop', run: quit } satisfies Command] : []),
      ...(Object.keys(ROWS) as RowId[]).filter((id) => (startup || id !== 'startup') && (accounts || id !== 'manage') && !(isReal && (id === 'hiddenTabs' || id === 'sampleSize'))).map((id): Command => ({ id: `row-${id}`, title: ROWS[id].title, group: 'Setting', keywords: ROWS[id].words, run: () => (id === 'manage' ? openAccounts() : openSettings(id)) })),
      ...MODES.map((mode): Command => ({ id: mode, title: `Mode: ${capital(mode)}`, group: 'Setting', keywords: 'theme appearance', run: () => change({ mode }) })),
      ...DENSITIES.map((density): Command => ({ id: density, title: `Density: ${capital(density)}`, group: 'Setting', keywords: 'spacing rows', run: () => change({ density }) })),
      ...[
        ...['all', ...mailAccounts.map((a) => a.id)].flatMap((account) =>
          FOLDERS.filter((f) => account !== 'all' || (f !== 'spam' && f !== 'trash')).map((f): FolderRef => ({ account, folder: f })),
        ),
        ...mailAccounts.flatMap((a) => a.others.map(({ id, name }): FolderRef => ({ account: a.id, folder: 'other', id, name }))),
      ].map((ref): Command => ({
        id: folderKey(ref),
        title: folderTitle(ref, mailAccounts),
        group: 'Folder',
        run: () => {
          goTo(ref);
          focusContent();
        },
      })),
    ];
  }, [mailAccounts, isReal, change, cramped, fit.tight, goTo, openAccounts, openSettings, roomRight, roomBottom, setLayout, single, checkMail]);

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
      <Navigation accounts={mailAccounts} marks={marks} current={folder} unread={counts} closed={settings.closedAccounts} onClosedChange={(closedAccounts) => change({ closedAccounts })} onSelect={chooseFolder} />,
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
    folderTitle(folder, mailAccounts),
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
      {unreadable && (
        <div className="pane-empty">
          <p>Heron could not read your accounts. Try again, or close Heron and open it again.</p>
          <button type="button" className="btn" onClick={real.retry}>
            Try again
          </button>
        </div>
      )}
      {rows.failed && (
        <div className="list-failed" role="alert">
          <p>Heron could not read this folder. Try again, or close Heron and open it again.</p>
          <button
            type="button"
            className="btn"
            onClick={() => {
              rows.read();
              focusContent();
            }}
          >
            Try again
          </button>
        </div>
      )}
      {unreadable ? null : rows.total === 0 ? (
        <p className="pane-empty">{emptyWords()}</p>
      ) : (
        <div className="column list-body">
          <MessageList
            label={tabbed ? `${folderTitle(folder, mailAccounts)}, ${TAB_NAMES[tab]}` : folderTitle(folder, mailAccounts)}
            list={rows}
            outgoing={folder.folder === 'sent' || folder.folder === 'drafts'}
            selectedId={selectedId}
            density={settings.density}
            textSize={settings.textSize}
            show={settings.list}
            wide={wide}
            now={now}
            accounts={folder.account === 'all' ? marks : null}
            justRead={opened?.justRead ? opened.id : null}
            onSelect={setSelectedId}
            onOpen={openMessage}
          />
          {rows.total === null && !rows.failed && (
            <Later>
              <p className="pane-empty">Loading this folder</p>
            </Later>
          )}
        </div>
      )}
    </div>,
    showFolders,
  );

  /** Never "Nothing here." while mail of the folder can still be on its way. */
  function emptyWords() {
    const of = isReal ? mailAccounts.filter((a) => folder.account === 'all' || a.id === folder.account) : [];
    if (of.some((a) => a.state.is === 'syncing' || (a.lastSync === null && a.state.is !== 'problem'))) return 'Nothing here yet. Heron is getting your mail.';
    return of.some((a) => a.lastSync === null) ? 'Nothing here yet. Heron cannot get your mail. Choose Manage accounts to see why.' : 'Nothing here.';
  }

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

  function content() {
    if (!selected) {
      return (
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
      );
    }
    const { value } = conversation;
    if (value) {
      const unreadIds = opened?.id === selected.id ? opened.unreadIds : [];
      // The row of a combined view says which other accounts have the message.
      const also = (selected.also ?? []).flatMap((id) => marks[id] ?? []);
      return <ReadingPane key={value.id} account={marks[value.accountId] ?? NO_MARK} also={also} conversation={value} unreadIds={unreadIds} frames={frames} askPictures={settings.pictures === 'ask' || value.spam === true} files={source.files} />;
    }
    // Where the messages will be, so that focus has a place to wait.
    return (
      <div className="pane-empty reading-scroll" tabIndex={0} role="region" aria-label="Conversation">
        {value === null ? (
          <p role="status">This conversation is no longer here. It was moved or deleted. Choose another conversation.</p>
        ) : conversation.failed ? (
          <>
            <p role="alert">Heron could not read this conversation. Try again, or close Heron and open it again.</p>
            <button type="button" className="btn" onClick={conversation.retry}>
              Try again
            </button>
          </>
        ) : (
          <Later>
            <p role="status">Opening the conversation</p>
          </Later>
        )}
      </div>
    );
  }

  const message = () =>
    pane(
      'reading',
      'Reading pane',
      <>
        {content()}
        {isReal && (
          <div className="reading-note" role="status">
            {telling && selected && (
              <div>
                <p>Heron does not mark mail as read when you open it. It stays unread here and on your other devices.</p>
                <button
                  type="button"
                  className="btn"
                  onClick={() => {
                    // The button is about to go away.
                    document.querySelector<HTMLElement>('.reading-scroll')?.focus({ preventScroll: true });
                    setTelling(false);
                  }}
                >
                  Close this note
                </button>
              </div>
            )}
          </div>
        )}
      </>,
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

  /** From the status bar. Where the page already shows, it goes to the account that has the problem. */
  function toAccounts() {
    if (page !== 'accounts') return openAccounts();
    const at = document.querySelector<HTMLElement>('[data-problem]') ?? document.querySelector<HTMLElement>('main[aria-label="Accounts"] h1');
    at?.focus();
  }

  // A screen reader hears that mail is being fetched once, and not at each round. After the first one, the words only show.
  const fetching = isReal && mailAccounts.some((a) => a.state.is === 'syncing' || a.lastSync === null);
  const rounds = useRef({ on: false, heard: false });
  rounds.current.heard ||= rounds.current.on && !fetching;
  rounds.current.on = fetching;

  /** What the status bar says about real mail. Progress and times are not read aloud, so they stand beside the words that are. */
  function mailStatus() {
    const broken = mailAccounts.filter((a) => a.state.is === 'problem');
    const held = broken.filter((a) => a.state.is === 'problem' && a.state.problem.from === 'sync' && a.state.problem.error === 'held');
    const without = broken.filter((a) => !held.includes(a));
    const cannot = (what: string, of: typeof broken) => (of.length ? [`Heron cannot get ${what} for ${allOf.format(of.map((a) => a.name))}.`] : []);
    const syncing = mailAccounts.flatMap((a) => (a.state.is === 'syncing' ? [a.state] : []));
    const total = syncing.reduce((sum, state) => sum + state.total, 0);
    const done = syncing.reduce((sum, state) => sum + state.done, 0);
    const words = real.failed
      ? 'Heron could not read your accounts. Try again, or close Heron and open it again.'
      : broken.length
        ? [...cannot('mail', without), ...cannot('all mail', held)].join(' ')
        : uncounted
          ? 'Heron could not count your unread mail. Try again, or close Heron and open it again.'
          : mailAccounts.some((a) => a.lastSync === null)
            ? 'Getting your mail for the first time'
            : syncing.length
              ? 'Getting mail'
              : null;
    const action = real.failed
      ? { label: 'Try again', run: real.retry }
      : broken.length
        ? { label: 'Manage accounts', run: toAccounts }
        : uncounted
          ? { label: 'Try again', run: recount }
          : null;
    // An update takes the place of good news only.
    if (updates?.shows && !action) return null;
    const heard = words === 'Getting mail' && rounds.current.heard;
    return (
      <>
        <span>
          <span role="status">{heard ? null : words}</span>
          {heard && words}
          {/* The oldest, so that it holds for every account, also without a network. */}
          {words === null && `Mail was last checked ${checkedAt(Math.min(...mailAccounts.map((a) => a.lastSync!)), now)}.`}
          {!action && total > 0 && `, ${done.toLocaleString('en-US')} of ${total.toLocaleString('en-US')} ${total === 1 ? 'message' : 'messages'}`}
        </span>
        {action && (
          <button type="button" className="btn ghost" onClick={action.run}>
            {action.label}
          </button>
        )}
      </>
    );
  }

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
          <SettingsPage settings={settings} real={isReal} accounts={mailAccounts} marks={marks} tabNames={TAB_NAMES} updates={updates} onChange={change} onClose={closeSettings} onAccounts={accounts && openAccounts} goTo={row} />
        )}
        {page === 'accounts' && accounts && <AccountsPage accounts={accounts} changes={mail?.onChange} onClose={() => openSettings('manage')} />}
        {/* Stays behind the other pages, so the list keeps its place and the messages stay open. */}
        <main className={`panes${page !== 'mail' ? ' behind' : ''}`} aria-label="Mail" style={{ gridTemplate: gridTemplate(drawn, fit.sizes) }}>
          <h1 className="sr-only">Mail</h1>
          {parts}
        </main>
      </div>
      <footer className="statusbar">
        {/* With no words of its own, it takes no room before the words about real mail. */}
        <span className={updates?.shows || (!isReal && !pending) ? undefined : 'blank'}>
          {/* Only updates are read aloud, and not the ordinary text that comes back after them. */}
          <span role="status">{updates?.shows && updates.words}</span>
          {!updates?.shows && !isReal && !pending && 'Sample mail. Heron is not connected to any account.'}
        </span>
        {updates?.shows && (updates.action || updates.busy) && (
          <button type="button" className="btn ghost" aria-disabled={updates.busy || undefined} onClick={updates.action?.run}>
            {updates.action?.label ?? 'Working'}
          </button>
        )}
        {(isReal || real.failed) && mailStatus()}
        <span>{rows.total !== null && `${rows.total.toLocaleString('en-US')} ${rows.total === 1 ? 'conversation' : 'conversations'}`}</span>
      </footer>
      {question && frames && <LinkDialog question={question} onOpen={frames.open} onClose={() => setQuestion(null)} />}
      {stored && stored.is !== 'ready' && <StorageDialog stored={stored} updates={updates} onChange={setStored} />}
      {offers && <StartupDialog updates={!!updates?.works && settings.updates === 'auto'} onDone={() => change({ startupOffered: true })} />}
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
      {help && <HelpDialog topic={help} sample={unreadable ? null : pending ? 'opening' : !isReal} updates={!!updates?.works} onClose={() => setHelp(null)} />}
    </div>
  );
}
