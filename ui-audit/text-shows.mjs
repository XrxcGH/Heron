// Finds text that is on the page but not in the picture, such as text painted in the color behind it. Contrast themes
// change colors after the page has set them, so only the pixels tell the truth.

/** The text that cannot be seen, as [{ detail, where, text, box }]. */
export async function hiddenText(page) {
  const lines = await page.evaluate(textLines);
  if (!lines.length) return [];
  const picture = (await page.screenshot({ scale: 'css' })).toString('base64');
  const shares = await page.evaluate(oneColorShares, [picture, lines.map((l) => l.box)]);
  return lines.filter((_, i) => shares[i] > 0.985).map((l) => ({ ...l, detail: 'The text here cannot be seen: its place in the picture is one flat color.' }));
}

/** Every line of text that is in view with nothing over it. */
function textLines() {
  const out = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node.data.trim();
    const el = node.parentElement;
    if (!/[\p{L}\p{N}]/u.test(text) || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const range = document.createRange();
    range.selectNodeContents(node);
    for (const r of range.getClientRects()) {
      // The part that no scrolling or cutting box hides.
      let [left, top, right, bottom] = [Math.max(0, r.left), Math.max(0, r.top), Math.min(innerWidth, r.right), Math.min(innerHeight, r.bottom)];
      for (let up = el; up; up = up.parentElement) {
        if (getComputedStyle(up).overflow === 'visible') continue;
        const o = up.getBoundingClientRect();
        [left, top, right, bottom] = [Math.max(left, o.left), Math.max(top, o.top), Math.min(right, o.right), Math.min(bottom, o.bottom)];
      }
      if (right - left < 6 || bottom - top < r.height * 0.9) continue;
      const over = document.elementFromPoint((left + right) / 2, (top + bottom) / 2);
      if (!over || !(over === el || el.contains(over) || over.contains(el))) continue;
      out.push({ where: `${el.tagName.toLowerCase()}${el.className && typeof el.className === 'string' ? `.${el.className.split(' ')[0]}` : ''}`, text: text.slice(0, 40), box: [left, top, right - left, bottom - top].map(Math.round) });
    }
  }
  return out;
}

/** For each box, how much of it is its most common color. */
async function oneColorShares([picture, boxes]) {
  const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${picture}`)).blob());
  const pen = new OffscreenCanvas(bitmap.width, bitmap.height).getContext('2d');
  pen.drawImage(bitmap, 0, 0);
  return boxes.map(([x, y, w, h]) => {
    // One pixel in from the edge, so the edge of a plate behind the text does not count.
    const { data } = pen.getImageData(x + 1, y + 1, Math.max(1, w - 2), Math.max(1, h - 2));
    const seen = new Map();
    for (let i = 0; i < data.length; i += 4) {
      const color = (data[i] << 16) | (data[i + 1] << 8) | data[i + 2];
      seen.set(color, (seen.get(color) ?? 0) + 1);
    }
    return Math.max(...seen.values()) / (data.length / 4);
  });
}
