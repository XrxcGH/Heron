// Heron's own line icons on a 16 by 16 grid.
const PATHS = {
  inbox: 'M2 9.5 4 3h8l2 6.5V13H2zM2 9.5h3.5L6.5 11h3l1-1.5H14',
  drafts: 'M9.5 3.5 12.5 6.5 6 13H3v-3zM8 5l3 3',
  sent: 'M14 2 7 9M14 2 9.5 14 7 9 2 6.5z',
  archive: 'M2 3h12v3H2zM3 6v7h10V6M6.5 9h3',
  spam: 'M5.5 2h5L14 5.5v5L10.5 14h-5L2 10.5v-5zM8 5v3.5M8 11v.1',
  trash: 'M3 4.5h10M6 4.5V3h4v1.5M4.5 4.5 5 13h6l.5-8.5',
  reminders: 'M8 4.5V8l2.5 1.5M8 2a6 6 0 1 0 0 12A6 6 0 0 0 8 2z',
  scheduled: 'M2.5 4h11v9.5h-11zM2.5 7h11M5.5 2.5V5M10.5 2.5V5',
  compose: 'M8 3v10M3 8h10',
  people: 'M8 2.5a2.75 2.75 0 1 0 0 5.5 2.75 2.75 0 0 0 0-5.5zM2.75 13.5c.4-2.6 2.5-4 5.25-4s4.85 1.4 5.25 4',
  updates: 'M2.5 5 8 2.5 13.5 5v6L8 13.5 2.5 11zM2.5 5 8 7.5 13.5 5M8 7.5v6',
  newsletters: 'M2.5 3h9v10h-9zM11.5 6h2v5.5a1.5 1.5 0 0 1-1.5 1.5M5 6h4M5 8.5h4M5 11h2.5',
  promotions: 'M2.5 2.5h5.5l5.5 5.5-5.5 5.5L2.5 8zM5.5 5.5v.1',
  search: 'M7 2.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9zM10.5 10.5 14 14',
  more: 'M8 3.5v.1M8 8v.1M8 12.5v.1',
  grip: 'M6 4v.1M6 8v.1M6 12v.1M10 4v.1M10 8v.1M10 12v.1',
  chevron: 'M6 4l4 4-4 4',
  down: 'M4 6l4 4 4-4',
  up: 'M4 10l4-4 4 4',
  back: 'M9 3.5 4.5 8 9 12.5M5 8h8',
  panes: 'M2 3h12v10H2zM6 3v10M10 3v10',
  single: 'M2 3h12v10H2zM6 3v10',
  clip: 'M12.5 7 7.7 11.8a2.5 2.5 0 0 1-3.5-3.5L9.4 3a1.7 1.7 0 0 1 2.4 2.4L6.7 10.5',
  star: 'M8 2l1.8 3.8 4.2.5-3.1 2.9.8 4.1L8 11.3l-3.7 2 .8-4.1L2 6.3l4.2-.5z',
  settings: 'M2 5h6M12 5h2M2 11h2M8 11h6M10 3.2a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6zM6 9.2a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z',
  close: 'M4 4l8 8M12 4l-8 8',
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name }: { name: IconName }) {
  return (
    <svg className="icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}
