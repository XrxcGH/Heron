// Spelling, grammar, and style, all on this computer. Harper finds American spelling, articles, repeated words, and
// missing Oxford commas. The patterns below add the project's own rules.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { Dialect, LocalLinter } from 'harper.js';
import { binaryInlined as binary } from 'harper.js/binaryInlined';

/** Names and terms that are right although a dictionary does not know them, one per line. */
const known = new Set(readFileSync(join(import.meta.dirname, 'words.txt'), 'utf8').split(/\r?\n/).filter((w) => w && !w.startsWith('#')));

const RULES = [
  [/[\u2013\u2014]|&[mn]dash;/, 'Has a long dash. Use a period, comma, colon, or parentheses.'],
  [/\w - \w/, 'Has a hyphen used as a dash.'],
  [/\b(e\.g|i\.e)\./i, 'Write "for example" or "that is".'],
  [/\betc\b/i, 'Name the things instead of "etc."'],
  [/\bsimply\b/i, 'Leave out "simply".'],
  [/\b(oops|whoops|uh-oh)\b/i, 'Say what happened instead.'],
  [/[^.]\.\.\.(?!\.)(?![\w[{(])/, 'Use the single character for an ellipsis.'],
  [/\p{L} {2,}\p{L}/u, 'Has two spaces in a row.'],
  [/\p{L} [,.;:!?](\s|$)/u, 'Has a space before punctuation.'],
  [/\b(delve|seamless(ly)?|robust|leverag(e|ing)|utiliz(e|ing)|cutting-edge|game.changer|empower(ing)?|effortless(ly)?|supercharge)\b/i, 'Uses a stock phrase. Say it plainly.'],
  [/\b(colour|behaviour|centre|organis|licence|cancelled|labelled|grey|catalogue|favourite|dialogue box|customis|personalis|recognis|synchronis)/i, 'Uses British spelling.'],
  [/\b(he|she|his|hers|him|her)\b/i, 'Uses a gendered pronoun. Use "you" or "they".'],
];
/** Only for words in the app's window. */
const APP_RULES = [
  [/!/, 'Has an exclamation point.'],
  [/\p{Extended_Pictographic}/u, 'Has an emoji.'],
  [/\b(please|sorry)\b/i, 'Leave out "please" and "sorry". Say what to do.'],
  [/\b(IMAP|SMTP|SQL|JSON|localStorage|null|stack trace|exception)\b/, 'Uses a technical word that most people do not know.'],
];
/** Harper's advice that is wrong for this project more often than it is right. */
const SKIP = /informal `?ctrl|compound|en dash|Did you mean “too”|space at the end|no termination/i;

let ready;
async function harper() {
  ready ??= (async () => {
    const linter = new LocalLinter({ binary, dialect: Dialect.American });
    await linter.setup();
    // Labels are short, and code comments are not essays.
    await linter.setLintConfig({ ...(await linter.getDefaultLintConfig()), LongSentences: false, ToDoHyphen: false });
    await linter.importWords([...known]);
    return linter;
  })();
  return ready;
}

/** What is wrong with one piece of text. `kind` is 'label' or 'sentence' in the app's window, or 'prose' anywhere else. */
export async function problemsIn(text, kind = 'prose') {
  const plain = text.replace(/`[^`]*`/g, 'code').replace(/https?:\S+/g, 'link').replace(/[\w.-]+@[\w-]+(\.[\w-]+)+/g, (_, _end, at) => (at ? 'address' : 'Address')).replace(/\b[\w-]+\.(md|js|mjs|ts|tsx|css|json|yml|toml|txt)\b/g, 'file').replace(/data-[\w-]+(="[^"]*")?/g, 'code').replace(/\b(every) (one of)\b/gi, '$1thing in');
  const list = [];
  for (const [pattern, why] of kind === 'prose' ? RULES : [...RULES, ...APP_RULES]) {
    const hit = pattern.exec(plain);
    if (hit) list.push(`${why} Found "${hit[0]}".`);
  }
  if (kind !== 'prose') {
    const words = plain.replace(/\b(Ctrl|Shift|Alt|Page Up|Page Down|Home|End|Enter|Escape|Tab)\b(\+\w)?/g, '').split(/\s+/).filter((w) => /^\p{L}/u.test(w));
    const capitals = words.slice(1).filter((w, i) => /^\p{Lu}\p{Ll}/u.test(w) && !/[.!?:]$/.test(words[i]) && !known.has(w.replace(/[^\p{L}]/gu, '')));
    if (words.length > 1 && words.length < 8 && capitals.length >= words.length - 1) list.push('Use sentence case: capitalize only the first word and names.');
    if (/^\p{Ll}/u.test(plain) && kind === 'sentence') list.push('Start with a capital letter.');
  }
  for (const lint of await (await harper()).lint(plain, { language: kind === 'prose' ? 'markdown' : 'plaintext' })) {
    const message = lint.message();
    const word = lint.get_problem_text();
    if (!SKIP.test(message) && !known.has(word) && !/^(Capitalization|Enhancement|Readability|WordChoice)$/.test(lint.lint_kind())) list.push(`${message} Found "${word}".`);
  }
  return [...new Set(list)];
}

/** Checks words collected from the app's window. */
export async function writingProblems(items) {
  const out = [];
  const seen = new Set();
  for (const { text, kind, state } of items) {
    if (seen.has(text)) continue;
    seen.add(text);
    for (const detail of await problemsIn(text, kind)) out.push({ rule: 'writing', state, text, detail });
  }
  return out;
}
