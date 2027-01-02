/** How the app looks now. A message without colors of its own follows it. */
export type Look = { dark: boolean; accent: string; /** How large text is. 1 is the ordinary size. */ scale: number };

/** A message that is ready to show. */
export type Shown = {
  id: number;
  /** Where its frame is. */
  address: string;
  /** The only link addresses that the frame may report. */
  links: string[];
  /** Whether pictures from the internet are left out. */
  waiting: boolean;
  /** Whether it has no look of its own, so it follows the app. */
  plain: boolean;
  /** Whether its design is left out, because that is too large or takes too long. */
  simple: boolean;
  /** The positions of the attachments that show as pictures in the text. */
  inside: number[];
};

/** A link that needs an answer before it opens, or that Heron cannot open yet. */
export type LinkQuestion = {
  address: string;
  /** The other site that its text names. */
  names: string | null;
  /** It is not in the message as Heron checked it, so it never opens. */
  unknown: boolean;
};

/** The part of the app that cleans messages. A plain browser, as in tests, does not have it. */
export interface Frames {
  /** A message as it was sent, or a stored one by its id. */
  show(message: string | { id: string }, look: Look, pictures: boolean): Promise<Shown>;
  hide(id: number): void;
  open(address: string): void;
  /** Calls back when a link was used that needs an answer. Returns how to stop. */
  onQuestion(ask: (question: LinkQuestion) => void): () => void;
}

/** An address to show in little room. The site is always whole, because its end says who it belongs to. */
export function shortAddress(address: string): string {
  const site = /^[a-z]+:\/\/[^/?#]*/.exec(address)?.[0].length ?? 0;
  return address.length > site + 100 ? `${address.slice(0, site + 100)}\u2026` : address;
}

/** Taller than this, a message scrolls inside its frame. */
export const TALLEST = 50_000;

/** No more places than this are found in one message. The same number as in frame.js. */
const MOST_FOUND = 1000;

/** The keys that a frame passes on: Escape, the refresh key, Ctrl+F, and the three of zoom. */
const KEYS = ['back', 'check', 'find', 'in', 'out', 'actual'] as const;
export type Key = (typeof KEYS)[number];

type Report = { height: number } | { link: string | null } | { key: Key } | { found: number } | { at: number };

/** What a frame reported, or null if it is not something that a frame of ours says. */
export function readReport(data: unknown, links: string[]): Report | null {
  if (typeof data !== 'object' || data === null) return null;
  const { height, link, key, found, at } = data as Record<string, unknown>;
  if (typeof height === 'number' && height >= 0 && height < Infinity) return { height: Math.min(Math.ceil(height), TALLEST) };
  if (KEYS.includes(key as Key)) return { key: key as Key };
  if (typeof found === 'number' && Number.isInteger(found) && found >= 0 && found <= MOST_FOUND) return { found };
  if (typeof at === 'number' && at >= 0 && at <= TALLEST) return { at };
  if (link === null || (typeof link === 'string' && links.includes(link))) return { link };
  return null;
}
