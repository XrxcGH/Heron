export type Command = {
  id: string;
  title: string;
  group: 'Command' | 'Setting' | 'Folder';
  /** Extra words that should find it. */
  keywords?: string;
  run(): void;
};

const fold = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** Commands that hold every word of the query, in any order. Those whose title starts with the query come first, then those whose title holds every word. */
export function findCommands(all: Command[], query: string): Command[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const start = words.join(' ');
  const matches = all.filter((command) => {
    const text = fold(`${command.title} ${command.group} ${command.keywords ?? ''}`);
    return words.every((word) => text.includes(word));
  });
  const first = (command: Command) => {
    const title = fold(command.title);
    return title.startsWith(start) ? 0 : words.every((word) => title.includes(word)) ? 1 : 2;
  };
  return matches.sort((a, b) => first(a) - first(b));
}
