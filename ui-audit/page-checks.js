// Runs inside the page. Measures what is on screen and returns findings, without knowing any of the app's class names.
// `window.__uiAudit(limits)` returns [{ rule, where, text, detail, box }].
//
// An element that breaks a rule on purpose carries data-ui-ok="rule-id: reason". The reason is required, and the
// report lists every one that was used.
(() => {
  const px = (v) => parseFloat(v) || 0;
  const cs = (el) => getComputedStyle(el);
  const rect = (el) => el.getBoundingClientRect();
  const round = (n) => Math.round(n * 10) / 10;
  const CONTROL =
    'button, a[href], input:not([type=hidden]), select, textarea, summary, [role=button], [role=tab], [role=menuitem], [role=menuitemcheckbox], [role=menuitemradio], [role=checkbox], [role=switch], [role=radio], [role=option], [role=slider], [role=link]';
  const POPUP = '[role=menu], [role=dialog], [role=alertdialog], dialog, [role=tooltip], [popover]';

  // Colors ------------------------------------------------------------------------------------------------------------

  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 1;
  const ink = canvas.getContext('2d', { willReadFrequently: true });
  const colors = new Map();
  /** Any CSS color as red, green, blue, and how solid it is, from 0 to 1. */
  function rgba(value) {
    if (!colors.has(value)) {
      ink.clearRect(0, 0, 1, 1);
      ink.fillStyle = '#000';
      ink.fillStyle = value;
      ink.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = ink.getImageData(0, 0, 1, 1).data;
      colors.set(value, [r, g, b, a / 255]);
    }
    return colors.get(value);
  }
  const over = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
  const channel = (v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  const light = (c) => 0.2126 * channel(c[0]) + 0.7152 * channel(c[1]) + 0.0722 * channel(c[2]);
  const contrast = (a, b) => (Math.max(light(a), light(b)) + 0.05) / (Math.min(light(a), light(b)) + 0.05);
  /** The solid color behind an element, or null when a picture or gradient is in the way. */
  function behind(el) {
    const layers = [];
    for (let e = el; e; e = e.parentElement) {
      const s = cs(e);
      if (s.backgroundImage !== 'none') return null;
      const c = rgba(s.backgroundColor);
      if (c[3] > 0) layers.push(c);
      if (c[3] >= 0.99) break;
    }
    return layers.reverse().reduce((under, top) => over(top, under), rgba(cs(document.documentElement).colorScheme.includes('dark') ? '#121212' : '#fff'));
  }
  function opacity(el) {
    let o = 1;
    for (let e = el; e; e = e.parentElement) o *= parseFloat(cs(e).opacity);
    return o;
  }

  // What is on screen -------------------------------------------------------------------------------------------------

  const inter = (a, b) => ({ left: Math.max(a.left, b.left), top: Math.max(a.top, b.top), right: Math.min(a.right, b.right), bottom: Math.min(a.bottom, b.bottom) });
  const area = (r) => Math.max(0, r.right - r.left) * Math.max(0, r.bottom - r.top);
  const clips = (v) => v !== 'visible';
  const scrolls = (v) => v === 'auto' || v === 'scroll';
  const inside = (el) => {
    const r = rect(el);
    const left = r.left + el.clientLeft;
    const top = r.top + el.clientTop;
    return { left, top, right: left + (el.clientWidth || r.width), bottom: top + (el.clientHeight || r.height) };
  };
  /** Text that only a screen reader meets, such as "Unread" beside a dot. */
  const forReaders = (el) => {
    for (let e = el; e && e !== document.body; e = e.parentElement) {
      const r = rect(e);
      if (r.width <= 1.5 && r.height <= 1.5 && clips(cs(e).overflowX)) return true;
    }
    return false;
  };
  /** The part of the window where an element can show, after every box around it has cut it. */
  function window_(el) {
    let view = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
    let position = cs(el).position;
    for (let e = el.parentElement; e && e !== document.documentElement; e = e.parentElement) {
      if (position === 'fixed') break;
      const s = cs(e);
      if (position === 'absolute' && s.position === 'static') continue;
      if (clips(s.overflowX) || clips(s.overflowY)) view = inter(view, inside(e));
      position = s.position;
    }
    return view;
  }
  const covered = (el, box) => {
    const x = (box.left + box.right) / 2;
    const y = (box.top + box.bottom) / 2;
    const hit = document.elementFromPoint(x, y);
    return hit !== null && !el.contains(hit) && !hit.contains(el) && !hit.closest('label')?.contains(el);
  };

  /** Whether something solid lies between two texts at a spot, so only the upper one shows. */
  function hidden(a, b, spot) {
    const stack = document.elementsFromPoint((spot.left + spot.right) / 2, (spot.top + spot.bottom) / 2);
    const lower = stack.indexOf(a) > stack.indexOf(b) ? a : b;
    if (!stack.includes(a) || !stack.includes(b)) return true;
    return stack.slice(0, stack.indexOf(lower)).some((el) => !el.contains(lower) && rgba(cs(el).backgroundColor)[3] > 0.95);
  }

  function where(el) {
    const parts = [];
    for (let e = el; e && e !== document.body && parts.length < 4; e = e.parentElement) {
      const role = e.getAttribute('role');
      const name = typeof e.className === 'string' && e.className.trim() ? `.${e.className.trim().split(/\s+/)[0]}` : '';
      parts.unshift(`${e.tagName.toLowerCase()}${name}${role ? `[${role}]` : ''}`);
    }
    return parts.join(' > ');
  }

  window.__uiAudit = (limits) => {
    const found = [];
    const excused = [];
    const seen = new Set();
    function add(rule, el, detail, text = '') {
      const marked = el.closest(`[data-ui-ok*="${rule}:"]`);
      if (marked) {
        const reason = marked.dataset.uiOk.split(';').find((part) => part.trim().startsWith(`${rule}:`))?.split(':').slice(1).join(':').trim();
        if (reason) return void excused.push({ rule, where: where(marked), reason });
      }
      const key = `${rule}|${where(el)}|${detail.replace(/[\d.]+/g, '#')}`;
      if (seen.has(key)) return;
      seen.add(key);
      const r = rect(el);
      found.push({ rule, where: where(el), text: text.slice(0, 80), detail, box: [r.left, r.top, r.width, r.height].map(Math.round) });
    }

    const all = [...document.body.querySelectorAll('*')].filter((el) => {
      if (/^(SCRIPT|STYLE|TEMPLATE|NOSCRIPT)$/.test(el.tagName)) return false;
      const r = rect(el);
      return r.width > 0 && r.height > 0 && el.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && area(inter(r, window_(el))) > 0 && !forReaders(el);
    });
    const shown = new Set(all);

    // Each run of text with its lines, and the top and bottom of its real ink.
    const texts = [];
    const pen = document.createElement('canvas').getContext('2d');
    const range = document.createRange();
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let node = walk.nextNode(); node; node = walk.nextNode()) {
      const el = node.parentElement;
      if (!shown.has(el) || !node.data.trim() || el.closest('svg, select')) continue;
      range.selectNodeContents(node);
      const lines = [...range.getClientRects()].filter((r) => r.width > 0.5 && r.height > 0.5);
      if (!lines.length) continue;
      const s = cs(el);
      const words = node.data.replace(/\s+/g, ' ').trim();
      const cased = s.textTransform === 'uppercase' ? words.toUpperCase() : words;
      pen.font = `${s.fontStyle} ${s.fontWeight} ${s.fontSize} ${s.fontFamily}`;
      const m = pen.measureText(cased);
      const caps = pen.measureText('H');
      const line = lines[0];
      const last = lines.at(-1);
      const base = (r) => r.top + (r.height * m.fontBoundingBoxAscent) / (m.fontBoundingBoxAscent + m.fontBoundingBoxDescent);
      texts.push({
        el,
        text: words,
        lines,
        size: px(s.fontSize),
        left: Math.min(...lines.map((r) => r.left)),
        right: Math.max(...lines.map((r) => r.right)),
        inkTop: base(line) - m.actualBoundingBoxAscent,
        inkBottom: base(last) + m.actualBoundingBoxDescent,
        middle: base(line) - caps.actualBoundingBoxAscent / 2,
        low: base(line) - pen.measureText('x').actualBoundingBoxAscent / 2,
        isWord: /[\p{L}\p{N}]/u.test(words),
      });
    }

    // Sideways scrolling and things past the window's edge --------------------------------------------------------------

    const root = document.documentElement;
    if (root.scrollWidth > root.clientWidth + 1) add('scroll-sideways', document.body, `The window scrolls sideways: ${root.scrollWidth} px of content in ${root.clientWidth} px.`);
    for (const el of all) {
      const s = cs(el);
      if (!scrolls(s.overflowX) || el.scrollWidth <= el.clientWidth + 1 || el.matches('pre, textarea, input')) continue;
      add('scroll-sideways', el, `Scrolls sideways: ${el.scrollWidth} px of content in ${el.clientWidth} px.${s.scrollbarWidth === 'none' ? ' Its scroll bar is hidden, so nothing shows that there is more.' : ''}`);
    }
    for (const el of all) {
      if (!el.matches(POPUP)) continue;
      const r = rect(el);
      const past = { left: -r.left, top: -r.top, right: r.right - innerWidth, bottom: r.bottom - innerHeight };
      for (const [side, by] of Object.entries(past)) if (by > 1) add('popup-inside', el, `Runs ${round(by)} px past the ${side} edge of the window.`, el.getAttribute('aria-label') ?? '');
    }
    for (const el of all) {
      if (!el.matches(CONTROL) || el.closest('[role=listbox], [role=grid], [role=tree]')) continue;
      const r = rect(el);
      let scroller = false;
      for (let e = el.parentElement; e; e = e.parentElement) if (scrolls(cs(e).overflowY) || scrolls(cs(e).overflowX)) scroller = true;
      if (scroller) continue;
      const v = inter(r, window_(el));
      if (area(v) < area(r) - Math.max(r.width, r.height)) add('control-cut', el, `Part of this control is cut off: ${round(v.right - v.left)} by ${round(v.bottom - v.top)} px shows of ${round(r.width)} by ${round(r.height)}.`, el.innerText || el.getAttribute('aria-label') || '');
    }

    // Text that is cut, or drawn over other text -------------------------------------------------------------------------

    for (const t of texts) {
      for (let e = t.el, first = true; e && e !== document.body; e = e.parentElement, first = false) {
        const s = cs(e);
        const v = inside(e);
        if (scrolls(s.overflowX) || (scrolls(s.overflowY) && !first)) break;
        const sideways = clips(s.overflowX) && (t.right > v.right + 1 || t.left < v.left - 1);
        const single = t.lines.length === 1;
        const below = clips(s.overflowY) && !scrolls(s.overflowY) && single && t.inkBottom > v.bottom + 0.75 && t.inkTop < v.bottom;
        const above = clips(s.overflowY) && !scrolls(s.overflowY) && single && t.inkTop < v.top - 0.75 && t.inkBottom > v.top;
        const lines = clips(s.overflowY) && !scrolls(s.overflowY) && !single && t.inkBottom > v.bottom + 1 && s.webkitLineClamp === 'none';
        if (below || above) add('text-cut', t.el, `Letters are cut at the ${below ? 'bottom' : 'top'} by ${round(below ? t.inkBottom - v.bottom : v.top - t.inkTop)} px.`, t.text);
        else if (lines) add('text-cut', t.el, 'Lines of text are hidden, and nothing shows that there is more.', t.text);
        if (sideways && s.textOverflow !== 'ellipsis') add('text-cut', t.el, `Text is cut ${round(Math.max(t.right - v.right, v.left - t.left))} px early with no ellipsis.`, t.text);
        if (sideways || below || above || lines) {
          // A row in a list opens to show everything. Anywhere else, the full text needs a tooltip.
          if (sideways && s.textOverflow === 'ellipsis' && !t.el.closest('[role=option], [role=row], [role=treeitem]') && !t.el.closest('[title]')) add('cut-has-tooltip', t.el, 'Text ends in an ellipsis, and no tooltip gives the rest.', t.text);
          if (sideways && s.textOverflow === 'ellipsis' && v.right - v.left < t.size * 3) add('text-cut', t.el, `Only ${round(v.right - v.left)} px is left for this text, too little to read any of it.`, t.text);
          break;
        }
        if (s.position === 'fixed') break;
      }
    }
    const layer = (el) => el.closest(`${POPUP}, [role=listbox]`);
    const words = texts.filter((t) => t.isWord).map((t) => ({ t, view: window_(t.el) })).map(({ t, view }) => ({ ...t, boxes: t.lines.map((l) => inter({ left: l.left, right: l.right, top: l.top + l.height * 0.15, bottom: l.bottom - l.height * 0.15 }, inter(view, t.el === document.body ? view : clips(cs(t.el).overflowX) ? inside(t.el) : view))).filter((b) => area(b) > 0) }));
    words.sort((a, b) => a.left - b.left);
    words.forEach((a, i) => {
      for (let j = i + 1; j < words.length && words[j].left < a.right; j++) {
        const b = words[j];
        if (a.el === b.el || layer(a.el) !== layer(b.el)) continue;
        const hit = a.boxes.flatMap((p) => b.boxes.map((q) => inter(p, q))).find((o) => o.right - o.left > 2 && o.bottom - o.top > 2);
        if (hit && !hidden(a.el, b.el, hit)) add('text-overlap', a.el, `Drawn over "${b.text.slice(0, 40)}".`, a.text);
      }
    });
    for (const t of texts) {
      const bad = /\b(undefined|NaN|null|Invalid Date|lorem ipsum|TODO|FIXME)\b|\[object |\{\{|\$\{/.exec(t.text);
      if (bad && !t.el.closest('[role=option], [role=article], article')) add('placeholder-text', t.el, `Shows "${bad[0]}", which looks like a mistake in the code.`, t.text);
      if (t.isWord && t.size < limits.smallestText - 0.01) add('text-size', t.el, `Text is ${round(t.size)} px. The smallest allowed is ${limits.smallestText} px.`, t.text);
      if (t.isWord && t.size < limits.wholeBelow && Math.abs(t.size - Math.round(t.size)) > 0.01) add('whole-text-size', t.el, `Text is ${t.size.toFixed(2)} px. Whole sizes are sharper.`, t.text);
    }

    // Padding, centering, and alignment ----------------------------------------------------------------------------------

    const paints = (el) => {
      const s = cs(el);
      const parent = el.parentElement;
      const borders = px(s.borderLeftWidth) > 0 && px(s.borderRightWidth) > 0 && rgba(s.borderLeftColor)[3] > 0.05;
      const fill = rgba(s.backgroundColor);
      const same = parent && fill.join() === rgba(cs(parent).backgroundColor).join();
      return borders || (fill[3] > 0.04 && !same) || s.boxShadow !== 'none';
    };
    /** Something drawn on top of the padding, such as the icon in a search box. */
    const drawnOver = (el, from, to) => {
      const r = rect(el);
      return all.some((o) => {
        if (o === el || o.contains(el) || !o.matches('svg, img, button, [role=img]')) return false;
        const q = rect(o);
        return q.left >= from - 1 && q.right <= to + 1 && q.top >= r.top - 1 && q.bottom <= r.bottom + 1;
      });
    };
    const isBar = (el) => {
      const s = cs(el);
      const r = rect(el);
      return s.display.endsWith('flex') && s.flexDirection.startsWith('row') && r.height <= 72 && r.width >= 120;
    };
    for (const el of all) {
      if (el.closest('svg') || el.matches('html, body, br, option')) continue;
      const s = cs(el);
      const r = rect(el);
      if (s.display === 'inline' || s.display === 'contents' || r.width < 12) continue;
      const [l, rt, tp, bt] = [px(s.paddingLeft), px(s.paddingRight), px(s.paddingTop), px(s.paddingBottom)];
      const matters = paints(el) || el.matches(CONTROL) || isBar(el);
      if (!matters) continue;
      const indented = el.matches('ul, ol, [role=treeitem], [aria-level], blockquote, select');
      if (Math.abs(l - rt) > 1 && !indented) {
        const wide = l > rt;
        const gap = wide ? [r.left, r.left + l] : [r.right - rt, r.right];
        if (!drawnOver(el, gap[0], gap[1])) add('padding-sides', el, `Padding is ${round(l)} px on the left and ${round(rt)} px on the right.`, el.innerText?.slice(0, 60) ?? '');
      }
      if (Math.abs(tp - bt) > 1 && (el.matches(CONTROL) || isBar(el)) && !el.matches('textarea')) add('padding-ends', el, `Padding is ${round(tp)} px at the top and ${round(bt)} px at the bottom.`, el.innerText?.slice(0, 60) ?? '');
    }
    // The gap that shows, for controls and badges that wrap their content or center it.
    for (const el of all) {
      if (el.closest('svg') || el.matches('input, select, textarea, [role=option], [role=row]')) continue;
      const s = cs(el);
      const r = rect(el);
      const control = el.matches(CONTROL);
      const badge = !control && paints(el) && r.height <= 32 && r.width <= 160 && px(s.borderTopLeftRadius) > 0;
      if (!control && !badge) continue;
      const own = texts.filter((t) => el.contains(t.el));
      const pictures = [...el.querySelectorAll('svg, img')].filter((p) => shown.has(p)).map(rect);
      if (!own.length && !pictures.length) continue;
      if (own.some((t) => t.lines.length > 1)) continue;
      // Part of it is scrolled out of view, so its content cannot be measured.
      if (area(inter(r, window_(el))) < area(r) - 1) continue;
      const left = Math.min(...own.map((t) => t.left), ...pictures.map((p) => p.left));
      const right = Math.max(...own.map((t) => t.right), ...pictures.map((p) => p.right));
      const [a, b] = [left - r.left, r.right - right];
      const centered = s.textAlign === 'center' || s.justifyContent === 'center' || s.placeContent.startsWith('center');
      const iconOnly = !own.length && pictures.length === 1 && r.width <= 64;
      const wraps = s.display.startsWith('inline') || badge;
      if ((centered || iconOnly || wraps) && paddingSame(s) && a > 0 && b > 0 && Math.abs(a - b) > limits.centerX) add('center-sideways', el, `Content sits ${round(a)} px from the left edge and ${round(b)} px from the right.`, el.innerText || el.getAttribute('aria-label') || '');
      if (r.height <= 64) {
        const mid = (r.top + r.bottom) / 2;
        for (const p of pictures) if (Math.abs((p.top + p.bottom) / 2 - mid) > limits.centerY) add('center-upright', el, `An icon sits ${round(Math.abs((p.top + p.bottom) / 2 - mid))} px ${(p.top + p.bottom) / 2 > mid ? 'below' : 'above'} the middle.`, el.innerText || el.getAttribute('aria-label') || '');
        const rows = new Set(own.map((t) => Math.round(t.middle / 4)));
        const main = own.toSorted((x, y) => y.size - x.size)[0];
        if (main && rows.size <= 2 && r.height < main.size * 3) {
          const off = main.middle - mid;
          if (Math.abs(off) > Math.max(limits.centerY, main.size * 0.1) + 0.5) add('center-upright', el, `Text sits ${round(Math.abs(off))} px ${off > 0 ? 'below' : 'above'} the middle.`, main.text);
        }
      }
    }
    function paddingSame(s) {
      return Math.abs(px(s.paddingLeft) - px(s.paddingRight)) <= 1;
    }
    // Every icon, dot, and letter tile sits level with the words beside it. Its middle may be anywhere from the middle of
    // a capital letter to the middle of a small one. Beside several lines, it follows the first line or the whole block.
    const small = (r) => r.width >= 4 && r.height >= 4 && r.width <= 40 && r.height <= 40;
    const graphics = all.filter((el) => {
      if (el.parentElement.closest('svg') || !small(rect(el))) return false;
      if (el.matches('svg, img, input[type=checkbox], input[type=radio]')) return true;
      return !el.matches(CONTROL) && paints(el) && el.innerText.trim().length <= 1 && !el.querySelector('svg, img');
    });
    const pairs = [];
    for (const el of graphics) {
      if (covered(el, rect(el))) continue;
      const r = rect(el);
      const near = texts
        .filter((t) => !el.contains(t.el) && t.text.length > 1 && el.parentElement.parentElement?.contains(t.el) && !covered(t.el, inter(t.lines[0], window_(t.el))))
        .map((t) => ({ t, line: t.lines[0], gap: Math.max(t.left - r.right, r.left - t.right) }))
        .filter(({ line, gap }) => gap >= -1 && gap <= 24 && line.top < r.bottom && line.bottom > r.top)
        .sort((a, b) => a.gap - b.gap)[0]?.t;
      if (!near) continue;
      const parts = el.matches('svg') ? [...el.querySelectorAll('path, circle, rect, line, polyline, polygon, ellipse')].map(rect).filter((q) => q.width || q.height) : [];
      const drawn = parts.length ? (Math.min(...parts.map((q) => q.top)) + Math.max(...parts.map((q) => q.bottom))) / 2 : (r.top + r.bottom) / 2;
      const block = (near.inkTop + near.inkBottom) / 2;
      const off = (y, slack) => {
        if (near.lines.length > 1 && Math.abs(y - block) <= slack) return 0;
        return y < near.middle - slack ? y - near.middle : y > near.low + slack ? y - near.low : 0;
      };
      pairs.push(round((r.top + r.bottom) / 2 - (near.middle + near.low) / 2));
      const by = off((r.top + r.bottom) / 2, limits.centerY) || off(drawn, limits.centerY + 1);
      if (by) add('icon-in-line', el, `This graphic sits ${round(Math.abs(by))} px too ${by > 0 ? 'low' : 'high'} for the text beside it.`, near.text);
    }
    // Things side by side in one bar share a middle line, and controls in it share a height.
    for (const el of all) {
      if (!isBar(el)) continue;
      const s = cs(el);
      const kids = [...el.children].filter((k) => shown.has(k) && !/absolute|fixed/.test(cs(k).position) && rect(k).height > 4);
      if (kids.length < 2 || s.flexWrap !== 'nowrap') continue;
      const mids = kids.map((k) => (rect(k).top + rect(k).bottom) / 2);
      const ends = kids.map((k) => rect(k).bottom);
      const spread = (list) => Math.max(...list) - Math.min(...list);
      if (spread(mids) > 1.5 && spread(ends) > 1.5 && s.alignItems !== 'baseline' && s.alignItems !== 'last baseline') add('row-aligned', el, `Items side by side are ${round(spread(mids))} px out of line.`, el.innerText?.slice(0, 60) ?? '');
      const controls = kids.filter((k) => k.matches('button, input:not([type=checkbox], [type=radio], [type=range], [type=color]), select') && paints(k));
      if (controls.length > 1 && spread(controls.map((k) => rect(k).height)) > 1) add('same-height', el, `Controls in one row have different heights: ${[...new Set(controls.map((k) => round(rect(k).height)))].join(', ')} px.`, el.innerText?.slice(0, 60) ?? '');
    }
    // Three or more alike in a line: even gaps, and one shared edge.
    for (const el of all) {
      if (el.closest('svg, [role=article], article')) continue;
      const kids = [...el.children].filter((k) => shown.has(k) && !/absolute|fixed|sticky/.test(cs(k).position));
      const groups = Map.groupBy(kids, (k) => `${k.tagName}${k.getAttribute('role') ?? ''}`);
      for (const group of groups.values()) {
        if (group.length < 3) continue;
        const boxes = group.map(rect);
        const across = boxes.every((b, i) => !i || b.left >= boxes[i - 1].right - 1);
        const down = boxes.every((b, i) => !i || b.top >= boxes[i - 1].bottom - 1);
        const gaps = [];
        boxes.forEach((b, i) => {
          if (i && group[i].previousElementSibling === group[i - 1]) gaps.push(across ? b.left - boxes[i - 1].right : b.top - boxes[i - 1].bottom);
        });
        const plain = group.every((k) => k.matches(CONTROL) || k.matches('li, label'));
        if ((across || down) && plain && gaps.length > 1 && Math.max(...gaps) - Math.min(...gaps) > 1) add('even-gaps', el, `Gaps between items alike run from ${round(Math.min(...gaps))} to ${round(Math.max(...gaps))} px.`, el.innerText?.slice(0, 60) ?? '');
        if (down && !across) {
          const lefts = boxes.map((b) => b.left);
          const off = Math.max(...lefts) - Math.min(...lefts);
          if (off > 0.75 && off < 6) add('shared-edge', el, `Left edges of items in a column are ${round(off)} px apart, which looks like a mistake.`, el.innerText?.slice(0, 60) ?? '');
        }
      }
    }
    for (const el of all) {
      if (!el.matches('dialog:modal, [role=dialog][aria-modal=true], [role=alertdialog]')) continue;
      const r = rect(el);
      const off = (r.left + r.right) / 2 - innerWidth / 2;
      if (Math.abs(off) > 1) add('dialog-centered', el, `The dialog sits ${round(Math.abs(off))} px to the ${off > 0 ? 'right' : 'left'} of the middle.`);
    }

    // Sizes to click, contrast, and pictures -----------------------------------------------------------------------------

    const targets = all.filter((el) => el.matches(CONTROL) && !el.parentElement.closest('button, a[href], [role=option], [role=menuitem], [role=tab]'));
    const target = (el) => (el.matches('input[type=checkbox], input[type=radio]') && el.closest('label')) || el;
    for (const el of targets) {
      const r = rect(target(el));
      if (r.width >= limits.target - 0.1 && r.height >= limits.target - 0.1) continue;
      const inSentence = el.tagName === 'A' && cs(el).display === 'inline' && [...el.parentElement.childNodes].some((n) => n.nodeType === 3 && /\p{L}/u.test(n.data));
      if (!inSentence) add('target-size', el, `${round(r.width)} by ${round(r.height)} px to click. The smallest allowed is ${limits.target} by ${limits.target}.`, el.innerText || el.getAttribute('aria-label') || '');
    }
    // A click has to work on the whole face of a control: in the middle, and near each corner of the part that shows.
    // The open list of a search or choice box covers what is under it on purpose, and so does a menu or dialog.
    const lists = [...document.querySelectorAll('[role=combobox][aria-expanded=true][aria-controls]')].map((box) => document.getElementById(box.getAttribute('aria-controls'))?.parentElement).filter((list) => list && !list.querySelector('main'));
    // What is open on top may cover the page, and not its own controls.
    const onTop = (over, el) => {
      const popup = over.closest(POPUP);
      return (popup && !popup.contains(el)) || lists.some((list) => list.contains(over) && !list.contains(el));
    };
    // The edge between two panes can be caught a few pixels inside each one, but the line itself lies over nothing.
    const besideEdge = (over, [x, y]) => {
      const edge = over.closest('[role=separator]');
      if (!edge) return false;
      const r = rect(edge);
      const away = Math.max(r.left - x, x - r.right, r.top - y, y - r.bottom);
      return away > 0 && away <= 6;
    };
    for (const el of targets) {
      const r = inter(rect(el), window_(el));
      if (r.right - r.left < 12 || r.bottom - r.top < 12 || cs(el).display === 'inline' || cs(el).pointerEvents === 'none') continue;
      const spots = [[(r.left + r.right) / 2, (r.top + r.bottom) / 2], ...[r.left + 5, r.right - 5].flatMap((x) => [r.top + 5, r.bottom - 5].map((y) => [x, y]))];
      const label = el.closest('label') ?? el.labels?.[0];
      const over = spots
        .map((spot) => [document.elementFromPoint(...spot), spot])
        .find(([hit, spot]) => hit && !el.contains(hit) && !hit.contains(el) && !label?.contains(hit) && !besideEdge(hit, spot) && !onTop(hit, el))?.[0];
      if (over) add('control-covered', el, `Part of this is under "${where(over)}", so a click there misses.`, el.innerText || el.getAttribute('aria-label') || '');
    }
    const disabled = (el) => el.closest(':disabled, [aria-disabled=true]');
    const readable = (el, color, size, weight, text) => {
      const back = behind(el);
      if (!back) return;
      const c = rgba(color).slice();
      c[3] *= opacity(el);
      if (c[3] < 0.02) return;
      const large = size >= 24 || (size >= 18.66 && weight >= 700);
      const need = disabled(el) ? limits.contrastOff : large ? limits.contrastLarge : limits.contrastText;
      const got = contrast(over(c, back), back);
      if (got < need - 0.005) add('contrast-text', el, `Contrast is ${got.toFixed(2)} to 1, and it needs ${need}.`, text);
    };
    for (const t of texts) if (!covered(t.el, inter(t.lines[0], window_(t.el)))) readable(t.el, cs(t.el).color, t.size, +cs(t.el).fontWeight, t.text);
    for (const el of all) {
      if (el.matches('input, textarea') && el.placeholder && !el.value) {
        const s = getComputedStyle(el, '::placeholder');
        readable(el, s.color, px(s.fontSize), +s.fontWeight, el.placeholder);
      }
      if (el.matches('input:not([type=checkbox], [type=radio], [type=range], [type=color], [type=hidden]), textarea, select') && !disabled(el)) {
        const s = cs(el);
        const out = behind(el.parentElement);
        if (out) {
          const line = px(s.borderTopWidth) > 0 ? contrast(over(rgba(s.borderTopColor), out), out) : 1;
          const fill = contrast(behind(el) ?? out, out);
          if (Math.max(line, fill) < limits.contrastLarge) add('contrast-control', el, `The box's edge has a contrast of ${Math.max(line, fill).toFixed(2)} to 1, and it needs ${limits.contrastLarge}.`, el.getAttribute('aria-label') ?? el.placeholder);
        }
      }
      if (el.matches('svg') && !disabled(el) && el.closest('button, a[href], [role=button], [role=tab]') && !texts.some((t) => el.closest('button, a[href], [role=button], [role=tab]').contains(t.el))) {
        const back = behind(el.parentElement);
        const shape = el.querySelector('path, circle, rect, line, polyline, polygon') ?? el;
        const s = cs(shape);
        const paint = [s.stroke, s.fill].filter((v) => v && v !== 'none').map((v) => rgba(v)).find((c) => c[3] > 0.1);
        if (back && paint) {
          const c = paint.slice();
          c[3] *= opacity(el);
          const got = contrast(over(c, back), back);
          if (got < limits.contrastLarge) add('contrast-control', el, `The icon has a contrast of ${got.toFixed(2)} to 1, and it needs ${limits.contrastLarge}.`, el.closest('button, a[href], [role=button], [role=tab]').getAttribute('aria-label') ?? '');
        }
      }
      if (el.matches('img') && el.complete && !el.naturalWidth) add('picture-loads', el, 'This picture did not load.', el.alt);
    }
    for (const row of all) {
      if (!row.matches('[role=option]')) continue;
      const inner = row.querySelector('a[href], button, input, select, textarea, [tabindex="0"]');
      if (inner) add('option-is-plain', inner, 'A control sits inside a list option, where screen readers cannot reach it.');
    }
    return { found, excused, counts: { elements: all.length, texts: texts.length, pairs: pairs.length, farthest: Math.max(0, ...pairs.map(Math.abs)) } };
  };
})();
