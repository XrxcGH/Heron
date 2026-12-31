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
// The app does not hear the keys that are pressed here. It needs only these two.
addEventListener('keydown', (event) => {
  if (event.key === 'Escape') tell({ key: 'back' });
  if (!event.ctrlKey || event.key.toLowerCase() !== 'f') return;
  event.preventDefault();
  tell({ key: 'find' });
});
let last = null;
for (const type of ['mouseover', 'mouseout', 'focusin', 'focusout'])
  addEventListener(type, (event) => {
    const leaving = type === 'mouseout' || type === 'focusout';
    const link = leaving ? null : (event.target.closest('a[href]')?.href ?? null);
    if (link !== last) tell({ link: (last = link) });
  });
