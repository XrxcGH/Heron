// Checks the rules that a script can check. `npm run check:text` covers the whole history of HEAD and the files on disk.
//
//   --staged         checks what is staged, for the pre-commit hook
//   --message FILE   checks one commit message, for the commit-msg hook
//   --push           checks the commits, tags, and names a push would send, from git's pre-push lines on stdin
//   --remote NAME    with --push, skips commits already known to be on that remote
//   --repo PATH      checks another repository, such as the wiki, with the `.private-terms` of the current one
//
// Personal detail means an email address outside the example domains, a path in someone's user folder, or a word listed
// in `.private-terms`. That file has one term per line, stays on the computer, and is ignored by git. A problem names the
// file, line, and commit, never the detail, because the output may reach a public log.
//
// Long dashes are a matter of style, so only current or staged files are checked for them, never old commits.
import { isUtf8 } from 'node:buffer';
import { execFileSync } from 'node:child_process';
import { existsSync, lstatSync, readFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { parseArgs } from 'node:util';

const COMMIT = /^(ADD|UPDATE|FIX|DOCS|TEST|BUILD|REMOVE|MERGE): \S/;
// GitHub's own merge commit for a pull request check is not one of ours.
const GITHUB_MERGE = /^Merge [0-9a-f]{40} into [0-9a-f]{40}$/;
// The last part of a domain starts with a letter, so `name@1.2.3` is a version. The first check keeps long lines fast.
const ADDRESS = /(?<![\p{L}\p{N}_.+-])[\p{L}\p{N}_.+-]+@(?:(?:[\p{L}\p{N}_-]+\.)+\p{L}[\p{L}\p{N}_-]+|\d+(?:\.\d+){3})/giu;
// `icon@2x.png` is a file name. `git@github.com` is the same for everyone, and Dependabot signs off with support@github.com.
const SAFE_ADDRESS =
  /(@(([\w-]+\.)*example\.(com|net|org)|users\.noreply\.github\.com|\d+(\.\d+)?x\.(png|jpe?g|gif|svg|webp))|^(noreply|git|support)@github\.com)$/i;
// What may come before the users folder: a drive, a compiler flag, a mounted drive, /var, a network share, or nothing.
const FOLDER_START =
  /(?:\b[a-z](?::|%3a)|(?<![\w-])-[a-z]|(?<![\w.~@\\/-])(?:(?:\/(?:mnt|cygdrive))?\/[a-z]|\/var|\\{2,}[\w.$-]+(?:\\+[\w.$-]+)?)?)/;
const SLASH = /(?:[\\/]|%5c|%2f)+/;
// The public folder and the one on GitHub's build computers name no person.
const PERSON = /(?!(?:public|runner)(?![\w.-]))[\p{L}\p{N}_]/u;
const USER_FOLDER = new RegExp([FOLDER_START, SLASH, /(?:users|home)/, SLASH, PERSON].map((part) => part.source).join(''), 'iu');
// Tools and font authors write these, so their dashes are not ours to change.
const DASHES_ALLOWED = ['package-lock.json', 'Cargo.lock', 'OFL.txt'];

/** @param {string} subject */
export function badCommit(subject) {
  return !COMMIT.test(subject) && !GITHUB_MERGE.test(subject);
}

/** The 1-based numbers of the lines that hold an em or en dash. @param {string} text */
export function dashLines(text) {
  return text.split('\n').flatMap((line, index) => (/[\u2013\u2014]/.test(line) ? [index + 1] : []));
}

/**
 * The 1-based numbers of the lines that hold personal detail.
 * @param {string} text
 * @param {string[]} terms
 */
export function privateLines(text, terms = []) {
  // An accented letter can be stored in two ways, and NFC makes them equal.
  const lowerTerms = terms.map((term) => term.normalize('NFC').toLowerCase());
  return text.normalize('NFC').split('\n').flatMap((line, index) => {
    const addresses = line.replaceAll('%40', '@').match(ADDRESS) ?? [];
    const lower = line.toLowerCase();
    const found =
      addresses.some((address) => !SAFE_ADDRESS.test(address)) ||
      USER_FOLDER.test(line) ||
      lowerTerms.some((term) => lower.includes(term));
    return found ? [index + 1] : [];
  });
}

/** The text of a file, or null when it is binary. Windows tools may write UTF-16, which starts with a mark. */
function toText(/** @type {Buffer} */ bytes) {
  if (bytes[0] === 0xff && bytes[1] === 0xfe) return bytes.toString('utf16le');
  if (bytes[0] === 0xfe && bytes[1] === 0xff) return new TextDecoder('utf-16be').decode(bytes);
  if (bytes.includes(0)) return null;
  return bytes.toString(isUtf8(bytes) ? 'utf8' : 'latin1');
}

/** Checks one repository. Each method returns its problems as lines of text. */
function checker(/** @type {string} */ root, /** @type {string[]} */ terms) {
  const git = (/** @type {string[]} */ args, input = '') =>
    execFileSync('git', args, { cwd: root, input, maxBuffer: Infinity, stdio: 'pipe' });
  const fields = (/** @type {string[]} */ args, input = '') => git(args, input).toString('utf8').split('\0');

  /** Reads blobs in one git process. @param {string[]} ids */
  function* readBlobs(ids) {
    const output = git(['cat-file', '--batch'], ids.map((id) => `${id}\n`).join(''));
    let at = 0;
    for (const id of ids) {
      const end = output.indexOf('\n', at);
      const [, type, size] = output.toString('utf8', at, end).split(' ');
      if (type !== 'blob') throw new Error(`Cannot read blob ${id}`);
      const start = end + 1;
      at = start + Number(size) + 1;
      yield /** @type {const} */ ([id, output.subarray(start, at - 1)]);
    }
  }

  const badName = (/** @type {string} */ path) => privateLines(path, terms).length > 0;

  /** `where` names the commit, or gives another way to find a file whose name cannot be shown. */
  function nameProblems(/** @type {string} */ path, /** @type {string} */ where) {
    return badName(path) ? [`A file name has personal detail, ${where}`] : [];
  }

  function contentProblems(/** @type {string} */ path, /** @type {Buffer} */ bytes, /** @type {string} */ where, dashes = false) {
    const text = toText(bytes);
    if (!text) return [];
    const name = badName(path) ? '(name not shown)' : path;
    const checkDashes = dashes && !DASHES_ALLOWED.includes(basename(path));
    return [
      ...privateLines(text, terms).map((line) => `${name}:${line} has personal detail, ${where}`),
      ...(checkDashes ? dashLines(text).map((line) => `${name}:${line} has a long dash, ${where}`) : []),
    ];
  }

  function currentFiles() {
    return fields(['ls-files', '-coz', '--exclude-standard', '--deduplicate']).flatMap((path, index) => {
      const file = join(root, path);
      if (!path || !lstatSync(file, { throwIfNoEntry: false })?.isFile()) return [];
      const where = `current file ${index + 1}`;
      return [...nameProblems(path, where), ...contentProblems(path, readFileSync(file), where, true)];
    });
  }

  function stagedFiles() {
    const files = fields(['ls-files', '-sz']).flatMap((entry) => {
      const [, mode, id, path] = entry.match(/^(\d+) (\w+) \d\t(.*)$/s) ?? [];
      // Mode 160000 is a submodule, which has no blob here.
      return path && mode !== '160000' ? [{ id, path }] : [];
    });
    const blobs = new Map(readBlobs([...new Set(files.map((file) => file.id))]));
    return files.flatMap(({ id, path }) => {
      const where = `staged as blob ${id.slice(0, 10)}`;
      return [...nameProblems(path, where), ...contentProblems(path, blobs.get(id), where, true)];
    });
  }

  /** @param {string[]} range arguments for git rev-list */
  function commits(range) {
    const ids = git(['rev-list', '--reverse', ...range]).toString('utf8');
    // The oldest commit of each blob and name. A raw diff gives every name a blob ever had, and rev-list only one.
    const blobs = new Map();
    const names = new Map();
    const raw = fields(['diff-tree', '--stdin', '-r', '--root', '-m', '--no-renames', '-z'], ids);
    let commit = '';
    for (let i = 0; i < raw.length; i++) {
      if (!raw[i].startsWith(':')) {
        commit = raw[i].slice(0, 10);
        continue;
      }
      const [, mode, , id, status] = raw[i].split(' ');
      const path = raw[++i];
      if (status === 'D') continue;
      if (!names.has(path)) names.set(path, commit);
      if (mode !== '160000' && !blobs.has(id)) blobs.set(id, { path, commit });
    }
    const problems = [...names].flatMap(([path, first]) => nameProblems(path, `commit ${first}`));
    for (const [id, bytes] of readBlobs([...blobs.keys()])) {
      const { path, commit: first } = blobs.get(id);
      problems.push(...contentProblems(path, bytes, `commit ${first}`));
    }
    for (const entry of fields(['log', '-z', '--no-show-signature', '--format=%H%n%an%n%ae%n%cn%n%ce%n%B', ...range])) {
      if (!entry) continue;
      const [hash, author, authorAddress, committer, committerAddress, ...message] = entry.split('\n');
      const where = `commit ${hash.slice(0, 10)}`;
      problems.push(...personProblems('author', author, authorAddress, where));
      problems.push(...personProblems('committer', committer, committerAddress, where));
      problems.push(...messageProblems(message.join('\n'), where));
    }
    return problems;
  }

  /** Git makes up an address such as name@computer when none is set, so only known safe addresses pass. */
  function personProblems(/** @type {string} */ role, /** @type {string} */ name, /** @type {string} */ address, /** @type {string} */ where) {
    return [
      ...(privateLines(name, terms).length ? [`The ${role} name is personal detail, ${where}`] : []),
      ...(!SAFE_ADDRESS.test(address) || privateLines(address, terms).length
        ? [`The ${role} address is personal detail, ${where}`]
        : []),
    ];
  }

  /** Checks a branch or tag name, and the message and tagger when the tag has them. */
  function refProblems(/** @type {string} */ ref, /** @type {string} */ id) {
    const problems = badName(ref) ? [`A branch or tag name has personal detail, object ${id.slice(0, 10)}`] : [];
    // A tag can point at another tag.
    for (;;) {
      const where = `object ${id.slice(0, 10)}`;
      const type = git(['cat-file', '-t', id]).toString('utf8').trim();
      if (type === 'commit') return problems;
      if (type !== 'tag') return [...problems, `A tag must point at a commit, because nothing else is checked, ${where}`];
      const tag = git(['cat-file', 'tag', id]).toString('utf8');
      problems.push(...privateLines(tag, terms).map((line) => `Tag line ${line} has personal detail, ${where}`));
      const [header] = tag.split('\n\n');
      const [, name, address] = header.match(/^tagger (.*?) ?<(.*)>/m) ?? [];
      if (address !== undefined) problems.push(...personProblems('tagger', name, address, where));
      id = header.split('\n')[0].replace('object ', '');
    }
  }

  function tags() {
    const refs = git(['for-each-ref', '--merged=HEAD', '--format=%(objectname) %(refname)', 'refs/tags']).toString('utf8');
    return refs.split('\n').filter(Boolean).flatMap((line) => {
      const [id, ref] = line.split(' ');
      return refProblems(ref, id);
    });
  }

  function messageProblems(/** @type {string} */ message, /** @type {string} */ where) {
    const [subject] = message.trim().split('\n');
    return [
      ...(badCommit(subject) ? [`The subject does not follow KEYWORD: Summary, ${where}`] : []),
      ...privateLines(message, terms).map((line) => `Message line ${line} has personal detail, ${where}`),
    ];
  }

  function messageFile(/** @type {string} */ file) {
    const text = readFileSync(file, 'utf8');
    // Git sets this in the hook when no editor was used, and then it keeps every line.
    if (process.env.GIT_EDITOR === ':') return messageProblems(text, 'new commit');
    // `git commit --verbose` puts the diff below this line, and git drops it along with the comment lines.
    const [message] = text.split(/^\S+ -{24} >8 -{24}\r?$/m);
    return messageProblems(git(['stripspace', '--strip-comments'], message).toString('utf8'), 'new commit');
  }

  /** @param {string} input git's pre-push lines: local ref, local id, remote ref, remote id */
  function push(input, /** @type {string | undefined} */ remote) {
    const isZero = (/** @type {string} */ id) => /^0+$/.test(id);
    const refs = input.split('\n').filter(Boolean).map((line) => line.trim().split(' '));
    const tips = refs.map((ref) => ref[1]).filter((id) => !isZero(id));
    if (!tips.length) return [];
    const problems = refs.flatMap(([, id, ref]) => (isZero(id) ? [] : refProblems(ref, id)));
    // The remote may have a commit that was never fetched. Git cannot leave that out, so more commits are checked.
    const known = refs.map((ref) => ref[3]).filter((id) => {
      if (isZero(id)) return false;
      const [found] = git(['cat-file', '--batch-check'], `${id}\n`).toString('utf8').split('\n');
      return !found.endsWith(' missing');
    });
    return [...problems, ...commits([...tips, '--not', ...known, ...(remote ? [`--remotes=${remote}`] : []), '--'])];
  }

  return { currentFiles, stagedFiles, commits, tags, messageFile, push };
}

function main() {
  const { values } = parseArgs({
    options: {
      staged: { type: 'boolean' },
      push: { type: 'boolean' },
      remote: { type: 'string' },
      message: { type: 'string' },
      repo: { type: 'string' },
    },
  });
  const revParse = (/** @type {string} */ option, cwd = process.cwd()) =>
    execFileSync('git', ['rev-parse', '--path-format=absolute', option], { cwd, encoding: 'utf8', stdio: 'pipe' }).trim();
  const here = revParse('--show-toplevel');
  // Git would answer for the repository around a plain folder, and the folder itself would go unchecked.
  if (values.repo && revParse('--show-prefix', values.repo)) throw new Error('--repo needs the top folder of a repository');
  const root = values.repo ? revParse('--show-toplevel', values.repo) : here;

  // A linked worktree does not get the ignored file, so look in the main one too.
  const termsFile = [here, join(revParse('--git-common-dir'), '..')]
    .map((folder) => join(folder, '.private-terms'))
    .find((file) => existsSync(file));
  if (!termsFile) console.log('No .private-terms here, so only addresses and user folders count as personal detail.');
  const termsText = termsFile ? toText(readFileSync(termsFile)) : '';
  if (termsText === null) throw new Error('.private-terms is not a text file');
  const terms = termsText.split('\n').map((term) => term.trim()).filter(Boolean);

  const check = checker(root, terms);
  let problems;
  if (values.staged) problems = check.stagedFiles();
  else if (values.message) problems = check.messageFile(values.message);
  else if (values.push) problems = check.push(readFileSync(0, 'utf8'), values.remote);
  else problems = [...check.currentFiles(), ...check.commits(['HEAD', '--']), ...check.tags()];

  for (const problem of problems) console.error(problem);
  console.log(problems.length ? `Problems found: ${problems.length}` : 'Text and commit messages are fine.');
  process.exitCode = problems.length ? 1 : 0;
}

if (import.meta.main) {
  try {
    main();
  } catch (error) {
    // Messages from Node and git can hold a path in someone's user folder, so they are not shown.
    const gitFailed = 'a git command failed. It needs a repository with at least one commit';
    console.error(`The check could not run: ${error.code ?? (error.status === undefined ? error.message : gitFailed)}.`);
    process.exitCode = 1;
  }
}
