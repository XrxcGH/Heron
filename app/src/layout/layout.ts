// The arrangement of the main window: which panes show, in what order, and how big they are. Plain functions, so the
// rules can be tested without a window.

export const PANES = ['nav', 'list', 'reading'] as const;
export type PaneId = (typeof PANES)[number];
export type SizeKey = 'nav' | 'reading' | 'readingHeight';

export type Layout = {
  /** Left to right. With the reading pane at the bottom, list and reading go top to bottom. */
  order: PaneId[];
  /** The folders, the list, or both. Hiding the reading pane is the same as the Gmail-style view. */
  hidden: PaneId[];
  reading: 'right' | 'bottom';
  sizes: Record<SizeKey, number>;
  /** `single` is the Gmail-style view, where a message takes the place of the list. */
  view: 'panes' | 'single';
};

export const LIST_MIN = 240;
/** Heights are for the default text size, and grow with it. */
export const LIST_MIN_HEIGHT = 182;
export const SIZE_LIMITS: Record<SizeKey, { min: number; max: number }> = {
  nav: { min: 180, max: 420 },
  reading: { min: 280, max: 2400 },
  /** Room for the subject, the actions, and a line of the message. */
  readingHeight: { min: 240, max: 1600 },
};

export const DEFAULT_LAYOUT: Layout = {
  order: ['nav', 'list', 'reading'],
  hidden: [],
  reading: 'right',
  sizes: { nav: 224, reading: 550, readingHeight: 380 },
  view: 'panes',
};

const isPane = (value: unknown): value is PaneId => PANES.includes(value as PaneId);
const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), Math.max(min, max));
const clampSize = (key: SizeKey, px: number) => clamp(Math.round(px), SIZE_LIMITS[key].min, SIZE_LIMITS[key].max);

/** Reads a stored layout. Each part that is missing or wrong falls back to its default. */
export function parseLayout(value: unknown): Layout {
  if (typeof value !== 'object' || value === null) return DEFAULT_LAYOUT;
  const v = value as Record<string, unknown>;
  const order = Array.isArray(v.order) ? v.order.filter(isPane) : [];
  const hidden = Array.isArray(v.hidden) ? (['nav', 'list'] as const).filter((id) => (v.hidden as unknown[]).includes(id)) : [];
  const stored = (typeof v.sizes === 'object' && v.sizes !== null ? v.sizes : {}) as Record<string, unknown>;
  const size = (key: SizeKey) => {
    const px = stored[key];
    return typeof px === 'number' && Number.isFinite(px) ? clampSize(key, px) : DEFAULT_LAYOUT.sizes[key];
  };
  return {
    order: order.length === PANES.length && new Set(order).size === PANES.length ? order : DEFAULT_LAYOUT.order,
    hidden,
    reading: v.reading === 'bottom' ? 'bottom' : 'right',
    sizes: { nav: size('nav'), reading: size('reading'), readingHeight: size('readingHeight') },
    // An older build stored a hidden reading pane instead. A view that is stored since then wins.
    view: v.view === 'single' || (v.view === undefined && Array.isArray(v.hidden) && v.hidden.includes('reading')) ? 'single' : 'panes',
  };
}

/** What is drawn, from left to right. When stacked, the list and the reading pane share a column, from top to bottom. */
export type Arrangement = { panes: PaneId[]; stacked: boolean; single: boolean };

const isBefore = (layout: Layout, a: PaneId, b: PaneId) => layout.order.indexOf(a) < layout.order.indexOf(b);

export function arrangePanes(layout: Layout, view: Layout['view'], messageOpen: boolean, tight = false, navOpen = false): Arrangement {
  if (tight) return { panes: [navOpen ? 'nav' : messageOpen ? 'reading' : 'list'], stacked: false, single: true };
  const besideNav = (content: PaneId[], anchor: PaneId): PaneId[] =>
    layout.hidden.includes('nav') ? content
    : isBefore(layout, 'nav', anchor) ? ['nav', ...content]
    : [...content, 'nav'];
  if (view === 'single') return { panes: besideNav([messageOpen ? 'reading' : 'list'], 'list'), stacked: false, single: true };
  // At the bottom, the folders keep to the side of the list, which is where they are when it shows.
  if (layout.hidden.includes('list')) return { panes: besideNav(['reading'], layout.reading === 'bottom' ? 'list' : 'reading'), stacked: false, single: false };
  if (layout.reading === 'right') return { panes: layout.order.filter((id) => !layout.hidden.includes(id)), stacked: false, single: false };
  const content: PaneId[] = isBefore(layout, 'list', 'reading') ? ['list', 'reading'] : ['reading', 'list'];
  return { panes: besideNav(content, 'list'), stacked: true, single: false };
}

/** Swaps two panes. The folders move past the list and the reading pane together when those share one place, or one is hidden. */
export function swapPanes(layout: Layout, a: PaneId, b: PaneId, { panes, stacked, single }: Arrangement): Layout {
  if (!stacked && !single && panes.includes('list')) return { ...layout, order: layout.order.map((id) => (id === a ? b : id === b ? a : id)) };
  const content = layout.order.filter((id) => id !== 'nav');
  const movesNav = a === 'nav' || b === 'nav';
  if (!movesNav) content.reverse();
  const navFirst = panes.includes('nav') ? panes[0] === 'nav' : isBefore(layout, 'nav', 'list');
  return { ...layout, order: navFirst !== movesNav ? ['nav', ...content] : [...content, 'nav'] };
}

/** Moves a pane past its neighbor on the screen. At the edge, it returns the same layout. */
export function movePane(layout: Layout, id: PaneId, direction: -1 | 1, drawn: Arrangement): Layout {
  const line = drawn.stacked ? drawn.panes.filter((pane) => pane !== (id === 'nav' ? 'reading' : 'nav')) : drawn.panes;
  const neighbor = line[line.indexOf(id) + direction];
  return line.includes(id) && neighbor ? swapPanes(layout, id, neighbor, drawn) : layout;
}

/** Where the reading pane is in relation to the list. Null when it is before the list, where someone moved it. */
export function readingPlace(layout: Layout): 'right' | 'bottom' | 'off' | null {
  if (layout.view === 'single') return 'off';
  return isBefore(layout, 'reading', 'list') && !layout.hidden.includes('list') ? null : layout.reading;
}

/** Puts the reading pane after the list, at its right or below it. */
export function placeReading(layout: Layout, reading: Layout['reading']): Layout {
  if (readingPlace(layout) === reading) return layout;
  if (layout.hidden.includes('list')) {
    // Only the folders and the reading pane are seen, so the folders stay on the side they are on.
    const navFirst = isBefore(layout, 'nav', layout.view === 'single' || layout.reading === 'bottom' ? 'list' : 'reading');
    return { ...layout, order: navFirst ? ['nav', 'list', 'reading'] : ['list', 'reading', 'nav'], view: 'panes', reading };
  }
  const order = isBefore(layout, 'reading', 'list') ? layout.order.flatMap((id) => (id === 'reading' ? [] : id === 'list' ? [id, 'reading' as const] : [id])) : layout.order;
  return { ...layout, order, view: 'panes', reading };
}

export function togglePane(layout: Layout, id: PaneId): Layout {
  if (id === 'reading') {
    return layout.view === 'single' ? { ...layout, view: 'panes' } : { ...layout, view: 'single', hidden: layout.hidden.filter((pane) => pane !== 'list') };
  }
  return { ...layout, hidden: layout.hidden.includes(id) ? layout.hidden.filter((pane) => pane !== id) : [...layout.hidden, id] };
}

/** The pane that takes the space the others leave. */
const flexible = ({ panes }: Arrangement): PaneId => (panes.includes('list') ? 'list' : panes.includes('reading') ? 'reading' : 'nav');

/** Which way a pane grows when its divider moves toward the end. */
export function growDirection(drawn: Arrangement, id: PaneId): 1 | -1 {
  return drawn.panes.indexOf(id) < drawn.panes.indexOf(flexible(drawn)) ? 1 : -1;
}

/** The CSS `grid-template` for the panes. Each pane has an area with its id, and its divider has one ending in `-line`. */
export function gridTemplate(drawn: Arrangement, sizes: Layout['sizes']): string {
  const fill = 'minmax(0, 1fr)';
  const middle = flexible(drawn);
  const tracks = (panes: PaneId[], px: (id: PaneId) => number) =>
    panes.flatMap((id, index) => {
      const track = { name: id as string, size: id === middle ? fill : `${px(id)}px` };
      const next = panes[index + 1];
      return next ? [track, { name: `${index < panes.indexOf(middle) ? id : next}-line`, size: '1px' }] : [track];
    });
  const columns = tracks(drawn.stacked ? drawn.panes.filter((id) => id !== 'reading') : drawn.panes, (id) => (id === 'nav' ? sizes.nav : sizes.reading));
  const rows = drawn.stacked ? tracks(drawn.panes.filter((id) => id !== 'nav'), () => sizes.readingHeight) : [{ name: middle, size: fill }];
  const areas = rows.map((row) => `"${columns.map(({ name }) => (name === middle ? row.name : name)).join(' ')}" ${row.size}`);
  return `${areas.join(' ')} / ${columns.map(({ size }) => size).join(' ')}`;
}

export function resizePane(layout: Layout, key: SizeKey, px: number): Layout {
  return { ...layout, sizes: { ...layout.sizes, [key]: clampSize(key, px) } };
}

/** `least` and `most` are the limits of each size here. */
export type Fit = Pick<Layout, 'sizes' | 'view'> & { tight: boolean; least: Layout['sizes']; most: Layout['sizes'] };

/**
 * What to draw in a window of this size. Stored sizes stay as they are, so a pane gets its width back when the window
 * grows. When the panes cannot all fit, a message takes the place of the list. When it is `tight`, even the folders do.
 */
export function fitLayout(layout: Layout, width: number, height: number, textScale = 1): Fit {
  const navShown = !layout.hidden.includes('nav');
  const listShown = !layout.hidden.includes('list');
  const beside = layout.reading === 'right';
  const leastList = LIST_MIN * textScale;
  const listMin = listShown ? leastList : 0;
  const { nav, reading, readingHeight } = SIZE_LIMITS;
  const listMinHeight = Math.round(LIST_MIN_HEIGHT * textScale);
  const readingMinHeight = Math.round(readingHeight.min * Math.max(textScale, 1));
  const contentMin = beside ? listMin + reading.min : Math.max(listMin, reading.min);
  const tooNarrow = width < (navShown ? nav.min : 0) + contentMin;
  const tooShort = !beside && listShown && height < listMinHeight + readingMinHeight;
  const tight = navShown && width < nav.min * textScale + leastList;
  const single = layout.view === 'single' || tooNarrow || tooShort || tight;

  const navMax = width - (single ? leastList : contentMin);
  const navWidth = navShown ? clamp(layout.sizes.nav, nav.min, navMax) : 0;
  const least = { nav: nav.min, reading: reading.min, readingHeight: readingMinHeight };
  const most = {
    nav: clamp(navMax, nav.min, nav.max),
    reading: clamp(width - navWidth - listMin, reading.min, reading.max),
    readingHeight: clamp(height - listMinHeight, readingMinHeight, readingHeight.max),
  };
  return {
    view: single ? 'single' : 'panes',
    tight,
    least,
    most,
    sizes: {
      nav: navShown ? navWidth : layout.sizes.nav,
      reading: clamp(layout.sizes.reading, reading.min, most.reading),
      readingHeight: clamp(layout.sizes.readingHeight, readingMinHeight, most.readingHeight),
    },
  };
}
