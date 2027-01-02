import { expect, it } from 'vitest';
import { letterOf } from './keys';

it('gives the letter that a Latin keyboard types, and for another alphabet the letter of the place of the key', () => {
  expect(letterOf({ key: 'F', code: 'KeyF' })).toBe('f');
  // Dvorak types f where other keyboards have y, and u where they have f.
  expect(letterOf({ key: 'f', code: 'KeyY' })).toBe('f');
  expect(letterOf({ key: 'u', code: 'KeyF' })).toBe('u');
  // Cyrillic and Greek.
  expect(letterOf({ key: '\u0430', code: 'KeyF' })).toBe('f');
  expect(letterOf({ key: '\u03c6', code: 'KeyF' })).toBe('f');
  expect(letterOf({ key: '\u00e9', code: 'Digit2' })).toBe('\u00e9');
});
