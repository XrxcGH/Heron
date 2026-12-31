import { afterEach, describe, expect, it, vi } from 'vitest';
import { applyTheme } from '../theme/applyTheme';
import { DEFAULT_SETTINGS as D, keepSame, parseSettings, saveSettings, type Settings } from './settings';

describe('parseSettings', () => {
  it('uses the defaults when nothing usable is stored', () => {
    for (const raw of [null, '', '{', '[]', 'null', '7']) expect(parseSettings(raw)).toEqual(D);
    expect(D).toMatchObject({ mode: 'system', density: 'comfortable' });
  });
  it('keeps the good parts of damaged settings', () => {
    expect(parseSettings('{"mode":"dark","density":"huge"}')).toEqual({ ...D, mode: 'dark' });
  });
  it('drops a bad color, pattern, tab, and list choice', () => {
    const raw = { accent: 'red', textSize: 7, accounts: { a: { color: '#112233', pattern: 9 }, b: { color: 'x', pattern: 1 } }, hiddenTabs: ['people', 'updates'], list: { preview: 'no', edges: false }, trayExplained: 'yes', closedAccounts: [3, 'work'] };
    expect(parseSettings(JSON.stringify(raw))).toEqual({ ...D, hiddenTabs: ['updates'], list: { ...D.list, edges: false }, closedAccounts: ['work'] });
  });
  it('reads back what was saved', () => {
    const changed: Settings = {
      ...D,
      mode: 'dark',
      accent: '#ffee88',
      textSize: 150,
      font: 'serif',
      corners: 'round',
      density: 'roomy',
      accounts: { home: { color: '#112233', pattern: 4 } },
      hiddenTabs: ['updates'],
      list: { preview: false, edges: true, accountName: false },
      trayExplained: true,
      closedAccounts: ['home'],
    };
    expect(parseSettings(JSON.stringify(changed))).toEqual(changed);
  });
});

it('keeps every part that another window did not change', () => {
  const before = parseSettings('{"hiddenTabs":["updates"]}');
  const after = keepSame(before, parseSettings('{"hiddenTabs":["updates"],"mode":"dark"}'));
  expect(after.mode).toBe('dark');
  for (const key of ['hiddenTabs', 'layout', 'accounts', 'list'] as const) expect(after[key]).toBe(before[key]);
});

describe('saveSettings', () => {
  afterEach(() => vi.unstubAllGlobals());
  function storage(text: string) {
    const stored = { text, writes: 0 };
    vi.stubGlobal('localStorage', { getItem: () => stored.text, setItem: (_: string, next: string) => void ((stored.text = next), stored.writes++) });
    return stored;
  }
  it('stores only what changed, and keeps what it does not know', () => {
    const stored = storage('{"density":"cozy","future":{"a":1}}');
    saveSettings(D, D);
    expect(stored.writes).toBe(0);
    saveSettings(D, { ...D, mode: 'dark' });
    expect(JSON.parse(stored.text)).toEqual({ density: 'cozy', future: { a: 1 }, mode: 'dark' });
  });
  it('replaces storage it cannot read', () => {
    const stored = storage('{');
    saveSettings(D, { ...D, mode: 'dark' });
    expect(JSON.parse(stored.text)).toEqual({ mode: 'dark' });
  });
});

describe('applyTheme', () => {
  const root = () => {
    const attributes: Record<string, string> = {};
    const styles: Record<string, string> = {};
    const element = {
      style: { setProperty: (name: string, value: string) => void (styles[name] = value) },
      setAttribute: (name: string, value: string) => void (attributes[name] = value),
    };
    return { attributes, element: element as unknown as HTMLElement };
  };
  it('follows the system only when asked to', () => {
    const { attributes, element } = root();
    applyTheme(D, true, element);
    expect(attributes['data-theme']).toBe('dark');
    applyTheme(D, false, element);
    expect(attributes['data-theme']).toBe('light');
    applyTheme({ ...D, mode: 'dark' }, false, element);
    expect(attributes['data-theme']).toBe('dark');
  });
});
