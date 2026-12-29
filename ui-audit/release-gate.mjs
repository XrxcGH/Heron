// Stops a release unless every rule that a script cannot check was checked for exactly this app.
//   node ui-audit/release-gate.mjs            fails when something is missing
//   node ui-audit/release-gate.mjs --start    writes an empty record to fill in
//
// The record is `ui-audit/releases/VERSION.json`. Each rule gets "pass", or "not built: " and what is missing.
// `app` is git's id of the app folder, so any later change to the app makes the record out of date.
// The record is public: never write a name, an address, or anything from real mail in it.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { ITEMS } from './checklist.mjs';

/** What is wrong with a record. An empty list means the release may go ahead. */
export function gateProblems(record, app, items = ITEMS) {
  const problems = [];
  if (record.app !== app) problems.push('The app changed after these checks. Check it again.');
  for (const { id, text, by, when } of items.filter((i) => i.by !== 'script')) {
    const answer = record.rules?.[id];
    if (answer === 'pass') continue;
    if (when && /^not built: \S/.test(answer ?? '')) continue;
    problems.push(`${id} (${by}) is ${answer ? `"${answer}"` : 'not recorded'}: ${text}`);
  }
  return problems;
}

if (import.meta.main) {
  const { version } = JSON.parse(readFileSync('package.json', 'utf8'));
  const app = execFileSync('git', ['rev-parse', 'HEAD:app'], { encoding: 'utf8' }).trim();
  const file = join(import.meta.dirname, 'releases', `${version}.json`);
  if (process.argv.includes('--start')) {
    if (existsSync(file)) throw new Error(`${version}.json exists already.`);
    mkdirSync(join(file, '..'), { recursive: true });
    writeFileSync(file, `${JSON.stringify({ app, rules: Object.fromEntries(ITEMS.filter((i) => i.by !== 'script').map((i) => [i.id, ''])) }, null, 2)}\n`);
    console.log(`Fill in ui-audit/releases/${version}.json`);
  } else {
    const problems = existsSync(file) ? gateProblems(JSON.parse(readFileSync(file, 'utf8')), app) : [`There is no record for ${version}. Start one with --start.`];
    for (const p of problems) console.error(p);
    console.log(problems.length ? `Not ready for release: ${problems.length} problems` : `The UI checklist is complete for ${version}.`);
    process.exitCode = problems.length ? 1 : 0;
  }
}
