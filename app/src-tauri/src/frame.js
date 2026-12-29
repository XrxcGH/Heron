const box = document.body.firstElementChild;
const tell = (message) => parent.postMessage(message, '*');
const measure = () => tell({ height: Math.ceil(box.scrollHeight + box.offsetHeight - box.clientHeight) });
new ResizeObserver(measure).observe(box);
measure();
let last = null;
for (const type of ['mouseover', 'mouseout', 'focusin', 'focusout'])
  addEventListener(type, (event) => {
    const leaving = type === 'mouseout' || type === 'focusout';
    const link = leaving ? null : (event.target.closest('a[href]')?.href ?? null);
    if (link !== last) tell({ link: (last = link) });
  });
