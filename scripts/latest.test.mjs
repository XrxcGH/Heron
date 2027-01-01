import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash, generateKeyPairSync, sign as signBytes } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { after, test } from 'node:test';
import { compare } from './newer.mjs';
import { latest, signatureProblems } from './latest.mjs';

const folder = mkdtempSync(join(tmpdir(), 'heron-latest-'));
after(() => rmSync(folder, { recursive: true }));

// The tool that signs a release, with keys that are thrown away.
const tauri = (...args) => execFileSync(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'signer', ...args], { stdio: 'pipe' });
const newKey = (name) => {
  tauri('generate', '--ci', '--password', 'made up', '--write-keys', join(folder, name));
  return readFileSync(join(folder, `${name}.pub`), 'utf8').trim();
};
const sign = (name, version) => {
  const file = join(folder, 'Heron.exe');
  tauri('sign', '--private-key-path', join(folder, name), '--password', 'made up', ...(version ? ['--app-version', version] : []), file);
  return readFileSync(`${file}.sig`, 'utf8').trim();
};

test('only an installer that Heron will accept is announced', () => {
  const installer = Buffer.from('MZ made up');
  writeFileSync(join(folder, 'Heron.exe'), installer);
  const key = newKey('own');
  const other = newKey('other');
  const right = { installer, signature: sign('own', '1.3.0'), key, version: '1.3.0' };
  const says = (change) => signatureProblems({ ...right, ...change }).join(' ');
  assert.equal(says({}), '');
  assert.match(says({ installer: Buffer.from('MZ made up.') }), /not for this installer/);
  assert.match(says({ version: '1.4.0' }), /not for version 1\.4\.0/);
  assert.match(says({ signature: sign('own') }), /not for version/);
  assert.match(says({ key: other }), /another key/);
  assert.match(says({ key: '' }), /no public key/);
  assert.match(says({ signature: '' }), /cannot be read/);
  const changed = Buffer.from(Buffer.from(right.signature, 'base64').toString().replace('version:1.3.0', 'version:1.4.0')).toString('base64');
  assert.match(says({ signature: changed, version: '1.4.0' }), /comment of the signature was changed/);
});

test('nothing is announced that Heron cannot read', () => {
  const installer = Buffer.from('MZ made up');
  writeFileSync(join(folder, 'Heron.exe'), installer);
  const right = { installer, signature: sign('own', '1.3.0'), key: readFileSync(join(folder, 'own.pub'), 'utf8').trim(), version: '1.3.0' };
  const says = (change) => signatureProblems({ ...right, ...change }).join(' ');
  assert.equal(says({}), '');
  const plain = (text) => Buffer.from(text, 'base64').toString();
  const coded = (text) => Buffer.from(text).toString('base64');
  // Node skips what does not belong there, and Heron refuses it. A line end after the last line is fine.
  const spoiled = (text) => [`${text}\n`, ` ${text}`, `${text.slice(0, 9)}\n${text.slice(9)}`, `${text.slice(0, 9)}*${text.slice(9)}`];
  const [title, inner] = plain(right.key).split('\n');
  const letters = Buffer.from(inner, 'base64');
  letters.write('XX', 'latin1');
  // One byte too few or too many, and a comment that is not UTF-8.
  const sized = [letters.subarray(0, 41), Buffer.concat([letters, Buffer.alloc(1)])].map((one) => {
    const changed = Buffer.from(one);
    changed.write('Ed', 'latin1');
    return coded(`${title}\n${changed.toString('base64')}`);
  });
  const notText = (text) => Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(text, 'base64')]).toString('base64');
  for (const key of [...sized, notText(right.key), ...spoiled(right.key), ...spoiled(inner).slice(1).map((one) => coded(`${title}\n${one}`)), coded(`${title}\n${letters.toString('base64')}`), coded(inner)])
    assert.match(says({ key }), /key in the app cannot be read/, JSON.stringify(key));
  const parts = plain(right.signature).split('\n');
  const changedAt = (at, text) => coded(parts.map((part, i) => (i === at ? text : part)).join('\n'));
  const old = Buffer.from(parts[1], 'base64');
  old.write('Ed', 'latin1');
  for (const signature of [notText(right.signature), ...spoiled(right.signature), changedAt(1, old.toString('base64')), ...spoiled(parts[1]).map((one) => changedAt(1, one)), changedAt(2, parts[2].replace('trusted comment: ', ''))])
    assert.match(says({ signature }), /signature cannot be read/, JSON.stringify(signature));
  assert.match(says({ signature: changedAt(3, ` ${parts[3]}`) }), /comment of the signature was changed/);
});

test('Heron takes the first version that a signature names', () => {
  // A name with a tab in it can add a version, so this signs such a comment itself.
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const id = Buffer.alloc(8, 7);
  const key = Buffer.concat([Buffer.from('Ed'), id, publicKey.export({ format: 'der', type: 'spki' }).subarray(-32)]);
  const installer = Buffer.from('MZ made up');
  const own = signBytes(null, createHash('blake2b512').update(installer).digest(), privateKey);
  const says = (comment) => {
    const second = signBytes(null, Buffer.concat([own, Buffer.from(comment)]), privateKey);
    const lines = ['untrusted comment: x', Buffer.concat([Buffer.from('ED'), id, own]).toString('base64'), `trusted comment: ${comment}`, second.toString('base64'), ''];
    const coded = (text) => Buffer.from(text).toString('base64');
    return signatureProblems({ installer, signature: coded(lines.join('\n')), key: coded(`untrusted comment: x\n${key.toString('base64')}\n`), version: '1.3.0' }).join(' ');
  };
  assert.equal(says('timestamp:1\tversion:1.3.0\tversion:1.1.0'), '');
  assert.match(says('timestamp:1\tversion:1.1.0\tversion:1.3.0'), /not for version 1\.3\.0/);
});

test('latest.json is written only for one installer with the right signature', () => {
  const place = join(folder, 'place');
  const name = 'Heron_1.3.0_x64-setup.exe';
  writeFileSync(join(folder, 'Heron.exe'), 'MZ made up');
  const signature = sign('own', '1.3.0');
  const pubkey = readFileSync(join(folder, 'own.pub'), 'utf8').trim();
  const written = (files) => {
    rmSync(place, { recursive: true, force: true });
    mkdirSync(join(place, 'app/src-tauri'), { recursive: true });
    mkdirSync(join(place, 'files'));
    writeFileSync(join(place, 'app/src-tauri/tauri.conf.json'), JSON.stringify({ version: '1.3.0', plugins: { updater: { pubkey } } }));
    for (const [file, text] of Object.entries(files)) writeFileSync(join(place, 'files', file), text);
    const { status } = spawnSync(process.execPath, [resolve('scripts/latest.mjs'), 'files'], { cwd: place });
    const list = join(place, 'files/latest.json');
    assert.equal(status === 0, existsSync(list));
    return existsSync(list) && JSON.parse(readFileSync(list, 'utf8'));
  };
  const right = { [name]: 'MZ made up', [`${name}.sig`]: `${signature}\n` };
  const list = written(right);
  assert.equal(list.version, '1.3.0');
  assert.equal(list.platforms['windows-x86_64'].signature, signature);
  assert.equal(written({ ...right, [name]: 'MZ changed' }), false);
  assert.equal(written({ ...right, 'other.exe': 'MZ' }), false);
  assert.equal(written({ [name]: 'MZ made up' }), false);
});

test('the address is one that Heron accepts', () => {
  const { platforms } = latest({ name: 'Heron_1.3.0_x64-setup.exe', signature: 'x', version: '1.3.0', date: '' });
  assert.equal(platforms['windows-x86_64'].url, 'https://github.com/XrxcGH/Heron/releases/download/v1.3.0/Heron_1.3.0_x64-setup.exe');
});

test('a version is newer only when Heron would take it', () => {
  const order = ['0.1.0-alpha.1', '0.1.0-alpha.2', '0.1.0-alpha.10', '0.1.0-alpha.beta', '0.1.0-beta', '0.1.0', '0.1.1', '0.2.0', '0.10.0', '1.0.0'];
  for (const [i, a] of order.entries()) for (const [j, b] of order.entries()) assert.equal(Math.sign(compare(a, `v${b}`)), Math.sign(i - j), `${a} ${b}`);
});

test('only the build of main looks for updates', () => {
  // Without this, a released copy would never update again.
  assert.match(readFileSync('.github/workflows/build.yml', 'utf8'), /HERON_UPDATES: \$\{\{ github\.event_name == 'push' && github\.ref == 'refs\/heads\/main' && 'on'/);
  assert.match(readFileSync('app/src-tauri/src/updates.rs', 'utf8'), /option_env!\("HERON_UPDATES"\)\.filter\(\|on\| \*on == "on"\)/);
});

test('the test of a real update runs only by hand, and keeps nothing', () => {
  const workflow = readFileSync('.github/workflows/build.yml', 'utf8').replaceAll('\r\n', '\n');
  const jobs = workflow.split('\njobs:\n')[1].split(/^ {2}(?=[\w-]+:$)/m).filter((job) => /^[\w-]+:\n/.test(job));
  const update = jobs.find((job) => job.startsWith('update:'));
  assert.match(update, /\n {4}if: \$\{\{ inputs\.update \}\}\n/);
  assert.doesNotMatch(update, /upload-artifact|rust-cache|secrets\.|permissions:/);
  assert.equal(jobs.length, 5);
  for (const job of jobs) if (job !== update) assert.match(job, /\n {4}if: \$\{\{ !inputs\.update \}\}\n/);
  // It changes what Windows trusts, so never on a person's computer.
  const env = { ...process.env, GITHUB_ACTIONS: '' };
  assert.equal(spawnSync(process.execPath, ['scripts/test-update.mjs'], { env }).status, 1);
});
