// Where the app keeps its settings, so that a check can start in any look.
export const SETTINGS_KEY = 'heron.settings';

// The numbers the checks use. The UI checklist explains each one.
export const LIMITS = {
  smallestText: 11, // px, before the user's text size setting
  wholeBelow: 20, // px: smaller text looks blurry at sizes such as 13.5
  target: 24, // px, WCAG 2.2, 2.5.8
  contrastText: 4.5, // WCAG 2.2, 1.4.3
  contrastLarge: 3, // large text, and the edges of controls (1.4.11)
  contrastOff: 3, // unavailable controls: WCAG asks for nothing, but people still need to read them
  centerX: 1.5, // px
  centerY: 1, // px
};

const EXTREME = ['#fff3a0', '#101010', '#ffffff', '#00ff66', '#7a0019'];

/** What to try. `quick` runs on every push, and `full` before every release. */
export function combos(quick) {
  const base = { width: 1280, height: 800, scale: 1, settings: { mode: 'light' } };
  const make = (name, width, height, settings = {}, more = {}) => ({ ...base, name, width, height, ...more, settings: { ...base.settings, ...settings } });
  const list = [
    make('light', 1280, 800),
    make('dark', 1280, 800, { mode: 'dark' }),
    make('narrow', 480, 480),
    make('narrow-dark-large', 480, 640, { mode: 'dark', textSize: 150, density: 'roomy' }),
    make('snapped', 700, 800, { density: 'compact' }),
    make('large-text', 1280, 800, { textSize: 150, density: 'comfortable' }),
    make('high-contrast', 1280, 800, { mode: 'dark' }, { forcedColors: 'active' }),
  ];
  if (quick) return list;
  list.push(make('high-contrast-light', 1280, 800, {}, { forcedColors: 'active' }));
  return [
    ...list,
    make('zoomed-in', 320, 640),
    make('laptop', 1366, 768, { mode: 'dark', density: 'compact', corners: 'square' }),
    make('laptop-125', 1093, 614, { corners: 'round' }, { scale: 1.25 }),
    make('laptop-150', 911, 512, { mode: 'dark', textSize: 110 }, { scale: 1.5 }),
    make('scale-200', 960, 540, { density: 'roomy' }, { scale: 2 }),
    make('desktop', 1920, 1080, { density: 'roomy', font: 'system' }),
    make('wide', 2560, 1440, { mode: 'dark', font: 'serif' }),
    make('small-text', 1280, 800, { textSize: 90, density: 'compact', font: 'system' }),
    make('compact-large', 1000, 640, { textSize: 150, density: 'compact', font: 'serif' }),
    make('bottom-pane', 1280, 800, { layout: { order: ['nav', 'list', 'reading'], hidden: [], reading: 'bottom', view: 'panes' } }),
    make('single-view', 1280, 800, { mode: 'dark', layout: { order: ['nav', 'list', 'reading'], hidden: [], reading: 'right', view: 'single' } }),
    make('single-view-large', 1000, 700, { textSize: 150, mode: 'dark', layout: { order: ['nav', 'list', 'reading'], hidden: [], reading: 'right', view: 'single' } }),
    make('single-view-narrow', 950, 700, { mode: 'dark', layout: { order: ['nav', 'list', 'reading'], hidden: [], reading: 'right', view: 'single' } }),
    make('panes-reversed', 1280, 800, { layout: { order: ['reading', 'list', 'nav'], hidden: [], reading: 'right', view: 'panes' } }),
    ...EXTREME.flatMap((accent) => ['light', 'dark'].map((mode) => make(`accent-${accent.slice(1)}-${mode}`, 1280, 800, { mode, accent }))),
  ];
}
