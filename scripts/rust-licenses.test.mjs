import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isAllowed, moreText } from './rust-licenses.mjs';

test('one allowed choice is enough, and everything joined by AND must be allowed', () => {
  for (const good of ['MIT', 'MIT/GPL-3.0', 'GPL-3.0 OR Apache-2.0', '(MIT OR Apache-2.0) AND Unicode-3.0']) assert.equal(isAllowed(good), true, good);
  for (const bad of [null, '', 'GPL-3.0', 'MIT AND GPL-3.0', 'LicenseRef-Other']) assert.equal(isAllowed(bad), false, String(bad));
});

test('a license comment at the top of a code file is found, and a file without one stops the build', () => {
  const license = 'Copyright (c) 2025, SOMEONE\nRedistribution is permitted.';
  assert.equal(moreText('a.h', `/*\n** A note.\n*/\n/*\n${license.replace(/^/gm, '** ')}\n*/\nint a; /* Copyright other */`), `A note.\n\n\n${license}`);
  assert.equal(moreText('LICENSE-a', `${license}\n`), license);
  for (const none of ['', 'int a;', '/* Only a note. */ int a;']) assert.throws(() => moreText('a.h', none), /no license text/);
});
