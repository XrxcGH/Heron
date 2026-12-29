import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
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
