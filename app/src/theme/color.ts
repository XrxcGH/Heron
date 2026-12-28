// Works out readable colors from any color a person chooses.

type Rgb = [number, number, number];

export const isColor = (value: unknown): value is string => typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value);

const parse = (hex: string): Rgb => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16)) as Rgb;
const format = (rgb: Rgb) => `#${rgb.map((c) => Math.round(c).toString(16).padStart(2, '0')).join('')}`;

/** `amount` of `b` over `a`, from 0 to 1. */
export function mix(a: string, b: string, amount: number): string {
  const [from, to] = [parse(a), parse(b)];
  return format(from.map((c, i) => c + (to[i]! - c) * amount) as Rgb);
}

function luminance(hex: string): number {
  const [r, g, b] = parse(hex).map((c) => {
    const v = c / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  }) as Rgb;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function contrast(a: string, b: string): number {
  const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y) as [number, number];
  return (high + 0.05) / (low + 0.05);
}

/** The same hue and saturation, `amount` (0 to 1) of the way to white or to black. */
function shade(color: string, amount: number, lighter: boolean): string {
  const rgb = parse(color).map((c) => c / 255) as Rgb;
  const [low, high] = [Math.min(...rgb), Math.max(...rgb)];
  const from = (low + high) / 2;
  const to = from + ((lighter ? 1 : 0) - from) * amount;
  const room = (lightness: number) => 1 - Math.abs(2 * lightness - 1);
  // A color that is almost white or black has almost no hue. Without a limit, it would turn into a vivid one.
  const scale = room(from) === 0 ? 0 : Math.min(room(to) / room(from), 5);
  return format(rgb.map((c) => Math.min(1, Math.max(0, to + (c - from) * scale)) * 255) as Rgb);
}

/** The nearest shade of `color` that reaches `least` to 1 on every one of `surfaces`. It moves toward the side `ink` is on. */
export function readable(color: string, surfaces: string[], ink: string, least: number): string {
  const lighter = luminance(ink) > luminance(surfaces[0]!);
  for (let step = 0; step < 100; step++) {
    const candidate = shade(color, step / 100, lighter);
    if (surfaces.every((surface) => contrast(candidate, surface) >= least)) return candidate;
  }
  return ink;
}

/** The accent Heron starts with. Where it is too dark to read, the text color takes its place. */
export const INK = '#333333';

/** The accents to choose from. None looks like an inbox tab, a default account color, or a warning, in either mode. */
export const ACCENTS: [string, string][] = [
  ['Ink', INK],
  ['Bill orange', '#b35e00'],
  ['Postbox red', '#e4002c'],
  ['Plum', '#481848'],
  ['Rose', '#d6008f'],
  ['Straw', '#867235'],
  ['Sage', '#4a7f6a'],
  ['Airmail blue', '#007cae'],
];

export type ModeColors = { panel: string; ink: string; muted: string; on: string };

/** The accent family: the color itself, a stronger one, a soft surface, and what goes on top of the color. */
export function accentColors(chosen: string, { panel, ink, muted, on }: ModeColors) {
  const nearest = readable(chosen, [panel], ink, 4.6);
  const accent = chosen === INK && nearest !== chosen ? ink : nearest;
  // As strong as it can be while muted text, the faintest there is, still reads on it.
  let amount = 0.2;
  while (amount > 0 && contrast(muted, mix(panel, accent, amount)) < 4.6) amount -= 0.01;
  const soft = mix(panel, accent, Math.max(amount, 0));
  return { accent, strong: mix(accent, ink, 0.3), soft, on: contrast(on, accent) >= 4.5 ? on : panel };
}
