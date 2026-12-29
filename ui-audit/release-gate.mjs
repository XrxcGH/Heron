// Stops a release unless every rule that a script cannot check was checked for exactly this app.
//   node ui-audit/release-gate.mjs            fails when something is missing
//   node ui-audit/release-gate.mjs --start    writes an empty record to fill in
//
// The record is `ui-audit/releases/VERSION.json`. Each rule gets "pass", or "not built: " and what is missing.
// Whoever prepared the release and a reviewer who did not work on it each approve it with "approved " and the value of `app`.
// `app` stands for every file that the app is built from, so any later change to one makes the record out of date.
// The record is public: never write a name, an address, or anything from real mail in it.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { ITEMS } from './checklist.mjs';

export const SOURCES = ['app', 'crates', 'scripts', '.github', '.cargo', '.gitattributes', 'Cargo.toml', 'Cargo.lock', 'package.json', 'package-lock.json', 'rust-toolchain.toml', 'LICENSE', 'NOTICE'];

/** Who has to approve a release. The record never says who they are. */
const APPROVERS = ['developer', 'auditor'];

/** One id for all the committed files that the app is built from. */
export function appId(repo = '.') {
  const listed = execFileSync('git', ['-C', repo, 'ls-tree', 'HEAD', '--', ...SOURCES], { encoding: 'utf8' });
  const missing = SOURCES.filter((name) => !listed.includes(`\t${name}\n`));
  if (missing.length) throw new Error(`Not in the repository: ${missing.join(', ')}. Update SOURCES.`);
  return createHash('sha256').update(listed).digest('hex');
}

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
  for (const who of APPROVERS) if (record.approvals?.[who] !== `approved ${app}`) problems.push(`The ${who} has not approved this app. An approval says "approved ${app}".`);
  return problems;
}

if (import.meta.main) {
  const { version } = JSON.parse(readFileSync('package.json', 'utf8'));
  const app = appId();
  const file = join(import.meta.dirname, 'releases', `${version}.json`);
  if (process.argv.includes('--start')) {
    if (existsSync(file)) throw new Error(`${version}.json exists already.`);
    mkdirSync(join(file, '..'), { recursive: true });
    const approvals = Object.fromEntries(APPROVERS.map((who) => [who, '']));
    writeFileSync(file, `${JSON.stringify({ app, approvals, rules: Object.fromEntries(ITEMS.filter((i) => i.by !== 'script').map((i) => [i.id, ''])) }, null, 2)}\n`);
    console.log(`Fill in ui-audit/releases/${version}.json`);
  } else {
    const problems = existsSync(file) ? gateProblems(JSON.parse(readFileSync(file, 'utf8')), app) : [`There is no record for ${version}. Start one with --start.`];
    for (const p of problems) console.error(p);
    console.log(problems.length ? `Not ready for release: ${problems.length} problems` : `The UI checklist is complete for ${version}, and both approvals are there.`);
    process.exitCode = problems.length ? 1 : 0;
  }
}
