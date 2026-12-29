import { globSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { accountMarks, defaultLook } from '../mail/marks';
import { MODE_COLORS } from './applyTheme';
import { ACCENTS, accentColors, contrast, INK, mix, readable } from './color';

const src = join(import.meta.dirname, '..');
const css = readFileSync(join(src, 'theme/tokens.css'), 'utf8');

function tokens(mode: string): Record<string, string> {
  const block = css.split(`:root[data-theme='${mode}'] {`)[1]!.split('\n}')[0]!;
  return Object.fromEntries([...block.matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1]!, m[2]!]));
}

const SURFACES = ['bg', 'bg-2', 'panel', 'panel-2', 'panel-hover', 'accent-soft'];
/** Colors that are hard to read somewhere: very pale, very dark, very bright, and gray. */
const CHOSEN = ['#fffbcc', '#ffff00', '#ffffff', '#000000', '#0a0a0a', '#00ff00', '#ff00ff', '#808080', ...ACCENTS.map(([, color]) => color)];
const TABS = ['people', 'updates', 'newsletters', 'promotions'].map((tab) => `tab-${tab}`);

/** How different two colors look (OKLab). Under about 0.05, they pass for the same. */
function difference(a: string, b: string): number {
  const [from, to] = [a, b].map((hex) => {
    const [r, g, bl] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)) as [number, number, number];
    const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * bl);
    const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * bl);
    const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * bl);
    return [0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s, 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s];
  });
  return Math.hypot(...from!.map((v, i) => v - to![i]!));
}
const spread = (hex: string) => {
  const parts = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
  return Math.max(...parts) - Math.min(...parts);
};

it('gives the first eight accounts a different color and pattern each', () => {
  const looks = Array.from({ length: 8 }, (_, index) => defaultLook(index));
  expect(new Set(looks.map((look) => look.color)).size).toBe(8);
  expect(new Set(looks.map((look) => look.pattern)).size).toBe(8);
});

describe.each(['light', 'dark'] as const)('%s mode', (mode) => {
  const t = tokens(mode);
  const pairs: [string, string, number][] = [
    ...SURFACES.flatMap((s) => ['text', 'text-2', 'muted'].map((c): [string, string, number] => [c, s, 4.5])),
    ['on-accent', 'accent', 4.5],
    ...['good', 'warn', 'bad'].flatMap((c): [string, string, number][] => [[c, `${c}-soft`, 4.5], [c, 'panel', 4.5]]),
    // Shapes and lines that carry meaning need 3 to 1.
    ...['accent', 'border-input', 'star', ...TABS].map((c): [string, string, number] => [c, 'panel', 3]),
    ...['accent', 'star'].map((c): [string, string, number] => [c, 'accent-soft', 3]),
  ];
  it.each(pairs)('%s on %s is at least %d to 1', (front, back, least) => {
    expect(contrast(t[front]!, t[back]!)).toBeGreaterThanOrEqual(least);
  });
  it('measures chosen colors against these same surfaces', () => {
    expect(MODE_COLORS[mode]).toMatchObject({ panel: t.panel, ink: t.text, muted: t.muted });
  });
  it('gives accounts colors that differ from each other and from the inbox tabs', () => {
    const accounts = Array.from({ length: 8 }, (_, index) => ({ id: String(index), name: 'A', address: 'a@example.com' }));
    const shown = Object.values(accountMarks(accounts, {}, MODE_COLORS[mode])).map((mark) => (mark.style as Record<string, string>)['--account']!);
    shown.forEach((color, index) => {
      for (const other of [...shown.slice(index + 1), ...TABS.map((tab) => t[tab]!)]) expect(difference(color, other), `${color} and ${other}`).toBeGreaterThan(0.06);
    });
  });
  it('offers accents that differ from each other, the inbox tabs, the accounts, and warnings', () => {
    const accounts = Array.from({ length: 8 }, (_, index) => ({ id: String(index), name: 'A', address: 'a@example.com' }));
    const marks = Object.values(accountMarks(accounts, {}, MODE_COLORS[mode])).map((mark) => (mark.style as Record<string, string>)['--account']!);
    const shown = ACCENTS.map(([name, color]) => ({ name, color: accentColors(color, MODE_COLORS[mode]).accent }));
    shown.forEach(({ name, color }, index) => {
      // Ink and the People tab are both neutral on purpose. The tab also has an icon and a word.
      const tabs = TABS.filter((tab) => name !== 'Ink' || tab !== 'tab-people').map((tab) => t[tab]!);
      const others = [...shown.slice(index + 1).map((other) => other.color), ...marks, ...tabs, t.good!, t.warn!, t.bad!];
      for (const other of others) expect(difference(color, other), `${name} (${color}) and ${other}`).toBeGreaterThan(0.06);
    });
  });
  it('leaves a color alone when it can be read, and keeps white and black gray', () => {
    const fine = mode === 'light' ? '#b3262e' : '#ff9aa5';
    expect(readable(fine, [t.panel!], t.text!, 4.6)).toBe(fine);
    for (const color of ['#fffcfc', '#010000', '#ffffff', '#000000']) expect(spread(accentColors(color, MODE_COLORS[mode]).accent), color).toBeLessThan(30);
  });
  it('starts with an accent as strong as the text', () => {
    expect(accentColors(INK, MODE_COLORS[mode]).accent).toBe(mode === 'light' ? INK : t.text);
  });
  it.each(CHOSEN)('keeps everything readable when %s is chosen', (color) => {
    const { accent, strong, soft, on } = accentColors(color, MODE_COLORS[mode]);
    expect(contrast(on, accent)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(accent, t.panel!)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(strong, t.panel!)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(accent, soft)).toBeGreaterThanOrEqual(3);
    for (const text of ['text', 'text-2', 'muted']) expect(contrast(t[text]!, soft), text).toBeGreaterThanOrEqual(4.5);

    const account = { id: 'a', name: 'A', address: 'a@example.com' };
    const style = accountMarks([account], { a: { color, pattern: 1 } }, MODE_COLORS[mode]).a!.style as Record<string, string>;
    expect(contrast(style['--on-account']!, style['--account']!)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(style['--account']!, mix(t.panel!, style['--account']!, 0.18))).toBeGreaterThanOrEqual(3);
  });
});

it('uses every color by its token, and only tokens that exist', () => {
  const defined = new Set([...css.matchAll(/--([\w-]+):/g)].map((m) => m[1]!));
  for (const file of globSync('**/*.css', { cwd: src }).filter((name) => !name.endsWith('tokens.css') && !name.endsWith('fonts.css'))) {
    const text = readFileSync(join(src, file), 'utf8');
    expect(text.match(/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/gi), file).toBeNull();
    const local = new Set([...text.matchAll(/--([\w-]+):/g)].map((m) => m[1]!));
    const missing = [...text.matchAll(/var\(--([\w-]+)/g)].map((m) => m[1]!).filter((name) => !defined.has(name) && !local.has(name));
    expect(missing.filter((name) => !['tab', 'account', 'on-account', 'pattern'].includes(name)), file).toEqual([]);
  }
});
