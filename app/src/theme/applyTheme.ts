import type { Settings } from '../settings/settings';
import { accentColors, type ModeColors } from './color';

/** The surfaces and inks of tokens.css that chosen colors are measured against. tokens.test.ts keeps them the same. */
export const MODE_COLORS: Record<'light' | 'dark', ModeColors> = {
  light: { panel: '#ffffff', ink: '#1c1c1c', muted: '#5c5c5c', on: '#ffffff' },
  dark: { panel: '#202020', ink: '#f2f2f2', muted: '#aaaaaa', on: '#141414' },
};

export function modeOf(mode: Settings['mode'], systemDark: boolean): 'light' | 'dark' {
  return mode === 'system' ? (systemDark ? 'dark' : 'light') : mode;
}

type Look = Pick<Settings, 'mode' | 'accent' | 'textSize' | 'font' | 'corners'>;

export function applyTheme(look: Look, systemDark: boolean, root: HTMLElement = document.documentElement): void {
  const mode = modeOf(look.mode, systemDark);
  root.setAttribute('data-theme', mode);
  root.setAttribute('data-font', look.font);
  root.setAttribute('data-corners', look.corners);
  root.style.setProperty('--text-scale', String(look.textSize / 100));
  const { accent, strong, soft, on } = accentColors(look.accent, MODE_COLORS[mode]);
  root.style.setProperty('--accent', accent);
  root.style.setProperty('--accent-strong', strong);
  root.style.setProperty('--accent-soft', soft);
  root.style.setProperty('--on-accent', on);
}
