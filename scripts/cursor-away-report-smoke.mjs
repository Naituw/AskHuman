// Exercises real CLI/MCP/daemon flows against a private account fixture and loopback Telegram.
// All Cursor identities and binding tokens below belong to this fixture.
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { randomUUID } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import { createConnection } from "node:net";
import { createInterface } from "node:readline";

if (process.platform === "win32") {
  console.log("SKIP private account smoke requires Unix sockets");
  process.exit(0);
}
const source = path.resolve(process.argv[2] ?? "src-tauri/target/local-install/AskHuman");
const root = fs.realpathSync(fs.mkdtempSync(path.join(process.platform === "darwin" ? "/tmp" : os.tmpdir(), "ah-cursor-report-")));
const account = path.join(root, "account"), data = path.join(account, ".askhuman");
fs.mkdirSync(data, { recursive: true });
const binary = path.join(root, "AskHuman");
fs.copyFileSync(source, binary); fs.chmodSync(binary, 0o700);
const prefix = ["--development-capabilities", "--internal-system-fixture-v2", account, "--"];
const env = { ...process.env };
for (const key of Object.keys(env)) {
  if (/^(ASKHUMAN_|CODEX_|CLAUDE_|CURSOR_|GROK_|PI_)/.test(key)) delete env[key];
}
Object.assign(env, {
  HOME: path.join(root, "caller"),
  GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: path.join(root, "gitconfig"),
});
fs.writeFileSync(env.GIT_CONFIG_GLOBAL, "");
const cursor = { ...env, ASKHUMAN_FROM_MCP: "1", ASKHUMAN_MCP_INSTANCE_ID: "private-cursor", ASKHUMAN_MCP_AGENT_KIND: "cursor", ASKHUMAN_MCP_AGENT_SESSION_ID: "private-session" };
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const children = new Set(), cards = [], messages = [], updates = [];
let update = 0, message = 0, autoAnswer = true, daemon;
function answer(card) {
  const callbacks = card.keyboard.flat().map(button => button.callback_data);
  for (const callbackData of ["toggle:0", "submit"].filter(data => callbacks.includes(data))) {
    const id = ++update;
    updates.push({ update_id: id, callback_query: { id: String(id), data: callbackData, from: { id: 1 }, message: { message_id: card.id, chat: { id: 1 } } } });
  }
}
const api = http.createServer(async (request, response) => {
  let raw = ""; for await (const chunk of request) raw += chunk;
  const method = request.url.split("/").at(-1);
  const body = raw && request.headers["content-type"]?.includes("application/json") ? JSON.parse(raw) : {};
  let result = true;
  if (method === "getUpdates") { await sleep(30); result = updates.splice(0); }
  if (method === "sendMessage") {
    result = { message_id: ++message, chat: { id: 1 }, text: body.text };
    messages.push(body.text);
    if (body.reply_markup?.inline_keyboard?.flat().some(button => button.callback_data === "submit")) {
      const card = { id: message, text: body.text, keyboard: body.reply_markup.inline_keyboard };
      cards.push(card);
      if (autoAnswer) answer(card);
    }
  }
  if (method === "sendDocument" || method === "sendPhoto") {
    result = { message_id: ++message, chat: { id: 1 } };
  }
  response.setHeader("content-type", "application/json");
  response.end(JSON.stringify({ ok: true, result }));
});
await new Promise(resolve => api.listen(0, "127.0.0.1", resolve));
const config = {
  general: { language: "en", menuBarIcon: "off", popupPrewarm: false, daemonLifecycle: "keepalive", away: { capsule: false, welcomeBack: false } },
  channels: { autoActivation: false, popup: { enabled: false }, telegram: { enabled: true, botToken: "123:private", chatId: "1", apiBaseUrl: `http://127.0.0.1:${api.address().port}` } },
};
const saveConfig = () => fs.writeFileSync(path.join(data, "config.json"), JSON.stringify(config));
function child(args, environment = env, stdio = ["ignore", "pipe", "pipe"]) {
  const process = spawn(binary, [...prefix, ...args], { cwd: root, env: environment, stdio });
  children.add(process); process.once("exit", () => children.delete(process));
  return process;
}
function run(args, environment = cursor) {
  return new Promise((resolve, reject) => {
    const process = child(args, environment); let stdout = "", stderr = "";
    const timeout = setTimeout(() => { process.kill("SIGKILL"); reject(new Error(`CLI timeout ${args[0]}`)); }, 45000);
    process.stdout.on("data", chunk => stdout += chunk); process.stderr.on("data", chunk => stderr += chunk);
    process.once("error", error => { clearTimeout(timeout); reject(error); });
    process.once("close", code => { clearTimeout(timeout); resolve({ code, stdout, stderr }); });
  });
}
async function until(check, label) {
  const deadline = Date.now() + 45000;
  while (Date.now() < deadline) {
    try { if (await check()) return; } catch {}
    await sleep(100);
  }
  throw new Error(`Timeout waiting for ${label}; evidence ${root}`);
}
function ipc(payload, type) {
  return new Promise((resolve, reject) => {
    const socket = createConnection(path.join(data, "daemon.sock"));
    const timeout = setTimeout(() => { socket.destroy(); reject(new Error("IPC timeout")); }, 1500);
    socket.on("error", error => { clearTimeout(timeout); reject(error); });
    createInterface({ input: socket }).on("error", () => {}).on("line", line => {
      const value = JSON.parse(line);
      if (value.type === type) { clearTimeout(timeout); socket.destroy(); resolve(value); }
    });
    socket.once("connect", () => socket.write(`${JSON.stringify(payload)}\n`));
  });
}
const away = op => ipc({ type: "away", op }, "away");
async function start() {
  const log = fs.openSync(path.join(root, "daemon.log"), "a");
  daemon = child(["daemon", "run"], env, ["ignore", log, log]); fs.closeSync(log);
  await until(() => ipc({ type: "status" }, "status"), "daemon startup");
}
const ok = result => { assert.equal(result.code, 0, result.stderr); return result.stdout; };
// Owned requests stored under `owned/<prefix>/`: Cursor away reports, or an Agent's own notes (`note`).
function records(prefix = "cursor-away-report") {
  const result = spawnSync("sqlite3", [path.join(data, "state/requests.sqlite3"), `SELECT payload FROM metadata WHERE key LIKE 'owned/${prefix}/%' ORDER BY key`], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim().split("\n").filter(Boolean).map(JSON.parse);
}
const unread = (prefix) => records(prefix).filter(record => record.effect === "waiting");
const receipt = output => assert.match(output, /\[cursor_away_report_saved\][\s\S]*\[user_confirmed_end_turn\]/);
async function markRead(card) {
  answer(card);
  await until(() => unread().length === 0, "read acknowledgement");
}

try {
  saveConfig(); await start(); await away({ op: "start" });
  assert.doesNotMatch(ok(await run(["DEFAULT OFF", "-q", "Continue?", "-o", "ack", "--escalate", "done"])), /cursor_away_report_saved/);
  assert.equal(cards.length, 1); assert.equal(records().length, 0);
  console.log("PASS default off retains ordinary escalation");

  config.cursorDesktop = { endEscalationsWhileAway: true }; saveConfig(); await sleep(2500);
  autoAnswer = false;
  const attachment = path.join(root, "report.txt"); fs.writeFileSync(attachment, "private evidence");

  // Agent notes are off unless switched on (docs/specs/agent-notes.md D24): the report is the
  // "Unread report" card it was before notes existed, with one Read choice.
  receipt(ok(await run(["SAVED REPORT", "-q", "Deploy?", "-o", "Deploy", "-f", attachment, "--escalate", "complete"])));
  await until(() => cards.length === 2, "unread card with notes off");
  assert.equal(unread().length, 1);
  const saved = unread()[0];
  assert.notEqual(saved.task.task.async, true);
  assert.match(JSON.stringify(saved.task), /SAVED REPORT/);
  assert.match(JSON.stringify(saved.task), /Deploy\?/);
  assert.match(JSON.stringify(saved.task), /report.txt/);
  assert.match(cards.at(-1).text, /Unread report/);
  const readChoices = cards.at(-1).keyboard.flat().filter(button => button.callback_data === "toggle:0");
  assert.equal(readChoices.length, 1); assert.match(cards.at(-1).text, /Read/);
  await markRead(cards.at(-1));
  console.log("PASS notes off keeps the Unread report card with its Read choice");

  // An Agent cannot send a note while the switch is off: `--no-reply` (and its old name `--async`) is an
  // unknown option like any other, and nothing is stored.
  for (const flag of ["--no-reply", "--async"]) {
    const refused = await run(["PRIVATE NOTE", flag]);
    assert.equal(refused.code, 1);
    assert.match(refused.stderr, new RegExp(`unknown option: ${flag}`));
    assert.doesNotMatch(refused.stdout + refused.stderr, /message_delivered/);
    assert.equal(records("note").length, 0);
  }
  console.log("PASS notes off refuse --no-reply and --async as unknown options");

  config.experimental = { agentNotes: true }; saveConfig(); await sleep(2500);
  const beforeReport = messages.length;
  receipt(ok(await run(["SAVED REPORT", "-q", "Deploy?", "-o", "Deploy", "-f", attachment, "--escalate", "complete"])));
  await until(() => cards.length === 3, "unread card");
  assert.equal(unread().length, 1);
  const report = unread()[0].task.task;
  assert.equal(report.async, true);
  assert.equal(report.message.text, "SAVED REPORT\n\nDeploy?\n\n- Deploy");
  assert.equal(report.message.files[0].name, "report.txt");
  const choices = cards.at(-1).keyboard.flat();
  assert.equal(choices.length, 1);
  assert.equal(choices[0].callback_data, "submit");
  assert.match(choices[0].text, /^(Received|已收到)$/);
  assert.deepEqual(report.questions.map(q => [q.message, q.predefinedOptions.map(o => o.text)]), [["", [choices[0].text]]]);
  const rendered = messages.slice(beforeReport).join("\n");
  assert.match(rendered, /SAVED REPORT/);
  assert.doesNotMatch(rendered, /Unread report|Escalation reason|待阅汇报|升级理由|\bcomplete\b/);
  console.log("PASS ordinary ask returns before acknowledgement and preserves report content");

  config.cursorDesktop.endEscalationsWhileAway = false; saveConfig(); await sleep(2500);
  await away({ op: "end" });
  const previous = daemon;
  ok(await run(["daemon", "stop", "--force"], env));
  await until(() => previous.exitCode !== null, "explicit stop");
  assert.equal(unread().length, 1); await sleep(500);
  assert.ok(!fs.existsSync(path.join(data, "daemon.sock")), "owned reports must not auto-start a stopped daemon");
  await start();
  await until(() => cards.length === 4, "restored unread card");
  assert.equal(unread().length, 1);
  await markRead(cards.at(-1));
  console.log("PASS unread survives caller exit, disabled preference, away ending and daemon stop/start");

  config.cursorDesktop.endEscalationsWhileAway = true; saveConfig(); await sleep(2500);
  await away({ op: "start" });
  const count = records().length;
  // Auto-run todos were retired: an old prompt may still pass `--auto`, which adds an ordinary todo (with a
  // note on stderr). A queued todo waits for the human and never redirects a report.
  const added = await run(["todo", "add", "--auto", "PRIVATE ORDINARY WORK"]);
  ok(added); assert.match(added.stderr, /--auto is no longer supported|--auto 已不再支持/);
  // The project now has a todo an Agent may claim, so the receipt offers it (in English, without its words)
  // and still carries the user's authorization to end once none is left.
  const offered = ok(await run(["QUEUED REPORT", "--escalate", "done"]));
  receipt(offered);
  assert.match(offered, /This project has todos you can claim\./);
  assert.match(offered, /prefer taking one you can do on your own/);
  assert.match(offered, /If none is left that you can do on your own, end this turn now/);
  assert.doesNotMatch(offered, /PRIVATE ORDINARY WORK|End this turn now\. Do not call/);
  await until(() => records().length === count + 1 && unread().length === 1 && cards.length === 5, "report with a todo queued");
  await markRead(cards.at(-1));
  console.log("PASS a queued todo does not redirect an away report, and the receipt offers it");

  // Once another Agent holds the todo nothing is left to claim: the receipt is the plain one again.
  const otherAgent = { ...env, CURSOR_AGENT: "1", CURSOR_CONVERSATION_ID: "other-session" };
  const listing = ok(await run(["todo", "list", "--ids"], otherAgent));
  const todoId = listing.match(/^\s*1\. \[([^\]]+)\]/m)?.[1];
  assert.ok(todoId, `the queued todo is listed:\n${listing}`);
  ok(await run(["todo", "claim", todoId], otherAgent));
  const held = ok(await run(["HELD REPORT", "--escalate", "done"]));
  receipt(held);
  assert.doesNotMatch(held, /todos you can claim/);
  assert.match(held, /End this turn now\. Do not call AskHuman again/);
  await until(() => records().length === count + 2 && unread().length === 1 && cards.length === 6, "report with the todo held");
  await markRead(cards.at(-1));
  console.log("PASS a todo another Agent holds is not offered and the receipt ends the turn plainly");

  await away({ op: "session", sessionKey: "sid:private-session", setting: "mute" });
  assert.match(ok(await run(["MUTED", "--escalate", "done"])), /turned AskHuman off/);
  await away({ op: "session", sessionKey: "sid:private-session", setting: "follow" });
  assert.match(ok(await run(["LEGACY", "--escalate"])), /did not include a reason/);
  autoAnswer = true;
  const codex = { ...cursor, ASKHUMAN_MCP_AGENT_KIND: "codex", ASKHUMAN_MCP_AGENT_SESSION_ID: "private-codex" };
  assert.doesNotMatch(ok(await run(["CODEX", "-o", "ack", "--escalate", "done"], codex)), /cursor_away_report_saved/);
  console.log("PASS mute, legacy escalation and other-agent isolation");

  // Bind a real MCP tools/call through the same one-time private token format as the hook.
  const mcp = child(["mcp"], env, ["pipe", "pipe", "pipe"]);
  mcp.stderr.pipe(fs.createWriteStream(path.join(root, "mcp.log")));
  const pending = new Map(); let rpcId = 0;
  createInterface({ input: mcp.stdout }).on("line", line => {
    const reply = JSON.parse(line), waiter = pending.get(reply.id);
    if (waiter) { pending.delete(reply.id); clearTimeout(waiter.timer); reply.error ? waiter.reject(new Error(JSON.stringify(reply.error))) : waiter.resolve(reply.result); }
  });
  function rpc(method, params) {
    return new Promise((resolve, reject) => {
      const id = ++rpcId, timer = setTimeout(() => { pending.delete(id); reject(new Error(`MCP timeout ${method}`)); }, 45000);
      pending.set(id, { resolve, reject, timer });
      mcp.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  }
  await rpc("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "private-report-smoke", version: "1" } });
  mcp.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
  autoAnswer = false;
  // The handoff is a parameter of `ask`; the old `whats_next` tool is no longer listed but still answers.
  for (const [label, name, extra] of [["ask", "ask", {}], ["ask with whats_next", "ask", { whats_next: {} }], ["legacy whats_next", "whats_next", {}]]) {
    const token = randomUUID(), directory = path.join(data, "state/session-tokens");
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
    fs.writeFileSync(path.join(directory, `${token}.json`), JSON.stringify({ agent_kind: "cursor", session_id: "private-mcp", tool_name: name, expires_at_ms: Date.now() + 30000 }), { mode: 0o600 });
    const before = cards.length;
    const result = await rpc("tools/call", { name, arguments: { message: `MCP ${label} report`, escalate: "complete", ...extra, __askhuman_session_token_v1: token } });
    assert.ok(!result.isError, JSON.stringify(result));
    receipt(result.content.filter(item => item.type === "text").map(item => item.text).join("\n"));
    await until(() => cards.length === before + 1, `MCP ${label} card`);
    await markRead(cards.at(-1));
  }
  console.log("PASS trusted MCP ask (with and without whats_next) and the legacy whats_next tool return end receipts before acknowledgement");
  await away({ op: "end" });
  autoAnswer = true;
  assert.doesNotMatch(ok(await run(["NORMAL", "-o", "ack", "--escalate", "done"])), /cursor_away_report_saved/);
  assert.equal(unread().length, 0);
  console.log("PASS normal-mode isolation");

  // With the switch on an Agent's own note is stored, shown with one Received button, and gone once received.
  autoAnswer = false;
  const beforeNote = cards.length, messagesBeforeNote = messages.length;
  const delivered = ok(await run(["PRIVATE NOTE", "--no-reply"]));
  assert.match(delivered, /^\[no_reply_message_delivered\]/);
  await until(() => cards.length === beforeNote + 1, "note card");
  assert.equal(unread("note").length, 1);
  const noteChoices = cards.at(-1).keyboard.flat();
  assert.equal(noteChoices.length, 1);
  assert.equal(noteChoices[0].callback_data, "submit");
  assert.match(noteChoices[0].text, /^(Received|已收到)$/);
  // The channel sends the note's text first and then the card that carries the label and the button.
  assert.match(cards.at(-1).text, /Note · no reply needed|留言 · 无需回复/);
  assert.match(messages.slice(messagesBeforeNote).join("\n"), /PRIVATE NOTE/);
  answer(cards.at(-1));
  await until(() => unread("note").length === 0, "note acknowledgement");

  // The old name of the flag (docs/specs/ask-call-shapes.md D13) sends the same note and gets the same receipt.
  const beforeLegacy = cards.length;
  assert.match(ok(await run(["PRIVATE LEGACY NOTE", "--async"])), /^\[no_reply_message_delivered\]/);
  await until(() => cards.length === beforeLegacy + 1, "legacy note card");
  assert.equal(unread("note").length, 1);
  answer(cards.at(-1));
  await until(() => unread("note").length === 0, "legacy note acknowledgement");
  console.log("PASS the old --async flag still sends the same note");
  console.log(`PASS notes on store an Agent's note, show Received and clear it; private evidence ${root}`);
} finally {
  for (const process of children) process.kill("SIGTERM");
  await sleep(300); for (const process of children) process.kill("SIGKILL");
  api.closeAllConnections(); await new Promise(resolve => api.close(resolve));
}
