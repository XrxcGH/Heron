// What the app asks of its own window. In a plain browser, as in tests, there is no window to ask.
import type { Frames, LinkQuestion } from './reading/frames';
import type { Mode } from './settings/settings';

const inApp = '__TAURI_INTERNALS__' in window;
const appWindow = async () => (await import('@tauri-apps/api/window')).getCurrentWindow();

export const closeWindow = inApp ? () => void appWindow().then((window) => window.close()) : null;

const invoke = async <T>(command: string, values: Record<string, unknown>): Promise<T> => (await import('@tauri-apps/api/core')).invoke<T>(command, values);

export const frames: Frames | null = inApp
  ? {
      show: (raw, look, pictures) => invoke('show_message', { raw, look, pictures }),
      hide: (id) => void invoke('hide_message', { id }),
      open: (address) => void invoke('open_link', { address }),
      onQuestion(ask) {
        const stop = import('@tauri-apps/api/event').then(({ listen }) => listen<LinkQuestion>('link', (event) => ask(event.payload)));
        return () => void stop.then((end) => end());
      },
    }
  : null;

/** Makes the title bar light or dark with the page. */
export function setWindowMode(mode: Mode): void {
  if (inApp) void appWindow().then((window) => window.setTheme(mode === 'system' ? null : mode));
}
