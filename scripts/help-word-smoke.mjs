// Real-process regression for `AskHuman help …` (docs/specs/ask-call-shapes.md D19): the word is a request
// for help, never a question for the human. A private instance, no GUI, channel credentials or model calls.
// If a line below were taken for an ask it would start a daemon and wait for an answer that never comes,
// so the run would time out and the daemon socket would exist.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

const binary = path.resolve(process.argv[2] ?? 'src-tauri/target/local-install/AskHuman');
assert.ok(fs.statSync(binary).isFile(), 'pass a freshly built AskHuman executable');
const temp = fs.realpathSync(fs.mkdtempSync(path.join(process.platform === 'darwin' ? '/tmp' : os.tmpdir(), 'ahhw-')));
const home = path.join(temp, 'instance');
fs.mkdirSync(home);
// No window can open here, whatever a regression makes of a line below.
fs.writeFileSync(path.join(home, 'config.json'), JSON.stringify({
  general: { popupPrewarm: false, menuBarIcon: 'off' }, channels: { popup: { enabled: false } },
}));
// A private account home, and none of the caller's AskHuman variables.
const env = { ...process.env, HOME: temp };
for (const name of Object.keys(env)) if (name.startsWith('ASKHUMAN_')) delete env[name];

function run(...args) {
  const output = spawnSync(binary, ['--instance', 'isolated', '--home', home, ...args], {
    cwd: temp, env, encoding: 'utf8', timeout: 20000, maxBuffer: 4 * 1024 * 1024,
  });
  assert.equal(output.error, undefined, `${args.join(' ')}: ${output.error}`);
  return { status: output.status, stdout: output.stdout, stderr: output.stderr };
}

// `a` printed what `b` prints, text and exit code alike.
function assertSame(a, b, what) {
  assert.equal(a.status, 0, `${what}: ${a.stderr}`);
  assert.equal(b.status, 0, `${what}: ${b.stderr}`);
  assert.ok(a.stdout.length + a.stderr.length > 0, `${what}: printed nothing`);
  assert.deepEqual(a, b, what);
}

try {
  const agentHelp = run('--agent-help');
  const generalHelp = run('--help');
  assert.equal(agentHelp.status, 0);
  assert.equal(generalHelp.status, 0);
  assert.notEqual(agentHelp.stdout, generalHelp.stdout);

  // The bare word: how to ask.
  for (const word of ['help', 'Help', 'HELP']) assertSame(run(word), agentHelp, word);

  // A subcommand: what that subcommand prints for `<subcommand> help`.
  for (const topic of ['agents', 'channel', 'config', 'dev', 'doctor', 'popup', 'setup', 'todo']) {
    assertSame(run('help', topic), run(topic, 'help'), `help ${topic}`);
  }
  assertSame(run('help', 'TODO'), run('todo', 'help'), 'help TODO');
  assertSame(run('help', 'todo', 'add'), run('todo', 'help', 'add'), 'help todo add');

  // Subcommands with no help of their own, and anything else: the general help.
  for (const word of ['away', 'daemon', 'update', 'mcp', 'cursor', 'nonsense']) {
    assertSame(run('help', word), generalHelp, `help ${word}`);
  }

  // Nothing above started a daemon or a GUI host.
  for (const socket of ['daemon.sock', 'gui-host.sock']) {
    assert.ok(!fs.existsSync(path.join(home, socket)), `${socket} exists: a line was taken for an ask`);
  }
  console.log('PASS: AskHuman help answers with help and starts nothing');
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
