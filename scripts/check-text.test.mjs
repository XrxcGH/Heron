import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { badCommit, dashLines, privateLines } from './check-text.mjs';

test('commit subjects need a keyword, a colon, and a summary', () => {
  assert.equal(badCommit('ADD: Thing'), false);
  assert.equal(badCommit('MERGE: stage-1/shell into main'), false);
  assert.equal(badCommit('Add thing'), true);
  assert.equal(badCommit('CHORE: Thing'), true);
  assert.equal(badCommit('ADD:'), true);
});

test('long dashes are found by line', () => {
  assert.deepEqual(dashLines('a \u2014 b\nc'), [1]);
  assert.deepEqual(dashLines('a\nb \u2013 c'), [2]);
  assert.deepEqual(dashLines('a - b'), []);
});

test('personal detail is found by line', () => {
  const at = '@';
  assert.deepEqual(privateLines(`ok\nwrite to someone${at}mail.test`), [2]);
  assert.deepEqual(privateLines(['C:', 'Users', 'someone', 'x'].join('\\')), [1]);
  assert.deepEqual(privateLines('Our Secret Project', ['secret project']), [1]);
});

test('example addresses and file names are fine', () => {
  assert.deepEqual(privateLines('sam@example.com, a.b@example.org, sam@mail.example.com, icon@2x.png, icon@1.5x.png'), []);
  assert.deepEqual(privateLines('actions/checkout@v4, actions/checkout@v4.1.2, vite@7.0.0, @scope/name@1.2.3, git@github.com:a/b'), []);
});

test('Dependabot can sign off, and other people at the same domain cannot', () => {
  assert.deepEqual(privateLines('Signed-off-by: dependabot[bot] <support@github.com>'), []);
  assert.deepEqual(privateLines('Signed-off-by: A <other' + '@github.com>'), [1]);
});

test('encoded addresses and addresses that look like image names are found', () => {
  assert.deepEqual(privateLines(['someone', 'mail.test'].join('%40')), [1]);
  assert.deepEqual(privateLines(['someone', '2x.com'].join('@')), [1]);
  assert.deepEqual(privateLines(['someone', '10.0.0.1'].join('@')), [1]);
});

test('a term is found in both forms of an accented letter', () => {
  assert.deepEqual(privateLines('mu\u0308ller', ['M\u00fcller']), [1]);
});

test('a very long line is checked quickly', () => {
  const start = performance.now();
  for (const text of ['a', '/', '\\', '%5c', 'a.', 'a@']) privateLines(text.repeat(200_000));
  assert.ok(performance.now() - start < 5000);
});

test('user folders are found in every common form', () => {
  for (const parts of [['', 'home', 'sam'], ['see ', 'Users', 'sam'], ['', 'c', 'Users', 'sam'], ['', 'mnt', 'c', 'Users', 'sam']]) {
    assert.deepEqual(privateLines(parts.join('/')), [1], parts.join(' '));
  }
  const rare = [
    ['', '', 'server', 'Users', 'sam'].join('\\'),
    ['C:', 'Users', '\u00dcnal'].join('\\'),
    ['C:', 'Users', 'sam'].join('%5C'),
    ['', 'cygdrive', 'c', 'Users', 'sam'].join('/'),
    ['', 'var', 'home', 'sam'].join('/'),
    ['-I', 'home', 'sam'].join('/'),
    ['', 'home', 'runners'].join('/'),
  ];
  for (const path of rare) assert.deepEqual(privateLines(path), [1], path);
  assert.deepEqual(privateLines(`/home/runner/work, C:\\Users\\Public\\x, and '@/home/view'`), []);
  assert.deepEqual(privateLines('src/home/index.ts and https://example.com/users/list'), []);
});

// Made-up detail, put together here so that this file passes its own check.
const ADDRESS = ['someone', 'mail.test'].join('@');
const DASH = '\u2014';
const SCRIPT = join(import.meta.dirname, 'check-text.mjs');
// Git sets variables such as GIT_DIR in a hook, and they would point the scratch commands at the real repository.
const env = {
  ...Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith('GIT_'))),
  GIT_CONFIG_GLOBAL: join(tmpdir(), 'no-such-git-config'),
  GIT_CONFIG_NOSYSTEM: '1',
};

/** A scratch repository with one clean commit. @param {import('node:test').TestContext} t */
function scratch(t) {
  const root = mkdtempSync(join(tmpdir(), 'check-text-'));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 5 }));
  const repo = {
    root,
    git: (...args) => execFileSync('git', args, { cwd: root, env, encoding: 'utf8', stdio: 'pipe' }).trim(),
    write: (file, content) => writeFileSync(join(root, file), content),
    commit(message = 'ADD: Thing') {
      repo.git('add', '-A');
      repo.git('commit', '-q', '--allow-empty', '-m', message);
      return repo.git('rev-parse', 'HEAD');
    },
    check(args = [], input = '') {
      const result = spawnSync(process.execPath, [SCRIPT, ...args], { cwd: root, env, input, encoding: 'utf8' });
      const output = result.stdout + result.stderr;
      assert.ok(!output.includes(ADDRESS), 'the output must not show the detail');
      return { ok: result.status === 0, output };
    },
  };
  repo.git('init', '-q', '-b', 'main');
  repo.git('config', 'user.name', 'Sam');
  repo.git('config', 'user.email', 'sam@example.com');
  repo.write('a.txt', 'clean\n');
  repo.commit();
  return repo;
}

test('a clean repository passes', (t) => {
  const { ok, output } = scratch(t).check();
  assert.ok(ok, output);
});

test('detail added in one commit and removed in the next is found, with its file, line, and commit', (t) => {
  const repo = scratch(t);
  repo.write('a.txt', `clean\n${ADDRESS}\n`);
  const bad = repo.commit();
  repo.write('a.txt', 'clean\n');
  repo.commit('FIX: Thing');
  const { ok, output } = repo.check();
  assert.equal(ok, false);
  assert.match(output, new RegExp(`a\\.txt:2 has personal detail, commit ${bad.slice(0, 10)}`));
});

test('any text file is checked, whatever its extension, and binary files are not', (t) => {
  const repo = scratch(t);
  const names = ['a.txt', 'b.svg', 'c.lock', 'd.csv', 'package-lock.json', 'OFL.txt', 'LICENSE'];
  for (const name of names) repo.write(name, ADDRESS);
  repo.write('utf16.log', Buffer.from(`\ufeff${ADDRESS}`, 'utf16le'));
  repo.write('utf16be.log', Buffer.from(`\ufeff${ADDRESS}`, 'utf16le').swap16());
  repo.write('image.bin', `\0${ADDRESS}`);
  const { output } = repo.check();
  for (const name of [...names, 'utf16.log', 'utf16be.log']) assert.ok(output.includes(`${name}:1 has personal detail`), name);
  assert.ok(!output.includes('image.bin'));
});

test('--staged reads the staged content, not the file on disk', (t) => {
  const repo = scratch(t);
  repo.write('a.txt', ADDRESS);
  repo.write('b.txt', DASH);
  repo.git('add', '-A');
  repo.write('a.txt', 'clean\n');
  repo.write('b.txt', 'clean\n');
  const { ok, output } = repo.check(['--staged']);
  assert.equal(ok, false);
  assert.match(output, /a\.txt:1 has personal detail, staged/);
  assert.match(output, /b\.txt:1 has a long dash, staged/);
  repo.git('add', '-A');
  repo.write('a.txt', ADDRESS);
  assert.ok(repo.check(['--staged']).ok);
});

test('file names are checked when staged and in old commits, and are not shown', (t) => {
  const repo = scratch(t);
  // The same content under a clean name first, so git stores one blob for both.
  repo.write(`${ADDRESS}.txt`, 'clean\n');
  repo.git('add', '-A');
  assert.match(repo.check(['--staged']).output, /A file name has personal detail, staged as blob/);
  repo.commit();
  repo.git('rm', '-q', `${ADDRESS}.txt`);
  repo.commit('REMOVE: Thing');
  assert.match(repo.check().output, /A file name has personal detail, commit/);
});

test('commit messages and addresses are checked', (t) => {
  const repo = scratch(t);
  repo.commit(`ADD: Thing\n\nThanks to ${ADDRESS}`);
  repo.git('-c', `user.email=${ADDRESS}`, 'commit', '-q', '--allow-empty', '-m', 'Add thing');
  const { output } = repo.check();
  assert.match(output, /Message line 3 has personal detail/);
  assert.match(output, /The author address is personal detail/);
  assert.match(output, /The committer address is personal detail/);
  assert.match(output, /The subject does not follow/);
});

test('names of people and addresses without a full domain are checked', (t) => {
  const repo = scratch(t);
  repo.write('.git/info/exclude', '.private-terms\n');
  repo.write('.private-terms', 'zebrafish\n');
  repo.git('-c', 'user.name=Zebrafish', 'commit', '-q', '--allow-empty', '-m', 'ADD: Thing');
  repo.git('-c', 'user.email=someone@computer', 'commit', '-q', '--allow-empty', '-m', 'ADD: Thing');
  const { output } = repo.check();
  for (const role of ['author', 'committer']) {
    assert.match(output, new RegExp(`The ${role} name is personal detail`));
    assert.match(output, new RegExp(`The ${role} address is personal detail`));
  }
});

test('tags and the names of branches and tags are checked', (t) => {
  const repo = scratch(t);
  const zero = '0'.repeat(40);
  const push = (ref) => repo.check(['--push'], `${ref} ${repo.git('rev-parse', ref)} ${ref} ${zero}\n`);
  repo.git('tag', '-a', 'good', '-m', 'Release');
  assert.ok(push('refs/tags/good').ok);
  assert.ok(repo.check().ok);
  repo.git('tag', '-a', 'message', '-m', `Thanks to ${ADDRESS}`);
  repo.git('tag', '-a', 'nested', 'message', '-m', 'Release');
  for (const tag of ['message', 'nested']) assert.match(push(`refs/tags/${tag}`).output, /Tag line 6 has personal detail/);
  assert.match(repo.check().output, /Tag line 6 has personal detail/);
  repo.git('-c', 'user.email=someone@computer', 'tag', '-a', 'tagger', '-m', 'Release');
  assert.match(push('refs/tags/tagger').output, /The tagger address is personal detail/);
  repo.git('branch', ADDRESS);
  assert.match(push(`refs/heads/${ADDRESS}`).output, /A branch or tag name has personal detail/);
  repo.git('tag', 'file', 'HEAD:a.txt');
  assert.match(push('refs/tags/file').output, /A tag must point at a commit/);
});

test('content that only a merge commit adds is found', (t) => {
  const repo = scratch(t);
  repo.git('switch', '-qc', 'side');
  repo.commit();
  repo.git('switch', '-q', 'main');
  repo.commit();
  repo.git('merge', '-q', '--no-commit', '--no-ff', 'side');
  repo.write('a.txt', ADDRESS);
  repo.commit('MERGE: side into main');
  repo.write('a.txt', 'clean\n');
  repo.commit('FIX: Thing');
  assert.match(repo.check().output, /a\.txt:1 has personal detail, commit/);
});

test('long dashes count in current files only, and not in lock files or font licenses', (t) => {
  const repo = scratch(t);
  for (const name of ['package-lock.json', 'Cargo.lock', 'OFL.txt']) repo.write(name, DASH);
  repo.write('a.txt', DASH);
  repo.commit();
  const { output } = repo.check();
  assert.match(output, /a\.txt:1 has a long dash/);
  assert.match(output, /Problems found: 1\b/);
  repo.write('a.txt', 'clean\n');
  repo.commit('FIX: Thing');
  assert.ok(repo.check().ok);
});

test('--push checks only commits that the remote does not have', (t) => {
  const repo = scratch(t);
  const zero = '0'.repeat(40);
  const line = (local, remote) => `refs/heads/main ${local} refs/heads/main ${remote}\n`;
  repo.write('a.txt', ADDRESS);
  const bad = repo.commit();
  repo.write('a.txt', 'clean\n');
  const fixed = repo.commit('FIX: Thing');
  const last = repo.commit('ADD: More');
  const push = (input, ...args) => repo.check(['--push', ...args], input);

  assert.equal(push(line(last, zero)).ok, false, 'a new branch');
  assert.equal(push(line(last, `${bad.slice(0, -4)}0000`)).ok, false, 'a remote commit that is not here');
  assert.equal(push(line(last, repo.git('rev-parse', `${bad}^`))).ok, false, 'the bad commit is new');
  assert.ok(push(line(last, fixed)).ok, 'the remote has the bad commit');
  assert.ok(push(`(delete) ${zero} refs/heads/main ${bad}\n`).ok, 'a deletion');
  assert.ok(push('').ok, 'nothing to push');
  repo.git('update-ref', 'refs/remotes/origin/main', fixed);
  assert.ok(push(line(last, zero), '--remote', 'origin').ok, 'a new branch on a remote with the bad commit');
  assert.equal(push(line(last, zero), '--remote', 'other').ok, false, 'another remote');
});

test('--message checks a message file', (t) => {
  const repo = scratch(t);
  const check = (text) => {
    repo.write('message', text);
    return repo.check(['--message', 'message']);
  };
  assert.ok(check('ADD: Thing\n\n# A comment\n').ok);
  assert.ok(check(`ADD: Thing\n# ${'-'.repeat(24)} >8 ${'-'.repeat(24)}\n-${ADDRESS}\n`).ok);
  assert.equal(check('Add thing\n').ok, false);
  assert.match(check(`ADD: Thing\n\n${ADDRESS}\n`).output, /Message line 3/);
});

test('in a real commit, comment lines count only when git keeps them', (t) => {
  const repo = scratch(t);
  repo.write('a.txt', ADDRESS);
  repo.commit();
  repo.write('.git/hooks/commit-msg', `#!/bin/sh\nexec "${process.execPath}" "${SCRIPT}" --message "$1"\n`.replaceAll('\\', '/'));
  chmodSync(join(repo.root, '.git/hooks/commit-msg'), 0o755);
  repo.write('.git/editor', '#!/bin/sh\n{ echo "FIX: Thing"; cat "$1"; } > "$1.new" && mv "$1.new" "$1"\n');
  repo.git('config', 'core.editor', 'sh .git/editor');
  // The branch name is in the comments, and the removed line is in the diff that --verbose adds.
  repo.git('switch', '-qc', ADDRESS);
  repo.write('a.txt', 'clean\n');
  repo.git('add', '-A');
  repo.git('-c', 'core.commentChar=;', 'commit', '-q', '--verbose');
  repo.git('commit', '-q', '--allow-empty');
  assert.equal(repo.git('log', '-1', '--format=%B'), 'FIX: Thing');
  assert.throws(() => repo.git('commit', '-q', '--allow-empty', '-m', `ADD: Thing\n\n# ${ADDRESS}`), /Message line 3/);
});

test('the terms file works as UTF-16 and from a linked worktree', (t) => {
  const repo = scratch(t);
  repo.write('.git/info/exclude', '.private-terms\ntree\n');
  repo.write('.private-terms', Buffer.from('\ufeffm\u00fcller\r\n', 'utf16le'));
  repo.git('worktree', 'add', '-q', 'tree', '-b', 'side');
  repo.write('tree/a.txt', Buffer.from('M\u00fcller', 'latin1'));
  const result = spawnSync(process.execPath, [SCRIPT], { cwd: join(repo.root, 'tree'), env, encoding: 'utf8' });
  assert.match(result.stderr, /a\.txt:1 has personal detail/);
});

test('a failure says so without a path or a stack trace', (t) => {
  const repo = scratch(t);
  const missing = repo.check(['--message', 'no-such-folder/file']);
  assert.equal(missing.output, 'No .private-terms here, so only addresses and user folders count as personal detail.\nThe check could not run: ENOENT.\n');
  repo.git('update-ref', '-d', 'HEAD');
  const { ok, output } = repo.check();
  assert.equal(ok, false);
  assert.match(output, /could not run: a git command failed/);
  assert.doesNotMatch(output, /\n {4}at /);
});

test('--repo checks another repository with the terms of the current one', (t) => {
  const here = scratch(t);
  const wiki = scratch(t);
  here.write('.git/info/exclude', '.private-terms\n');
  here.write('.private-terms', 'secret project\r\n');
  wiki.write('Home.md', 'Our Secret Project');
  assert.ok(here.check().ok);
  const { ok, output } = here.check(['--repo', wiki.root]);
  assert.equal(ok, false);
  assert.match(output, /Home\.md:1 has personal detail/);
  // A plain folder inside a repository must not pass because the repository around it does.
  mkdirSync(join(here.root, 'folder'));
  assert.equal(here.check(['--repo', join(here.root, 'folder')]).ok, false);
});
