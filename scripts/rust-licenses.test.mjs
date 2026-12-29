import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isAllowed } from './rust-licenses.mjs';

test('one allowed choice is enough, and everything joined by AND must be allowed', () => {
  for (const good of ['MIT', 'MIT/GPL-3.0', 'GPL-3.0 OR Apache-2.0', '(MIT OR Apache-2.0) AND Unicode-3.0']) assert.equal(isAllowed(good), true, good);
  for (const bad of [null, '', 'GPL-3.0', 'MIT AND GPL-3.0', 'LicenseRef-Other']) assert.equal(isAllowed(bad), false, String(bad));
});
