import type { ReactNode } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import '../theme/fonts.css';
import '../theme/tokens.css';
import '../theme/marks.css';
import '../theme/base.css';

let root: Root | null = null;

/** Draws in a full-size page, in place of whatever the last test drew. */
export async function render(node: ReactNode): Promise<HTMLElement> {
  unmount();
  const host = document.createElement('div');
  host.id = 'root';
  document.body.append(host);
  root = createRoot(host);
  root.render(node);
  await settle();
  return host;
}

export function unmount(): void {
  root?.unmount();
  root = null;
  document.getElementById('root')?.remove();
}

/** Waits for drawing and for size changes to be seen. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 4; i++) await new Promise((done) => requestAnimationFrame(done));
}
