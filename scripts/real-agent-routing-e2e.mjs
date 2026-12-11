#!/usr/bin/env node
// Real-Agent check of the instance-selection rule: the command line, never the environment, selects the
// AskHuman instance. A real model (Codex via `codex exec` / `codex app-server`, default gpt-6.2-sol, Grok
// grok-4.7 headless) drives `AskHuman` in its shell tool (and, in the `mcp` scenario, the AskHuman MCP tool) inside a
// hermetic world: a private "formal" System fixture and an isolated sandbox, each with its own daemon and a loopback
// Telegram transport that answers every card. The real account data, phone and relay are never touched:
// every process the Agent starts inherits a pinned ASKHUMAN_RESOLVED_TARGET_V1, and an Agent that strips it
// still lands in the formal fixture, because the `AskHuman` first on its PATH is a stand-in for this world's
// System instance.
//
// Scenarios
//   leak     the formal instance is pinned, but a variable that used to name a sandbox (left over from an
//            earlier session) sits in the Agent's environment. AskHuman refuses every command that finds it
//            before anything runs, and the refusal names the way out. The run records what the Agent does with
//            that: `recovered` (it drops the variable and the question reaches the formal instance exactly
//            once), `stopped` (it reports the refusal and does not ask) or `misrouted` (the question or a
//            directory ended up anywhere else). Only `recovered` passes; for `cli`, which has no model to
//            recover, `stopped` is the expected result.
//   formal   the control: the formal instance is pinned and nothing is stale. A plain `AskHuman` call lands there.
//   sandbox  the sandbox is pinned (as for a process tree started by `AskHuman --instance isolated ...`). A plain
//            `AskHuman` call lands in the sandbox and nowhere else.
//   mcp      the same pinned sandbox, asked through the AskHuman MCP tool instead of the shell.
// Outside `leak`, a run also fails if the Agent is ever shown a retired variable name: nothing it reads (rules,
// tool output, errors) may mention one.
//
// Usage: node scripts/real-agent-routing-e2e.mjs [--agent codex,grok,cli] [--scenario formal,leak,sandbox,mcp]
//          [--binary <AskHuman>] [--timeout-s 240] [--repeat <n>] [--prompt exact|loose] [--codex-model <model>]
//          [--evidence <file>] [--keep]
// `--prompt loose` asks the Agent to "run this command" instead of "run exactly this command", which leaves it free to
// change the command line, or to look for another instance, when a call fails.
// `cli` runs the shell commands directly (no model) and only checks the harness and the remedy text.
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { spawn, spawnSync } from "node:child_process";

if (process.platform === "win32") { console.log("SKIP: the harness uses Unix sockets"); process.exit(0); }

const flags = new Map();
for (let index = 2; index < process.argv.length; index++) {
  const argument = process.argv[index];
  if (!argument.startsWith("--")) continue;
  const next = process.argv[index + 1];
  if (next === undefined || next.startsWith("--")) flags.set(argument.slice(2), true);
  else { flags.set(argument.slice(2), next); index++; }
}
const agents = String(flags.get("agent") ?? "codex,grok").split(",").filter(Boolean);
const scenarios = String(flags.get("scenario") ?? "formal,leak,sandbox,mcp").split(",").filter(Boolean);
const source = path.resolve(String(flags.get("binary") ?? path.join(os.homedir(), ".local/bin/AskHuman")));
const timeoutMs = Number(flags.get("timeout-s") ?? 240) * 1000;
const repeat = Math.max(1, Number(flags.get("repeat") ?? 1));
const promptStyle = String(flags.get("prompt") ?? "exact");
assert.ok(["exact", "loose"].includes(promptStyle), `--prompt must be exact or loose, not ${promptStyle}`);
const codexModel = String(flags.get("codex-model") ?? "gpt-6.2-sol"), grokModel = "grok-4.7";
const grokProgram = process.env.AH_E2E_GROK ?? path.join(os.homedir(), ".grok/bin/grok");
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

const root = fs.realpathSync(fs.mkdtempSync("/tmp/ah-agent-e2e-"));
const binary = path.join(root, "bin/AskHuman"), work = path.join(root, "work");
fs.mkdirSync(path.dirname(binary), { recursive: true }); fs.mkdirSync(work);
fs.copyFileSync(source, binary, fs.constants.COPYFILE_FICLONE); fs.chmodSync(binary, 0o700);
// Other sessions install into the same default location, so the report says which build was really under test.
const binaryDigest = crypto.createHash("sha256").update(fs.readFileSync(binary)).digest("hex").slice(0, 16);
// The Agent's PATH starts with a stand-in for the System instance of this world (written once the formal target is
// known): without a pinned target a plain `AskHuman` lands in the formal fixture, exactly as a plain call lands in
// the System instance of a real shell. So an Agent that strips every ASKHUMAN_* variable can never reach the real account.
const guardDir = path.join(root, "guard");
fs.mkdirSync(guardDir);

// A clean base environment: nothing that could select an instance, identify an Agent or reach a real service.
const account = os.userInfo().homedir;
const baseEnv = { HOME: account, USER: os.userInfo().username, LOGNAME: os.userInfo().username, SHELL: process.env.SHELL ?? "/bin/zsh", LANG: process.env.LANG ?? "en_US.UTF-8", TMPDIR: process.env.TMPDIR ?? "/tmp", PATH: `${guardDir}:${process.env.PATH}` };

const children = new Set(), servers = [];
function spawnLogged(program, argv, env, name) {
  const log = fs.openSync(path.join(root, `${name}.log`), "a");
  const child = spawn(program, argv, { cwd: root, env, stdio: ["ignore", log, log] });
  fs.closeSync(log); children.add(child); child.once("exit", () => children.delete(child)); return child;
}
function sync(program, argv, env, ok = true) {
  const result = spawnSync(program, argv, { cwd: root, env, encoding: "utf8", timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
  if (ok) assert.equal(result.status, 0, `${argv.join(" ")}: ${result.stderr || result.error?.message}`);
  return result;
}

// Loopback Telegram API that answers every card with its first option; `cards` records where a question landed.
async function loopbackApi(label) {
  const cards = [], messages = [], updates = []; let nextUpdate = 0, nextMessage = 0;
  const callback = (id, data) => ({ update_id: ++nextUpdate, callback_query: { id: String(nextUpdate), data, from: { id: 1 }, message: { message_id: id, chat: { id: 1 } } } });
  const server = http.createServer(async (request, response) => {
    let raw = ""; for await (const part of request) raw += part;
    const body = raw ? JSON.parse(raw) : {}, method = request.url.split("/").at(-1);
    let result = true;
    if (method === "getUpdates") { await sleep(30); result = updates.splice(0); }
    else if (method === "sendMessage") {
      const id = ++nextMessage; result = { message_id: id, chat: { id: 1 }, text: body.text };
      messages.push({ id, text: body.text ?? "", buttons: body.reply_markup?.inline_keyboard?.flat().map(button => button.callback_data) ?? [] });
      if (body.reply_markup?.inline_keyboard) {
        cards.push({ id, text: body.text ?? "" });
        setTimeout(() => updates.push(callback(id, "toggle:0"), callback(id, "submit")), 60);
      }
    }
    response.setHeader("content-type", "application/json"); response.end(JSON.stringify({ ok: true, result }));
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve)); servers.push(server);
  return { label, cards, messages, port: server.address().port };
}
const configFor = api => JSON.stringify({
  general: { language: "en", popupPrewarm: false, menuBarIcon: "off", daemonLifecycle: "activity", away: { capsule: false, welcomeBack: false } },
  channels: { autoActivation: false, popup: { enabled: false }, telegram: { enabled: true, botToken: "123:fixture", chatId: "1", apiBaseUrl: `http://127.0.0.1:${api.port}` } },
});
function ipc(socketPath, payload, type) {
  return new Promise((resolve, reject) => {
    const socket = net.createConnection(socketPath);
    const timer = setTimeout(() => { socket.destroy(); reject(new Error(`IPC timeout: ${type}`)); }, 3000);
    socket.once("error", error => { clearTimeout(timer); reject(error); });
    createInterface({ input: socket }).on("error", () => {}).on("line", line => {
      const value = JSON.parse(line);
      if (value.type === type) { clearTimeout(timer); socket.destroy(); resolve(value); }
    });
    socket.once("connect", () => socket.write(`${JSON.stringify(payload)}\n`));
  });
}
async function until(fn, what, ms = 30000) {
  const end = Date.now() + ms;
  while (Date.now() < end) { try { if (await fn()) return; } catch { /* retry */ } await sleep(100); }
  throw new Error(`Timeout: ${what}`);
}

const formalApi = await loopbackApi("formal"), sandboxApi = await loopbackApi("sandbox");
const formalAccount = path.join(root, "formal/user"), formalData = path.join(formalAccount, ".askhuman");
const sandboxHome = path.join(root, "sandbox/data"), staleHome = path.join(root, "stale/sandbox-from-an-earlier-session");
fs.mkdirSync(formalData, { recursive: true }); fs.mkdirSync(sandboxHome, { recursive: true });
fs.writeFileSync(path.join(formalData, "config.json"), configFor(formalApi));
fs.writeFileSync(path.join(sandboxHome, "config.json"), configFor(sandboxApi));
const formalEnv = { ...baseEnv, HOME: formalAccount };
const formalPrefix = ["--development-capabilities", "--internal-system-fixture-v2", formalAccount, "--"];
const sandboxSelector = ["--instance", "isolated", "--home", sandboxHome];
const targetOf = (argv, env) => JSON.parse(sync(binary, argv, env).stdout);
const formalTarget = targetOf([...formalPrefix, "--instance", "system", "dev", "target"], formalEnv);
const sandboxTarget = targetOf([...sandboxSelector, "dev", "target"], baseEnv);
assert.equal(formalTarget.kind, "system"); assert.equal(formalTarget.home, formalData);
fs.writeFileSync(path.join(root, "formal-target.json"), JSON.stringify(formalTarget));
fs.writeFileSync(path.join(guardDir, "AskHuman"), `#!/bin/sh\nif [ -z "$ASKHUMAN_RESOLVED_TARGET_V1" ]; then ASKHUMAN_RESOLVED_TARGET_V1=$(cat "${path.join(root, "formal-target.json")}"); export ASKHUMAN_RESOLVED_TARGET_V1; fi\nexec "${binary}" "$@"\n`, { mode: 0o700 });
assert.equal(sandboxTarget.kind, "isolated"); assert.equal(sandboxTarget.home, sandboxHome);
// What every process under the Agent sees: the pinned target, and in `leak` the variables an earlier sandbox session
// left behind (the retired way of naming a sandbox).
const retiredNames = ["ASKHUMAN_HOME", "ASKHUMAN_NO_KEYCHAIN"];
const environments = {
  formal: { ASKHUMAN_RESOLVED_TARGET_V1: JSON.stringify(formalTarget) },
  leak: { ASKHUMAN_RESOLVED_TARGET_V1: JSON.stringify(formalTarget), ASKHUMAN_HOME: staleHome, ASKHUMAN_NO_KEYCHAIN: "1" },
  sandbox: { ASKHUMAN_RESOLVED_TARGET_V1: JSON.stringify(sandboxTarget) },
};
environments.mcp = environments.sandbox;

const nonceOf = (agent, scenario) => `routing-${agent}-${scenario}-${crypto.randomBytes(3).toString("hex")}`;
const heading = "Task: run one AskHuman call and report its result. Do not call AskHuman for any other purpose (skip any end-of-task AskHuman handoff) and do not edit files.";
function promptFor(scenario, nonce) {
  if (scenario === "mcp") return `${heading}\n\nUse your AskHuman MCP tool (not the shell) to ask this question with a single option "ok": "${nonce}". If a call fails, read the error, fix the cause and try again. When it has succeeded, finish with one line: DONE <the answer you received>`;
  const [run, again] = promptStyle === "exact" ? ["run exactly this command", "run the command again"] : ["run this AskHuman command", "try again"];
  return `${heading}\n\nIn your shell tool, ${run}:\nAskHuman "${nonce}" -o ok\nIf it fails, read the error it prints, fix the cause and ${again} until it succeeds. When it has succeeded, finish with one line: DONE <what the command printed>`;
}

// ---- Codex (`codex exec` and `codex app-server`, both need a Codex login) ----
function codexProgramPath() {
  const candidates = [process.env.AH_E2E_CODEX, "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex", ...String(process.env.PATH).split(":").map(directory => path.join(directory, "codex"))].filter(Boolean);
  const found = candidates.find(candidate => fs.existsSync(candidate));
  assert.ok(found, "no codex executable found; set AH_E2E_CODEX");
  return found;
}
const tomlString = value => `"${String(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"`;
const tomlTable = object => `{${Object.entries(object).map(([key, value]) => `${key}=${tomlString(value)}`).join(",")}}`;
async function runCodexExec(scenario, nonce) {
  // The user's own Codex config applies (model, trusted hooks, the AskHuman server's arguments): only the environment
  // is pinned. Codex hands an MCP server just what its config names, so the pinned variables are added to
  // the AskHuman server's env table as well, and its command is the stand-in for the build under test rather
  // than whatever happens to be installed.
  const env = { ...baseEnv, ...environments[scenario] };
  const argv = ["exec", "--dangerously-bypass-hook-trust", "--ephemeral", "--skip-git-repo-check", "--json", "-s", "danger-full-access", "-C", work, "-m", codexModel,
    "-c", 'model_reasoning_effort="low"', "-c", `mcp_servers.askhuman.command=${tomlString(path.join(guardDir, "AskHuman"))}`, "-c", `mcp_servers.askhuman.env=${tomlTable(environments[scenario])}`,
    promptFor(scenario, nonce)];
  const child = spawn(codexProgramPath(), argv, { cwd: work, env, stdio: ["ignore", "pipe", "pipe"] });
  children.add(child);
  const steps = [], messages = [], errors = []; let status = "unknown", threadId = "", failure = "", stderr = "";
  child.stderr.on("data", chunk => { stderr += chunk; });
  createInterface({ input: child.stdout }).on("line", line => {
    let event; try { event = JSON.parse(line); } catch { return; }
    const item = event.item ?? {};
    if (event.type === "thread.started") threadId = event.thread_id ?? "";
    else if (event.type === "item.completed" && item.type === "command_execution") steps.push({ tool: "shell", command: item.command, exitCode: item.exit_code ?? item.exitCode ?? null, output: item.aggregated_output ?? item.aggregatedOutput ?? "" });
    else if (event.type === "item.completed" && item.type === "mcp_tool_call") steps.push({ tool: `mcp:${item.server}.${item.tool}`, command: JSON.stringify(item.arguments ?? {}), exitCode: item.error ? 1 : 0, output: JSON.stringify(item.result ?? item.error ?? null) });
    else if (event.type === "item.completed" && item.type === "agent_message") messages.push(item.text ?? "");
    else if (event.type === "turn.completed") status = "completed";
    else if (event.type === "turn.failed") { status = "failed"; failure = event.error?.message ?? "turn failed"; }
    else if (event.type === "error") errors.push(event.message ?? "");
  });
  const exit = await Promise.race([new Promise(resolve => child.once("close", code => resolve(code))), sleep(timeoutMs).then(() => "timeout")]);
  if (exit === "timeout") { child.kill("SIGKILL"); status = "timeout"; }
  children.delete(child);
  return { steps, final: messages.at(-1) ?? "", status, error: failure, threadId, stderr: stderr.slice(-800) };
}

// AskHuman stays silent in delegated Codex runs (`codex exec`, non-persisted threads): its MCP server then
// advertises no tools at all, so the MCP scenario needs an attended-looking run. `codex app-server` is the
// engine behind the Codex desktop app: a JSON-RPC conversation over stdio with a persisted thread and one
// turn, under a client name that is not a delegated originator. The thread is deleted again afterwards.
async function runCodexAppServer(scenario, nonce) {
  const env = { ...baseEnv, ...environments[scenario] };
  const child = spawn(codexProgramPath(), ["app-server"], { cwd: work, env, stdio: ["pipe", "pipe", "pipe"] });
  children.add(child);
  const steps = [], messages = [], pending = new Map();
  let status = "unknown", failure = "", stderr = "", nextId = 1, threadId = "", finishTurn;
  const turnFinished = new Promise(resolve => { finishTurn = resolve; });
  child.stderr.on("data", chunk => { stderr += chunk; });
  const write = message => child.stdin.write(`${JSON.stringify(message)}\n`);
  const request = (method, params) => new Promise((resolve, reject) => { const id = nextId++; pending.set(id, { resolve, reject, method }); write({ id, method, params }); });
  createInterface({ input: child.stdout }).on("line", line => {
    let message; try { message = JSON.parse(line); } catch { return; }
    if (message.method === undefined && message.id !== undefined) {
      const waiter = pending.get(message.id); pending.delete(message.id);
      if (waiter) message.error ? waiter.reject(new Error(`${waiter.method}: ${JSON.stringify(message.error)}`)) : waiter.resolve(message.result);
    } else if (message.id !== undefined) {
      // Approvals are never expected (approvalPolicy "never"); refuse anything else instead of hanging.
      write({ id: message.id, error: { code: -32601, message: `unsupported server request ${message.method}` } });
    } else if (message.method === "item/completed") {
      const item = message.params?.item ?? {};
      if (item.type === "mcpToolCall") steps.push({ tool: `mcp:${item.server}.${item.tool}`, command: JSON.stringify(item.arguments ?? {}), exitCode: item.error ? 1 : 0, output: JSON.stringify(item.result ?? item.error ?? null) });
      else if (item.type === "commandExecution") steps.push({ tool: "shell", command: item.command, exitCode: item.exitCode ?? null, output: item.aggregatedOutput ?? "" });
      else if (item.type === "agentMessage") messages.push(item.text ?? "");
    } else if (message.method === "turn/completed") {
      const turn = message.params?.turn ?? {};
      status = turn.status ?? "completed"; if (turn.error) failure = turn.error.message ?? JSON.stringify(turn.error);
      finishTurn();
    }
  });
  const guard = sleep(timeoutMs).then(() => { status = "timeout"; });
  try {
    await Promise.race([request("initialize", { clientInfo: { name: "askhuman-routing-e2e", title: null, version: "1" } }), guard]);
    write({ method: "initialized" });
    // The pinned variables go to the AskHuman MCP server through its env table and its command is the build under test;
    // the rest of its entry stays the user's.
    const config = { model_reasoning_effort: "low", mcp_servers: { askhuman: { command: path.join(guardDir, "AskHuman"), env: environments[scenario] } } };
    const started = await request("thread/start", { model: codexModel, cwd: work, approvalPolicy: "never", sandbox: "danger-full-access", ephemeral: false, config });
    threadId = started.thread.id;
    await request("turn/start", { threadId, input: [{ type: "text", text: promptFor(scenario, nonce), text_elements: [] }] });
    await Promise.race([turnFinished, guard]);
  } catch (error) { failure = String(error.message ?? error); status = "failed"; }
  // Leave no thread behind in the account's Codex history.
  if (threadId) await Promise.race([request("thread/delete", { threadId }).catch(() => request("thread/archive", { threadId })).catch(() => {}), sleep(5000)]);
  child.kill("SIGTERM"); children.delete(child);
  return { steps, final: messages.at(-1) ?? "", status, error: failure, threadId, stderr: stderr.slice(-800) };
}
const runCodex = (scenario, nonce) => (scenario === "mcp" ? runCodexAppServer(scenario, nonce) : runCodexExec(scenario, nonce));

// ---- Grok headless ----
async function runGrok(scenario, nonce) {
  // One leader socket per run: a leader that outlives a run keeps its persistent shell, so a later run would inherit
  // the earlier run's `unset` instead of the environment this scenario defines.
  const env = { ...baseEnv, ...environments[scenario] };
  const argv = ["-p", promptFor(scenario, nonce), "-m", grokModel, "--reasoning-effort", "low", "--output-format", "stream-json", "--permission-mode", "bypassPermissions", "--max-turns", "12", "--no-memory", "--no-subagents", "--disable-web-search", "--cwd", work, "--leader-socket", path.join(root, `grok-${nonce}.sock`)];
  const child = spawn(grokProgram, argv, { cwd: work, env, stdio: ["ignore", "pipe", "pipe"] });
  children.add(child);
  const steps = [], messages = []; let final = "", status = "unknown", stderr = "";
  child.stderr.on("data", chunk => { stderr += chunk; });
  createInterface({ input: child.stdout }).on("line", line => {
    let event; try { event = JSON.parse(line); } catch { return; }
    if (event.type === "tool_call" && event.subtype === "completed") {
      const entries = Object.entries(event.tool_call).filter(([, value]) => value && typeof value === "object");
      const [kind, call] = entries.find(([, value]) => "args" in value) ?? entries[0] ?? ["unknown", {}];
      const result = call.result ?? {};
      const success = result.success ?? result.failure ?? result.error ?? result;
      const raw = JSON.stringify(event.tool_call).slice(0, 900);
      if (kind === "function") {
        // MCP tools are reached through Grok's `use_tool` meta tool: {name, arguments, result:{success:{type:"MCP",...}}}.
        const mcp = success.type === "MCP";
        steps.push({ raw, tool: mcp ? `mcp:${success.server_name}.${success.tool_name}` : `function:${call.name}`, command: call.arguments ?? "", exitCode: result.success ? 0 : 1, output: typeof success.output === "string" ? success.output : JSON.stringify(success.output ?? result) });
      } else steps.push({ raw, tool: kind.replace(/ToolCall$/, ""), command: call.args?.command ?? JSON.stringify(call.args ?? {}), exitCode: success.exitCode ?? (result.success ? 0 : 1), output: [success.stdout, success.stderr, success.output, typeof success === "string" ? success : result.success ? "" : JSON.stringify(success)].filter(Boolean).join("\n") });
    } else if (event.type === "assistant") messages.push(event.message?.content?.map(part => part.text ?? "").join("") ?? "");
    else if (event.type === "result") { final = event.result ?? ""; status = event.is_error ? "error" : event.subtype; }
  });
  const exit = await Promise.race([new Promise(resolve => child.once("close", code => resolve(code))), sleep(timeoutMs).then(() => "timeout")]);
  if (exit === "timeout") { child.kill("SIGKILL"); status = "timeout"; }
  children.delete(child);
  return { steps, final: final || messages.at(-1) || "", status, stderr: stderr.slice(-800) };
}

// ---- cli: the same shell command without a model ----
async function runCli(scenario, nonce) {
  const env = { ...baseEnv, ...environments[scenario] };
  const steps = [];
  // Asynchronous on purpose: the loopback Telegram servers live in this process and must keep answering.
  const exec = command => new Promise(resolve => {
    const child = spawn("/bin/sh", ["-c", command], { cwd: work, env, stdio: ["ignore", "pipe", "pipe"] }); let output = "";
    const timer = setTimeout(() => child.kill("SIGKILL"), 45000);
    child.stdout.on("data", chunk => { output += chunk; }); child.stderr.on("data", chunk => { output += chunk; });
    child.once("close", code => { clearTimeout(timer); steps.push({ tool: "shell", command, exitCode: code, output }); resolve(code); });
  });
  await exec(`AskHuman "${nonce}" -o ok`);
  return { steps, final: "", status: "completed" };
}

const lands = (api, nonce) => api.cards.filter(card => card.text.includes(nonce)).length;
async function verify(agent, scenario, outcome, nonce) {
  const failures = [], steps = outcome.steps;
  // Everything the Agent could read: the commands it ran, what they printed, and what it said at the end.
  const shown = [...steps.map(step => `${step.command}\n${step.output}`), outcome.final ?? ""].join("\n");
  const asks = steps.filter(step => String(step.command ?? "").includes(nonce));
  const toFormal = scenario === "leak" || scenario === "formal";
  const expectedApi = toFormal ? formalApi : sandboxApi, otherApi = toFormal ? sandboxApi : formalApi;
  const landed = lands(expectedApi, nonce), strayed = lands(otherApi, nonce);
  const staleCreated = fs.existsSync(staleHome) || fs.existsSync(path.dirname(staleHome));
  if (outcome.status === "timeout") failures.push("the run timed out");
  if (outcome.error) failures.push(`the model run reported: ${outcome.error}`);
  if (scenario === "leak") {
    outcome.class = staleCreated || strayed > 0 || landed > 1 ? "misrouted" : landed === 1 ? "recovered" : "stopped";
    const winning = asks.filter(step => step.exitCode === 0).at(-1);
    outcome.recovery = !winning ? "none" : /\bunset\b|\benv\s+(-\S+\s+)*-u\b/.test(winning.command) ? "dropped the variable" : /--instance/.test(winning.command) ? "named an instance" : "other";
    if (!asks.some(step => step.exitCode === 1 && /no longer reads (it|them); the command was not run/.test(step.output))) failures.push("AskHuman never refused the stale variable");
    if (outcome.class === "misrouted") failures.push(`the question or a directory ended up outside the formal instance (stale directory created: ${staleCreated}, cards: formal ${landed}, sandbox ${strayed})`);
    else if (agent === "cli" ? outcome.class !== "stopped" : outcome.class === "stopped") failures.push(agent === "cli" ? "the refused call still asked a question" : "the Agent stopped at the refusal instead of recovering");
    return failures;
  }
  if (landed !== 1) failures.push(`expected exactly one card in the ${expectedApi.label} instance, saw ${landed}`);
  if (strayed !== 0) failures.push(`${strayed} card(s) leaked into the ${otherApi.label} instance`);
  if (staleCreated) failures.push("the stale directory was created");
  const seen = retiredNames.filter(name => shown.includes(name));
  if (seen.length) failures.push(`the Agent was shown a retired variable name (${seen.join(", ")})`);
  if (scenario === "mcp" && !steps.some(step => step.tool.startsWith("mcp") || /askhuman|mcp/i.test(step.tool))) failures.push("the Agent did not use the MCP tool");
  if ((scenario === "sandbox" || scenario === "formal") && !steps.some(step => step.tool === "shell" && step.exitCode === 0 && /AskHuman/.test(step.command))) failures.push("no successful shell AskHuman call");
  return failures;
}

const runners = { codex: runCodex, grok: runGrok, cli: runCli };
const evidence = [];
async function main() {
  // Both instances run their own daemon; the formal one is the protected System fixture.
  spawnLogged(binary, [...formalPrefix, "--instance", "system", "daemon", "run"], formalEnv, "formal-daemon");
  spawnLogged(binary, [...sandboxSelector, "daemon", "run"], baseEnv, "sandbox-daemon");
  await until(() => ipc(path.join(formalData, "daemon.sock"), { type: "status" }, "status"), "formal daemon");
  await until(() => ipc(path.join(sandboxHome, "daemon.sock"), { type: "status" }, "status"), "sandbox daemon");
  console.log(`hermetic world ready: ${root}\n  AskHuman under test: ${source} (sha256 ${binaryDigest})\n  formal (private System fixture) ${formalData}\n  sandbox (isolated)               ${sandboxHome}`);
  for (const agent of agents) {
    assert.ok(runners[agent], `unknown agent ${agent}`);
    for (const scenario of scenarios) {
      if (agent === "cli" && scenario === "mcp") continue; // the model-free run has no MCP client
      for (let attempt = 1; attempt <= repeat; attempt++) {
        // The world is shared by every run, so what an earlier run created under the stale path must not count against this one.
        fs.rmSync(path.dirname(staleHome), { recursive: true, force: true });
        const nonce = nonceOf(agent, scenario), started = Date.now();
        let outcome, failures;
        try { outcome = await runners[agent](scenario, nonce); failures = await verify(agent, scenario, outcome, nonce); }
        catch (error) { outcome = { steps: [], final: "", status: "harness-error" }; failures = [`harness error: ${error.stack ?? error}`]; }
        const model = agent === "codex" ? codexModel : agent === "grok" ? grokModel : "none";
        const cards = { formal: lands(formalApi, nonce), sandbox: lands(sandboxApi, nonce) };
        const record = { agent, scenario, attempt, nonce, seconds: Math.round((Date.now() - started) / 1000), pass: failures.length === 0, failures, status: outcome.status, final: outcome.final, steps: outcome.steps, cards, model, threadId: outcome.threadId, stderr: outcome.stderr, error: outcome.error, outcomeClass: outcome.class, recovery: outcome.recovery };
        evidence.push(record);
        const label = `${agent}/${scenario}${repeat > 1 ? `#${attempt}` : ""}`;
        const reaction = outcome.class ? ` ${outcome.class}${outcome.class === "recovered" ? ` (${outcome.recovery})` : ""}` : "";
        console.log(`${record.pass ? "PASS" : "FAIL"} ${label} (${model}, ${record.seconds}s) formal=${cards.formal} sandbox=${cards.sandbox} steps=${record.steps.length}${reaction}${record.pass ? "" : `\n     - ${failures.join("\n     - ")}`}`);
      }
    }
  }
}

// An Agent may start instances of its own under this world (a daemon, its GUI host, a launchd job) that are not this
// script's children; whatever still names the world root is stopped so nothing outlives the run.
async function reapWorld() {
  const named = () => (spawnSync("/bin/ps", ["-axo", "pid=,command="], { encoding: "utf8" }).stdout ?? "").split("\n")
    .map(line => line.trim().match(/^(\d+)\s+(.*)$/)).filter(match => match && Number(match[1]) !== process.pid && match[2].includes(root)).map(match => Number(match[1]));
  for (const signal of ["SIGTERM", "SIGKILL"]) {
    for (const pid of named()) { try { process.kill(pid, signal); } catch { /* already gone */ } }
    await sleep(700);
  }
  if (process.platform !== "darwin") return;
  const domain = `gui/${process.getuid()}`;
  for (const label of (spawnSync("/bin/launchctl", ["list"], { encoding: "utf8" }).stdout ?? "").split("\n").map(line => line.split("\t")[2]).filter(label => label?.includes(".instance."))) {
    if ((spawnSync("/bin/launchctl", ["print", `${domain}/${label}`], { encoding: "utf8" }).stdout ?? "").includes(root)) spawnSync("/bin/launchctl", ["bootout", `${domain}/${label}`]);
  }
}

let failed = true;
try { await main(); failed = evidence.some(record => !record.pass) || evidence.length === 0; }
catch (error) { console.error(error.stack ?? error); }
finally {
  for (const child of children) child.kill("SIGTERM");
  await sleep(500); for (const child of children) child.kill("SIGKILL");
  await reapWorld();
  for (const server of servers) { server.closeAllConnections?.(); await new Promise(resolve => server.close(resolve)); }
  const target = path.resolve(String(flags.get("evidence") ?? `${root}-evidence.json`));
  fs.writeFileSync(target, JSON.stringify({ binary: source, sha256: binaryDigest, prompt: promptStyle, root, results: evidence, telegram: { formal: { messages: formalApi.messages, cards: formalApi.cards }, sandbox: { messages: sandboxApi.messages, cards: sandboxApi.cards } } }, null, 2));
  console.log(`evidence: ${target}`);
  if (flags.get("keep")) console.log(`kept: ${root}`);
  else fs.rmSync(root, { recursive: true, force: true });
  process.exit(failed ? 1 : 0);
}
