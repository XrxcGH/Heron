// Checks the source itself with `npm run check:source`, for rules a finished screen cannot show. Every color and space comes
// from the token file, and every tracked document, comment, and piece of interface text follows the writing rules.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { parseSync } from 'vite';
import { problemsIn } from './writing.mjs';

const TOKENS = 'app/src/theme/tokens.css';
const NAMED = /(?<![\w-])(white|black|red|green|blue|gray|grey|orange|purple|yellow|pink|navy|teal)(?![\w-])/i;
/** Tailwind's blue, indigo, and violet at 400 to 700: what tools choose when nobody does. */
const STOCK = /#(60a5fa|3b82f6|2563eb|1d4ed8|818cf8|6366f1|4f46e5|4338ca|a78bfa|8b5cf6|7c3aed|6d28d9)\b/i;

/** Marks that exist to show a color somebody chose. Contrast themes keep those, and nothing else. */
const COLOR_MARKS = ['.edge', '.tile', '.swatch', '.color'];

/** Colors that a contrast theme sets. A rule that uses them for both text and background still follows the theme. */
const SYSTEM = 'Highlight|HighlightText|SelectedItem|SelectedItemText|Canvas|CanvasText|ButtonFace|ButtonText';

/** True when the rule around this place sets its text and its background to the theme's colors. */
function followsTheme(css, index) {
  const body = css.slice(css.lastIndexOf('{', index) + 1, css.indexOf('}', index));
  return ['color', 'background(?:-color)?'].every((name) => new RegExp(`(?:^|[;\\s])${name}\\s*:\\s*(?:${SYSTEM})\\s*(?:;|$)`, 'i').test(body));
}

/** True when the rule around this place is only for color marks. */
function showsAColor(css, index) {
  const selector = css.slice(0, index).match(/([^{};]*)\{[^{}]*$/)?.[1] ?? '';
  return selector.split(',').every((part) => COLOR_MARKS.includes(part.trim()));
}

/** Style rules, as [line, problem]. `defined` holds every custom property the app sets. */
export function styleProblems(css, isTokens, defined = new Set()) {
  const out = [];
  const text = css.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '));
  const line = (index) => text.slice(0, index).split('\n').length;
  for (const m of text.matchAll(/([\w-]+)\s*:\s*([^;{}]+)(?=[;}])/g)) {
    const [, name, value] = m;
    const at = (problem) => out.push([line(m.index), `${problem}: ${name}: ${value.trim()}`]);
    if (/https?:/.test(value.replace(/url\("?data:[^)]*/g, ''))) at('Loads something from the web');
    if (STOCK.test(value)) at('Uses a stock library color');
    for (const v of value.matchAll(/var\((--[\w-]+)\s*(,)?/g)) if (defined.size && !defined.has(v[1]) && !v[2]) at(`Uses ${v[1]}, which is not defined`);
    if (isTokens) continue;
    const bare = value.replace(/url\([^)]*\)|var\([^)]*\)|"[^"]*"|'[^']*'/g, '');
    if (/#[\da-f]{3,8}\b|\b(rgb|hsl|oklch|oklab|lab|lch|hwb)a?\(/i.test(bare) || (/color|background|border|fill|stroke|shadow|outline/.test(name) && NAMED.test(bare))) at('Raw color outside the token file');
    if (/^(padding|margin|gap|row-gap|column-gap)/.test(name) && /(?<![\w.-])-?(?!1px)\d*\.?\d+(px|rem|em)\b/.test(bare)) at('Raw spacing outside the token file');
    if (name === 'font-size' && /\d(px|rem|pt)\b/.test(bare)) at('Raw text size outside the token file');
    if (name === 'font-family' && bare.trim() && !/inherit/.test(bare)) at('Raw font outside the token file');
    if (name === 'forced-color-adjust' && /none/.test(value) && !showsAColor(text, m.index) && !followsTheme(text, m.index)) at('Turns off Windows contrast themes');
  }
  return out;
}

/** The token names each look sets, so that light and dark can be compared. */
export function missingTokens(css) {
  const looks = {};
  for (const [, selector, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const mode = /data-theme=['"]?(light|dark)/.exec(selector)?.[1];
    if (mode) (looks[mode] ??= new Set(), [...body.matchAll(/(--[\w-]+)\s*:/g)].forEach((m) => looks[mode].add(m[1])));
  }
  if (!looks.light || !looks.dark) return ['The light and dark token blocks were not found.'];
  return [...looks.light.symmetricDifference(looks.dark)].map((name) => `${name} is set in only one of light and dark.`);
}

/** Comments and interface text in a script, as [line, text, kind]. A `note` is a comment after code on the same line. */
export function wordsIn(file, code) {
  const { program, comments, errors } = parseSync(file, code);
  if (errors.length) throw new Error(`${file} could not be read: ${errors[0].message}`);
  const line = (at) => code.slice(0, at).split('\n').length;
  const out = [];
  for (const c of comments) {
    const text = code.slice(c.start, c.end).replace(/^\/\*\*?|\*\/$|^\/\/ ?/g, '').replace(/^\s*\* ?/gm, '').replace(/@(param|returns|type)[^\n]*/g, '').replace(/^ {2,}.*$/gm, '').replace(/^\s*\/\/ ?/gm, '').trim();
    // Instructions to tools are not sentences.
    if (!text || /^(\/ <|eslint-)/.test(text)) continue;
    const alone = !code.slice(code.lastIndexOf('\n', c.start - 1) + 1, c.start).trim();
    out.push([line(c.start), text, alone ? 'prose' : 'note', c.start]);
  }
  (function visit(node, parent) {
    if (!node || typeof node !== 'object') return;
    if (Array.isArray(node)) return node.forEach((item) => visit(item, parent));
    if (node.type === 'JSXText' && /\p{L}{2}/u.test(node.value)) out.push([line(node.start), node.value.replace(/\s+/g, ' ').trim(), 'label', node.start]);
    if (node.type === 'Literal' && typeof node.value === 'string' && parent?.type !== 'ImportDeclaration' && /^\p{Lu}.* \p{L}/u.test(node.value)) out.push([line(node.start), node.value, 'label', node.start]);
    for (const [key, value] of Object.entries(node)) if (key !== 'type') visit(value, node);
  })(program);
  return out.sort((a, b) => a[3] - b[3]).map((item) => item.slice(0, 3));
}

/** Joins comment lines that follow each other, so a sentence is read whole. */
function joined(list) {
  const out = [];
  for (const item of list) {
    const last = out.at(-1);
    if (last && item[2] === 'prose' && last[2] === 'prose' && item[0] === last.end + 1) (last[1] += ` ${item[1]}`), (last.end = item[0]);
    else out.push(Object.assign([...item], { end: item[0] }));
  }
  return out;
}

if (import.meta.main) {
  const files = execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard'], { encoding: 'utf8' }).split('\n').filter(Boolean);
  const read = (file) => readFileSync(file, 'utf8');
  const problems = [];
  const styles = files.filter((f) => /^app\/.*\.css$/.test(f));
  const scripts = files.filter((f) => /\.(ts|tsx|mjs|js)$/.test(f) && !/self-test/.test(f));
  const defined = new Set([...styles.map(read), ...scripts.map(read)].flatMap((t) => [...t.matchAll(/(--[a-z][\w-]*)['"]?\s*[:\],]/g)].map((m) => m[1])));
  for (const f of styles) for (const [line, problem] of styleProblems(read(f), f === TOKENS, defined)) problems.push(`${f}:${line} ${problem}`);
  if (!files.includes(TOKENS)) problems.push(`${TOKENS} is missing.`);
  else for (const problem of missingTokens(read(TOKENS))) problems.push(`${TOKENS} ${problem}`);

  let texts = 0;
  for (const f of scripts.filter((f) => !/\.test\.|\/sample|ui-audit\/(writing|check-source|states|checklist)\.mjs/.test(f))) {
    for (const [line, text, kind] of joined(wordsIn(f, read(f)))) {
      texts++;
      for (const p of await problemsIn(text, f.startsWith('app/') ? kind : 'prose')) problems.push(`${f}:${line} ${p}`);
    }
  }
  for (const f of files.filter((f) => f.endsWith('.md'))) {
    // The Code of Conduct is a published text.
    if (/CODE_OF_CONDUCT|^ui-audit\/report/.test(f)) continue;
    texts++;
    for (const p of await problemsIn(read(f).replace(/^```[\s\S]*?^```/gm, ''))) problems.push(`${f} ${p}`);
  }
  // A check that looked at nothing has not passed.
  if (styles.length < 2 || texts < 20) problems.push(`Too little was read: ${styles.length} style files and ${texts} texts.`);
  for (const p of problems) console.error(p);
  console.log(problems.length ? `${problems.length} problems` : `Source is fine: ${styles.length} style files and ${texts} texts.`);
  process.exit(problems.length ? 1 : 0);
}
