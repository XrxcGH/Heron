// What the app asks of its own window. In a plain browser, as in tests, there is no window to ask.
import type { Frames, LinkQuestion } from './reading/frames';
import type { Mode } from './settings/settings';
import type { Progress, Updates } from './updates/updates';

const inApp = '__TAURI_INTERNALS__' in window;
const appWindow = async () => (await import('@tauri-apps/api/window')).getCurrentWindow();

const invoke = async <T>(command: string, values: Record<string, unknown>): Promise<T> => (await import('@tauri-apps/api/core')).invoke<T>(command, values);

/** Calls back for each event of the app. Once it listens, gives how to stop. */
const hear = async <T>(name: string, heard: (value: T) => void) => (await import('@tauri-apps/api/event')).listen<T>(name, (event) => heard(event.payload));

/** The same, and returns how to stop at once. */
function onEvent<T>(name: string, heard: (value: T) => void): () => void {
  const stop = hear(name, heard);
  return () => void stop.then((end) => end());
}

export const frames: Frames | null = inApp
  ? {
      show: (raw, look, pictures) => invoke('show_message', { raw, look, pictures }),
      hide: (id) => void invoke('hide_message', { id }),
      open: (address) => void invoke('open_link', { address }),
      onQuestion: (ask) => onEvent<LinkQuestion>('link', ask),
    }
  : null;

export const updates: Updates | null = inApp
  ? {
      choose: (choice) => invoke('choose_updates', { choice }),
      check: () => invoke('check_for_updates', {}),
      download: () => void invoke('download_update', {}),
      restart: () => void invoke('restart_to_update', {}),
      onProgress: (changed) => onEvent<Progress>('update', changed),
    }
  : null;

/** What the app says about its stored mail. */
export type Stored =
  | { is: 'ready' }
  | { is: 'unreadable' | 'keyMissing' | 'keyDamaged' | 'inUse' | 'newer' }
  | { is: 'aside'; folders: string[] }
  | { is: 'failed'; reason: string };

export const storage = inApp
  ? {
      open: () => invoke<Stored>('open_mail', {}),
      /** With the problem that the person saw. Nothing happens when it is another one by now. */
      startAgain: (shown: 'unreadable' | 'keyMissing') => invoke<Stored>('start_again', { shown }),
      showAside: () => invoke<void>('show_aside', {}),
      asideTold: () => invoke<void>('aside_told', {}),
    }
  : null;

/** Whether Windows starts Heron. */
export const startup = inApp
  ? {
      isOn: () => invoke<boolean>('starts_with_windows', {}),
      set: (on: boolean) => invoke<void>('set_start_with_windows', { on }),
    }
  : null;

/** Stops Heron. Closing the window only hides it. */
export const quit = inApp ? () => void invoke('quit', {}) : null;

/** Ready once the page hears that the window closes. */
let hearsClosing: Promise<unknown> = Promise.resolve();

/** What happens when the window closes. */
export const tray = inApp
  ? {
      /** Says whether the page wants to show its words about the tray before the window closes. It waits until the page can be asked. */
      explains: (explains: boolean) => void hearsClosing.then(() => invoke('explain_tray', { explains })),
      onClosing: (ask: () => void) => {
        const stop = hear<null>('closing', ask);
        hearsClosing = stop;
        return () => void stop.then((end) => end());
      },
      /** The words show, so the window waits. Without this it closes by itself. */
      explained: () => void invoke('tray_explained', {}),
      close: () => void invoke('close_window', {}),
    }
  : null;

/** Shows on the tray icon how many conversations are unread. */
export function setUnread(count: number): void {
  if (inApp) void invoke('set_unread', { count });
}

/** Makes the title bar light or dark with the page. */
export function setWindowMode(mode: Mode): void {
  if (inApp) void appWindow().then((window) => window.setTheme(mode === 'system' ? null : mode));
}
