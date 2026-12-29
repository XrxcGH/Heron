// Writes the licenses of the Rust code in the Windows app to app/dist/licenses-rust.txt, which ships with it. Stops when a
// crate has a license that is not in the list below, or no license text.
import { execFileSync } from 'node:child_process';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const ROOT = join(import.meta.dirname, '..');
const EXTRA = join(ROOT, 'app/src-tauri/licenses');
const ALLOWED = ['0BSD', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', 'CC0-1.0', 'CDLA-Permissive-2.0', 'ISC', 'MIT', 'MIT-0', 'MPL-2.0', 'Unicode-3.0', 'Unlicense', 'Zlib'];
/** Crates that leave out their license file, and where its text is. The rest of the texts are in the licenses folder. */
const SAME_TEXT = { selectors: 'cssparser', 'webview2-com-sys': 'webview2-com' };
/**
 * License files that a crate keeps under another name or in another folder. A crate whose name ends in `-src` only brings C
 * code for the build, but that code ends up in the app. `license` is for the part that Heron uses.
 */
export const MORE_TEXT = {
  // SQLCipher and SQLite. Heron does not build the LibTomCrypt code that is also in it. "blessing" is SQLite's public domain notice.
  'sqlcipher-src': { files: ['sqlcipher/LICENSE-sqlcipher'], license: 'MIT AND BSD-3-Clause' },
  // Only the comments at the top of the file.
  'aws-lc-sqlcipher': { files: ['src/sqlcipher_provider.h'], license: 'MIT AND BSD-3-Clause' },
  psl: {
    files: [],
    license: 'Apache-2.0 AND MPL-2.0',
    note: 'The endings of domains in it come from the Public Suffix List of Mozilla, under the Mozilla Public License 2.0. License: https://spdx.org/licenses/MPL-2.0.html. Source: https://publicsuffix.org/list/public_suffix_list.dat',
  },
};

/**
 * True when every license that applies is allowed. `OR` and the older `/` offer a choice, and `AND` does not.
 * @param {string | null} expression
 */
export function isAllowed(expression) {
  const parts = (expression ?? '').replaceAll('/', ' OR ').replace(/[()]/g, ' ').trim().split(/\s+/);
  const names = parts.filter((part) => part !== 'OR' && part !== 'AND');
  if (!names[0]) return false;
  // With an AND anywhere, every name must be allowed. That is stricter than needed, and never too loose.
  return parts.includes('AND') ? names.every((name) => ALLOWED.includes(name)) : names.some((name) => ALLOWED.includes(name));
}

/** The crates that end up in the app, without build tools and macros. */
function cratesInApp() {
  const metadata = JSON.parse(
    execFileSync('cargo', ['metadata', '--format-version', '1', '--locked', '--filter-platform', 'x86_64-pc-windows-msvc'], {
      cwd: ROOT,
      maxBuffer: 256 * 1024 * 1024,
      encoding: 'utf8',
    }),
  );
  const packages = new Map(metadata.packages.map((item) => [item.id, item]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const isMacro = (id) => packages.get(id).targets.some((target) => target.kind.includes('proc-macro'));
  const found = new Set();
  const visit = (id) => {
    if (found.has(id) || isMacro(id)) return;
    found.add(id);
    for (const dep of nodes.get(id).deps) {
      if (dep.dep_kinds.some(({ kind }) => kind === null || (kind === 'build' && packages.get(dep.pkg).name.endsWith('-src')))) visit(dep.pkg);
    }
  };
  for (const id of metadata.workspace_members) visit(id);
  for (const id of metadata.workspace_members) found.delete(id);
  return [...found].map((id) => packages.get(id)).sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * A license file as it is, or the comments at the top of a code file.
 * @param {string} name
 * @param {string} text
 */
export function moreText(name, text) {
  const found = name.endsWith('.h') ? /^(\s*\/\*[\s\S]*?\*\/)+/.exec(text)?.[0].replace(/^[ \t]*(\/\*|\*\/|\*{1,2}(?!\/) ?)/gm, '') : text;
  if (!found || !/copyright/i.test(found) || !/redistribut|permission/i.test(found)) throw new Error(`${name} has no license text.`);
  return found.trim();
}

function licenseText(crate) {
  const folder = dirname(crate.manifest_path);
  const files = readdirSync(folder).filter((name) => /^(licen[sc]e|copying|notice|unlicense)/i.test(name));
  const texts = files.flatMap((name) => {
    try {
      return [readFileSync(join(folder, name), 'utf8').trim()];
    } catch {
      // A folder of licenses. The crates that have one also have a file.
      return [];
    }
  });
  for (const name of MORE_TEXT[crate.name]?.files ?? []) texts.push(moreText(name, readFileSync(join(folder, name), 'utf8')));
  if (MORE_TEXT[crate.name]?.note) texts.push(MORE_TEXT[crate.name].note);
  if (texts.length) return texts.join('\n\n');
  if (SAME_TEXT[crate.name]) return `The license text is the one under ${SAME_TEXT[crate.name]}.`;
  return readdirSync(EXTRA).includes(`${crate.name}.txt`) ? readFileSync(join(EXTRA, `${crate.name}.txt`), 'utf8').trim() : null;
}

if (import.meta.main) {
  const problems = [];
  const crates = cratesInApp();
  for (const name of Object.keys(MORE_TEXT)) {
    if (!crates.some((crate) => crate.name === name)) problems.push(`${name} is no longer in the app. Check where its license text went, and update MORE_TEXT.`);
  }
  const sections = crates.map((crate) => {
    const text = licenseText(crate);
    const license = MORE_TEXT[crate.name]?.license ?? crate.license;
    if (!isAllowed(license)) problems.push(`${crate.name} has the license "${license}", which is not in the list.`);
    if (!text) problems.push(`${crate.name} has no license text. Add it as app/src-tauri/licenses/${crate.name}.txt.`);
    return `${crate.name} ${crate.version}\nLicense: ${license}\nSource: https://crates.io/crates/${crate.name}/${crate.version}\n\n${text}`;
  });
  if (problems.length) {
    console.error(problems.join('\n'));
    process.exit(1);
  }
  sections.push(`Microsoft Edge WebView2 loader\nSource: https://www.nuget.org/packages/Microsoft.Web.WebView2\n\n${readFileSync(join(EXTRA, 'webview2-loader.txt'), 'utf8').trim()}`);
  mkdirSync(join(ROOT, 'app/dist'), { recursive: true });
  writeFileSync(
    join(ROOT, 'app/dist/licenses-rust.txt'),
    `The Rust code in Heron includes the projects below. Where there is a choice, Heron uses the Apache License 2.0 or the MIT License.\n\n${sections.join(`\n\n${'='.repeat(80)}\n\n`)}\n`,
  );
  console.log(`Wrote the licenses of ${sections.length} Rust projects.`);
}
