// Writes the file that tells every copy of Heron about a new version, after checking the signed installer as the app will.
//   node scripts/latest.mjs FOLDER        with one installer and its .sig in the folder
import { createHash, createPublicKey, verify } from 'node:crypto';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const RELEASES = 'https://github.com/XrxcGH/Heron/releases/download';
/** What comes before the 32 bytes of the key in the form that Node reads. */
const KEY_START = Buffer.from('302a300506032b6570032100', 'hex');

const text = (base64) => Buffer.from(base64, 'base64').toString('utf8');

/** What is wrong with a signature. An empty list means that Heron accepts it for this version. */
export function signatureProblems({ installer, signature, key, version }) {
  // A key is two letters, an id of 8 bytes, and the key. A signature starts the same way.
  const keyBytes = Buffer.from(text(key).split('\n')[1] ?? '', 'base64');
  const [, first = '', comment = '', second = ''] = text(signature).split('\n');
  const signed = Buffer.from(first, 'base64');
  if (keyBytes.length !== 42) return ['The app has no public key.'];
  if (signed.length !== 74 || signed.toString('latin1', 0, 2) !== 'ED') return ['The signature cannot be read.'];
  if (!signed.subarray(2, 10).equals(keyBytes.subarray(2, 10))) return ['The installer is signed with another key than the one in the app.'];
  const publicKey = createPublicKey({ key: Buffer.concat([KEY_START, keyBytes.subarray(10)]), format: 'der', type: 'spki' });
  const own = signed.subarray(10);
  const trusted = comment.replace(/^trusted comment: /, '');
  const problems = [];
  if (!verify(null, createHash('blake2b512').update(installer).digest(), publicKey, own)) problems.push('The signature is not for this installer.');
  if (!verify(null, Buffer.concat([own, Buffer.from(trusted)]), publicKey, Buffer.from(second, 'base64'))) problems.push('The comment of the signature was changed.');
  if (!trusted.split('\t').includes(`version:${version}`)) problems.push(`The signature is not for version ${version}.`);
  return problems;
}

export function latest({ name, signature, version, date }) {
  return { version, pub_date: date, platforms: { 'windows-x86_64': { signature, url: `${RELEASES}/v${version}/${name}` } } };
}

if (import.meta.main) {
  const folder = process.argv[2];
  const { version, plugins } = JSON.parse(readFileSync('app/src-tauri/tauri.conf.json', 'utf8'));
  const names = readdirSync(folder).sort();
  const name = `Heron_${version}_x64-setup.exe`;
  if (names.join() !== `${name},${name}.sig`) throw new Error(`Expected ${name} and its .sig, and found: ${names.join(', ')}`);
  const signature = readFileSync(join(folder, `${name}.sig`), 'utf8').trim();
  const problems = signatureProblems({ installer: readFileSync(join(folder, name)), signature, key: plugins.updater.pubkey, version });
  if (problems.length) throw new Error(problems.join(' '));
  writeFileSync(join(folder, 'latest.json'), `${JSON.stringify(latest({ name, signature, version, date: new Date().toISOString() }), null, 2)}\n`);
}
