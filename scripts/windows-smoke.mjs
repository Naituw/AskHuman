// Desktop smoke test for a Windows build. See docs/windows-vm-testing.md.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { once } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const usage = "node scripts/windows-smoke.mjs [path/to/AskHuman.exe]  (interactive Windows desktop)";
if (process.argv[2] === "--help") {
  console.log(usage);
  process.exit(0);
}
if (process.platform !== "win32" || process.argv.length > 3) {
  console.error(usage);
  process.exit(2);
}
const candidate = path.resolve(process.argv[2] ?? "src-tauri/target/local-install/AskHuman.exe");
if (!fs.statSync(candidate, { throwIfNoEntry: false })?.isFile()) {
  console.error("Build AskHuman first or specify the installed binary.\n" + usage);
  process.exit(2);
}

const driver = fileURLToPath(new URL("./windows-smoke-ui.ps1", import.meta.url));
const root = fs.mkdtempSync(path.join(os.tmpdir(), "ah-smoke-"));
const bin = path.join(root, "AskHuman.exe");
const home = path.join(root, "isolated");
const project = path.join(root, "目录 Project");
const file = path.join(project, "中文 附件.md");
const prefix = ["--instance", "isolated", "--home", home];
const env = { ...process.env };
for (const key of Object.keys(env)) {
  if (/^(ASKHUMAN_|CODEX_|CLAUDE_|CURSOR_|GROK_|PI_SESSION|PI_CODING)/i.test(key)) delete env[key];
}
const options = { cwd: project, env, windowsHide: true, timeout: 60000 };
const pass = (label) => console.log("PASS " + label);

function run(program, args, input) {
  const result = spawnSync(program, args, { ...options, encoding: "utf8", timeout: 45000, input });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error([path.basename(program), ...args].join(" ") + "\n" + result.stdout + result.stderr);
  }
  return result.stdout.trim();
}
const cli = (...args) => run(bin, [...prefix, ...args]);
function ui(step) {
  const out = run("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-STA", "-ExecutionPolicy", "Bypass",
    "-File", driver, step, root,
  ]);
  if (out) console.log(out);
}

async function question(args, step) {
  const child = spawn(bin, [...prefix, ...args, "--output", "json"], options);
  const text = [];
  child.stdout.on("data", (chunk) => text.push(chunk));
  child.stderr.pipe(process.stderr);
  const closed = once(child, "close");
  try {
    ui(step);
    const [code] = await closed;
    assert.equal(code, 0);
    const reply = JSON.parse(Buffer.concat(text));
    assert.equal(reply.channel, "popup");
    return reply.answers[0];
  } finally {
    if (child.exitCode === null) child.kill();
  }
}

async function mcp() {
  const child = spawn(bin, [...prefix, "mcp"], options);
  const closed = once(child, "close");
  child.stderr.pipe(process.stderr);
  const lines = createInterface({ input: child.stdout });
  let id = 0;
  async function rpc(method, params = {}, step) {
    const line = once(lines, "line", { signal: AbortSignal.timeout(45000) });
    child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }) + "\n");
    if (step) ui(step);
    const reply = JSON.parse((await line)[0]);
    assert.equal(reply.id, id);
    assert(!reply.error, JSON.stringify(reply.error));
    return reply.result;
  }
  try {
    await rpc("initialize", {
      protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "windows-smoke", version: "1" },
    });
    child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
    const { tools } = await rpc("tools/list");
    for (const name of ["ask", "show_last", "todo"]) assert(tools.some((tool) => tool.name === name));
    const result = await rpc("tools/call", {
      name: "ask",
      arguments: {
        message: "Windows MCP smoke",
        questions: [{ question: "能否回复？", options: [{ text: "收到并确认" }, { text: "取消" }] }],
      },
    }, "Mcp");
    assert.match(result.content[0].text, /收到并确认/);
    const last = await rpc("tools/call", { name: "show_last", arguments: {} });
    assert.match(last.content[0].text, /收到并确认/);
    pass("MCP tools, answer and show_last");
  } finally {
    child.stdin.end();
    lines.close();
    await closed;
  }
}

function session(cwd) {
  const session_id = randomUUID();
  for (const [event, hook_event_name] of [["session-start", "SessionStart"], ["turn-start", "UserPromptSubmit"]]) {
    run(bin, [...prefix, "__agent-hook", "codex", event],
      JSON.stringify({ session_id, cwd, hook_event_name, source: "startup", prompt: "Windows smoke" }));
  }
  const records = JSON.parse(cli("agents", "monitor", "--json"));
  assert(records.some((r) => r.sessionId === session_id && r.cwd === cwd));
}

// Match LaunchRecord's new-task payload, but use a temporary batch file in place of an Agent.
async function terminal() {
  // App execution aliases can be runnable even when Node's stat reports ENOENT.
  const apps = path.join(process.env.LOCALAPPDATA, "Microsoft/WindowsApps");
  if (!fs.readdirSync(apps).includes("wt.exe")) {
    console.log("SKIP Windows Terminal (wt.exe alias unavailable)");
    return;
  }
  const shim = path.join(root, "check.cmd");
  fs.writeFileSync(shim, '@echo off\r\nnode.exe "%~dp0check.cjs"\r\n');
  fs.writeFileSync(path.join(root, "check.cjs"), [
    "const fs = require('node:fs');",
    "fs.writeFileSync(__dirname + '/cwd.tmp', JSON.stringify([process.cwd(),process.env.ASKHUMAN_AGENT_TASK_LAUNCH_ID]));",
    "fs.renameSync(__dirname + '/cwd.tmp', __dirname + '/cwd.json');",
  ].join("\n"));
  const records = path.join(home, "state/agent-launches");
  fs.mkdirSync(records, { recursive: true });
  const id = randomUUID();
  const task = "Windows smoke";
  const hash = (s) => createHash("sha256").update(s).digest("hex");
  const createdAt = Math.floor(Date.now() / 1000);
  const record = path.join(records, id + ".json");
  fs.writeFileSync(record, JSON.stringify({
    id, createdAt, expiresAt: createdAt + 300, source: { channel: "gui", target: "" },
    task, taskSha256: hash(task), payloadSha256: hash(JSON.stringify([task, [], [], { type: "new" }])),
    cwd: path.toNamespacedPath(project), kind: "codex", permission: "agent-default",
    executable: path.toNamespacedPath(shim), askhumanExecutable: bin,
  }));
  const result = path.join(root, "cwd.json");
  const watcher = fs.watch(root);
  const ready = new Promise((resolve) => {
    watcher.on("change", (_, name) => { if (name === "cwd.json") resolve(); });
    AbortSignal.timeout(30000).addEventListener("abort", () => resolve());
  });
  try {
    run(path.join(apps, "wt.exe"), ["-w", "ah-" + id, "new-tab", "--startingDirectory", project,
      bin, ...prefix, "__agent-launch", id]);
    await ready;
  } finally {
    watcher.close();
  }
  const [cwd, launch] = JSON.parse(fs.readFileSync(result, "utf8"));
  assert.equal(cwd.toLowerCase(), project.toLowerCase());
  assert.equal(launch, id);
  assert(!fs.existsSync(record));
  pass("Windows Terminal, .cmd child directory and launch ID");
}

async function smoke() {
  console.log(cli("--version"));
  cli("daemon", "start");
  assert.match(cli("daemon", "status"), /running/);
  cli("doctor");
  pass("daemon startup and doctor");

  cli("todo", "add", "核对中文项目任务", "-f", file);
  assert.match(cli("todo", "list"), /中文 附件\.md/);
  cli("todo", "note", "1", "smoke note");
  assert.match(cli("todo", "show", "1"), /smoke note/);
  pass("project todo, attachment and note");
  cli("daemon", "restart");
  assert.match(cli("todo", "list"), /核对中文项目任务/);
  pass("daemon restart and persisted todo");

  const choice = await question([
    "-q", "请选择测试结果", "-o", "正常收到", "-o", "取消测试", "--select-only", "-f", file,
  ], "Preview");
  assert.deepEqual(choice.selected_options, ["正常收到"]);
  const text = await question(["-q", "请填写测试文本"], "Text");
  assert.equal(text.user_input, "123456");
  pass("popup, Markdown preview, selection, text input and Ctrl+Enter");
  await mcp();

  cli("--settings");
  ui("Settings");
  cli("--history");
  ui("History");
  pass("settings and history");

  session(project);
  cli("agents", "monitor");
  ui("Single");
  session(path.toNamespacedPath(project));
  ui("Merged");
  pass("one Windows project for two path spellings, with todo count");

  cli("--todos");
  ui("Todos");
  assert.doesNotMatch(cli("todo", "list"), /核对中文项目任务/);
  pass("todo display, copy directory and complete");
  ui("Tray");
  await terminal();
}

fs.mkdirSync(project);
fs.mkdirSync(home);
fs.copyFileSync(candidate, bin);
fs.writeFileSync(file, "# Windows 预览\n\n中文附件测试。\n");
fs.writeFileSync(path.join(home, "config.json"), JSON.stringify({
  general: { language: "zh", menuBarIcon: "always" },
  channels: { autoActivation: false, popup: { enabled: true } },
}));

try {
  await smoke();
} catch (error) {
  process.exitCode = 1;
  console.error("FAIL", error);
} finally {
  try {
    cli("update", "prepare");
    ui("Cleanup");
    if (!process.exitCode) fs.rmSync(root, { recursive: true });
  } catch (error) {
    process.exitCode = 1;
    console.error("Cleanup failed", error);
  }
  if (process.exitCode) console.error("Test files and diagnostics retained in " + root);
}
