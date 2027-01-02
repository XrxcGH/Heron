import { expect, it } from 'vitest';
import { fullDate, isoDate, shortDate } from './dates';

it('shows the time today, the day this year, and the year before that', () => {
  const now = new Date(2026, 5, 10, 15).getTime();
  expect(shortDate(new Date(2026, 5, 10, 9, 5).getTime(), now)).toMatch(/^9:05\sAM$/);
  expect(shortDate(new Date(2026, 0, 2, 9).getTime(), now)).toBe('Jan 2');
  expect(shortDate(new Date(2025, 11, 31, 9).getTime(), now)).toBe('Dec 31, 2025');
});

it('says that there is no date, for one that is missing or not a number', () => {
  for (const date of [undefined, null, Number.NaN, Infinity, 1e20, 'Monday'] as unknown as number[]) {
    expect([shortDate(date, 0), fullDate(date), isoDate(date)]).toEqual(['No date', 'No date', undefined]);
  }
  expect(isoDate(0)).toBe('1970-01-01T00:00:00.000Z');
});
