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

function runDirect(...args) {
  const output = spawnSync(binary, args, {
    cwd: temp, env, encoding: 'utf8', timeout: 20000, maxBuffer: 4 * 1024 * 1024,
  });
  assert.equal(output.error, undefined, `${args.join(' ')}: ${output.error}`);
  return { status: output.status, stdout: output.stdout, stderr: output.stderr };
}

function run(...args) {
  return runDirect('--instance', 'isolated', '--home', home, ...args);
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
  assert.equal(agentHelp.status, 0);

  // The bare word: how to ask.
  for (const word of ['help', 'Help', 'HELP']) assertSame(run(word), agentHelp, word);

  // A subcommand: what that subcommand prints for `<subcommand> help`.
  for (const topic of ['agents', 'away', 'channel', 'config', 'daemon', 'dev', 'doctor', 'popup', 'setup', 'todo', 'todo-sync', 'update']) {
    assertSame(run('help', topic), run(topic, 'help'), `help ${topic}`);
  }
  assertSame(run('help', 'TODO'), run('todo', 'help'), 'help TODO');
  assertSame(run('help', 'todo', 'add'), run('todo', 'help', 'add'), 'help todo add');

  // `cursor` is dispatched before `--instance` routing and forwards `cursor help` to `cursor-agent`,
  // so `help cursor` prints what direct `cursor --help` prints.
  const cursorHelp = runDirect('cursor', '--help');
  assertSame(run('help', 'cursor'), cursorHelp, 'help cursor');
  assertSame(run('help', 'CURSOR'), cursorHelp, 'help CURSOR');

  // The HTML guide: one text whatever the case, and not the help for asking.
  const htmlGuide = run('help', 'html');
  assert.equal(htmlGuide.status, 0, htmlGuide.stderr);
  assert.match(htmlGuide.stdout, /```html preview/);
  assert.match(htmlGuide.stdout, /--foreground/);
  assert.notDeepEqual(htmlGuide.stdout, agentHelp.stdout, 'help html printed the help for asking');
  assertSame(run('help', 'HTML'), htmlGuide, 'help HTML');
  assertSame(run('help', 'html', 'preview'), htmlGuide, 'help html preview');
  // The line an Agent reads before it writes one points here, with the name this binary goes by.
  assert.match(agentHelp.stdout, /`[^`\n]*AskHuman[^`\n]* help html`/);

  // Subcommands with no help of their own, and anything else: how to ask, like the bare word.
  for (const word of ['mcp', 'nonsense']) {
    assertSame(run('help', word), agentHelp, `help ${word}`);
  }

  // Nothing above started a daemon or a GUI host.
  for (const socket of ['daemon.sock', 'gui-host.sock']) {
    assert.ok(!fs.existsSync(path.join(home, socket)), `${socket} exists: a line was taken for an ask`);
  }
  console.log('PASS: AskHuman help answers with help and starts nothing');
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
