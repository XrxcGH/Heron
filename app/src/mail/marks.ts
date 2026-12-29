import type { CSSProperties } from 'react';
import type { AccountLook } from '../settings/settings';
import { mix, readable, type ModeColors } from '../theme/color';
import type { Account } from './types';

export const PATTERNS = ['Solid', 'Stripes', 'Long dashes', 'Two lines', 'Short dashes', 'Reverse stripes', 'Dash and dot', 'Thin line'] as const;
/** Each is clearly different from the others and from the colors of the inbox tabs. */
const COLORS = ['#b8321a', '#6a3fc0', '#6e1a34', '#5c6a00', '#2458b8', '#7a4a42', '#1f7a35', '#54627a'];

/** How an account is drawn: its name, the letter on its tile, and the class and colors that make its mark. */
export type AccountMark = { name: string; letter: string; className: string; style: CSSProperties };
export type AccountMarks = Record<string, AccountMark>;

/** The look an account has until someone chooses another. The first eight are all different. */
export function defaultLook(index: number): AccountLook {
  return { color: COLORS[index % COLORS.length]!, pattern: (index % PATTERNS.length) + 1 };
}

/** Marks by account id, in colors that show on this mode's surfaces. */
export function accountMarks(accounts: Account[], looks: Record<string, AccountLook>, colors: ModeColors): AccountMarks {
  return Object.fromEntries(
    accounts.map((account, index) => {
      const { color, pattern } = looks[account.id] ?? defaultLook(index);
      const shown = readable(color, [colors.panel, mix(colors.panel, color, 0.2)], colors.ink, 4.5);
      return [
        account.id,
        {
          name: account.name,
          letter: [...account.name.trim()][0]?.toUpperCase() ?? '?',
          className: `pattern-${pattern}`,
          style: { '--account': shown, '--on-account': colors.on } as CSSProperties,
        },
      ];
    }),
  );
}
