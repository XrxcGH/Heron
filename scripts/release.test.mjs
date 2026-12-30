// Runs the steps of the release workflow on this computer, with stand-ins for GitHub and for the download of the signing tool.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, beforeEach, test } from 'node:test';
import { allowsOnlyMain } from './protected.mjs';

const WORKFLOW = readFileSync('.github/workflows/release.yml', 'utf8').replaceAll('\r\n', '\n');
const [HEAD, ...PARTS] = WORKFLOW.split(/\n  (?=(?:check|sign|publish):\n)/);
const JOBS = Object.fromEntries(PARTS.map((part) => [part.slice(0, part.indexOf(':')), part]));

/** The script of a step. */
function script(job, name) {
  const [, rest] = JOBS[job].split(`- name: ${name}\n`);
  assert.ok(rest, name);
  const [step] = rest.split(/\n      (?=[-#])/);
  const [, block, line] = /\n        run: (?:\|\n([\s\S]*)|(.*))/.exec(`\n${step}`);
  return line ?? block.replace(/^ {10}/gm, '');
}

// Windows can have another bash first, so this takes the one that comes with git.
const BASH = process.platform === 'win32' ? join(execFileSync('git', ['--exec-path'], { encoding: 'utf8' }).trim(), '../../../bin/bash.exe') : 'bash';
const STAND_INS = `
gh() {
  echo "$*" >> asked
  case "$*" in
    *deployment-branch-policies*) cat rules ;;
    *environments/release*) cat environment ;;
    *repos/owner/repo/tags*) cat tags ;;
    "run list"*build.yml*) cat build ;;
    "run list"*ui.yml*) cat full ;;
    "release list"*) cat drafts ;;
    "release download"*) cp -r there uploaded ;;
    "release create"* | "release edit"*) ;;
    *) echo "nobody expected: gh $*"; return 1 ;;
  esac
}
curl() { cp given.tgz tool.tgz; }
`;

const folder = mkdtempSync(join(tmpdir(), 'heron-release-'));
after(() => rmSync(folder, { recursive: true }));
const give = (files) => Object.entries(files).forEach(([name, text]) => writeFileSync(join(folder, name), text));
beforeEach(() => {
  rmSync(folder, { recursive: true });
  for (const name of ['app/src-tauri', 'files', 'there']) mkdirSync(join(folder, name), { recursive: true });
  cpSync('scripts', join(folder, 'scripts'), { recursive: true });
  give({ 'package.json': '{ "version": "1.3.0" }', 'app/src-tauri/tauri.conf.json': '{ "version": "1.3.0" }', asked: '', output: '' });
});

/** Whether a step passes, and what it asked GitHub. */
function run(job, name, env = {}) {
  give({ asked: '' });
  const { status, stdout, stderr } = spawnSync(BASH, ['--noprofile', '--norc', '-eo', 'pipefail', '-c', STAND_INS + script(job, name)], {
    cwd: folder,
    encoding: 'utf8',
    env: { ...process.env, GH_REPO: 'owner/repo', GITHUB_SHA: 'abc', GITHUB_OUTPUT: 'output', TAG: 'v1.3.0', ...env },
  });
  const asked = readFileSync(join(folder, 'asked'), 'utf8');
  return { passes: status === 0, asked, says: stdout + stderr };
}

test('each job of a release has only the rights that it needs', () => {
  assert.deepEqual(Object.keys(JOBS), ['check', 'sign', 'publish']);
  assert.match(HEAD, /\non:\n  workflow_dispatch:\n/);
  assert.match(HEAD, /\npermissions: \{\}\n/);
  assert.match(HEAD, /\nconcurrency:\n  group: release\n/);
  // GitHub then stops at the first command that fails, also inside a pipe.
  assert.match(HEAD, /\n    shell: bash\n/);
  const { check, sign, publish } = JOBS;
  assert.match(check, /\n    if: github\.ref == 'refs\/heads\/main'\n/);
  assert.match(sign, /\n    needs: check\n/);
  assert.match(publish, /\n    needs: \[check, sign\]\n/);
  assert.match(sign, /\n    environment: release\n/);
  assert.doesNotMatch(check + publish, /\n +environment:/);
  assert.match(publish, /contents: write/);
  assert.doesNotMatch(check + sign, /: write/);
  // Only the signing job gets the key, and nothing from the repository runs there.
  assert.equal(sign.match(/\$\{\{ secrets\./g).length, 2);
  assert.doesNotMatch(publish, /secrets\./);
  assert.doesNotMatch(sign, /actions\/checkout|setup-node|\b(npm|npx|node) /);
  assert.match(sign, /signer sign --app-version "\$VERSION"/);
  for (const [, version] of WORKFLOW.matchAll(/uses: \S+@(.*)/g)) assert.match(version, /^[\da-f]{40} #/);
  assert.equal(WORKFLOW.match(/actions\/checkout@/g).length, WORKFLOW.match(/persist-credentials: false/g).length);
});

test('a release starts with the approvals, and publishes last', () => {
  const inOrder = (job, ...parts) => {
    const at = parts.map((part) => JOBS[job].indexOf(part));
    assert.ok(at.every((place, i) => place > (at[i - 1] ?? -1)), `${job}: ${at}`);
  };
  inOrder('check', 'name: The key is only', 'run: npm run check:release\n', 'name: This version is new', 'name: The key is protected', 'gh run download', 'actions/upload-artifact');
  inOrder('publish', 'node scripts/latest.mjs files', 'gh release create', 'gh release edit');
});

test('no step is switched off, and no failure is passed over', () => {
  assert.doesNotMatch(WORKFLOW, /continue-on-error|\bset \+/);
  // Only the first job has a condition, and no step.
  assert.deepEqual(WORKFLOW.match(/^[ -]*if:.*/gm), ["    if: github.ref == 'refs/heads/main'"]);
  // What comes after a failure always stops the job.
  const commands = WORKFLOW.replace(/^ +SEEN: .*/m, '');
  for (const [, then] of commands.matchAll(/\|\|(.*)/g)) assert.match(then, /^ \{ echo ".*"; exit 1; \}$/);
  assert.match(JOBS.sign, /\n +curl --fail .* --proto '=https' /);
});

test('the installer that is published is the one that was tested', () => {
  assert.ok(JOBS.check.includes('\n      - run: gh run download "${{ steps.runs.outputs.build }}" --name windows-installer --dir installer\n'));
  assert.match(readFileSync('.github/workflows/build.yml', 'utf8'), /\n +name: windows-installer\r?\n/);
  const passed = (job, action) => [...JOBS[job].matchAll(new RegExp(`actions/${action}-artifact@.*\\n +with:\\n((?: {10}.*\\n)+)`, 'g'))].map(([, how]) => how.replaceAll(' '.repeat(10), ''));
  const upload = (name, path) => [`name: ${name}\npath: ${path}\nif-no-files-found: error\nretention-days: 7\n`];
  assert.deepEqual(passed('check', 'upload'), upload('installer', 'installer/*.exe'));
  assert.deepEqual(passed('sign', 'download'), ['name: installer\npath: installer\n']);
  assert.deepEqual(passed('sign', 'upload'), upload('signature', 'installer/*.sig'));
  assert.deepEqual(passed('publish', 'download'), ['path: files\nmerge-multiple: true\n']);
});

test('a key that the whole repository can use stops a release', () => {
  const name = 'The key is only in the release environment';
  // GitHub fills this in, so the key itself never reaches the job.
  assert.ok(JOBS.check.includes("SEEN: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY != '' || secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD != '' }}\n"));
  assert.equal(run('check', name, { SEEN: 'false' }).passes, true);
  assert.equal(run('check', name, { SEEN: 'true' }).passes, false);
});

test('only an environment for main alone is protected', () => {
  const own = { deployment_branch_policy: { protected_branches: false, custom_branch_policies: true } };
  const main = { type: 'branch', name: 'main' };
  const rules = (...list) => ({ total_count: list.length, branch_policies: list });
  assert.equal(allowsOnlyMain(own, rules(main)), true);
  for (const [environment, list] of [
    [{ deployment_branch_policy: null }, rules(main)],
    [{ deployment_branch_policy: { protected_branches: true, custom_branch_policies: false } }, rules(main)],
    [own, rules()],
    [own, rules({ type: 'tag', name: 'main' })],
    [own, rules({ type: 'branch', name: '*' })],
    [own, rules(main, { type: 'tag', name: 'v*' })],
    // More than GitHub shows at once.
    [own, { total_count: 31, branch_policies: [main] }],
  ])
    assert.equal(allowsOnlyMain(environment, list), false, JSON.stringify([environment, list]));

  const passes = () => run('check', 'The key is protected').passes;
  // Without an answer from GitHub, nothing is protected.
  assert.equal(passes(), false);
  give({ environment: JSON.stringify(own), rules: JSON.stringify(rules(main)) });
  assert.equal(passes(), true);
  give({ rules: JSON.stringify(rules(main, main)) });
  assert.equal(passes(), false);
});

test('only a newer version is released', () => {
  const passes = () => run('check', 'This version is new').passes;
  assert.equal(passes(), false, 'no answer from GitHub');
  give({ tags: 'v1.2.0\nv1.3.0-beta.1\nother\n' });
  assert.equal(passes(), true);
  assert.equal(readFileSync(join(folder, 'output'), 'utf8'), 'version=1.3.0\n');
  for (const tag of ['v1.3.0', 'v1.10.0']) {
    give({ tags: `v1.2.0\n${tag}\n` });
    assert.equal(passes(), false, tag);
  }
  give({ tags: '', 'package.json': '{ "version": "1.4.0" }' });
  assert.equal(passes(), false, 'two versions');
});

test('a release needs both runs of this very commit', () => {
  const find = () => run('check', 'Find the runs of this commit');
  give({ build: '11', full: '22' });
  const { passes, asked } = find();
  assert.equal(passes, true);
  assert.equal(readFileSync(join(folder, 'output'), 'utf8'), 'build=11\n');
  for (const [workflow, event] of [['build.yml', 'push'], ['ui.yml', 'workflow_dispatch']])
    assert.ok(asked.includes(`run list --workflow ${workflow} --commit abc --branch main --event ${event} --status success `), asked);
  for (const missing of ['build', 'full']) {
    give({ build: '11', full: '22', [missing]: '' });
    assert.equal(find().passes, false, missing);
  }
});

test('a signing tool with another checksum never runs', () => {
  writeFileSync(join(folder, 'cargo-tauri'), 'made up');
  execFileSync(BASH, ['--noprofile', '--norc', '-c', 'tar --create --gzip --file given.tgz cargo-tauri'], { cwd: folder });
  rmSync(join(folder, 'cargo-tauri'));
  const passes = (sum) => run('sign', 'Get the signing tool', { TOOL: 'https://example.com/', TOOL_SHA256: sum }).passes;
  assert.match(JOBS.sign, /\n      TOOL: https:\/\/github\.com\/tauri-apps\/tauri\/releases\/download\/tauri-cli-v\d+\.\d+\.\d+\/\S+\n      TOOL_SHA256: [\da-f]{64}\n/);
  assert.equal(passes('0'.repeat(64)), false);
  assert.equal(existsSync(join(folder, 'cargo-tauri')), false);
  assert.equal(passes(createHash('sha256').update(readFileSync(join(folder, 'given.tgz'))).digest('hex')), true);
  assert.equal(existsSync(join(folder, 'cargo-tauri')), true);
});

test('everything goes to a new draft', () => {
  const upload = () => run('publish', 'Upload everything to a draft');
  give({ drafts: '', 'files/latest.json': '{}' });
  const { passes, asked } = upload();
  assert.equal(passes, true);
  assert.match(asked, /release create v1\.3\.0 files\/latest\.json --draft --target abc /);
  give({ drafts: '{"tagName":"v1.3.0"}' });
  const again = upload();
  assert.equal(again.passes, false);
  assert.doesNotMatch(again.asked, /release create/);
});

test('a draft becomes public only when it is whole and still the newest', () => {
  const publish = () => {
    rmSync(join(folder, 'uploaded'), { recursive: true, force: true });
    const { passes, asked } = run('publish', 'Check what GitHub has, then publish');
    const isPublic = /release edit v1\.3\.0 --draft=false --latest/.test(asked);
    assert.equal(passes, isPublic);
    return isPublic;
  };
  const right = { tags: 'v1.2.0\n', 'files/latest.json': '{}', 'there/latest.json': '{}' };
  give(right);
  assert.equal(publish(), true);
  give({ 'there/latest.json': '{ }' });
  assert.equal(publish(), false, 'changed');
  // A newer one came out after the check, and this job ran again.
  give({ ...right, tags: 'v1.2.0\nv1.4.0\n' });
  assert.equal(publish(), false, 'older');
  rmSync(join(folder, 'tags'));
  assert.equal(publish(), false, 'no answer from GitHub');
  give(right);
  rmSync(join(folder, 'there/latest.json'));
  assert.equal(publish(), false, 'missing');
});
