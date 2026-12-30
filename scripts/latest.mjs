// Writes the file that tells every copy of Heron about a new version, after checking the signed installer as the app will.
//   node scripts/latest.mjs FOLDER        with one installer and its .sig in the folder
import { createHash, createPublicKey, verify } from 'node:crypto';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const RELEASES = 'https://github.com/XrxcGH/Heron/releases/download';
/** What comes before the 32 bytes of the key in the form that Node reads. */
const KEY_START = Buffer.from('302a300506032b6570032100', 'hex');

/** Heron refuses a key or signature with a space, a line end, or a wrong letter. Node skips those, so nothing may be lost here. */
function bytes(base64 = '') {
  const decoded = Buffer.from(base64, 'base64');
  return decoded.toString('base64') === base64 ? decoded : Buffer.alloc(0);
}
/** Heron refuses a text that is not UTF-8 too, and Node changes the wrong bytes. */
function lines(base64) {
  const text = bytes(base64).toString('utf8');
  return Buffer.from(text).equals(bytes(base64)) ? text.split('\n') : [];
}

/** What is wrong with a signature. An empty list means that Heron accepts it for this version. */
export function signatureProblems({ installer, signature, key, version }) {
  // A key is two letters, an id of 8 bytes, and the key. A signature starts the same way.
  const keyBytes = bytes(lines(key)[1]);
  const [, first, comment = '', second] = lines(signature);
  const signed = bytes(first);
  if (!key) return ['The app has no public key.'];
  if (keyBytes.length !== 42 || keyBytes.toString('latin1', 0, 2) !== 'Ed') return ['The public key in the app cannot be read.'];
  if (signed.length !== 74 || signed.toString('latin1', 0, 2) !== 'ED') return ['The signature cannot be read.'];
  if (!signed.subarray(2, 10).equals(keyBytes.subarray(2, 10))) return ['The installer is signed with another key than the one in the app.'];
  const publicKey = createPublicKey({ key: Buffer.concat([KEY_START, keyBytes.subarray(10)]), format: 'der', type: 'spki' });
  const own = signed.subarray(10);
  const start = 'trusted comment: ';
  if (!comment.startsWith(start)) return ['The signature cannot be read.'];
  const trusted = comment.slice(start.length);
  const problems = [];
  if (!verify(null, createHash('blake2b512').update(installer).digest(), publicKey, own)) problems.push('The signature is not for this installer.');
  if (!verify(null, Buffer.concat([own, Buffer.from(trusted)]), publicKey, bytes(second))) problems.push('The comment of the signature was changed.');
  // Heron takes the first version that the comment names.
  if (trusted.split('\t').find((field) => field.startsWith('version:')) !== `version:${version}`) problems.push(`The signature is not for version ${version}.`);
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
