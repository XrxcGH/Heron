import type { Settings } from './settings';

/** One row of the Settings page. The search box in the window finds the same titles and words. */
export type RowId = Exclude<keyof Settings, 'trayExplained' | 'startupOffered' | 'readNoticeSeen' | 'closedAccounts'> | 'startup' | 'manage';

export const ROWS: Record<RowId, { title: string; about: string; words: string }> = {
  mode: {
    title: 'Mode',
    about: 'System follows the light or dark setting of the computer.',
    words: 'theme color light dark night',
  },
  accent: {
    title: 'Accent color',
    about: 'Marks what is selected, focused, or unread. Heron adjusts any color until it can be read.',
    words: 'theme highlight custom',
  },
  textSize: {
    title: 'Text size',
    about: 'Rows, buttons, and icons grow with the text.',
    words: 'font zoom larger bigger smaller scale',
  },
  font: {
    title: 'Typeface',
    about: 'Easy to read keeps letters such as I, l, and 1 apart, which helps when checking an address.',
    words: 'font letters hyperlegible serif',
  },
  density: {
    title: 'Density',
    about: 'How much space each conversation takes in the list.',
    words: 'compact comfortable roomy spacing rows',
  },
  corners: {
    title: 'Corners',
    about: 'The shape of buttons, menus, and cards.',
    words: 'round square shape radius',
  },
  manage: {
    title: 'Accounts',
    about: 'Add an account, change how it signs in, or remove it.',
    words: 'email address password server google sign in add remove',
  },
  accounts: {
    title: 'Account marks',
    about: 'The color and edge pattern that show which account a conversation belongs to.',
    words: 'color pattern stripe edge',
  },
  hiddenTabs: {
    title: 'Inbox tabs',
    about: 'Mail from a tab you hide goes to People.',
    words: 'categories show hide tab people updates newsletters promotions',
  },
  list: {
    title: 'Message list',
    about: 'What each row shows. Account marks and names appear where accounts are combined.',
    words: 'preview snippet stripe rows details',
  },
  pictures: {
    title: 'Pictures in messages',
    about: 'Loading a picture can tell the sender that you opened a message. In Spam, Heron always asks first.',
    words: 'images remote tracking privacy load block',
  },
  startup: {
    title: 'Start with Windows',
    about: 'Heron has to be running to do its work on time. Started by Windows, it stays in the tray beside the clock without a window.',
    words: 'startup boot sign in launch tray background',
  },
  updates: {
    title: 'Heron updates',
    about: 'Heron gets updates from its releases on GitHub, and never restarts by itself.',
    words: 'version upgrade new install automatic',
  },
  layout: {
    title: 'Layout',
    about: 'Drag a pane by its grip, or use the menu on the pane, to move it. Drag a divider, or use the arrow keys on it, to resize. The View menu shows and hides panes.',
    words: 'panes arrangement move resize',
  },
  sampleSize: {
    title: 'Sample mail',
    about: 'How many made-up conversations to show.',
    words: 'test speed conversations messages',
  },
};
