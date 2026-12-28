import { globSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { accountMarks } from '../mail/marks';
import { MODE_COLORS } from './applyTheme';
import { accentColors, contrast, mix } from './color';

const src = join(import.meta.dirname, '..');
const css = readFileSync(join(src, 'theme/tokens.css'), 'utf8');

function tokens(mode: string): Record<string, string> {
  const block = css.split(`:root[data-theme='${mode}'] {`)[1]!.split('\n}')[0]!;
  return Object.fromEntries([...block.matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1]!, m[2]!]));
}

const SURFACES = ['bg', 'bg-2', 'panel', 'panel-2', 'panel-hover', 'accent-soft'];
/** Colors that are hard to read somewhere: very pale, very dark, very bright, and gray. */
const CHOSEN = ['#fffbcc', '#ffff00', '#ffffff', '#000000', '#0a0a0a', '#00ff00', '#ff00ff', '#808080', '#2252a8', '#b3262e', '#2d5a3d', '#b34700'];
const TABS = ['people', 'updates', 'newsletters', 'promotions'].map((tab) => `tab-${tab}`);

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
