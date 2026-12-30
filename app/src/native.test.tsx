import { afterEach, expect, it, vi } from 'vitest';

afterEach(() => vi.unstubAllGlobals());

it('offers to explain the tray only once the page hears that the window closes', async () => {
  const asked: string[] = [];
  let listens = () => {};
  vi.stubGlobal('__TAURI_INTERNALS__', {
    transformCallback: () => 1,
    invoke: (command: string) => {
      asked.push(command);
      return command === 'plugin:event|listen' ? new Promise<void>((done) => (listens = done)) : Promise.resolve();
    },
  });
  vi.resetModules();
  const { tray } = await import('./native');
  tray!.onClosing(() => {});
  tray!.explains(true);
  await vi.waitFor(() => expect(asked).toEqual(['plugin:event|listen']));
  await new Promise((done) => setTimeout(done, 100));
  expect(asked).toEqual(['plugin:event|listen']);
  listens();
  await vi.waitFor(() => expect(asked).toEqual(['plugin:event|listen', 'explain_tray']));
});
