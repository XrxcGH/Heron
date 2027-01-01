import { DEFAULT_LAYOUT, parseLayout, type Layout } from '../layout/layout';
import type { Tab } from '../mail/types';
import { INK, isColor } from '../theme/color';

export const MODES = ['system', 'light', 'dark'] as const;
export const DENSITIES = ['compact', 'comfortable', 'roomy'] as const;
export const TEXT_SIZES = [90, 100, 110, 125, 150] as const;
export const FONTS = ['hyperlegible', 'system', 'serif'] as const;
export const CORNERS = ['square', 'soft', 'round'] as const;
/** People is always there, because mail from a hidden tab goes to it. */
export const HIDEABLE_TABS = ['updates', 'newsletters', 'promotions'] as const satisfies Tab[];
/** How many sample conversations to show. */
export const SAMPLE_SIZES = [2_000, 100_000] as const;
/** Whether pictures from the internet show at once. In Spam they always wait for a click. */
export const PICTURES = ['show', 'ask'] as const;
/** What Heron does when a newer version is out. */
export const UPDATES = ['auto', 'ask', 'never'] as const;
export const PATTERN_COUNT = 8;

export type Mode = (typeof MODES)[number];
export type Density = (typeof DENSITIES)[number];
export type AccountLook = { color: string; pattern: number };

export type Settings = {
  mode: Mode;
  accent: string;
  textSize: (typeof TEXT_SIZES)[number];
  font: (typeof FONTS)[number];
  density: Density;
  corners: (typeof CORNERS)[number];
  /** By account id. An account that is not here has its default look. */
  accounts: Record<string, AccountLook>;
  hiddenTabs: Tab[];
  /** What a row in the message list shows. */
  list: { preview: boolean; edges: boolean; accountName: boolean };
  pictures: (typeof PICTURES)[number];
  updates: (typeof UPDATES)[number];
  layout: Layout;
  sampleSize: (typeof SAMPLE_SIZES)[number];
  /** Whether the person was told that Heron keeps running in the tray. Not a choice, so Settings does not show it. */
  trayExplained: boolean;
  /** Whether the person answered the offer to start Heron with Windows. Windows itself knows the answer. */
  startupOffered: boolean;
  /** Whether Heron said that opening real mail does not mark it read. Not a row in Settings. */
  readNoticeSeen: boolean;
  /** The ids of the accounts whose folders are put away. Not a row in Settings. */
  closedAccounts: string[];
};

export const DEFAULT_SETTINGS: Settings = {
  mode: 'system',
  accent: INK,
  textSize: 100,
  font: 'hyperlegible',
  density: 'comfortable',
  corners: 'soft',
  accounts: {},
  hiddenTabs: [],
  list: { preview: true, edges: true, accountName: true },
  pictures: 'show',
  updates: 'auto',
  layout: DEFAULT_LAYOUT,
  sampleSize: 2_000,
  trayExplained: false,
  startupOffered: false,
  readNoticeSeen: false,
  closedAccounts: [],
};

const KEY = 'heron.settings';

type Fields = Record<string, unknown>;
const fields = (value: unknown): Fields => (typeof value === 'object' && value !== null ? (value as Fields) : {});

function oneOf<T>(allowed: readonly T[], value: unknown, fallback: T): T {
  return allowed.includes(value as T) ? (value as T) : fallback;
}

function parseLooks(value: unknown): Settings['accounts'] {
  return Object.fromEntries(
    Object.entries(fields(value)).flatMap(([id, look]) => {
      const { color, pattern } = fields(look);
      const known = Number.isInteger(pattern) && (pattern as number) >= 1 && (pattern as number) <= PATTERN_COUNT;
      return isColor(color) && known ? [[id, { color, pattern: pattern as number }]] : [];
    }),
  );
}

/** Reads stored settings. Each part that is missing or wrong falls back to its default, and the rest is kept. */
export function parseSettings(raw: string | null): Settings {
  let value: unknown;
  try {
    value = JSON.parse(raw ?? '');
  } catch {
    return DEFAULT_SETTINGS;
  }
  const v = fields(value);
  const d = DEFAULT_SETTINGS;
  const list = fields(v.list);
  const flag = (key: keyof Settings['list']) => (typeof list[key] === 'boolean' ? list[key] : d.list[key]);
  return {
    mode: oneOf(MODES, v.mode, d.mode),
    accent: isColor(v.accent) ? v.accent : d.accent,
    textSize: oneOf(TEXT_SIZES, v.textSize, d.textSize),
    font: oneOf(FONTS, v.font, d.font),
    density: oneOf(DENSITIES, v.density, d.density),
    corners: oneOf(CORNERS, v.corners, d.corners),
    accounts: parseLooks(v.accounts),
    hiddenTabs: Array.isArray(v.hiddenTabs) ? HIDEABLE_TABS.filter((tab) => (v.hiddenTabs as unknown[]).includes(tab)) : d.hiddenTabs,
    list: { preview: flag('preview'), edges: flag('edges'), accountName: flag('accountName') },
    pictures: oneOf(PICTURES, v.pictures, d.pictures),
    updates: oneOf(UPDATES, v.updates, d.updates),
    layout: parseLayout(v.layout),
    sampleSize: oneOf(SAMPLE_SIZES, v.sampleSize, d.sampleSize),
    trayExplained: v.trayExplained === true,
    startupOffered: v.startupOffered === true,
    readNoticeSeen: v.readNoticeSeen === true,
    closedAccounts: Array.isArray(v.closedAccounts) ? v.closedAccounts.filter((id) => typeof id === 'string') : d.closedAccounts,
  };
}

export function loadSettings(): Settings {
  return parseSettings(localStorage.getItem(KEY));
}

/** Stores only what changed, so what another window or a newer version stored is kept. */
export function saveSettings(before: Settings, after: Settings): void {
  const changed = (Object.keys(after) as (keyof Settings)[]).filter((key) => after[key] !== before[key]);
  if (!changed.length) return;
  let stored: Fields = {};
  try {
    stored = fields(JSON.parse(localStorage.getItem(KEY) ?? ''));
  } catch {
    // Nothing usable is stored yet.
  }
  localStorage.setItem(KEY, JSON.stringify({ ...stored, ...Object.fromEntries(changed.map((key) => [key, after[key]])) }));
}

/** `next`, with every part that says the same as before kept as it was, so nothing is drawn again for it. */
export function keepSame(before: Settings, next: Settings): Settings {
  const kept = (Object.keys(next) as (keyof Settings)[]).filter((key) => JSON.stringify(next[key]) === JSON.stringify(before[key]));
  return { ...next, ...Object.fromEntries(kept.map((key) => [key, before[key]])) };
}

/** Calls back when another window saves settings. Returns how to stop. */
export function watchSettings(changed: (settings: Settings) => void): () => void {
  const listen = (event: StorageEvent) => {
    if (event.key === KEY || event.key === null) changed(loadSettings());
  };
  window.addEventListener('storage', listen);
  return () => window.removeEventListener('storage', listen);
}
