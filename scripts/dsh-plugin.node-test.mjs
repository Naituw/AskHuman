// Hermetic end-to-end checks of the DeepSeek Harness plugin AskHuman installs
// (src-tauri/resources/integrations/dsh/plugin.mjs).
//
// The generated plugin is rendered exactly as `dsh_plugin.rs` renders it, then loaded against a
// fake host (the `ctx` a Cordis host hands to a plugin) and a fake AskHuman executable that records
// every call and answers from a canned reply table. No DeepSeek Harness install, no daemon and no
// network are involved, so this runs anywhere `node --test` does, except that the stand-in
// AskHuman is a script with a shebang line, which Windows does not run.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test as nodeTest } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

const test = (name, body) =>
  nodeTest(name, { skip: process.platform === 'win32' && 'the stand-in AskHuman is a shebang script' }, body);

const TEMPLATE = fileURLToPath(new URL('../src-tauri/resources/integrations/dsh/plugin.mjs', import.meta.url));
const CONFIG_TOKEN = '__ASKHUMAN_CONFIG_JSON__';
const LONG_TIMEOUT_MS = 86_400_000;

// The stand-in for `AskHuman`: hook invocations log their argv + stdin payload and print the canned
// reply for that argv (nothing when there is none, or never when it is told to hang); `__dsh-host`
// plays the daemon's side of the bridge, logging every frame the plugin writes and replaying the
// scripted frames after `hello` (a frame with `afterDone` waits for the answer to that command).
function fakeAskHumanSource(dir) {
  return `#!${process.execPath}
const fs = require('fs');
const path = require('path');
const DIR = ${JSON.stringify(dir)};
const args = process.argv.slice(2);
const log = (file, value) => fs.appendFileSync(path.join(DIR, file), JSON.stringify(value) + '\\n');
const readJson = (file, fallback) => { try { return JSON.parse(fs.readFileSync(path.join(DIR, file), 'utf8')); } catch { return fallback; } };
if (args[0] === '__dsh-host') {
  let buffer = '';
  let started = false;
  const done = new Set();
  let waiting = readJson('bridge-script.json', []);
  const flush = () => {
    const ready = waiting.filter((frame) => !frame.afterDone || done.has(frame.afterDone));
    waiting = waiting.filter((frame) => !ready.includes(frame));
    for (const frame of ready) {
      const { afterDone, ...wire } = frame;
      process.stdout.write(JSON.stringify(wire) + '\\n');
    }
  };
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk) => {
    buffer += chunk;
    for (let end = buffer.indexOf('\\n'); end >= 0; end = buffer.indexOf('\\n')) {
      const line = buffer.slice(0, end);
      buffer = buffer.slice(end + 1);
      if (!line) continue;
      const frame = JSON.parse(line);
      log('bridge.jsonl', frame);
      if (frame.type === 'done') done.add(frame.commandId);
      if (frame.type === 'hello') started = true;
      if (started) flush();
    }
  });
  process.stdin.on('end', () => process.exit(0));
} else {
  process.on('SIGTERM', () => { log('calls.jsonl', { args, event: 'terminated' }); process.exit(0); });
  let input = '';
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk) => { input += chunk; });
  process.stdin.on('end', () => {
    let payload = null;
    try { payload = JSON.parse(input); } catch {}
    log('calls.jsonl', { args, payload, env: { DSH_SESSION_ID: process.env.DSH_SESSION_ID, DSH_SHELL: process.env.DSH_SHELL }, cwd: process.cwd() });
    const reply = readJson('replies.json', {})[args.join(' ')];
    if (reply === undefined) return;
    if (reply && reply.__hang) { setInterval(() => {}, 1000); return; }
    process.stdout.write(JSON.stringify(reply));
  });
}
`;
}

let importCounter = 0;

// A Cordis-like `ctx`: events dispatch to every handler (prepended ones first); a waterfall event
// hands each handler a `next` that reaches the following handler and finally the host's default.
function makeCtx(services) {
  const handlers = new Map();
  const disposers = [];
  return {
    agents: new Map(),
    on(event, fn, prepend = false) {
      const list = handlers.get(event) ?? [];
      if (prepend) list.unshift(fn);
      else list.push(fn);
      handlers.set(event, list);
    },
    effect(fn) {
      disposers.push(fn());
    },
    get(key) {
      return services[key];
    },
    handlersOf: (event) => handlers.get(event) ?? [],
    dispose() {
      for (const dispose of disposers.splice(0)) dispose?.();
    },
  };
}

function waitFor(predicate, what, timeoutMs = 8000) {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const tick = () => {
      let value;
      try {
        value = predicate();
      } catch {
        value = undefined;
      }
      if (value) return resolve(value);
      if (Date.now() - started > timeoutMs) return reject(new Error(`timed out waiting for ${what}`));
      setTimeout(tick, 15);
    };
    tick();
  });
}

function jsonLines(file) {
  try {
    return fs
      .readFileSync(file, 'utf8')
      .split('\n')
      .filter(Boolean)
      .map((line) => JSON.parse(line));
  } catch {
    return [];
  }
}

// The services a full-featured host offers.
function fullServices(dir, record) {
  return {
    appReady: { onReady: (callback) => callback() },
    profileContext: { name: 'web', home: path.join(dir, 'dsh-home') },
    sessionController: {
      async prompt(request) {
        record.prompts.push(request);
      },
      async create({ workspaceId }) {
        record.creates.push(workspaceId);
        if (record.failCreates > 0) {
          record.failCreates -= 1;
          throw Object.assign(new Error('the host could not create the session'), { code: 'session/failed' });
        }
        return { sessionId: `session-${randomUUID()}` };
      },
      async modelCatalog() {
        return {
          default: { provider: 'mock', model: 'mock-model' },
          groups: [
            {
              id: 'mock',
              name: 'Mock',
              models: [{ id: 'mock-model', name: 'Mock model', reasoning: { efforts: [{ id: 'low', name: 'Low' }], defaultEffort: 'low' } }],
            },
          ],
        };
      },
      async selectModel(selection) {
        record.models.push(selection);
      },
      async rename(request) {
        if (request.sessionId === 'session-unknown') {
          throw Object.assign(new Error('There is no such session'), { code: 'session/not-found' });
        }
        record.titles.push(request);
      },
    },
    workspaceRegistry: {
      list: () => [{ id: 'ws-1', path: dir, title: 'Project' }],
      async create(directory) {
        record.workspaces.push(directory);
        return { id: `ws-${record.workspaces.length}` };
      },
    },
    sandboxPolicy: { registerWritableRoot: (session, root) => record.grants.push({ session, root }) },
  };
}

async function startHost(t, { config = {}, services, withServices = true, withAgents = true, bridgeScript = [], failCreates = 0 } = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-plugin-test-')));
  const executable = path.join(dir, 'AskHuman');
  fs.writeFileSync(executable, fakeAskHumanSource(dir), { mode: 0o755 });
  const workspace = path.join(dir, 'workspace');
  fs.mkdirSync(workspace);
  fs.writeFileSync(path.join(dir, 'bridge-script.json'), JSON.stringify(typeof bridgeScript === 'function' ? bridgeScript(workspace, dir) : bridgeScript));
  const record = { prompts: [], creates: [], models: [], titles: [], workspaces: [], grants: [], failCreates };
  const pluginConfig = {
    version: 1,
    executable,
    programName: 'AskHuman',
    transcriptsDir: path.join(dir, 'transcripts'),
    cli: true,
    mcp: false,
    lifecycle: true,
    stop: false,
    subagentGuard: true,
    permission: true,
    contextRecovery: true,
    askQuestion: true,
    writableRoots: [],
    ...config,
  };
  const pluginFile = path.join(dir, 'plugin.mjs');
  fs.writeFileSync(pluginFile, fs.readFileSync(TEMPLATE, 'utf8').replace(CONFIG_TOKEN, JSON.stringify(pluginConfig)));
  const plugin = await import(`${pathToFileURL(pluginFile).href}?run=${++importCounter}`);
  const ctx = makeCtx(services ?? (withServices ? fullServices(dir, record) : {}));
  if (!withAgents) delete ctx.agents;
  plugin.apply(ctx);
  t.after(async () => {
    ctx.dispose();
    // The fake processes were just told to stop: give them a moment before the directory goes.
    await new Promise((resolve) => setTimeout(resolve, 60));
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 });
  });

  const host = {
    dir,
    workspace,
    ctx,
    record,
    config: pluginConfig,
    setReplies: (replies) => fs.writeFileSync(path.join(dir, 'replies.json'), JSON.stringify(replies)),
    calls: () => jsonLines(path.join(dir, 'calls.jsonl')),
    called: (...args) => host.calls().filter((call) => call.args && call.args.join(' ') === args.join(' ')),
    bridge: () => jsonLines(path.join(dir, 'bridge.jsonl')),
    done: () => host.bridge().filter((frame) => frame.type === 'done'),
    // Plain event: every handler runs, in order.
    async emit(event, ...payload) {
      for (const handler of ctx.handlersOf(event)) await handler(...payload);
    },
    // Waterfall event: the first handler decides unless it calls `next`.
    waterfall(event, payload, fallback = 'host-default') {
      const list = ctx.handlersOf(event);
      let index = 0;
      const next = () => {
        const handler = list[index++];
        return handler ? handler(payload, next) : fallback;
      };
      return next();
    },
    agent({ id = `session-${randomUUID()}`, subagent = false, parent, cwd = workspace } = {}) {
      const agent = {
        id,
        options: {},
        injected: [],
        steered: [],
        session: { id, header: { cwd, ...(subagent ? { origin: 'subagent', parentSession: parent } : {}) }, snapshotEvents: () => [] },
        inject(message) {
          agent.injected.push(message);
        },
        steer(message) {
          agent.steered.push(message);
        },
      };
      ctx.agents.set(id, agent);
      return agent;
    },
  };
  return host;
}

const textOf = (message) => message.content.map((block) => block.text).join('\n');
const bash = (agent, callId, command, timeoutMs) => ({ agent, callId, name: 'bash', arguments: { command, ...(timeoutMs === undefined ? {} : { timeoutMs }) } });
const never = () => new AbortController().signal;

test('a session reaches AskHuman in order, carrying its identity', async (t) => {
  const host = await startHost(t);
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  await host.emit('session/event', agent.session, { type: 'permission/preset', data: { preset: 'danger-full-access' } });
  await host.emit('session/event', agent.session, { type: 'turn/start', data: { turn: 1 } });
  await host.emit('session/event', agent.session, { type: 'step/start', data: { turn: 1 } });
  await host.emit('session/event', agent.session, { type: 'permission/preset', data: { preset: 'default' } });
  await host.emit('session/event', agent.session, { type: 'turn/end', data: { turn: 1, reason: { kind: 'completed' } } });
  await host.emit('agent/disposed', { agent });
  const hooks = await waitFor(() => {
    const calls = host.calls().filter((call) => call.args[0] === '__agent-hook');
    return calls.length >= 4 ? calls : undefined;
  }, 'four lifecycle reports');
  assert.deepEqual(
    hooks.map((call) => call.args[2]),
    ['session-start', 'turn-start', 'turn-end', 'session-end'],
  );
  const [start, turn, end] = hooks;
  assert.equal(start.payload.permission_mode, undefined);
  assert.equal(turn.payload.permission_mode, 'danger-full-access');
  assert.equal(end.payload.permission_mode, 'default');
  assert.equal(start.args[1], 'dsh');
  assert.equal(start.payload.session_id, agent.id);
  assert.equal(start.payload.source, 'startup');
  assert.equal(start.payload.cwd, host.workspace);
  assert.equal(start.payload.transcript_path, path.join(host.dir, 'transcripts', `${agent.id}.jsonl`));
  assert.equal(start.env.DSH_SESSION_ID, agent.id);
  assert.equal(start.env.DSH_SHELL, '1');
  assert.equal(start.cwd, host.workspace);
  assert.equal(end.payload.stop_reason, 'stop');
  assert.match(end.payload.turn_id, /^\d+:1$/);
});

test('lifecycle off: nothing is reported and no bridge is started', async (t) => {
  const host = await startHost(t, { config: { lifecycle: false } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  await host.emit('agent/disposed', { agent });
  await new Promise((resolve) => setTimeout(resolve, 200));
  assert.deepEqual(host.called('__agent-hook', 'dsh', 'session-start'), []);
  assert.deepEqual(host.bridge(), []);
});

test('the sandbox grant is made per live root session and never for a sub-agent', async (t) => {
  const grant = path.join(os.tmpdir(), `dsh-plugin-grant-${randomUUID()}`);
  t.after(() => fs.rmSync(grant, { recursive: true, force: true }));
  const host = await startHost(t, { config: { writableRoots: [grant] } });
  const root = host.agent();
  await host.emit('agent/created', { agent: root, source: 'startup' });
  assert.equal(host.record.grants.length, 1);
  assert.equal(host.record.grants[0].session, root.session);
  assert.equal(host.record.grants[0].root, fs.realpathSync(grant));
  assert.ok(fs.statSync(grant).isDirectory(), 'the directory is created before it is granted');

  const child = host.agent({ subagent: true, parent: root.id });
  await host.emit('agent/created', { agent: child, source: 'startup' });
  assert.equal(host.record.grants.length, 1);

  // A resumed session gets the grant again: it is not saved with the history.
  await host.emit('agent/created', { agent: root, source: 'resume' });
  assert.equal(host.record.grants.length, 2);
});

test('a host without a sandbox policy still reports the session', async (t) => {
  const grant = path.join(os.tmpdir(), `dsh-plugin-grant-${randomUUID()}`);
  t.after(() => fs.rmSync(grant, { recursive: true, force: true }));
  const services = fullServices(os.tmpdir(), { prompts: [], creates: [], models: [], titles: [], workspaces: [], grants: [], failCreates: 0 });
  delete services.sandboxPolicy;
  const host = await startHost(t, { config: { writableRoots: [grant] }, services });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  await waitFor(() => host.called('__agent-hook', 'dsh', 'session-start').length === 1, 'the session report');
});

test('CLI mode sends an AskHuman call without the 24 h timeout back, and delivers interjections', async (t) => {
  const host = await startHost(t);
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });

  const refused = await host.waterfall('tools/pre-execute', bash(agent, 'c1', 'AskHuman "ready?" -o yes', 60_000));
  assert.deepEqual(refused, {
    kind: 'deny',
    reason: `AskHuman waits for a person: run the same command again with the tool argument timeoutMs set to ${LONG_TIMEOUT_MS}.`,
  });
  assert.equal((await host.waterfall('tools/pre-execute', bash(agent, 'c2', `${host.config.executable} --whats-next`))).kind, 'deny');
  assert.equal((await host.waterfall('tools/pre-execute', bash(agent, 'c3', 'FOO=1 env BAR=2 askhuman "x"', 120_000))).kind, 'deny');

  assert.equal(await host.waterfall('tools/pre-execute', bash(agent, 'c4', 'AskHuman "ready?"', LONG_TIMEOUT_MS)), 'host-default');
  assert.equal(await host.waterfall('tools/pre-execute', bash(agent, 'c5', 'ls -la')), 'host-default', 'other commands are left alone');

  host.setReplies({ '__agent-hook dsh activity': { block: true, reason: 'The person wrote: use the other branch' } });
  assert.deepEqual(await host.waterfall('tools/pre-execute', bash(agent, 'c6', 'ls')), {
    kind: 'deny',
    reason: 'The person wrote: use the other branch',
  });
});

test('CLI mode exempts standalone non-blocking AskHuman commands from the human wait timeout', async (t) => {
  const host = await startHost(t);
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });

  for (const command of [
    'AskHuman --agent-help',
    'AskHuman --agent-help 2>&1 | head -80',
    `env LANG=C "${host.config.executable}" --agent-help | head -n 60`,
    'AskHuman agents title "Flash"',
    'AskHuman todo add "Follow up later"',
    'AskHuman --show-last',
    'AskHuman --no-reply "Status update"',
    'AskHuman daemon status',
    'AskHuman __dsh-host',
    'AskHuman __pi-host',
    'AskHuman doctor',
    'AskHuman help',
    'AskHuman HELP todo',
    'AskHuman status',
    'AskHuman STATUS 2>&1 | head -80',
    "AskHuman -m 'A | B' --no-reply",
    "AskHuman todo add 'Show $(AskHuman -q example)'",
    "AskHuman --no-reply --stdin <<'EOF'\nAskHuman -q example\nEOF",
    'AskHuman --no-reply --stdin <<"END"\nAskHuman --whats-next\nEND',
    'AskHuman dev ask --help',
    'AskHuman dev ask -h',
    "AskHuman dev ask --worktree /repo --help -- 'Proceed?'",
  ]) {
    assert.equal(await host.waterfall('tools/pre-execute', bash(agent, randomUUID(), command)), 'host-default', command);
  }
  for (const command of [
    'AskHuman "Explain --agent-help" -o yes',
    'AskHuman --whats-next | head -80',
    'AskHuman --agent-help && AskHuman "ready?"',
    'AskHuman --whats-next; AskHuman --agent-help 2>&1 | head -60',
    'AskHuman --agent-help | AskHuman --stdin',
    'AskHuman agents title "Flash"; AskHuman --agent-help',
    'AskHuman agents title "Flash"; AskHuman -q "ready?"',
    "AskHuman -q '--help'",
    "AskHuman --question '-h'",
    "AskHuman -q 'Choose' -o '--async'",
    "AskHuman -q 'Choose' --option '--no-reply'",
    "AskHuman -q 'Choose' -o! '--help'",
    "AskHuman -m '--async'",
    "AskHuman -q 'Review?' -f '--help'",
    'AskHuman help --whats-next',
    'AskHuman help -q foo',
    "AskHuman HELP -q 'Proceed?'",
    "AskHuman status -q 'Continue?'",
    'AskHuman channel ios test-question',
    "AskHuman dev ask --worktree /repo -- 'Proceed?'",
    "AskHuman -q 'Choose' --escalate -o '--async' -o 'normal'",
    "AskHuman -q 'Choose' --escalate 'Review needed' -o '--async' -o 'normal'",
    "AskHuman dev ask --worktree /repo -- '--help'",
    "AskHuman -q 'Proceed?' # --no-reply",
    'AskHuman --agent-help |& AskHuman -q go',
    'AskHuman --agent-help & AskHuman -q go',
    'AskHuman todo list && (AskHuman -q go)',
    'AskHuman todo add "$(AskHuman -q go)"',
    "AskHuman --stdin <<'EOF'\nAskHuman --no-reply\nEOF",
    "AskHuman --no-reply --stdin <<'EOF'\nAskHuman --agent-help\nEOF\nAskHuman -q go",
    "AskHuman --no-reply --stdin <<\\EOF\nnote\nEOF\nAskHuman -q go",
    'diff <(sort a) <(sort b) && AskHuman --whats-next',
    'AskHuman --agent-help 2>&1 | head -80 && AskHuman -q go',
    'bash -lc \'cd /tmp && AskHuman -q "Proceed?"\'',
    'AskHuman -q "Should I run \\"mycli\\" --help first?"',
    'AskHuman --instance system cursor --whats-next',
    'AskHuman -q "Which flags?" --escalate="Cannot run --help locally"',
    'AskHuman --question="Run --help first?"',
  ]) {
    const result = await host.waterfall('tools/pre-execute', bash(agent, randomUUID(), command, 120_000));
    assert.equal(result.kind, 'deny', command);
  }
});

test('MCP mode registers the calling session before an AskHuman tool call', async (t) => {
  const host = await startHost(t, { config: { cli: false, mcp: true } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  const exec = { agent, callId: 'm1', name: 'mcp__askhuman__ask', arguments: { question: 'ready?' } };
  assert.equal(await host.waterfall('tools/pre-execute', exec), 'host-default');
  const [binding] = host.called('__context-recovery-hook', 'dsh', 'pre-tool-use');
  assert.ok(binding, 'the binding record is made before the call goes on');
  assert.equal(binding.payload.tool_name, 'mcp__askhuman__ask');
  assert.deepEqual(binding.payload.tool_input, { question: 'ready?' });
  assert.equal(binding.payload.session_id, agent.id);
  // The long-timeout rule is about shell commands: an MCP call is never denied for it, and neither
  // is a shell command in a mode that has no command line to wait for.
  assert.equal(await host.waterfall('tools/pre-execute', bash(agent, 'm2', 'AskHuman "x"', 1000)), 'host-default');
});

test('a sub-agent is told not to use AskHuman and is refused when it does', async (t) => {
  const host = await startHost(t);
  host.setReplies({ '__subagent-hook dsh': { hookSpecificOutput: { additionalContext: 'GUARD: you are a subagent.' } } });
  const root = host.agent();
  await host.emit('agent/created', { agent: root, source: 'startup' });
  const child = host.agent({ subagent: true, parent: root.id });
  await host.emit('agent/created', { agent: child, source: 'startup' });
  assert.equal(child.injected.length, 1);
  assert.equal(textOf(child.injected[0]), 'GUARD: you are a subagent.');
  assert.equal(child.injected[0].role, 'user');

  const refused = await host.waterfall('tools/pre-execute', bash(child, 's1', 'AskHuman "may I?"', LONG_TIMEOUT_MS));
  assert.deepEqual(refused, { kind: 'deny', reason: 'GUARD: you are a subagent.' });
  assert.deepEqual(await host.waterfall('tools/pre-execute', bash(child, 's-help', 'AskHuman --agent-help')), refused);
  const mcp = await host.waterfall('tools/pre-execute', { agent: child, callId: 's2', name: 'mcp__askhuman__ask', arguments: {} });
  assert.equal(mcp.kind, 'deny');
  assert.equal(await host.waterfall('tools/pre-execute', bash(child, 's3', 'ls')), 'host-default');

  // The sub-agent's activity is reported under its root session; it never starts a session of its own.
  const activity = await waitFor(() => host.called('__agent-hook', 'dsh', 'activity')[0], 'the sub-agent activity report');
  assert.equal(activity.payload.session_id, root.id);
  assert.equal(activity.payload.agent_id, child.id);
  assert.equal(host.called('__agent-hook', 'dsh', 'session-start').length, 1);
});

test('permission requests go to AskHuman and fall back to the host when it cannot answer', async (t) => {
  const host = await startHost(t);
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  await host.waterfall('tools/pre-execute', bash(agent, 'p1', 'cat ../outside.txt', 5000));
  const request = (extra = {}) => ({ agent, callId: 'p1', toolName: 'bash', reason: 'sandbox escalation', signal: never(), ...extra });

  host.setReplies({ '__permission-hook dsh': { hookSpecificOutput: { decision: { behavior: 'allow' } } } });
  assert.equal(await host.waterfall('approval/request', request()), 'allowed-once');
  const [asked] = host.called('__permission-hook', 'dsh');
  assert.equal(asked.payload.hook_event_name, 'PermissionRequest');
  assert.equal(asked.payload.tool_name, 'bash');
  assert.equal(asked.payload.tool_input.command, 'cat ../outside.txt', 'the command is found again by the call id');
  assert.equal(asked.payload.reason, 'sandbox escalation');

  host.setReplies({ '__permission-hook dsh': { hookSpecificOutput: { decision: { behavior: 'deny', message: 'not that file' } } } });
  assert.equal(await host.waterfall('approval/request', request()), 'rejected');
  assert.match(textOf(agent.injected.at(-1)), /not that file/);

  host.setReplies({});
  assert.equal(await host.waterfall('approval/request', request()), 'host-default', 'no answer: the host asks as usual');

  const aborted = new AbortController();
  aborted.abort();
  assert.equal(await host.waterfall('approval/request', request({ signal: aborted.signal })), 'cancelled');
});

test('permission forwarding off leaves approvals to the host without a process', async (t) => {
  const host = await startHost(t, { config: { permission: false } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  host.setReplies({ '__permission-hook dsh': { hookSpecificOutput: { decision: { behavior: 'allow' } } } });
  assert.equal(await host.waterfall('approval/request', { agent, callId: 'x', toolName: 'bash', signal: never() }), 'host-default');
  assert.deepEqual(host.called('__permission-hook', 'dsh'), []);
});

test("the model's own questions are answered through AskHuman", async (t) => {
  const host = await startHost(t);
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  const questions = [{ id: 'q1', question: 'Which branch?', options: [{ id: 'a', label: 'main' }] }];
  const request = (extra = {}) => ({ agent, questions, signal: never(), ...extra });

  host.setReplies({ '__ask-question-hook dsh': { answers: [{ id: 'q1', selected: ['a'] }] } });
  assert.deepEqual(await host.waterfall('user-questions/request', request()), { answers: [{ id: 'q1', selected: ['a'] }] });
  const [asked] = host.called('__ask-question-hook', 'dsh');
  assert.equal(asked.payload.tool_name, 'ask_user_question');
  assert.deepEqual(asked.payload.questions, questions);

  host.setReplies({ '__ask-question-hook dsh': { declined: 'The person dismissed the question.' } });
  await assert.rejects(() => host.waterfall('user-questions/request', request()), /The person dismissed the question\./);

  host.setReplies({});
  assert.equal(await host.waterfall('user-questions/request', request()), 'host-default');

  // Approval cards and timed waits stay with the host and never start a process.
  const before = host.called('__ask-question-hook', 'dsh').length;
  host.setReplies({ '__ask-question-hook dsh': { answers: [] } });
  const approval = [{ id: 'q', question: 'Allow?', intent: { kind: 'approval' }, options: [] }];
  assert.equal(await host.waterfall('user-questions/request', request({ questions: approval })), 'host-default');
  assert.equal(await host.waterfall('user-questions/request', request({ wait: { timed: true } })), 'host-default');
  assert.equal(host.called('__ask-question-hook', 'dsh').length, before);

  const child = host.agent({ subagent: true, parent: agent.id });
  await host.emit('agent/created', { agent: child, source: 'startup' });
  assert.equal(await host.waterfall('user-questions/request', request({ agent: child })), 'host-default');
});

test('the Stop confirmation continues a turn on request and is withdrawn when the person moves on', async (t) => {
  const host = await startHost(t, { config: { stop: true } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });

  host.setReplies({ '__stop-hook dsh confirm': { followup_message: 'Also run the linter' } });
  await host.emit('agent/turn-stopping', { agent, signal: never() });
  assert.equal(agent.steered.length, 1);
  assert.equal(textOf(agent.steered[0]), 'Also run the linter');
  assert.equal(host.called('__stop-hook', 'dsh', 'confirm')[0].payload.stop_reason, 'stop');

  host.setReplies({ '__stop-hook dsh confirm': {} });
  await host.emit('agent/turn-stopping', { agent, signal: never() });
  assert.equal(agent.steered.length, 1, 'ending the session adds no message');

  // The card is open (the fake never answers) and something else writes into the session.
  host.setReplies({ '__stop-hook dsh confirm': { __hang: true } });
  const pending = host.emit('agent/turn-stopping', { agent, signal: never() });
  await waitFor(() => host.called('__stop-hook', 'dsh', 'confirm').length === 3, 'the open confirmation');
  await host.emit('agent/inbox/inserted', { agent });
  await pending;
  await waitFor(() => host.calls().some((call) => call.event === 'terminated'), 'the confirmation process to be stopped');
  assert.equal(agent.steered.length, 1, 'a withdrawn card steers nothing');
});

test('Stop confirmation off: a finishing turn is left alone', async (t) => {
  const host = await startHost(t, { config: { stop: false } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  host.setReplies({ '__stop-hook dsh confirm': { followup_message: 'never asked' } });
  await host.emit('agent/turn-stopping', { agent, signal: never() });
  assert.deepEqual(host.called('__stop-hook', 'dsh', 'confirm'), []);
  assert.equal(agent.steered.length, 0);
});

test('after a compaction the recovery reminder is queued again', async (t) => {
  const host = await startHost(t);
  host.setReplies({ '__context-recovery-hook dsh session-start': { hookSpecificOutput: { additionalContext: 'Run AskHuman --show-last.' } } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  await host.emit('session/event', agent.session, { type: 'compaction/start', data: {} });
  await host.emit('session/event', agent.session, { type: 'compaction/end', data: {} });
  await waitFor(() => agent.injected.length === 1, 'the recovery reminder');
  assert.equal(textOf(agent.injected[0]), 'Run AskHuman --show-last.');
  const [recovery] = host.called('__context-recovery-hook', 'dsh', 'session-start');
  assert.equal(recovery.payload.source, 'compact');

  // A failed compaction replaced nothing: no reminder.
  await host.emit('session/event', agent.session, { type: 'compaction/start', data: {} });
  await host.emit('session/event', agent.session, { type: 'compaction/end', data: { error: { message: 'no' } } });
  await new Promise((resolve) => setTimeout(resolve, 150));
  assert.equal(agent.injected.length, 1);
});

test('nothing the plugin depends on can stop the host or the model', async (t) => {
  const host = await startHost(t, { config: { executable: '/nonexistent/AskHuman', stop: true } });
  const agent = host.agent();
  await host.emit('agent/created', { agent, source: 'startup' });
  await host.emit('session/event', agent.session, { type: 'turn/start', data: { turn: 1 } });
  await host.emit('session/event', agent.session, { type: 'step/start', data: { turn: 1 } });
  assert.equal(await host.waterfall('tools/pre-execute', bash(agent, 'n1', 'ls')), 'host-default');
  assert.equal(await host.waterfall('approval/request', { agent, callId: 'n1', toolName: 'bash', signal: never() }), 'host-default');
  assert.equal(await host.waterfall('user-questions/request', { agent, questions: [], signal: never() }), 'host-default');
  await host.emit('agent/turn-stopping', { agent, signal: never() });
  await host.emit('agent/disposed', { agent });
  assert.equal(agent.steered.length, 0);
});

// MARK: - the host link

const createFrame = (commandId, operationId, directory, extra = {}, afterDone) => ({
  type: 'run',
  commandId,
  ...(afterDone ? { afterDone } : {}),
  command: { kind: 'create', operationId, directory, prompt: 'Start here', ...extra },
});

test('the host checks in with what it can do, found by looking at the host', async (t) => {
  const host = await startHost(t);
  const hello = await waitFor(() => host.bridge().find((frame) => frame.type === 'hello'), 'the hello frame');
  assert.equal(hello.pid, process.pid);
  assert.equal(hello.profile, 'web');
  assert.equal(hello.home, path.join(host.dir, 'dsh-home'));
  assert.deepEqual(hello.abilities, { send: true, steer: true, create: true, catalog: true, title: true, missing: [] });
  assert.match(hello.id, /^[0-9a-f-]{36}$/);

  const bare = await startHost(t, { withServices: false });
  const bareHello = await waitFor(() => bare.bridge().find((frame) => frame.type === 'hello'), 'the hello frame of a host without services');
  assert.equal(bareHello.abilities.send, false);
  assert.equal(bareHello.abilities.steer, true);
  assert.equal(bareHello.abilities.create, false);
  assert.equal(bareHello.abilities.catalog, false);
  assert.equal(bareHello.abilities.title, false);
  assert.equal(bareHello.abilities.missing.length, 3, 'what is missing is named (create follows from send)');
  assert.match(bareHello.abilities.missing[0], /^send:/);
  assert.match(bareHello.abilities.missing[1], /^catalog:/);
  assert.match(bareHello.abilities.missing[2], /^title:/);

  const limited = await startHost(t, { withServices: false, withAgents: false });
  const { abilities } = await waitFor(() => limited.bridge()[0], 'hello without agent lookup');
  assert.equal(abilities.steer, false);
  assert.ok(abilities.missing.some((reason) => reason.startsWith('steer:')));
});

test('a session is renamed through the host, and what the host cannot do is told with a code word', async (t) => {
  const sessionId = `session-${randomUUID()}`;
  const frame = (commandId, command) => ({ type: 'run', commandId, command: { kind: 'title', ...command } });
  const host = await startHost(t, {
    bridgeScript: [
      frame('t1', { sessionId, title: '  Fix the login  ' }),
      frame('t2', { sessionId: 'session-unknown', title: 'Fix the login' }),
      frame('t3', { sessionId: 'bad id with spaces', title: 'Fix the login' }),
      frame('t4', { sessionId, title: '   ' }),
      frame('t5', { sessionId, title: 'two\nlines' }),
      frame('t6', { sessionId, title: 'x'.repeat(201) }),
    ],
  });
  const done = await waitFor(() => (host.done().length >= 6 ? host.done() : undefined), 'six answers');
  const byId = Object.fromEntries(done.map((entry) => [entry.commandId, entry.outcome]));
  assert.deepEqual(byId.t1, { ok: true });
  assert.deepEqual(host.record.titles, [{ sessionId, title: 'Fix the login' }], 'the host gets the trimmed title, once');
  assert.equal(byId.t2.code, 'sessionNotFound', 'a session the host does not hold is told apart from a failure');
  for (const id of ['t3', 't4', 't5', 't6']) assert.equal(byId[id].code, 'invalid', id);

  const without = await startHost(t, {
    services: {
      appReady: { onReady: (callback) => callback() },
      sessionController: { async prompt() {} },
    },
    bridgeScript: [frame('t1', { sessionId, title: 'Fix the login' })],
  });
  const refused = await waitFor(() => without.done()[0], 'the answer of a host that cannot rename');
  assert.equal(refused.outcome.code, 'unsupported');
  const hello = await waitFor(() => without.bridge().find((entry) => entry.type === 'hello'), 'its hello frame');
  assert.equal(hello.abilities.title, false, 'a host that cannot rename says so when it checks in');
});

test('a task is created once however often the same operation is asked for', async (t) => {
  const host = await startHost(t, {
    bridgeScript: (workspace) => [
      createFrame('c1', 'op-1', workspace, { title: 'Replay', model: 'mock/mock-model' }),
      // Asked again while the first is still being created, and again once it was answered.
      createFrame('c2', 'op-1', workspace, { title: 'Replay', model: 'mock/mock-model' }),
      createFrame('c3', 'op-2', workspace),
      createFrame('c4', 'op-1', workspace, { title: 'Replay', model: 'mock/mock-model' }, 'c1'),
    ],
  });
  const done = await waitFor(() => (host.done().length >= 4 ? host.done() : undefined), 'four answers');
  const byId = Object.fromEntries(done.map((frame) => [frame.commandId, frame.outcome]));
  assert.equal(byId.c1.ok, true);
  assert.ok(byId.c1.data.sessionId.startsWith('session-'));
  assert.deepEqual(byId.c2, byId.c1, 'the retry gets the first answer');
  assert.deepEqual(byId.c4, byId.c1, 'a retry after the answer gets it too');
  assert.notEqual(byId.c3.data.sessionId, byId.c1.data.sessionId);
  assert.equal(host.record.creates.length, 2, 'two distinct operations create two sessions');
  assert.equal(host.record.workspaces.length, 2);
  assert.deepEqual(
    host.record.titles.map((entry) => entry.title),
    ['Replay'],
  );
  assert.deepEqual(host.record.models, [{ sessionId: byId.c1.data.sessionId, provider: 'mock', model: 'mock-model' }]);
  assert.equal(host.record.prompts.length, 2);
  assert.equal(host.record.prompts[0].mode, 'queue');
  assert.equal(host.record.prompts[0].content[0].text, 'Start here');
});

test('a failed creation is not remembered, so the same operation may run again', async (t) => {
  const host = await startHost(t, {
    failCreates: 1,
    bridgeScript: (workspace) => [createFrame('c1', 'op-1', workspace), createFrame('c2', 'op-1', workspace, {}, 'c1')],
  });
  const done = await waitFor(() => (host.done().length >= 2 ? host.done() : undefined), 'two answers');
  const byId = Object.fromEntries(done.map((frame) => [frame.commandId, frame.outcome]));
  assert.equal(byId.c1.ok, false);
  assert.equal(byId.c1.code, 'failed');
  assert.equal(byId.c2.ok, true, 'nothing was created by the first attempt, so the second one runs');
  assert.equal(host.record.creates.length, 2);
});

test('commands that are malformed or unsupported are refused with a code word, not an exception', async (t) => {
  const host = await startHost(t, {
    bridgeScript: (workspace, dir) => [
      createFrame('c1', 'op-1', 'relative/path'),
      createFrame('c2', 'bad id with spaces', workspace),
      { type: 'run', commandId: 'c3', command: { kind: 'send', sessionId: 'session-x', operationId: 'op-3', text: '   ' } },
      { type: 'run', commandId: 'c4', command: { kind: 'teleport' } },
      createFrame('c5', 'op-5', path.join(dir, 'does-not-exist')),
    ],
  });
  const done = await waitFor(() => (host.done().length >= 5 ? host.done() : undefined), 'five refusals');
  const outcomes = Object.fromEntries(done.map((frame) => [frame.commandId, frame.outcome]));
  assert.deepEqual(
    ['c1', 'c2', 'c3', 'c5'].map((id) => outcomes[id].code),
    ['invalid', 'invalid', 'invalid', 'invalid'],
  );
  assert.equal(outcomes.c4.code, 'unsupported');
  assert.equal(host.record.creates.length, 0);
  assert.equal(host.record.prompts.length, 0);
});

const steerFrame = (operationId, extra = {}) => ({
  type: 'run',
  commandId: operationId,
  command: { kind: 'steer', sessionId: 'live', operationId, text: 'Keep going', ...extra },
});

test('controller steering sends an image without an empty caption', async (t) => {
  const host = await startHost(t, {
    bridgeScript(workspace) {
      const file = path.join(workspace, 'a.png');
      fs.writeFileSync(file, Buffer.from([1, 2, 3]));
      return [steerFrame('photo', { text: '', files: [{ path: file, name: 'a.png', isImage: true }] })];
    },
  });
  assert.equal((await waitFor(() => host.done()[0], 'image admission')).outcome.ok, true);
  assert.deepEqual(host.record.prompts, [{
    requestId: 'photo', sessionId: 'live', mode: 'steer',
    content: [{ type: 'image', mediaType: 'image/png', name: 'a.png', data: 'AQID' }],
  }]);
});

test('headless file-only steering starts with the file list', async (t) => {
  const host = await startHost(t, {
    withServices: false,
    bridgeScript: [steerFrame('file', { text: '', files: [{ path: '/tmp/a.txt', name: 'a.txt', isImage: false }] })],
  });
  const agent = host.agent({ id: 'live' });
  assert.equal((await waitFor(() => host.done()[0], 'file admission')).outcome.ok, true);
  assert.deepEqual(agent.steered[0].content, [{ type: 'text', text: 'Files:\n/tmp/a.txt' }]);
});

test('steering admits native images and staged files and confirms only the matching RPC', async (t) => {
  const host = await startHost(t, {
    bridgeScript(workspace) {
      const files = ['screen.PNG', 'notes.txt'].map((name, i) => {
        const file = path.join(workspace, name);
        fs.writeFileSync(file, name);
        return { path: file, name, isImage: i === 0 };
      });
      return [steerFrame('op-image', { files })];
    },
  });
  const agent = host.agent({ id: 'live' });
  host.ctx.fileUploads = {
    async upload(target, request, signal) {
      assert.equal(target, agent);
      assert.deepEqual(request, { name: 'notes.txt', data: Buffer.from('notes.txt').toString('base64') });
      assert.ok(signal instanceof AbortSignal);
      return { receiptId: 'receipt-1' };
    },
  };
  assert.deepEqual((await waitFor(() => host.done()[0], 'steer admission')).outcome, { ok: true, data: { accepted: true } });
  assert.deepEqual(host.record.prompts, [{
    requestId: 'op-image', sessionId: 'live', mode: 'steer',
    content: [
      { type: 'text', text: 'Keep going' },
      { type: 'image', mediaType: 'image/png', name: 'screen.PNG', data: Buffer.from('screen.PNG').toString('base64') },
      { type: 'file', receiptId: 'receipt-1' },
    ],
  }]);
  for (const [id, rpcId] of [['live', 'other'], ['other', 'op-image'], ['live', 'op-image'], ['live', 'op-image']]) {
    await host.emit('session/event', { id }, { type: 'user/message', data: { id: 'msg', source: { kind: 'user', rpcId } } });
  }
  const confirmations = () => host.bridge().filter((frame) => frame.type === 'steerConfirmed');
  await waitFor(() => confirmations()[0], 'RPC confirmation');
  assert.deepEqual(confirmations(), [{ type: 'steerConfirmed', sessionId: 'live', operationId: 'op-image' }]);
});

test('a lost steer reply stays uncertain until the matching message arrives', async (t) => {
  const host = await startHost(t, {
    services: { sessionController: { async prompt() { throw new Error('prompt timed out'); } } },
    bridgeScript: [steerFrame('late')],
  });
  const reply = await waitFor(() => host.done()[0], 'steer reply');
  assert.equal(reply.outcome.code, 'unknown');
  await host.emit('session/event', { id: 'live' }, { type: 'user/message', data: { id: 'late' } });
  const confirmation = await waitFor(() => host.bridge().find((frame) => frame.type === 'steerConfirmed'), 'late confirmation');
  assert.equal(confirmation.operationId, 'late');
});

test('a controller without uploads gets local file paths with the text', async (t) => {
  const host = await startHost(t, {
    bridgeScript: [steerFrame('op-file', { files: [{ path: '/tmp/a', name: 'a', isImage: false }] })],
  });
  host.agent({ id: 'live' });
  await waitFor(() => host.done()[0], 'file admission');
  assert.deepEqual(host.record.prompts[0].content, [{ type: 'text', text: 'Keep going\n\nFiles:\n/tmp/a' }]);
});

test('headless steering targets only a live agent and includes local file paths', async (t) => {
  const host = await startHost(t, {
    withServices: false,
    bridgeScript: [
      steerFrame('op-human', { files: [{ path: '/tmp/a', name: 'a', isImage: false }] }),
      steerFrame('op-missing', { sessionId: 'missing' }),
    ],
  });
  const agent = host.agent({ id: 'live' });
  await waitFor(() => host.done().length === 2, 'headless replies');
  assert.equal(host.done().find((f) => f.commandId === 'op-missing').outcome.code, 'sessionNotFound');
  assert.deepEqual(agent.steered, [{
    id: 'op-human', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: 'Keep going\n\nFiles:\n/tmp/a' }],
  }]);
});

test('agent steering preserves identity and transcript text even when a controller exists', async (t) => {
  const host = await startHost(t, {
    bridgeScript: [
      steerFrame('relay', { senderAgent: { kind: 'dsh', sessionId: 'origin' } }),
      steerFrame('external', {
        senderAgent: { kind: 'codex', sessionId: 'abcdef1234', title: 'Build' },
        text: '[Message from Agent codex:abcdef12 (Build)]\nCheck this',
      }),
    ],
  });
  const agent = host.agent({ id: 'live' });
  await host.emit('agent/created', { agent, source: 'resume' });
  await waitFor(() => host.done().length === 2, 'agent replies');
  assert.deepEqual(host.record.prompts, []);
  assert.deepEqual(agent.steered[0].source, { kind: 'agent-message', form: 'relay', senderSessionId: 'origin' });
  assert.deepEqual(agent.steered[1].source, { kind: 'askhuman-agent', fromKind: 'codex', fromSessionId: 'abcdef1234' });
  for (const data of agent.steered) await host.emit('session/event', agent.session, { type: 'user/message', data });
  await waitFor(() => host.bridge().filter((f) => f.type === 'steerConfirmed').length === 2, 'message confirmations');
  const rows = jsonLines(path.join(host.dir, 'transcripts', 'live.jsonl'));
  assert.deepEqual(rows.map((row) => [row.uuid, row.message.content[0].text]), [
    ['relay', '[Message from Agent dsh:origin]\nKeep going'],
    ['external', '[Message from Agent codex:abcdef12 (Build)]\nCheck this'],
  ]);
});

test('malformed steers never reach the controller', async (t) => {
  const invalid = [{ text: '', files: [] }, { text: '  ' }, { sessionId: 'bad id' }, { operationId: null }, { text: 'a\0b' }, { files: [{}] }, { senderAgent: { kind: 'dsh' } }];
  const host = await startHost(t, { bridgeScript: invalid.map((extra, i) => steerFrame('bad-' + i, extra)) });
  await waitFor(() => host.done().length === invalid.length, 'invalid replies');
  assert.ok(host.done().every((frame) => frame.outcome.code === 'invalid'));
  assert.deepEqual(host.record.prompts, []);
});

test('a message to a session is put into it, and its next turn names the operation', async (t) => {
  const sessionId = `session-${randomUUID()}`;
  const host = await startHost(t, {
    bridgeScript: [{ type: 'run', commandId: 's1', command: { kind: 'send', sessionId, operationId: 'op-send-1', text: 'Please continue' } }],
  });
  const done = await waitFor(() => host.done()[0], 'the send answer');
  assert.deepEqual(done.outcome, { ok: true });
  assert.equal(host.record.prompts.length, 1);
  assert.equal(host.record.prompts[0].sessionId, sessionId);
  assert.equal(host.record.prompts[0].mode, 'queue');
  assert.equal(host.record.prompts[0].content[0].text, 'Please continue');

  const agent = host.agent({ id: sessionId });
  await host.emit('agent/created', { agent, source: 'resume' });
  await host.emit('session/event', agent.session, { type: 'turn/start', data: { turn: 1 } });
  await host.emit('session/event', agent.session, { type: 'step/start', data: { turn: 1 } });
  const turnStart = await waitFor(() => host.called('__agent-hook', 'dsh', 'turn-start')[0], 'the turn report');
  assert.equal(turnStart.payload.control_operation_id, 'op-send-1', 'the turn answering the message says which one it was');
});

test('the catalog lists projects, models and what a new task can choose', async (t) => {
  const host = await startHost(t, { bridgeScript: [{ type: 'run', commandId: 'k1', command: { kind: 'catalog' } }] });
  const { outcome } = await waitFor(() => host.done()[0], 'the catalog answer');
  assert.equal(outcome.ok, true);
  assert.deepEqual(outcome.data.workspaces, [{ id: 'ws-1', path: host.dir, title: 'Project' }]);
  assert.equal(outcome.data.models.default, 'mock/mock-model');
  assert.equal(outcome.data.models.groups[0].models[0].id, 'mock/mock-model');
  assert.deepEqual(outcome.data.models.groups[0].models[0].efforts, [{ id: 'low', name: 'Low' }]);
});
