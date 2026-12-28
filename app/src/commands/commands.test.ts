import { expect, it } from 'vitest';
import { findCommands, type Command } from './commands';

const command = (title: string, group: Command['group'], keywords?: string): Command => ({
  id: title,
  title,
  group,
  ...(keywords ? { keywords } : {}),
  run() {},
});
const ALL = [
  command('Reset layout', 'Command', 'panes default'),
  command('Mode: Dark', 'Setting', 'theme night'),
  command('Work: Archive', 'Folder'),
  command('Archive', 'Folder', 'all accounts'),
  command('Café', 'Folder'),
];
const titles = (query: string) => findCommands(ALL, query).map((c) => c.title);

it('finds by title, group, and keyword', () => {
  expect(titles('dark')).toEqual(['Mode: Dark']);
  expect(titles('night')).toEqual(['Mode: Dark']);
  expect(titles('archive')).toEqual(['Archive', 'Work: Archive']);
});
it('puts a match in the title before one in the keywords', () => {
  const all = [command('Mode', 'Setting', 'light dark'), command('Mode: Dark', 'Setting')];
  expect(findCommands(all, 'mode dark').map((c) => c.title)).toEqual(['Mode: Dark', 'Mode']);
});
it('matches words in any order, and ignores case and accents', () => {
  expect(titles('LAYOUT reset')).toEqual(['Reset layout']);
  expect(titles('cafe')).toEqual(['Café']);
});
it('finds nothing for an empty or unknown query', () => {
  expect(titles('  ')).toEqual([]);
  expect(titles('zebra')).toEqual([]);
});
