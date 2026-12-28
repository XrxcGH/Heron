/** The least space between a menu and the edge of the window. */
const MARGIN = 4;
/** A menu moves up, over what opened it, rather than get shorter than this. */
const LEAST_HEIGHT = 200;

/** Moves an open menu sideways, and makes it scroll, when it would run past an edge of the window. */
export function keepInside(menu: HTMLElement): void {
  menu.style.translate = '';
  menu.style.maxHeight = '';
  const { left, right, top, height } = menu.getBoundingClientRect();
  const drawn = Math.min(height, Math.max(innerHeight - MARGIN - top, LEAST_HEIGHT));
  const x = Math.max(MARGIN - left, Math.min(0, innerWidth - MARGIN - right));
  const y = Math.min(0, innerHeight - MARGIN - top - drawn);
  menu.style.translate = `${x}px ${y}px`;
  if (drawn < height) menu.style.maxHeight = `${drawn}px`;
}
