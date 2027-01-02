// Find in the text that the page draws itself. A message in a frame is searched by its own script, frame.js.

/** Each paragraph marked `data-find` holds one piece of text. */
export function matches(root: Element, words: string): Range[] {
  if (!words.trim()) return [];
  const pattern = new RegExp(words.trim().replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\s+/g, '\\s+'), 'giu');
  return [...root.querySelectorAll('[data-find]')].flatMap(({ firstChild }) => {
    if (!(firstChild instanceof Text)) return [];
    return [...firstChild.data.matchAll(pattern)].map((match) => {
      const range = document.createRange();
      range.setStart(firstChild, match.index);
      range.setEnd(firstChild, match.index + match[0].length);
      return range;
    });
  });
}

/** Marks these places, beside what others marked under the same name. Returns how to stop. */
export function mark(name: 'heron-find' | 'heron-current', ranges: Range[]): () => void {
  let all = CSS.highlights.get(name);
  if (!all) {
    CSS.highlights.set(name, (all = new Highlight()));
    // The one in use lies over the others.
    all.priority = name === 'heron-current' ? 1 : 0;
  }
  for (const range of ranges) all.add(range);
  return () => {
    for (const range of ranges) all.delete(range);
  };
}

/** Scrolls the conversation so that the place `down` pixels below the top of `element` is in view. */
export function bringIntoView(element: Element, down: number): void {
  const scroller = element.closest('.reading-scroll');
  if (!scroller) return;
  const at = element.getBoundingClientRect().top + down - scroller.getBoundingClientRect().top;
  if (at < 0 || at > scroller.clientHeight - 40) scroller.scrollTop += at - scroller.clientHeight / 3;
}
