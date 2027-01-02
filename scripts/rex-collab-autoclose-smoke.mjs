#!/usr/bin/env node
// Usage: node scripts/rex-collab-autoclose-smoke.mjs [--bin <AskHuman>]
// Real Rex and AskHuman, with a model-free Pi stand-in on each terminal's real TTY.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import { createConnection, createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const self = fileURLToPath(import.meta.url);
const interrupt = new AbortController();
const quote = value => "'" + value.replaceAll("'", "'\\''") + "'";
const read = file => JSON.parse(fs.readFileSync(file, "utf8"));
function publish(file, value) {
  fs.writeFileSync(file + ".tmp", JSON.stringify(value));
  fs.renameSync(file + ".tmp", file);
}

function executable(candidates) {
  return candidates.find(file => {
    try {
      fs.accessSync(file, fs.constants.X_OK);
      return fs.statSync(file).isFile();
    } catch { return false; }
  });
}

function run(file, args, env, cwd, input) {
  const result = spawnSync(file, args, { env, cwd, input, encoding: "utf8", timeout: 45000 });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, `${path.basename(file)} ${args.join(" ")}: ${result.stderr || result.stdout}`);
  return result.stdout;
}

async function until(description, check, timeout = 30000) {
  const end = Date.now() + timeout;
  do {
    const value = await check();
    if (value) return value;
    await sleep(100, null, { signal: interrupt.signal });
  } while (Date.now() < end);
  throw new Error(`Timed out waiting for ${description}`);
}

// Both the private daemon's Status and the test supervisor's command channel use one JSON line.
async function request(socketPath, message) {
  const socket = createConnection({ path: socketPath, signal: interrupt.signal });
  socket.setTimeout(50000, () => socket.destroy(new Error(`No response from ${socketPath}`)));
  try {
    socket.write(JSON.stringify(message) + "\n");
    for await (const line of createInterface({ input: socket })) return JSON.parse(line);
    throw new Error(`Disconnected from ${socketPath}`);
  } finally {
    socket.destroy();
  }
}

async function verifyDaemon(home, pid) {
  const socket = path.join(home, "daemon.sock");
  const status = await request(socket, { type: "status" });
  assert.equal(status.type, "status");
  assert.equal(status.socket, socket);
  assert.equal(status.pid, pid);
}

const selector = home => ["--instance", "isolated", "--home", home];
function isolated(home) {
  const bin = path.join(home, "AskHuman");
  const env = {
    HOME: path.join(home, "user"), SHELL: "/bin/sh", PATH: `${home}/bin:/usr/bin:/bin`,
    TMPDIR: path.join(home, "tmp"), LANG: "en_US.UTF-8", GIT_CONFIG_NOSYSTEM: "1",
  };
  const prefix = selector(home);
  const cli = (args, input) => run(bin, [...prefix, ...args], env, home, input);
  const target = JSON.parse(cli(["dev", "target"]));
  assert.equal(target.kind, "isolated");
  assert.equal(target.noKeychain, true);
  assert.equal(target.home, home);
  assert.equal(fs.realpathSync(target.binary), bin);
  assert.notEqual(target.home, path.join(os.userInfo().homedir, ".askhuman"));
  env.ASKHUMAN_RESOLVED_TARGET_V1 = JSON.stringify(target);
  const monitor = id => JSON.parse(cli(["agents", "monitor", "--json"]))
    .find(row => row.kind === "pi" && row.sessionId === id);
  return { bin, env, prefix, cli, monitor };
}

// Rex starts terminals in the server's environment. Give __agent-launch the same explicit
// selector as the hooks, even when the server has never seen the driver's environment.
function terminalCommand(home, args) {
  return ["/bin/sh", "-c",
    'exec /usr/bin/env -i REX_BLOCK="$REX_BLOCK" REX_SERVER="$REX_SERVER" TERM="$TERM" "$@"',
    "smoke", `HOME=${home}/user`, "SHELL=/bin/sh", `TMPDIR=${home}/tmp`,
    `PATH=${home}/bin:/usr/bin:/bin`, "LANG=en_US.UTF-8", ...args];
}

// This PATH entry belongs only to the private daemon. Forward real requests and results,
// including the daemon's actual close payload, and refuse any unscoped fallback launch.
export function forwardRex(home) {
  const { rex, env, sessionId } = read(path.join(home, "rex.json"));
  const args = process.argv.slice(2);
  if (args[0] === "--autostart=false") args.shift();
  if (args[0] === "-S") {
    assert.match(args[1], /^unix:\/\//);
    args.splice(0, 2);
  }
  const record = event => fs.appendFileSync(path.join(home, "rex.jsonl"), JSON.stringify(event) + "\n");
  if (args[0] === "api" && args[1] === "call") {
    const method = args[2];
    if (method !== "server.status") {
      const payload = JSON.parse(args[3]);
      assert.equal(payload.session_id, sessionId);
      if (method === "block.close") {
        record({ method, ...payload });
        assert.equal(payload.keep_last, true);
        // Observe the pane between process shutdown and the real server's close operation.
        const { blocks } = JSON.parse(run(rex, ["--autostart=false", "block", "ls", "-s", sessionId, "--json"], env, home));
        const block = blocks.find(b => b.block_id === payload.block_id);
        assert.ok(block, "Stage 2 targeted a missing block");
        const markerFile = path.join(home, `${payload.block_id}.term`);
        if (fs.existsSync(markerFile)) {
          const marker = read(markerFile);
          record({ method: "beforeClose", blockId: block.block_id, terminated: !alive(marker.pid) });
        }
      } else if (method === "session.new_block") {
        const cmd = payload.options?.command;
        assert.ok(Array.isArray(cmd) && cmd.length === 3, `Unexpected new_block command: ${JSON.stringify(cmd)}`);
        const [binary, role, launchId] = cmd;
        assert.equal(binary, path.join(home, "AskHuman"));
        assert.equal(role, "__agent-launch");
        assert.ok(launchId);
        record({ method: "new_block", launchId, keepOpen: payload.options?.exit?.on_completion === false });
        payload.options.command = terminalCommand(home, [binary, ...selector(home), role, launchId]);
        payload.options.shell = "none";
        delete payload.options.interactive;
        args[3] = JSON.stringify(payload);
      } else if (method === "session.new_layer") {
        const cmd = payload.layout?.block?.options?.command;
        assert.ok(Array.isArray(cmd) && cmd.length === 3, `Unexpected new_layer command: ${JSON.stringify(cmd)}`);
        const [binary, role, launchId] = cmd;
        assert.equal(binary, path.join(home, "AskHuman"));
        assert.equal(role, "__agent-launch");
        assert.ok(launchId);
        record({ method: "new_block", launchId, keepOpen: payload.layout.block.options?.exit?.on_completion === false });
        payload.layout.block.options.command = terminalCommand(home, [binary, ...selector(home), role, launchId]);
        payload.layout.block.options.shell = "none";
        delete payload.layout.block.options.interactive;
        args[3] = JSON.stringify(payload);
      } else if (method === "session.new_split") {
        const cmd = payload.layout?.block?.options?.command;
        assert.ok(Array.isArray(cmd) && cmd.includes("__rex-child-dock"), `Unexpected new_split command: ${JSON.stringify(cmd)}`);
        record({ method: "dock_split", anchorId: payload.anchor_id });
        payload.layout.block.options.command = terminalCommand(home, cmd);
        payload.layout.block.options.shell = "none";
        args[3] = JSON.stringify(payload);
      } else {
        if (method === "session.swap_blocks") {
          record({ method: "swap_blocks", blockId: payload.block_id, otherBlockId: payload.other_block_id });
        }
        assert.ok([
          "session.view",
          "session.list_clients",
          "session.list_blocks",
          "session.move_block",
          "session.swap_blocks",
          "session.detach_block",
          "session.resize_pane",
          "session.float_block",
          "session.set_layer_state",
          "com.superlogical.terminal.size",
          "com.superlogical.terminal.resize",
        ].includes(method), `Unexpected Rex API method ${method}`);
      }
    }
  } else if (args[0] === "events") {
    assert.equal(args[1], "-s");
    assert.equal(args[2], sessionId);
  } else if (args[0] === "block" && args[1] === "rename") {
    // Allow shared-window block renames during title-sync checks.
  } else if (args[0] === "block" && args[1] === "inspect") {
    // Production resolves an anchor with -s <block>. Restrict that lookup to our exact session.
    assert.equal(args[2], "-s");
    assert.ok(args[3] === args[4] || args[3] === sessionId);
    args[3] = sessionId;
  } else if (args[0] === "block" && args[1] === "call") {
    assert.equal(args.length, 8);
    assert.equal(args[2], "-s");
    assert.equal(args[3], sessionId);
    assert.equal(args[4], "-b");
    assert.ok(["process", "program_status", "size", "format"].includes(args[6]), `Unexpected Rex block method ${args[6]}`);
    assert.equal(args[7], "-");
  } else {
    assert.deepEqual(args.slice(0, 3), ["split", "-s", sessionId]);
    const boundary = args.indexOf("--");
    assert.ok(boundary > 0);
    const [binary, role, launchId] = args.slice(boundary + 1);
    assert.equal(binary, path.join(home, "AskHuman"));
    assert.equal(role, "__agent-launch");
    assert.ok(launchId);
    record({ method: "split", launchId, keepOpen: args.includes("--keep-open") });
    args.splice(boundary + 1, 3, ...terminalCommand(home, [binary, ...selector(home), role, launchId]));
    // Skip the real account's interactive shell startup files.
    const interactive = args.indexOf("--interactive");
    assert.ok(interactive > 0);
    args[interactive] = "--shell=none";
  }
  const result = spawnSync(rex, ["--autostart=false", ...args], { env, stdio: "inherit" });
  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
}

// Pi is identified by the pi-coding-agent path in the Node argv. The supervisor itself
// must run the collaboration CLI so the daemon can verify its live process ancestry.
export async function runStub(home) {
  // Rex owns stderr. Preserve startup failures for the driver before it kills the session.
  process.on("uncaughtExceptionMonitor", error => {
    fs.appendFileSync(path.join(home, "stub.log"), `${process.env.REX_BLOCK} ${error.stack}\n`);
  });
  const { cli, env, monitor } = isolated(home);
  const { REX_BLOCK: blockId, ASKHUMAN_AGENT_TASK_LAUNCH_ID: launchId,
    ASKHUMAN_PARENT_SESSION_ID: parentId, ASKHUMAN_SUB_LABEL: label } = process.env;
  const task = process.argv.at(-1);
  const name = launchId ? label : task;
  assert.match(name, /^[a-z0-9-]+$/);
  assert.match(blockId, /^[\w:.-]+$/);
  const id = randomUUID();
  const pid = process.pid;
  env.PI_SESSION_ID = id;
  if (launchId) env.ASKHUMAN_AGENT_TASK_LAUNCH_ID = launchId;
  const hook = (event, fields = {}) => cli(["__agent-hook", "pi", event],
    JSON.stringify({ session_id: id, cwd: home, ...fields }));
  process.on("SIGTERM", () => {
    publish(path.join(home, `${blockId}.term`), { id, pid, at: Date.now() });
    process.exit(0);
  });

  await verifyDaemon(home, read(path.join(home, "pid.json")));
  hook("session-start");
  await until(`${name} SessionStart`, () => monitor(id)?.pid === pid);
  hook("turn-start", { prompt: task });
  const active = await until(`${name} TurnStart and spawn binding`, () => {
    const row = monitor(id);
    return row?.state === "working" && (!launchId || row.spawnedByCollab) && row;
  });
  assert.equal(active.terminal, "rex");
  assert.equal(active.cwd, home);
  assert.equal(active.pid, pid);
  if (launchId) {
    assert.ok(parentId);
    assert.equal(active.parentSessionId, parentId);
    if (active.supervisorSessionId) {
      assert.equal(active.supervisorSessionId, parentId);
      assert.equal(active.supervisionSource, "spawn");
    }
  } else {
    const server = createServer(socket => {
      createInterface({ input: socket }).once("line", line => {
        try {
          const args = JSON.parse(line);
          if (args[0] === "session-end") {
            hook("session-end");
            socket.end('{"ok":true}\n', () => process.exit(0));
          } else {
            socket.end(cli(["agents", ...args]) + "\n");
          }
        } catch (error) {
          socket.end(JSON.stringify({ error: error.message }) + "\n");
        }
      });
    });
    server.listen(path.join(home, `${name}.sock`));
    await once(server, "listening");
  }
  publish(path.join(home, `${name}.json`), { id, pid, blockId, launchId, parentId, keepOpen: active.keepOpen });
  if (task === "fail") process.exit(1);
  if (task === "complete") {
    cli(["--whats-next", `Finished ${name}`]);
    hook("turn-end", { stop_reason: "stop" });
  }
  // Idle and working stubs both remain attached until the actual process shutdown.
  process.stdin.resume();
}

function prepare(home, source) {
  for (const dir of ["user", "tmp", "bin", "pi-coding-agent"]) fs.mkdirSync(path.join(home, dir));
  const binary = path.join(home, "AskHuman");
  fs.copyFileSync(source, binary, fs.constants.COPYFILE_FICLONE);
  fs.chmodSync(binary, 0o700);
  const agent = path.join(home, "pi-coding-agent/stub.mjs");
  const guard = path.join(home, "forward.mjs");
  for (const [file, role] of [[agent, "runStub"], [guard, "forwardRex"]]) {
    fs.writeFileSync(file, `import { ${role} } from ${JSON.stringify(import.meta.url)};\nawait ${role}(${JSON.stringify(home)});\n`);
  }
  fs.writeFileSync(path.join(home, "bin/rex"), `#!/bin/sh\nexec ${quote(process.execPath)} ${quote(guard)} "$@"\n`, { mode: 0o700 });
  const ah = isolated(home);
  const configFile = path.join(home, "config.json");
  publish(configFile, {
    general: { language: "en", menuBarIcon: "off", popupPrewarm: false, daemonLifecycle: "activity" },
    channels: { autoActivation: false, popup: { enabled: false } },
    agentCollaboration: { enabled: true, defaultPolicy: "allow", autoCloseGraceSecs: 2, rexPlacement: "auto" },
    agentTasks: { terminal: "rex", launchCommands: { pi: [process.execPath, agent].map(quote).join(" ") } },
  });
  // Readiness requires Pi's managed lifecycle extension, even for a custom launch command.
  ah.cli(["agents", "mode", "pi", "cli"]);
  assert.ok(fs.existsSync(path.join(ah.env.HOME, ".pi/agent/extensions/askhuman/index.ts")));
  // The headless fixture cannot answer a workspace prompt. Trust only its temporary checkout.
  publish(path.join(ah.env.HOME, ".pi/agent/trust.json"), { [home]: true });
  return { ...ah, agent, configFile };
}

function alive(pid) {
  try { process.kill(pid, 0); return true; }
  catch (error) { if (error.code === "ESRCH") return false; throw error; }
}

async function scenarios(home, ah, daemonPid, rex, env, sessionId, hostId) {
  const { agent, configFile, monitor } = ah;
  const inSession = (command, action, ...args) =>
    run(rex, ["--autostart=false", command, action, "-s", sessionId, ...args], env, home);
  const api = method => JSON.parse(inSession("api", "call", method));
  const blocks = () => JSON.parse(inSession("block", "ls", "--json")).blocks;
  const present = actor => blocks().some(b => b.block_id === actor.blockId);
  const trace = method => fs.readFileSync(path.join(home, "rex.jsonl"), "utf8").trim()
    .split("\n").map(line => JSON.parse(line)).filter(row => row.method === method);
  const marker = actor => path.join(home, `${actor.blockId}.term`);
  async function actorInfo(name) {
    const file = path.join(home, `${name}.json`);
    const actor = await until(`${name} lifecycle reports`, () => fs.existsSync(file) && read(file));
    const info = JSON.parse(inSession("block", "inspect", actor.blockId, "--json"));
    assert.equal(info.session_id, sessionId);
    const { block } = info;
    assert.equal(block.block_id, actor.blockId);
    assert.equal(block.host_id, hostId);
    return { ...actor, name, windowId: block.window_id ?? null, placement: block.placement };
  }
  function windowOf(actor) {
    const view = api("session.view");
    if (view.session_id != null) assert.equal(view.session_id, sessionId);
    const window = view.windows.find(w => w.window_id === actor.windowId);
    assert.ok(window, `Missing window for ${actor.name}`);
    return window;
  }
  function tiled(parent, ...children) {
    const layers = windowOf(parent).layers;
    assert.ok(layers.every(layer => layer.kind === "tiled"), "Unexpected floating layer");
    const ids = layers.flatMap(layer => layer.blocks ?? []).map(b => b.block_id);
    assert.deepEqual(ids.sort(), [parent, ...children].map(actor => actor.blockId).sort());
  }
  function dockBlockOf(parent) {
    const layers = windowOf(parent).layers;
    const all = layers.flatMap(layer => layer.blocks ?? []);
    return all.find(b => b.label === "子会话") ?? null;
  }
  function docked(parent, activeDetail, ...hiddenChildren) {
    const win = windowOf(parent);
    const tiledLayers = win.layers.filter(layer => layer.kind === "tiled");
    const floatingLayers = win.layers.filter(layer => layer.kind !== "tiled");
    assert.equal(tiledLayers.length, 1, "Expected exactly one tiled layer in docked layout");
    assert.ok(floatingLayers.length <= 1, `Expected at most 1 minimized swap-pool layer, got ${floatingLayers.length}`);
    assert.ok(floatingLayers.every(layer => layer.state === "minimized"), "Floating swap-pool layer must be minimized");
    const dock = dockBlockOf(parent);
    assert.ok(dock, "Missing child dock pane");
    const tiledIds = tiledLayers.flatMap(layer => layer.blocks ?? []).map(b => b.block_id);
    const expectedTiled = [parent.blockId, dock.block_id, ...(activeDetail ? [activeDetail.blockId] : [])];
    assert.deepEqual(tiledIds.sort(), expectedTiled.sort());
    const pooledIds = new Set(floatingLayers.flatMap(layer => layer.blocks ?? []).map(b => b.block_id));
    assert.ok(pooledIds.size <= 1, `Expected at most 1 block in minimized swap pool, got ${pooledIds.size}`);
    const allBlocks = blocks();
    for (const child of hiddenChildren) {
      if (pooledIds.has(child.blockId)) {
        pooledIds.delete(child.blockId);
        continue;
      }
      const blk = allBlocks.find(b => b.block_id === child.blockId);
      assert.ok(blk, `Hidden child ${child.name} missing from session blocks`);
      assert.equal(blk.placement, "detached", `Hidden child ${child.name} should be detached`);
    }
    assert.equal(pooledIds.size, 0, "Minimized swap pool contains unexpected block");
    return dock.block_id;
  }
  function masterRatioOf(parent) {
    const layout = windowOf(parent).layers.find(l => l.kind === "tiled")?.layout;
    return layout?.split?.ratio ?? null;
  }
  function verticalSplitOf(parent, dockId, detailId) {
    const layout = windowOf(parent).layers.find(l => l.kind === "tiled")?.layout;
    const contains = (node, id) => Boolean(node && (node.block_id === id || (node.split && (contains(node.split.before, id) || contains(node.split.after, id)))));
    const walk = node => {
      const sp = node?.split;
      if (!sp) return null;
      if (sp.direction === "vertical" && contains(sp.before, dockId) && contains(sp.after, detailId)) return sp;
      return walk(sp.before) || walk(sp.after);
    };
    return walk(layout);
  }
  function assertAlive(actor) {
    assert.ok(present(actor) && alive(actor.pid), `${actor.name} did not survive`);
    assert.ok(!fs.existsSync(marker(actor)), `${actor.name} received SIGTERM`);
    const row = monitor(actor.id);
    assert.equal(row.pid, actor.pid);
    assert.notEqual(row.state, "ended");
    return row;
  }
  async function agents(parent, ...args) {
    const result = await request(path.join(home, `${parent.name}.sock`), args);
    assert.equal(result.ok, true, result.error || JSON.stringify(result));
    return result;
  }
  async function spawnChild(parent, name, task = "complete", keepOpen = false, extra = []) {
    await verifyDaemon(home, daemonPid);
    assertAlive(parent);
    const detached = extra.includes("--detached");
    const result = await agents(parent, "spawn", "pi", "--cwd", home, "--label", name,
      "--placement", "auto", ...(keepOpen ? ["--keep-open"] : []), ...extra, "--json", "--", task);
    assert.equal(result.route, "terminal");
    assert.equal(result.status, "started");
    assert.equal(result.parentSessionId, parent.id);
    assert.equal(result.supervisorSessionId, detached ? null : parent.id);
    const child = await actorInfo(name);
    assert.equal(child.id, result.sessionId);
    assert.equal(child.launchId, result.launchId);
    assert.equal(child.parentId, parent.id);
    assert.equal(child.keepOpen, keepOpen);
    assert.notEqual(child.blockId, parent.blockId);
    if (child.windowId) assert.equal(child.windowId, parent.windowId);
    const placedCalls = [...trace("split"), ...trace("new_block")].filter(call => call.launchId === child.launchId);
    assert.equal(placedCalls.length, 1, `Expected one Rex launch call for ${name}`);
    assert.equal(placedCalls[0].keepOpen, keepOpen);
    assert.equal(windowOf(parent).focused_block_id, parent.blockId);
    if (task !== "fail") assert.equal(assertAlive(child).state, "working");
    return child;
  }
  async function approve(parent, child, graceSecs) {
    const item = await until(`${child.name} supervisor inbox`, async () =>
      (await agents(parent, "inbox", "--json")).items.find(i => i.childSessionId === child.id));
    assert.equal(item.kind, "whats_next");
    const reply = await agents(parent, "reply", item.reqId, "--approve-end", "--json");
    assert.equal(reply.action, "approvedEnd");
    assert.equal(reply.childSessionId, child.id);
    const row = await until(`${child.name} approved TurnEnd`, () => {
      const current = monitor(child.id);
      return current.state === "idle" && current.approvedEnd?.completedAt &&
        (child.keepOpen || current.approvedEnd.dueAt) && current;
    });
    assert.equal(row.lastTurnResult.outcome, "completed");
    assert.equal(row.approvedEnd.turnGen, row.turnGen);
    assert.equal(row.approvedEnd.completedResultId, row.lastTurnResult.id);
    if (child.keepOpen) {
      assert.equal(row.approvedEnd.dueAt, undefined);
      return;
    }
    assert.equal(row.approvedEnd.dueAt - row.approvedEnd.completedAt, graceSecs);
    return row.approvedEnd.dueAt * 1000;
  }
  async function closed(child, timeout) {
    await until(`${child.name} shutdown and Rex block removal`,
      () => !present(child) && !alive(child.pid) && monitor(child.id)?.state === "ended", timeout);
    const signal = read(marker(child));
    assert.equal(signal.id, child.id);
    assert.equal(signal.pid, child.pid);
    return signal.at;
  }
  async function autoCloseAudit(child, trigger) {
    const audit = await until(`${child.name} automatic close audit`, async () =>
      (await agents(parent, "history", "--session", child.id, "--json")).entries
        .find(row => row.toSessionId === child.id && row.action === "close"));
    assert.equal(audit.fromSessionId, child.parentId);
    assert.equal(audit.outcome, "closed");
    assert.equal(audit.summary, trigger);
    return audit;
  }
  const focus = actor => {
    inSession("block", "focus", actor.blockId);
    assert.equal(windowOf(actor).focused_block_id, actor.blockId);
  };

  const parent = await actorInfo("parent");
  tiled(parent);
  const first = await spawnChild(parent, "grace");
  const due = await approve(parent, first, 2);
  assert.ok(await closed(first) >= due, "Closed before the grace deadline");
  const audit = await autoCloseAudit(first, "AutoGrace");
  assert.equal(audit.transport, "wrapperSocket");
  assert.deepEqual(trace("block.close"), []);
  const ended = (await agents(parent, "read", `pi:${first.id}`, "--json")).status;
  assert.equal(ended.quiescence, "ended");
  assert.equal(ended.parentSessionId, parent.id);
  const tree = (await agents(parent, "list", "--all", "--tree", "--json")).sessions;
  assert.ok(tree.some(row => row.sessionId === parent.id && row.isSelf && row.state !== "ended"));
  assert.ok(tree.some(row => row.sessionId === first.id && row.parentSessionId === parent.id &&
    row.state === "ended" && row.depth === 1));
  console.log("PASS 1  WrapperSocket grace close, no block.close, ended child retained");

  const kept = await spawnChild(parent, "kept", "complete", true);
  await approve(parent, kept);
  tiled(parent, kept);
  const receipt = await agents(parent, "close", `pi:${kept.id}`, "--json");
  assert.equal(receipt.stage, "rexBlockClose");
  assert.equal(receipt.processClosed, true);
  assert.equal(receipt.paneClosed, true);
  await closed(kept);
  assert.deepEqual(trace("block.close"), [
    { method: "block.close", session_id: sessionId, block_id: kept.blockId, keep_last: true },
  ]);
  assert.deepEqual(trace("beforeClose"), [{ method: "beforeClose", blockId: kept.blockId, terminated: true }]);
  assertAlive(parent);
  tiled(parent);
  const last = spawnSync(rex, ["--autostart=false", "api", "call", "block.close",
    JSON.stringify({ session_id: sessionId, block_id: parent.blockId, keep_last: true })],
    { env, cwd: home, encoding: "utf8", timeout: 15000 });
  assert.ifError(last.error);
  assert.ok(last.status > 0, "Rex accepted closing the last block");
  assert.match(last.stderr + last.stdout, /(?:last|only|sole)[ _-]+(?:remaining )?block/i);
  assertAlive(parent);
  console.log("PASS 2  Kept block closed by Stage 2, parent and last block protected");

  const focused = await spawnChild(parent, "focused");
  const focusDue = await approve(parent, focused, 2);
  focus(focused);
  assert.ok(Date.now() < focusDue, "Focus arrived after grace expiry");
  // The sweep runs independently of the grace timer. Require a real deferral before refocusing.
  await until("focus deferral", () => assertAlive(focused).approvedEnd.dueAt * 1000 > focusDue);
  assert.equal(windowOf(parent).focused_block_id, focused.blockId);
  assert.equal(assertAlive(focused).state, "idle");
  focus(parent);
  await closed(focused, 90000);
  console.log("PASS 3  Same-window focus protects focused child and reaps it after refocus");

  const failed = await spawnChild(parent, "failure", "fail");
  const capture = () => inSession("block", "capture", "-b", failed.blockId, "--unwrap", "--trim");
  await until("wrapper exit status", () => /AskHuman: Agent exited with exit status: 1\b/.test(capture()));
  assert.ok(!alive(failed.pid));
  // A command whose output differs from its echo proves a live interactive failure shell.
  inSession("block", "send", "-b", failed.blockId, "printf 'smoke-%s\\n' ready\r");
  await until("interactive failure shell", () => capture().includes("smoke-ready"));
  assert.ok(present(failed) && !fs.existsSync(marker(failed)));
  inSession("block", "send", "-b", failed.blockId, "exit\r");
  await until("failure shell cleanup", () => !present(failed));
  tiled(parent);
  console.log("PASS 4  Exit 1 preserved an interactive shell until explicit exit");

  const config = read(configFile);
  config.agentCollaboration.autoCloseGraceSecs = 600;
  publish(configFile, config);
  // Status reads changed collaboration settings synchronously, independent of file events.
  await verifyDaemon(home, daemonPid);
  const oldest = await spawnChild(parent, "oldest");
  const oldestDue = await approve(parent, oldest, 600);
  const second = await spawnChild(parent, "second");
  const secondDue = await approve(parent, second, 600);
  assert.equal(assertAlive(oldest).state, "idle");
  assert.equal(assertAlive(second).state, "idle");
  docked(parent, oldest, second);
  assert.ok(Date.now() < Math.min(oldestDue, secondDue));
  const third = await spawnChild(parent, "third", "working");
  assert.ok(await closed(oldest) < oldestDue, "Pressure did not reclaim the oldest child early");
  await autoCloseAudit(oldest, "PressureLayout");
  const postReclaimFloats = windowOf(parent).layers.filter(layer => layer.kind !== "tiled");
  assert.ok(postReclaimFloats.length <= 1 && postReclaimFloats.every(layer => layer.state === "minimized"),
    "Unexpected visible or extra floating layer after reclaim");
  assert.equal(assertAlive(third).state, "working");
  console.log("PASS 5  Auto placement reclaimed the oldest idle child with <=1 minimized swap pool");

  inSession("window", "new", "parent-exit", "--json", "--keep-open", "--cwd", home, "--shell=none",
    "--", ...terminalCommand(home, [process.execPath, agent, "supervisor"]));
  const supervisor = await actorInfo("supervisor");
  assert.notEqual(supervisor.windowId, parent.windowId);
  const approved = await spawnChild(supervisor, "approved");
  const approvedDue = await approve(supervisor, approved, 600);
  const busy = await spawnChild(supervisor, "busy", "working");
  docked(supervisor, approved, busy);
  assert.equal(assertAlive(approved).state, "idle");
  assert.equal(assertAlive(busy).supervisorSessionId, supervisor.id);
  await agents(supervisor, "session-end");
  await until("supervisor SessionEnd", () => monitor(supervisor.id)?.state === "ended" && !alive(supervisor.pid));
  assert.ok(await closed(approved) < approvedDue, "Parent exit did not reclaim the approved child early");
  await autoCloseAudit(approved, "ParentExit");
  await until("working child detached", () => !monitor(busy.id)?.supervisorSessionId);
  const survivor = assertAlive(busy);
  assert.equal(survivor.state, "working");
  assert.equal(survivor.parentSessionId, supervisor.id);
  assert.equal(survivor.supervisorSessionId, undefined);
  assert.equal(survivor.supervisionSource, undefined);
  assert.equal(survivor.approvedEnd, undefined);
  await verifyDaemon(home, daemonPid);
  console.log("PASS 6  Parent exit closed the approved child and detached the working child");

  inSession("window", "new", "dock-root", "--json", "--keep-open", "--cwd", home, "--shell=none",
    "--", ...terminalCommand(home, [process.execPath, agent, "dockroot"]));
  const dockRoot = await actorInfo("dockroot");
  tiled(dockRoot);
  const d1 = await spawnChild(dockRoot, "d1", "working");
  tiled(dockRoot, d1);
  assert.ok(Math.abs(masterRatioOf(dockRoot) - 0.54) < 0.03, `Expected ~0.54 split, got ${masterRatioOf(dockRoot)}`);

  const d2 = await spawnChild(dockRoot, "d2", "working");
  let dockId = await until("dock opens on 2nd child", () => {
    try { return docked(dockRoot, d1, d2); } catch { return null; }
  });
  const d3 = await spawnChild(dockRoot, "d3", "working", false, ["--detached"]);
  await until("detached child joins same tab dock without hijacking d1", () => {
    try { return docked(dockRoot, d1, d2, d3); } catch { return null; }
  });
  await until("dock TUI renders header collapse control, all 3 children, and no static bottom hint", () => {
    const cap = inSession("block", "capture", "-b", dockId, "--unwrap", "--trim");
    return cap.includes("子会话") && cap.includes("收起") && cap.includes("d1") && cap.includes("d2")
      && cap.includes("d3") && cap.includes("独立") && !cap.includes("切详情");
  });

  const vSplitBefore = verticalSplitOf(dockRoot, dockId, d1.blockId);
  assert.ok(vSplitBefore?.split_id, "Missing vertical split between dock and d1");

  // Select row 2 -> atomically swaps pooled d2 into detail slot, preserving vertical split ID!
  inSession("block", "send", "-b", dockId, "2");
  await until("row 2 atomically swaps d2 into detail", () => {
    try { return docked(dockRoot, d2, d1, d3); } catch { return null; }
  });
  assert.equal(verticalSplitOf(dockRoot, dockId, d2.blockId)?.split_id, vSplitBefore.split_id,
    "Atomic swap recreated vertical split");
  assert.ok(trace("swap_blocks").length >= 1, "Expected atomic session.swap_blocks call");

  // Select row 3 -> stages detached d3 through minimized pool & atomically swaps, preserving split ID!
  inSession("block", "send", "-b", dockId, "3");
  await until("row 3 atomically swaps detached d3 into detail", () => {
    try { return docked(dockRoot, d3, d1, d2); } catch { return null; }
  });
  assert.equal(verticalSplitOf(dockRoot, dockId, d3.blockId)?.split_id, vSplitBefore.split_id,
    "Detached switch recreated vertical split");

  // Re-selecting already-active row 3 is strictly idempotent (never collapses on click/double-click)
  inSession("block", "send", "-b", dockId, "3");
  inSession("block", "send", "-b", dockId, "3");
  await sleep(350);
  docked(dockRoot, d3, d1, d2);
  assert.ok(Math.abs(masterRatioOf(dockRoot) - 0.54) < 0.03, "Re-selecting active row unexpectedly collapsed detail");

  // Explicit collapse via Space -> collapses detail and widens Master to 72%
  inSession("block", "send", "-b", dockId, " ");
  await until("Space collapses detail to 72%", () => {
    try {
      docked(dockRoot, null, d1, d2, d3);
      return Math.abs(masterRatioOf(dockRoot) - 0.72) < 0.03;
    } catch { return false; }
  });
  await until("collapsed dock header shows expand button", () =>
    inSession("block", "capture", "-b", dockId, "--unwrap", "--trim").includes("展开"));

  // Select row 1 while collapsed -> widens Master first, expands straight to d1 at 54%
  inSession("block", "send", "-b", dockId, "1");
  await until("selecting row 1 restores detail at 54%", () => {
    try {
      docked(dockRoot, d1, d2, d3);
      return Math.abs(masterRatioOf(dockRoot) - 0.54) < 0.03;
    } catch { return false; }
  });

  // Simulate Cmd+W on active detail pane d1 -> auto-collapses to 72% via rex events
  run(rex, ["--autostart=false", "api", "call", "block.close", JSON.stringify({ session_id: sessionId, block_id: d1.blockId })], env, home);
  await until("closing detail pane collapses to 72% with d2, d3 remaining", () => {
    try {
      docked(dockRoot, null, d2, d3);
      return Math.abs(masterRatioOf(dockRoot) - 0.72) < 0.03;
    } catch { return false; }
  });

  // Simulate unexpected Cmd+W on Dock pane -> Strategy 1 surfaces d2 & d3 as right-aligned minimized floating layers!
  run(rex, ["--autostart=false", "api", "call", "block.close", JSON.stringify({ session_id: sessionId, block_id: dockId })], env, home);
  await until("unexpected dock close surfaces detached children as right-aligned minimized floats", () => {
    const win = windowOf(dockRoot);
    const floats = win.layers.filter(l => l.kind !== "tiled");
    if (floats.length !== 2) return false;
    const fids = floats.flatMap(l => l.blocks ?? []).map(b => b.block_id).sort();
    return JSON.stringify(fids) === JSON.stringify([d2.blockId, d3.blockId].sort())
      && floats.every(l => l.state === "minimized"
        && Math.abs(l.bounds[0] - 0.54) < 0.01 && Math.abs(l.bounds[2] - 0.46) < 0.01);
  });

  // Run `agents dock` -> reopens Dock and re-absorbs floats cleanly (1 detail + <=1 minimized swap pool)!
  const dockRes = await agents(dockRoot, "dock", "--json");
  assert.equal(dockRes.liveChildren, 2);
  dockId = await until("agents dock reopens and re-absorbs minimized floats", () => {
    try {
      const win = windowOf(dockRoot);
      const floats = win.layers.filter(l => l.kind !== "tiled");
      if (floats.length > 1 || !floats.every(l => l.state === "minimized")) return null;
      const d = dockBlockOf(dockRoot);
      return d && win.layers.find(l => l.kind === "tiled")?.blocks?.length === 3 ? d.block_id : null;
    } catch { return null; }
  });

  // Close d2 -> only d3 left -> Dock dissolves automatically to 54/46 split with zero floating layers!
  run(rex, ["--autostart=false", "api", "call", "block.close", JSON.stringify({ session_id: sessionId, block_id: d2.blockId })], env, home);
  await until("closing down to 1 child dissolves dock back to Master + d3 split", () => {
    try { tiled(dockRoot, d3); return true; } catch { return false; }
  });
  // Close d3 -> Master back to 100% full width!
  run(rex, ["--autostart=false", "api", "call", "block.close", JSON.stringify({ session_id: sessionId, block_id: d3.blockId })], env, home);
  await until("closing last child restores Master 100%", () => {
    try { tiled(dockRoot); return true; } catch { return false; }
  });
  console.log("PASS 7  Single-Tab Master-List-Detail Dock, atomic swap, idempotent clicks, collapse, Cmd+W recovery, agents dock, and dissolve");
}

async function stopDaemon(daemon, ah) {
  if (!daemon?.pid || daemon.exitCode !== null || daemon.signalCode !== null) return;
  const stopped = once(daemon, "exit");
  try {
    ah.cli(["daemon", "stop", "--force"]);
  } finally {
    const force = setTimeout(() => daemon.kill("SIGKILL"), 5000);
    try { await stopped; } finally { clearTimeout(force); }
  }
}

async function main() {
  const { values } = parseArgs({ options: { bin: { type: "string" } } });
  if (process.platform !== "darwin") return console.log("SKIP: AskHuman's Rex placement requires macOS");
  const onPath = name => process.env.PATH.split(path.delimiter).map(dir => path.resolve(dir, name));
  const rexHome = os.homedir();
  const rex = executable([
    ...onPath("rex").filter(file => !/\/Rex\.app\/Contents\/MacOS\/rex$/i.test(file)),
    path.join(rexHome, "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex"),
  ]);
  if (!rex) return console.log("SKIP: Rex CLI is not installed");
  const env = { HOME: rexHome, TMPDIR: os.tmpdir(), PATH: "/usr/bin:/bin", LANG: "en_US.UTF-8" };
  const probe = spawnSync(rex, ["--autostart=false", "api", "call", "server.status"],
    { env, encoding: "utf8", timeout: 15000 });
  if (probe.status !== 0) {
    return console.log(`SKIP: local Rex server unavailable (${probe.error?.message || probe.stderr.trim()})`);
  }
  const { host_id: hostId } = JSON.parse(probe.stdout);
  assert.ok(hostId, "Rex did not identify its local host");
  const source = executable(values.bin ? [path.resolve(values.bin)] : [
    path.resolve(path.dirname(self), "../src-tauri/target/local-install/AskHuman"),
    path.resolve(path.dirname(self), "../src-tauri/target/debug/AskHuman"),
    ...onPath("AskHuman"),
  ]);
  assert.ok(source, "AskHuman executable missing. Pass --bin <path>.");

  const temp = fs.realpathSync(os.tmpdir());
  for (const account of [rexHome, os.userInfo().homedir]) {
    const data = path.join(account, ".askhuman");
    const real = fs.existsSync(data) ? fs.realpathSync(data) : data;
    assert.ok(temp !== real && !temp.startsWith(real + path.sep), "Refusing a temporary root inside AskHuman data");
  }
  const home = fs.mkdtempSync(path.join(temp, "ah-r-"));
  let daemon, ah, sessionId;
  const cancel = () => interrupt.abort();
  const signals = ["SIGINT", "SIGTERM", "SIGHUP"];
  for (const signal of signals) process.on(signal, cancel);
  try {
    assert.ok(Buffer.byteLength(path.join(home, "supervisor.sock")) < 104, "Use a shorter TMPDIR");
    ah = prepare(home, source);
    const log = fs.openSync(path.join(home, "stdio.log"), "a");
    daemon = spawn(ah.bin, [...ah.prefix, "daemon", "run"], {
      cwd: home, env: ah.env, stdio: ["ignore", log, log],
    });
    fs.closeSync(log);
    await once(daemon, "spawn");
    publish(path.join(home, "pid.json"), daemon.pid);
    await until("isolated daemon startup", async () => {
      assert.equal(daemon.exitCode, null, "Isolated daemon exited at startup");
      if (!fs.existsSync(path.join(home, "daemon.sock"))) return false;
      await verifyDaemon(home, daemon.pid);
      return true;
    });
    const created = JSON.parse(run(rex, ["--autostart=false", "session", "new", `ah-autoclose-smoke-${Date.now()}`,
      "--json", "--keep-open", "--cwd", home, "--shell=none", "--",
      ...terminalCommand(home, [process.execPath, ah.agent, "parent"])], env, home));
    assert.match(created.session_id, /^session:[\w.-]+$/);
    sessionId = created.session_id;
    publish(path.join(home, "rex.json"), { rex, env, sessionId });
    await scenarios(home, ah, daemon.pid, rex, env, sessionId, hostId);
  } catch (error) {
    for (const file of ["stdio.log", "daemon.log", "rex.jsonl", "stub.log"]) {
      const log = path.join(home, file);
      if (fs.existsSync(log)) console.error(`${file}\n${fs.readFileSync(log, "utf8").slice(-3000)}`);
    }
    throw error;
  } finally {
    try {
      if (sessionId) run(rex, ["--autostart=false", "session", "kill", sessionId], env, home);
    } finally {
      try {
        await stopDaemon(daemon, ah);
      } finally {
        fs.rmSync(home, { recursive: true, force: true });
        for (const signal of signals) process.off(signal, cancel);
      }
    }
  }
}

if (path.resolve(process.argv[1]) === self) await main();
