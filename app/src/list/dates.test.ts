import { expect, it } from 'vitest';
import { shortDate } from './dates';

it('shows the time today, the day this year, and the year before that', () => {
  const now = new Date(2026, 5, 10, 15).getTime();
  expect(shortDate(new Date(2026, 5, 10, 9, 5).getTime(), now)).toMatch(/^9:05\sAM$/);
  expect(shortDate(new Date(2026, 0, 2, 9).getTime(), now)).toBe('Jan 2');
  expect(shortDate(new Date(2025, 11, 31, 9).getTime(), now)).toBe('Dec 31, 2025');
});
