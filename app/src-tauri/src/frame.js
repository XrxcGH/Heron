const page = document.documentElement;
const tell = (message) => parent.postMessage(message, '*');
const box = document.querySelector('heron-box');
// Important, so that no style of the message wins over it.
const atLeast = (px) => box.style.setProperty('min-height', `${px}px`, 'important');
// The whole page, with the space around the message and a scroll bar below it.
const measure = () => {
  // Text can flow out of a part with a height of its own, and the box would cut it off.
  const from = scrollY;
  atLeast(0);
  const more = box.scrollHeight - box.clientHeight;
  if (more > 0) atLeast(box.offsetHeight + more);
  // The page was shorter for a moment, and the browser may have moved it.
  if (scrollY !== from) scrollTo(scrollX, from);
  tell({ height: Math.ceil(page.getBoundingClientRect().height) + innerHeight - page.clientHeight });
};
new ResizeObserver(measure).observe(page);
addEventListener('resize', measure);
// The browser does not observe a frame that is out of view, and a message can start with no height at all.
document.addEventListener('load', measure, true);
document.addEventListener('toggle', measure, true);
measure();
// The app does not hear what is done here. It needs only Escape, the refresh key, Ctrl+F, and the keys and the wheel of zoom.
const zooms = { '+': 'in', '=': 'in', '-': 'out', _: 'out', 0: 'actual' };
addEventListener('keydown', (event) => {
  if (event.key === 'Escape') tell({ key: 'back' });
  // This key looks for new mail, and must not load the page again.
  if (event.key === 'F5') {
    event.preventDefault();
    tell({ key: 'check' });
  }
  if (!event.ctrlKey || event.altKey) return;
  // As in keys.ts: a keyboard for another alphabet gives the letter of the place of the key.
  const other = /[^\x00-\x7f]/.test(event.key) && !/\p{Script=Latin}/u.test(event.key);
  const letter = (other ? event.code.replace('Key', '') : event.key).toLowerCase();
  // A French keyboard needs Shift for 0, so its place counts when the key itself is no other zoom key.
  const key = letter === 'f' ? 'find' : (zooms[event.key] ?? (event.code === 'Digit0' ? 'actual' : undefined));
  if (!key) return;
  event.preventDefault();
  tell({ key });
});
let turned = 0;
addEventListener(
  'wheel',
  (event) => {
    if (!event.ctrlKey) return;
    event.preventDefault();
    // A wheel turns about 100 for each notch, and a touchpad only a few at a time.
    turned += event.deltaY;
    if (Math.abs(turned) < 50) return;
    tell({ key: turned < 0 ? 'in' : 'out' });
    turned = 0;
  },
  { passive: false },
);
// Marks what is looked for, without a change to the message, and says how often it is there. The same limit as in frames.ts.
// shortcut: words that the message splits with a line break or between two blocks are not found, and words that run across two
// blocks are. Keep track of the blocks if people miss this.
const search = (words, show) => {
  CSS.highlights.clear();
  const pieces = [];
  let text = '';
  const walker = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const inside = node.parentElement;
    // What a style hides is not found. Folded quoted text is, and unfolds.
    if (inside.closest('style, script') || (!inside.checkVisibility({ visibilityProperty: true }) && !inside.closest('details:not([open])'))) continue;
    pieces.push([text.length, node]);
    text += node.data;
  }
  const pattern = words.trim().replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\s+/g, '\\s+');
  const found = pattern ? [...text.matchAll(new RegExp(pattern, 'giu'))].slice(0, 1000) : [];
  // The matches come in order, so one walk over the pieces finds where each one starts and ends.
  let reached = 0;
  const pieceAt = (index) => {
    while (reached + 1 < pieces.length && pieces[reached + 1][0] <= index) reached++;
    return pieces[reached];
  };
  const ranges = found.map((match) => {
    const range = document.createRange();
    const [first, from] = pieceAt(match.index);
    const end = match.index + match[0].length;
    const [last, to] = pieceAt(end - 1);
    range.setStart(from, match.index - first);
    range.setEnd(to, end - last);
    return range;
  });
  CSS.highlights.set('heron-find', new Highlight(...ranges));
  tell({ found: ranges.length });
  const range = ranges[show];
  if (!range) return;
  for (let fold = range.startContainer.parentElement.closest('details'); fold; fold = fold.parentElement.closest('details')) fold.open = true;
  const current = new Highlight(range);
  current.priority = 1;
  CSS.highlights.set('heron-current', current);
  // The new height first, so that the app can scroll to the place.
  measure();
  const at = range.getBoundingClientRect();
  if (at.left < 0 || at.right > innerWidth) box.scrollLeft += at.left - innerWidth / 3;
  // shortcut: only a message taller than the app lets a frame be scrolls by itself, and is not followed by the app.
  if (page.scrollHeight > 50000) scrollBy(0, at.top - 100);
  tell({ at: Math.max(0, range.getBoundingClientRect().top) });
};
// The app says how large the message is, and what to find in it. No other window is heard.
addEventListener('message', (event) => {
  if (event.source !== parent) return;
  const { zoom, find, show } = event.data ?? {};
  if (typeof zoom === 'number') {
    // The body, so that the height of the page is still counted as it is drawn. Important, so that no style of the message wins.
    document.body.style.setProperty('zoom', zoom, 'important');
    measure();
  }
  if (typeof find === 'string') search(find, show);
});
let last = null;
for (const type of ['mouseover', 'mouseout', 'focusin', 'focusout'])
  addEventListener(type, (event) => {
    const leaving = type === 'mouseout' || type === 'focusout';
    const link = leaving ? null : (event.target.closest('a[href]')?.href ?? null);
    if (link !== last) tell({ link: (last = link) });
  });
