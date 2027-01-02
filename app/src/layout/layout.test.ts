import { describe, expect, it } from 'vitest';
import { arrangePanes, DEFAULT_LAYOUT as D, fitLayout, gridTemplate, LIST_MIN, movePane, parseLayout, placeReading, readingPlace, resizePane, swapPanes, togglePane, type Layout, type PaneId } from './layout';

const drawn = (layout: Layout, messageOpen = false) => arrangePanes(layout, layout.view, messageOpen);
const move = (layout: Layout, id: PaneId, direction: -1 | 1, messageOpen = false) => movePane(layout, id, direction, drawn(layout, messageOpen));
const BOTTOM: Layout = { ...D, reading: 'bottom' };
const SINGLE: Layout = { ...D, view: 'single' };

describe('moving panes', () => {
  it('changes nothing at the edge', () => {
    expect(move(D, 'nav', -1)).toBe(D);
    expect(move(D, 'reading', 1)).toBe(D);
    expect(move(BOTTOM, 'list', -1)).toBe(BOTTOM);
    expect(move(BOTTOM, 'reading', 1)).toBe(BOTTOM);
    expect(move(BOTTOM, 'nav', -1)).toBe(BOTTOM);
  });
  it('swaps with the neighbor and keeps all three panes', () => {
    expect(move(D, 'nav', 1).order).toEqual(['list', 'nav', 'reading']);
    expect(swapPanes(D, 'nav', 'reading', drawn(D)).order).toEqual(['reading', 'list', 'nav']);
  });
  it('steps over a hidden pane', () => {
    expect(drawn(move(togglePane(D, 'list'), 'nav', 1)).panes).toEqual(['reading', 'nav']);
  });
  it('moves only the folders while the list is hidden', () => {
    for (const layout of [D, BOTTOM]) {
      const moved = togglePane(move(togglePane(layout, 'list'), 'nav', 1), 'list');
      expect(drawn(moved).panes).toEqual(['list', 'reading', 'nav']);
      expect(drawn(togglePane(move(togglePane(moved, 'list'), 'nav', -1), 'list')).panes).toEqual(['nav', 'list', 'reading']);
    }
    // From between the list and the reading pane, too.
    const between: Layout = { ...D, order: ['list', 'nav', 'reading'], hidden: ['list'] };
    expect(drawn(move(between, 'nav', 1)).panes).toEqual(['reading', 'nav']);
  });
  it('keeps the folders on their side when the list hides', () => {
    const layout: Layout = { ...BOTTOM, order: ['list', 'nav', 'reading'] };
    expect(drawn(layout).panes.at(-1)).toBe('nav');
    expect(drawn(togglePane(layout, 'list')).panes.at(-1)).toBe('nav');
  });
  it('puts the reading pane after the list, and leaves the folders on their side', () => {
    expect(placeReading({ ...D, order: ['nav', 'reading', 'list'] }, 'bottom')).toMatchObject({ order: ['nav', 'list', 'reading'], reading: 'bottom' });
    expect(placeReading({ ...D, order: ['reading', 'list', 'nav'] }, 'right').order).toEqual(['list', 'reading', 'nav']);
    expect(placeReading({ ...SINGLE, order: ['list', 'nav', 'reading'] }, 'right')).toMatchObject({ order: ['list', 'nav', 'reading'], view: 'panes' });
    expect([D, BOTTOM, SINGLE, { ...D, order: ['reading', 'nav', 'list'] as PaneId[] }].map(readingPlace)).toEqual(['right', 'bottom', 'off', null]);
  });
  it('leaves the folders on their side when a place is chosen while the list is hidden', () => {
    const layout: Layout = { ...D, order: ['reading', 'nav', 'list'], hidden: ['list'] };
    expect(placeReading(layout, 'right')).toBe(layout);
    for (const from of [layout, { ...layout, reading: 'bottom' as const }, { ...layout, view: 'single' as const }]) {
      for (const place of ['right', 'bottom'] as const) {
        const side = (l: Layout) => drawn(l).panes.indexOf('nav');
        expect(side(placeReading(from, place)), `${from.view} ${from.reading} to ${place}`).toBe(side(from));
      }
    }
  });
  it('keeps the folders on their side when the list and the reading pane swap in a column', () => {
    for (const order of [D.order, ['list', 'nav', 'reading'], ['list', 'reading', 'nav']] as PaneId[][]) {
      const before = { ...BOTTOM, order };
      const side = drawn(before).panes.indexOf('nav');
      const after = move(before, 'list', 1);
      expect(drawn(after).panes.filter((id) => id !== 'nav')).toEqual(['reading', 'list']);
      expect(drawn(after).panes.indexOf('nav')).toBe(side);
    }
  });
  it('moves the folders past everything they are beside', () => {
    expect(drawn(move(BOTTOM, 'nav', 1)).panes).toEqual(['list', 'reading', 'nav']);
    expect(drawn(move(move(BOTTOM, 'nav', 1), 'nav', -1)).panes).toEqual(['nav', 'list', 'reading']);
    for (const messageOpen of [false, true]) {
      const moved = move(SINGLE, 'nav', 1, messageOpen);
      expect(drawn(moved, true).panes).toEqual(['reading', 'nav']);
      expect(drawn(moved, false).panes).toEqual(['list', 'nav']);
    }
  });
});

describe('hiding panes', () => {
  it('never hides both the list and the reading pane', () => {
    expect(togglePane(togglePane(D, 'list'), 'reading')).toEqual(SINGLE);
    expect(drawn(togglePane(D, 'list')).panes).toEqual(['nav', 'reading']);
    expect(parseLayout({ hidden: ['list', 'reading'] })).toMatchObject({ hidden: ['list'], view: 'single' });
    // The old part stays stored, so a view chosen since then has to win.
    expect(parseLayout({ hidden: ['reading'], view: 'panes' })).toMatchObject({ view: 'panes' });
  });
  it('shows a hidden pane again', () => {
    for (const id of ['nav', 'list', 'reading'] as const) expect(togglePane(togglePane(D, id), id)).toEqual(D);
  });
});

describe('the grid', () => {
  const template = (layout: Layout) => gridTemplate(drawn(layout), layout.sizes);
  it('gives the list the space that is left, with a divider beside each other pane', () => {
    expect(template(D)).toBe('"nav nav-line list reading-line reading" minmax(0, 1fr) / 224px 1px minmax(0, 1fr) 1px 550px');
    expect(template({ ...D, order: ['reading', 'nav', 'list'] })).toBe('"reading reading-line nav nav-line list" minmax(0, 1fr) / 550px 1px 224px 1px minmax(0, 1fr)');
  });
  it('stacks the list and the reading pane beside the folders', () => {
    expect(template(BOTTOM)).toBe('"nav nav-line list" minmax(0, 1fr) "nav nav-line reading-line" 1px "nav nav-line reading" 380px / 224px 1px minmax(0, 1fr)');
  });
  it('gives the space to what is left when panes are hidden', () => {
    expect(template(togglePane(D, 'list'))).toBe('"nav nav-line reading" minmax(0, 1fr) / 224px 1px minmax(0, 1fr)');
    expect(template(togglePane(SINGLE, 'nav'))).toBe('"list" minmax(0, 1fr) / minmax(0, 1fr)');
  });
});

describe('sizes', () => {
  it('keeps each pane within its limits', () => {
    expect(resizePane(D, 'nav', 10).sizes.nav).toBe(180);
    expect(resizePane(D, 'nav', 9999).sizes.nav).toBe(420);
    expect(resizePane(D, 'reading', 10).sizes.reading).toBe(280);
  });
  it('leaves the list usable when the window shrinks', () => {
    const wide = resizePane(resizePane(D, 'nav', 420), 'reading', 1200);
    for (const width of [700, 800, 1000, 1280, 1920]) {
      const fit = fitLayout(wide, width, 800);
      expect(fit.view).toBe('panes');
      expect(width - fit.sizes.nav - fit.sizes.reading).toBeGreaterThanOrEqual(LIST_MIN);
    }
  });
  it('leaves the list more room when the text is large', () => {
    const fit = fitLayout(D, 1000, 800, 1.5);
    expect(1000 - fit.sizes.nav - fit.sizes.reading).toBeGreaterThanOrEqual(LIST_MIN * 1.5);
  });
  it('needs more height for the panes when the text is large', () => {
    const small = resizePane(BOTTOM, 'readingHeight', 0);
    expect(fitLayout(small, 1280, 800).sizes.readingHeight).toBe(240);
    expect(fitLayout(small, 1280, 800, 1.5)).toMatchObject({ view: 'panes', sizes: { readingHeight: 360 }, least: { readingHeight: 360 }, most: { readingHeight: 527 } });
    for (const scale of [0.9, 1, 1.1, 1.25, 1.5]) {
      const { least } = fitLayout(small, 1280, 800, scale);
      expect(resizePane(small, 'readingHeight', least.readingHeight).sizes.readingHeight).toBe(least.readingHeight);
    }
    expect(fitLayout(small, 1280, 569, 1.5).view).toBe('single');
    expect(fitLayout(small, 1280, 422).view).toBe('panes');
  });
  it('shows one thing at a time when the panes cannot fit', () => {
    expect(fitLayout(D, 699, 800).view).toBe('single');
    expect(fitLayout({ ...D, reading: 'bottom' }, 1280, 299).view).toBe('single');
    expect(fitLayout(resizePane(D, 'nav', 420), 480, 800).sizes.nav).toBe(240);
  });
  it('shows one thing at a time when the reading pane is hidden', () => {
    expect(fitLayout(togglePane(D, 'reading'), 1280, 800).view).toBe('single');
  });
});

it('shows the folders or the mail, but not both, in a very small window or with large text', () => {
  expect(fitLayout(D, 480, 800).tight).toBe(false);
  expect(fitLayout(D, 480, 800, 1.5).tight).toBe(true);
  expect(fitLayout(D, 320, 640).tight).toBe(true);
  expect(fitLayout(togglePane(D, 'nav'), 320, 640).tight).toBe(false);
  expect(arrangePanes(D, 'single', false, true, false).panes).toEqual(['list']);
  expect(gridTemplate(arrangePanes(D, 'single', false, true, true), D.sizes)).toBe('"nav" minmax(0, 1fr) / minmax(0, 1fr)');
});

describe('stored layouts', () => {
  it('uses the default for anything damaged', () => {
    for (const bad of [null, 7, 'x', [], {}]) expect(parseLayout(bad)).toEqual(D);
    expect(parseLayout({ order: ['nav', 'nav', 'list'] }).order).toEqual(D.order);
    expect(parseLayout({ order: ['nav', 'list'] }).order).toEqual(D.order);
    expect(parseLayout({ sizes: { nav: NaN, reading: '5' } }).sizes).toEqual(D.sizes);
  });
  it('keeps the good parts', () => {
    const kept = parseLayout({ order: ['list', 'reading', 'nav'], reading: 'sideways', sizes: { nav: 300 } });
    expect(kept.order).toEqual(['list', 'reading', 'nav']);
    expect(kept.reading).toBe('right');
    expect(kept.sizes.nav).toBe(300);
  });
});
