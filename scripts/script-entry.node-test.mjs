import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scripts = path.dirname(fileURLToPath(import.meta.url));

// Node resolves symlinks for the entry module, while process.argv[1] keeps the path it was given. A script started
// through a symlink (a worktree under /tmp on macOS is behind one) must still recognise itself as the entry point.
function startedThroughSymlink(t, script, args) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'askhuman-entry-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const link = path.join(directory, 'scripts');
  fs.symlinkSync(scripts, link);
  return spawnSync(process.execPath, [path.join(link, script), ...args], { encoding: 'utf8' });
}

test('dev.mjs runs when it is started through a symlinked path', (t) => {
  const result = startedThroughSymlink(t, 'dev.mjs', ['--development-capabilities']);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), { systemFixture: 2 });
});

test('dev-build-record.mjs runs when it is started through a symlinked path', (t) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'askhuman-entry-root-')));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(path.join(root, 'src'));
  fs.writeFileSync(path.join(root, 'src/main.ts'), 'export const version = 1;\n');
  const result = startedThroughSymlink(t, 'dev-build-record.mjs', ['snapshot', root]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout.trim(), /^[0-9a-f]{64}$/);
});
