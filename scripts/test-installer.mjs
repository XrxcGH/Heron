// Installs the built installer, and checks what an upgrade and an uninstall keep. It writes and deletes entries that begin with
// "Heron: " in Windows, which on a person's computer holds the key to their mail. So it runs only on GitHub's throwaway computers.
//   node scripts/test-installer.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

if (!process.env.GITHUB_ACTIONS) {
  console.error('This test deletes what Heron keeps in Windows. It runs only on GitHub.');
  process.exit(1);
}

const bundle = resolve('target/release/bundle/nsis');
const setup = join(bundle, readdirSync(bundle).find((name) => name.endsWith('.exe')));
const dir = join(process.env.LOCALAPPDATA, 'Heron');
const app = join(dir, 'heron.exe');
const uninstaller = join(dir, 'uninstall.exe');

const run = (file, args, options) => {
  const done = spawnSync(file, args, { encoding: 'utf8', timeout: 60_000, ...options });
  assert.equal(done.status, 0, `${file} ${args.join(' ')} ended with ${done.status ?? done.error}. ${done.stderr ?? ''}`);
  return done.stdout;
};
const install = (...args) => {
  run(setup, args);
  assert.ok(existsSync(app), 'the installer did not install');
};
/** As the installer runs the old uninstaller: in place, with _?= last and without quotes. */
const uninstallInPlace = (...args) => run(uninstaller, ['/S', ...args, `_?=${dir}`], { windowsVerbatimArguments: true });
/** As Windows runs it. The uninstaller starts a copy of itself and ends, and only Start-Process waits for the copy too. */
const uninstall = (...args) => {
  const list = ['/S', ...args].map((arg) => `'${arg}'`).join(',');
  run('powershell', ['-NoProfile', '-Command', `exit (Start-Process -FilePath '${uninstaller}' -ArgumentList ${list} -Wait -PassThru).ExitCode`]);
  assert.ok(!existsSync(app), 'the uninstaller did not uninstall');
};

const RUN = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run';
const APPROVED = RUN.replace('\\Run', '\\Explorer\\StartupApproved\\Run');
const ENTRY = `"${app}" --hidden`;
/** What Task Manager writes for an entry that the person turned off. */
const OFF = '030000000000000000000000';
const value = (key) => {
  const found = spawnSync('reg', ['query', key, '/v', 'Heron'], { encoding: 'utf8' });
  return found.status === 0 ? found.stdout.match(/REG_\w+ +(.*?)\r?$/m)[1] : null;
};
const turnOn = () => run('reg', ['add', RUN, '/v', 'Heron', '/d', ENTRY, '/f']);

const HERONS = ['Heron: test Database key', 'Heron: test Sign-in ana@example.com'];
const OTHERS = ['Heron mail: test key', 'Heron test: not of this Heron'];
const cmdkey = (arg) => run('cmdkey', [arg], { windowsVerbatimArguments: true });
const kept = () => {
  const lines = cmdkey('/list').split('\n').map((line) => line.trim());
  return [...HERONS, ...OTHERS].filter((name) => lines.some((line) => line.endsWith(`=${name}`)));
};
const ALL = [...HERONS, ...OTHERS];

/** The entry is as the person left it, and every credential is there. */
const untouched = (after) => {
  assert.equal(value(RUN), ENTRY, `the entry to start with Windows after ${after}`);
  assert.equal(value(APPROVED), OFF, `the note that it is turned off after ${after}`);
  assert.deepEqual(kept(), ALL, `the credentials after ${after}`);
};

try {
  install('/S');
  turnOn();
  run('reg', ['add', APPROVED, '/v', 'Heron', '/t', 'REG_BINARY', '/d', OFF, '/f']);
  for (const name of ALL) cmdkey(`/generic:"${name}" /user:test /pass:made-up`);
  untouched('the first install');

  // Over the same version, the passive installer runs the old uninstaller by itself.
  install('/P');
  untouched('installing again');

  // An upgrade by hand, also with the box to delete the data ticked.
  uninstallInPlace('/DELETEAPPDATA');
  assert.ok(!existsSync(app), 'the old uninstaller did not uninstall');
  assert.deepEqual(kept(), ALL, 'an uninstall by an installer deleted credentials');
  install('/S');
  untouched('an upgrade by hand');

  uninstall('/UPDATE', '/DELETEAPPDATA');
  untouched('an update');
  install('/S');

  uninstall();
  assert.equal(value(RUN), null, 'Heron still starts with Windows after an uninstall');
  assert.deepEqual(kept(), ALL, 'an uninstall without the box deleted credentials');
  install('/S');
  assert.equal(value(RUN), null, 'installing after an uninstall turned on Start with Windows');

  turnOn();
  uninstall('/DELETEAPPDATA');
  assert.equal(value(RUN), null, 'Heron still starts with Windows after an uninstall');
  assert.deepEqual(kept(), OTHERS, 'the box did not delete exactly the credentials of Heron');
  console.log('Upgrades kept everything, and only an uninstall with the box deleted the credentials of Heron.');
} finally {
  for (const key of [RUN, APPROVED]) spawnSync('reg', ['delete', key, '/v', 'Heron', '/f']);
  for (const name of ALL) spawnSync('cmdkey', [`/delete:"${name}"`], { windowsVerbatimArguments: true });
}
