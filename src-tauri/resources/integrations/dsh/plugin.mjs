// Generated and managed by AskHuman. Changes inside this file will be replaced.
//
// The one runtime artifact AskHuman installs for DeepSeek Harness (`dsh`). DeepSeek Harness has no
// hook configuration, so this Cordis plugin carries every capability the other agents get from
// hooks: lifecycle reports, the Stop confirmation, human interjections, the sub-agent guard,
// permission forwarding, the ask-question takeover, context recovery and MCP side-channel binding.
// Each capability is switched by the flags AskHuman embeds below; none of them is tied to a
// DeepSeek Harness version. A call this file cannot make (an extension point that is missing or
// behaves differently) only disables that one capability, and nothing in here may ever stop the
// host or the model from working.
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const CONFIG = /* ASKHUMAN_CONFIG_BEGIN */ __ASKHUMAN_CONFIG_JSON__ /* ASKHUMAN_CONFIG_END */;
const ASK_TIMEOUT_MS = 24 * 60 * 60 * 1000;
const SHORT_TIMEOUT_MS = 30 * 1000;
const MCP_TOOL_PREFIX = "mcp__askhuman__";
const SHELL_TOOL = /^(bash|pwsh)/i;
const MAX_STDOUT_BYTES = 1024 * 1024;
const MAX_TOOL_INPUT_CHARS = 64 * 1024;
const MAX_RESULT_CHARS = 16 * 1024;
const DEBUG_LOG = process.env.ASKHUMAN_DSH_PLUGIN_DEBUG || "";
const FALLBACK_GUARD_TEXT = "You are a subagent. Do not use AskHuman.";

export const name = "askhuman";
export const inject = { agents: { required: true }, fileUploads: { required: false } };

// Messages sent by a person use the same source as input typed in the host.
const MESSAGE_SOURCE = { kind: "user" };

function debug(tag, data = {}) {
  if (!DEBUG_LOG) return;
  try {
    fs.appendFileSync(DEBUG_LOG, JSON.stringify({ t: Date.now(), tag, ...data }) + "\n");
  } catch {
    // Diagnostics must never disturb the host.
  }
}

const isObject = (value) => value !== null && typeof value === "object";

function userMessage(text) {
  return { id: randomUUID(), role: "user", content: [{ type: "text", text }], source: MESSAGE_SOURCE };
}

function textOf(blocks) {
  if (!Array.isArray(blocks)) return "";
  return blocks
    .filter((block) => block?.type === "text" && typeof block.text === "string")
    .map((block) => block.text)
    .join("\n")
    .trim();
}

function clip(text, limit) {
  const value = String(text ?? "");
  return value.length > limit ? value.slice(0, limit) : value;
}

function boundedInput(input) {
  try {
    const encoded = JSON.stringify(input);
    return encoded !== undefined && encoded.length <= MAX_TOOL_INPUT_CHARS ? input : {};
  } catch {
    return {};
  }
}

function safeCwd(cwd) {
  try {
    if (typeof cwd === "string" && cwd && fs.statSync(cwd).isDirectory()) return cwd;
  } catch {
    // Fall through to the home directory.
  }
  return os.homedir();
}

// MARK: - AskHuman child processes

const liveChildren = new Set();

/**
 * Runs one AskHuman command with a JSON payload on stdin and resolves with the JSON object it
 * prints (undefined when it prints nothing, fails, is aborted or times out). It never rejects.
 */
function run(args, payload, { cwd, env, timeoutMs = SHORT_TIMEOUT_MS, signal } = {}) {
  let child;
  let settle;
  const result = new Promise((resolve) => {
    settle = resolve;
  });
  let done = false;
  let stdout = "";
  let timer;
  const kill = () => {
    try {
      child?.kill();
    } catch {
      // Already gone.
    }
  };
  const finish = (value) => {
    if (done) return;
    done = true;
    clearTimeout(timer);
    signal?.removeEventListener("abort", onAbort);
    if (child) liveChildren.delete(child);
    settle(value);
  };
  const onAbort = () => {
    kill();
    finish(undefined);
  };
  if (signal?.aborted) {
    finish(undefined);
    return { result, kill };
  }
  signal?.addEventListener("abort", onAbort, { once: true });
  timer = setTimeout(() => {
    kill();
    finish(undefined);
  }, timeoutMs);
  try {
    child = spawn(CONFIG.executable, args, {
      cwd: safeCwd(cwd),
      env: env ?? process.env,
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
  } catch {
    finish(undefined);
    return { result, kill };
  }
  liveChildren.add(child);
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    if (stdout.length < MAX_STDOUT_BYTES) stdout += chunk;
  });
  child.stderr.resume();
  child.on("error", () => finish(undefined));
  child.on("close", () => {
    const trimmed = stdout.trim();
    if (!trimmed) return finish(undefined);
    try {
      const parsed = JSON.parse(trimmed);
      finish(isObject(parsed) ? parsed : undefined);
    } catch {
      finish(undefined);
    }
  });
  child.stdin.on("error", () => {});
  child.stdin.end(JSON.stringify(payload));
  return { result, kill };
}

// MARK: - Shell command recognition (CLI mode)

function shellTokens(segment) {
  const tokens = [];
  const pattern = /"([^"]*)"|'([^']*)'|([^\s]+)/g;
  for (const match of segment.matchAll(pattern)) {
    tokens.push(match[1] ?? match[2] ?? match[3] ?? "");
  }
  return tokens;
}

function basename(value) {
  const unquoted = value.replace(/^['"]|['"]$/g, "");
  const name = unquoted.split(/[\\/]/).pop()?.toLowerCase() ?? "";
  return name.endsWith(".exe") ? name.slice(0, -4) : name;
}

const ROUTING_OPTIONS = new Set(["--caller-agent", "--instance", "--worktree", "--home", "--config"]);
const NONBLOCKING_COMMANDS = new Set([
  "__dsh-host", "__pi-host",
  "agents", "todo", "daemon", "doctor", "config", "away", "popup", "update", "setup",
  "--agent-help", "--scripting-help", "--version", "-v", "--show-last", "--settings", "--inbox", "--history", "--todos",
]);
const ASK_VALUE_OPTIONS = new Set([
  "-q", "--question", "-o", "--option", "-o!", "--option!", "-f", "--file", "-m", "--message", "--output",
]);

function isNonblockingArgs(args) {
  // Pre-routing launchers are recognized only as the original first argument (cli/mod.rs).
  if (["cursor", "__bg", "__agent-hook"].includes(args[0])) return true;
  let i = 0;
  while (i < args.length) {
    const arg = args[i];
    if (arg === "--dev" || arg === "--prod") i += 1;
    else if (ROUTING_OPTIONS.has(arg.split("=", 1)[0])) i += arg.includes("=") ? 1 : 2;
    else break;
  }
  const first = args[i];
  if (NONBLOCKING_COMMANDS.has(first)) return true;
  if (first === "dev") {
    if (args[i + 1] !== "ask") return true;
    for (let j = i + 2; j < args.length && args[j] !== "--"; j++) {
      if (args[j] === "--help" || args[j] === "-h") return true;
    }
    return false;
  }
  if (first === "channel") return !(args[i + 1] === "ios" && args[i + 2] === "test-question");
  if (first?.toLowerCase() === "status" && args.length === i + 1) return true;
  if (first?.toLowerCase() === "help" && !args.slice(i + 1).some((word) => word.startsWith("-"))) return true;
  for (; i < args.length && args[i] !== "--"; i++) {
    if (ASK_VALUE_OPTIONS.has(args[i])) i += 1;
    else if (args[i] === "--escalate" && i + 1 < args.length && !args[i + 1].startsWith("-")) i += 1;
    else if (args[i].startsWith("--escalate=") || ASK_VALUE_OPTIONS.has(args[i].split("=", 1)[0])) return false;
    else if (["--no-reply", "--async", "--help", "-h"].includes(args[i])) return true;
  }
  return false;
}

// Strip a single trailing quoted heredoc (`--stdin <<'EOF'\n...\nEOF`) when nothing follows it.
function stripTrailingQuotedHeredoc(command) {
  const nl = command.indexOf("\n");
  if (nl < 0) return command;
  const header = command.slice(0, nl);
  const match = header.match(/<<(-?)[ \t]*(?:'([^']+)'|"([^"]+)")[ \t]*$/);
  if (!match) return command;
  const marker = match[2] ?? match[3];
  const stripTabs = Boolean(match[1]);
  const lines = command.slice(nl + 1).split("\n");
  const norm = (line) => (stripTabs ? line.replace(/^\t+/, "") : line).replace(/\r$/, "");
  if (norm(lines.at(-1) ?? "") !== marker) return command;
  if (lines.slice(0, -1).some((line) => norm(line) === marker)) return command;
  return header.slice(0, match.index).trimEnd();
}

// Fail-safe guard: reject any unquoted shell control syntax or double-quoted substitution before exempting.
function hasUnquotedShellMeta(command) {
  let quote = null;
  for (let i = 0; i < command.length; i++) {
    const ch = command[i];
    if (quote === "'") {
      if (ch === "'") quote = null;
    } else if (quote === '"') {
      if (ch === "\\") return true;
      else if (ch === '"') quote = null;
      else if ((ch === "$" && command[i + 1] === "(") || ch === "`") return true;
    } else if (ch === "\\") {
      return true;
    } else if (ch === "'" || ch === '"') {
      quote = ch;
    } else if ("#;&|(){}`\n<>".includes(ch) || (ch === "$" && command[i + 1] === "(")) {
      return true;
    }
  }
  return quote !== null;
}

function askHumanTokenIndex(tokens) {
  let index = 0;
  while (index < tokens.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[index])) index += 1;
  if (["command", "exec"].includes(tokens[index]?.toLowerCase())) index += 1;
  if (tokens[index]?.toLowerCase() === "env") {
    index += 1;
    while (index < tokens.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[index])) index += 1;
  }
  return index;
}

function askHumanCommandKind(command) {
  const allowed = new Set(["askhuman", "humaninloop", basename(CONFIG.programName), basename(CONFIG.executable)]);
  const trimmed = command.trim();
  const simple = stripTrailingQuotedHeredoc(trimmed)
    .replace(/[ \t]*\|[ \t]*head[ \t]+-(?:n[ \t]*)?\d+[ \t]*$/, "")
    .replace(/[ \t]+2>&1[ \t]*$/, "")
    .trim();
  if (!hasUnquotedShellMeta(simple)) {
    const tokens = shellTokens(simple);
    const index = askHumanTokenIndex(tokens);
    if (allowed.has(basename(tokens[index] ?? ""))) {
      return isNonblockingArgs(tokens.slice(index + 1)) ? "nonblocking" : "command";
    }
  }
  // Complex or compound shell commands stay fail-safe: if any segment runs AskHuman, require the 24h timeout.
  for (const segment of trimmed.split(/&&|\|\||[;|\n]/)) {
    const tokens = shellTokens(segment.trim());
    const index = askHumanTokenIndex(tokens);
    if (allowed.has(basename(tokens[index] ?? ""))) return "command";
  }
  return undefined;
}

function shellCommandOf(exec) {
  if (!SHELL_TOOL.test(String(exec?.name ?? ""))) return undefined;
  const command = exec.arguments?.command;
  return typeof command === "string" ? command : undefined;
}

// MARK: - Per-session state

// Live sessions by id. A sub-agent has a session of its own whose events are reported under its
// root session's id.
const sessions = new Map();
let epochCounter = 0;
let guardText;

function transcriptFile(id) {
  if (!id || /[\\/\0]/.test(id) || id === "." || id === "..") return undefined;
  return path.join(CONFIG.transcriptsDir, `${id}.jsonl`);
}

function reportsLifecycle() {
  return Boolean(CONFIG.lifecycle || CONFIG.stop);
}

function createState(agent) {
  const header = isObject(agent.session?.header) ? agent.session.header : {};
  const subagent = header.origin === "subagent";
  const parent = typeof header.parentSession === "string" ? header.parentSession : undefined;
  const rootId = subagent && parent ? (sessions.get(parent)?.rootId ?? parent) : agent.id;
  return {
    id: agent.id,
    agent,
    rootId,
    subagent,
    cwd: typeof header.cwd === "string" ? header.cwd : process.cwd(),
    epoch: ++epochCounter,
    transcript: subagent ? undefined : transcriptFile(agent.id),
    transcriptReady: false,
    turn: 0,
    reportedTurn: -1,
    lastText: "",
    calls: new Map(),
    chain: Promise.resolve(),
    stop: undefined,
    compacting: false,
    detached: false,
    model: undefined,
    effort: undefined,
    window: undefined,
    tokens: undefined,
    nativeKey: "",
    permissionMode: undefined,
  };
}

function hookEnv(st) {
  return { ...process.env, DSH_SHELL: "1", DSH_SESSION_ID: st.rootId };
}

function payloadFor(st, extra = {}) {
  const payload = {
    session_id: st.rootId,
    permission_mode: st.permissionMode,
    transcript_path: st.subagent ? transcriptFile(st.rootId) ?? null : st.transcript ?? null,
    cwd: st.cwd,
    ...extra,
  };
  if (st.subagent) payload.agent_id = st.id;
  return payload;
}

function options(st, extra = {}) {
  return { cwd: st.cwd, env: hookEnv(st), ...extra };
}

// Reports reach AskHuman in the order they were made: each waits for the one before it.
function enqueue(st, args, payload, extra) {
  st.chain = st.chain
    .then(() => run(args, payload, options(st, extra)).result)
    .catch(() => undefined);
  return st.chain;
}

function report(st, event, extra = {}) {
  if (!reportsLifecycle()) return;
  void enqueue(st, ["__agent-hook", "dsh", event], payloadFor(st, extra));
}

function turnId(st, turn) {
  return `${st.epoch}:${turn}`;
}

function stopFields(reason) {
  switch (reason?.kind) {
    case "completed":
      return { stop_reason: "stop" };
    case "aborted":
      return { stop_reason: "aborted" };
    case "error":
      return {
        stop_reason: "error",
        error_details: clip(reason.error?.message ?? reason.error?.code ?? "", 2000) || undefined,
      };
    case "max-tokens":
      return { stop_reason: "length" };
    default:
      return { stop_reason: String(reason?.kind ?? "unknown") };
  }
}

// MARK: - Native model / context reports

function reportNative(st) {
  if (st.subagent || (!CONFIG.cli && !CONFIG.lifecycle)) return;
  const usage =
    st.tokens !== undefined && st.window
      ? { tokens: st.tokens, contextWindow: st.window, percent: (st.tokens / st.window) * 100 }
      : null;
  const native = { model: st.model ?? null, reasoning: st.effort ?? null, usage };
  // Nothing is known before the first request goes out; an empty report would only cost a process.
  if (native.model === null && native.reasoning === null && usage === null) return;
  const key = JSON.stringify(native);
  if (key === st.nativeKey) return;
  st.nativeKey = key;
  void enqueue(st, ["__session-info", "dsh"], payloadFor(st, { native_context: native }));
}

function noteRequestHeader(st, header) {
  const config = header?.config;
  if (!isObject(config)) return;
  if (typeof config.model === "string") st.model = config.model;
  st.effort = typeof config.reasoningEffort === "string" ? config.reasoningEffort : undefined;
}

function noteUsage(st, usage) {
  if (!isObject(usage)) return;
  const tokens =
    (usage.inputTokens ?? 0) + (usage.cacheReadTokens ?? 0) + (usage.cacheWriteTokens ?? 0) + (usage.outputTokens ?? 0);
  if (Number.isFinite(tokens) && tokens > 0) st.tokens = tokens;
}

// MARK: - Transcript (Claude-shaped lines the AskHuman readers already understand)

function writeLine(st, record) {
  if (!st.transcript) return;
  try {
    if (!st.transcriptReady) {
      fs.mkdirSync(path.dirname(st.transcript), { recursive: true });
      st.transcriptReady = true;
    }
    fs.appendFileSync(st.transcript, `${JSON.stringify(record)}\n`);
  } catch (error) {
    debug("transcript-error", { id: st.id, message: String(error?.message ?? error) });
    st.transcript = undefined;
  }
}

function isoTime(time) {
  const value = typeof time === "number" && Number.isFinite(time) ? time : Date.now();
  return new Date(value).toISOString();
}

function userBlocks(content) {
  const blocks = [];
  for (const block of Array.isArray(content) ? content : []) {
    if (block?.type === "text" && typeof block.text === "string") {
      blocks.push({ type: "text", text: block.text });
    } else if (block?.type === "image" || block?.type === "file") {
      const label = block.attachment?.name ?? block.attachment?.fileName ?? block.attachment?.path ?? block.type;
      blocks.push({ type: "text", text: `[${block.type}: ${label}]` });
    }
  }
  return blocks;
}

function parseArguments(raw) {
  if (typeof raw !== "string") return isObject(raw) ? raw : {};
  try {
    return boundedInput(JSON.parse(raw));
  } catch {
    return {};
  }
}

function assistantBlocks(content) {
  const blocks = [];
  for (const block of Array.isArray(content) ? content : []) {
    if (block?.type === "text" && typeof block.text === "string") {
      blocks.push({ type: "text", text: block.text });
    } else if (block?.type === "reasoning" && typeof block.text === "string") {
      blocks.push({ type: "thinking", thinking: block.text });
    } else if (block?.type === "tool-call") {
      blocks.push({ type: "tool_use", id: block.id, name: block.name, input: parseArguments(block.arguments) });
    }
  }
  return blocks;
}

function recordEvent(st, event, { live }) {
  const data = event.data;
  switch (event.type) {
    case "user/message": {
      if (!["user", "agent-message", "askhuman-agent"].includes(data?.source?.kind)) return;
      const content = userBlocks(data.content);
      if (!content.length) return;
      writeLine(st, {
        type: "user",
        uuid: data.id,
        sessionId: st.id,
        timestamp: isoTime(event.time),
        message: { role: "user", content },
      });
      return;
    }
    case "assistant/message": {
      const message = data?.message;
      const content = assistantBlocks(message?.content);
      if (live) {
        const text = textOf(message?.content);
        if (text) st.lastText = text;
        noteUsage(st, data?.usage);
      }
      if (!content.length) return;
      writeLine(st, {
        type: "assistant",
        uuid: message.id,
        sessionId: st.id,
        timestamp: isoTime(event.time),
        message: { role: "assistant", model: message.source?.model, content },
      });
      return;
    }
    case "tool/result": {
      const message = data?.message;
      if (!message) return;
      writeLine(st, {
        type: "user",
        uuid: message.id,
        sessionId: st.id,
        timestamp: isoTime(event.time),
        message: {
          role: "user",
          content: [
            {
              type: "tool_result",
              tool_use_id: message.toolCallId,
              content: clip(textOf(message.content), MAX_RESULT_CHARS),
              is_error: Boolean(message.isError),
            },
          ],
        },
      });
      return;
    }
    case "session/title": {
      const title = typeof data?.title === "string" ? data.title.trim() : "";
      if (!title) return;
      writeLine(
        st,
        data.source?.kind === "user"
          ? { type: "custom-title", customTitle: title, sessionId: st.id }
          : { type: "ai-title", aiTitle: title, sessionId: st.id },
      );
      return;
    }
    case "request/header":
      noteRequestHeader(st, data?.header);
      return;
    case "request/context":
      if (typeof data?.contextWindow === "number") st.window = data.contextWindow;
      return;
    case "permission/preset":
      if (typeof data?.preset === "string") st.permissionMode = data.preset;
      return;
    default:
  }
}

// Writes the transcript of a session that already has history (resumed, or from before AskHuman
// was installed) once, so the readers see the whole conversation.
function backfill(st) {
  if (!st.transcript || fs.existsSync(st.transcript)) {
    return;
  }
  try {
    const events = st.agent.session?.snapshotEvents?.();
    if (!events) return;
    for (const event of events) recordEvent(st, event, { live: false });
  } catch (error) {
    debug("backfill-error", { id: st.id, message: String(error?.message ?? error) });
  }
}

function scanNative(st) {
  try {
    const events = st.agent.session?.snapshotEvents?.();
    if (!events) return;
    let presetSeen = false;
    for (let index = events.length - 1; index >= 0; index -= 1) {
      const event = events[index];
      if (event.type === "request/header" && st.model === undefined) noteRequestHeader(st, event.data?.header);
      if (event.type === "request/context" && st.window === undefined && typeof event.data?.contextWindow === "number") {
        st.window = event.data.contextWindow;
      }
      if (event.type === "assistant/message" && st.tokens === undefined) noteUsage(st, event.data?.usage);
      if (event.type === "permission/preset" && !presetSeen && typeof event.data?.preset === "string") {
        presetSeen = true;
        st.permissionMode = event.data.preset;
      }
      if (st.model !== undefined && st.window !== undefined && st.tokens !== undefined && presetSeen) break;
    }
  } catch {
    // Startup state is a nicety only.
  }
}

// MARK: - The host link
//
// One AskHuman child (`__dsh-host`) stays connected to the daemon for as long as this host lives.
// The daemon sends commands down that connection (put a message into a session, create a task,
// list what a new task can choose from) and each one runs here, on the host's own services: only
// code inside the host can drive its sessions. Nothing polls: the connection is the subscription.

const LAUNCH_ID_ENV = "ASKHUMAN_AGENT_TASK_LAUNCH_ID";
const BRIDGE_RESTART_DELAYS_MS = [1000, 2000, 4000, 8000, 10000];
const BRIDGE_STABLE_MS = 30 * 1000;
const MAX_BRIDGE_LINE_CHARS = 4 * 1024 * 1024;
const OPERATION_TTL_MS = 2 * 60 * 1000;
const PROMPT_ADMISSION_MS = 30 * 1000;
// How long a created task is remembered by its operation id, and how many are kept.
const CREATE_JOURNAL_TTL_MS = 60 * 60 * 1000;
const CREATE_JOURNAL_MAX = 64;
const COMMAND_ID_PATTERN = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;
const MAX_STEER_FILE_BYTES = 10 * 1024 * 1024;
const IMAGE_TYPES = { ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".webp": "image/webp", ".gif": "image/gif" };
const MAX_COMMAND_TEXT_BYTES = 200000;
const MAX_COMMAND_TITLE_CHARS = 200;

const succeeded = (data) => (data === undefined ? { ok: true } : { ok: true, data });
const failed = (code, message) => ({ ok: false, code, message: clip(message, 2000) });

// A host error carries a code word of its own ("session/not-found"); the daemon reads one of five.
function failedWith(error) {
  const code = String(error?.code ?? "");
  const message = String(error?.message ?? error);
  if (code === "session/not-found" || code === "workspace/not-found") return failed("sessionNotFound", message);
  if (code === "session/agent-busy") return failed("busy", message);
  if (code === "gateway/bad-request" || code.endsWith("/invalid")) return failed("invalid", message);
  return failed("failed", message);
}

function validId(id) {
  return typeof id === "string" && COMMAND_ID_PATTERN.test(id);
}

function validMessage({ sessionId, operationId, text }) {
  return validId(sessionId) && validId(operationId) && validText(text);
}

function validText(text) {
  return validOptionalText(text) && text.trim() !== "";
}

function validOptionalText(text) {
  return typeof text === "string" && !text.includes("\0") && Buffer.byteLength(text) <= MAX_COMMAND_TEXT_BYTES;
}

// A title is a short single line; the daemon cleans it first and the same limits hold here.
function validTitle(title) {
  return typeof title === "string" && title.trim() !== "" && [...title].length <= MAX_COMMAND_TITLE_CHARS && !/[\u0000-\u001f\u007f-\u009f]/.test(title);
}

// The version of the host as its package says. Shown to the person, never compared.
function hostVersion() {
  try {
    let dir = path.dirname(fs.realpathSync(process.argv[1]));
    for (let depth = 0; depth < 8; depth += 1) {
      const file = path.join(dir, "package.json");
      if (fs.existsSync(file)) {
        const meta = JSON.parse(fs.readFileSync(file, "utf8"));
        if (meta?.name === "@deepseek-ai/dsh" && typeof meta.version === "string") return meta.version;
      }
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
  } catch {
    // The version is a label only.
  }
  return undefined;
}

function createHostLink(ctx) {
  const link = { id: randomUUID(), child: undefined, buffer: "", started: false, stopped: false, attempt: 0, startedAt: 0, timer: undefined };
  // The operation the next turn of a session answers, set just before its prompt is accepted.
  const operations = new Map();
  // Steering is acknowledged by the message itself, independent of the next turn.
  const steers = new Map();
  // The tasks this host created (or is creating), by operation id: asking again with the same id
  // gets that answer instead of a second task, which is what makes a retry after a lost answer safe.
  const creates = new Map();

  const service = (key) => {
    try {
      return ctx.get(key) ?? undefined;
    } catch {
      return undefined;
    }
  };
  const has = (target, method) => typeof target?.[method] === "function";

  // What this host can do, found by looking at the host itself. A missing piece disables only the
  // command that needs it; no version number is ever consulted.
  function probeAbilities() {
    const controller = service("sessionController");
    const workspaces = service("workspaceRegistry");
    const missing = [];
    const send = has(controller, "prompt");
    if (!send) missing.push("send: the host has no session controller that accepts a prompt");
    const steer = send || has(ctx.agents, "get");
    if (!steer) missing.push("steer: the host has neither a prompt controller nor live agent lookup");
    const create = send && has(controller, "create") && has(workspaces, "create");
    if (send && !create) missing.push("create: the host cannot create a session in a project");
    const catalog = has(workspaces, "list") && has(controller, "modelCatalog");
    if (!catalog) missing.push("catalog: the host lists no projects or models");
    const title = has(controller, "rename");
    if (!title) missing.push("title: the host has no session controller that renames a session");
    return { send, steer, create, catalog, title, missing };
  }

  function hello() {
    const profile = service("profileContext");
    return {
      type: "hello",
      id: link.id,
      pid: process.pid,
      profile: typeof profile?.name === "string" ? profile.name : undefined,
      dshVersion: hostVersion(),
      home: typeof profile?.home === "string" ? profile.home : process.env.DSH_HOME,
      launchId: process.env[LAUNCH_ID_ENV] || undefined,
      abilities: probeAbilities(),
    };
  }

  function write(frame) {
    try {
      link.child?.stdin.write(`${JSON.stringify(frame)}\n`);
    } catch (error) {
      debug("bridge-write-error", { message: String(error?.message ?? error) });
    }
  }

  // MARK: commands

  async function prompt(controller, sessionId, operationId, text) {
    operations.set(sessionId, { operationId, at: Date.now() });
    try {
      await controller.prompt(
        { requestId: randomUUID(), sessionId, mode: "queue", content: [{ type: "text", text }] },
        AbortSignal.timeout(PROMPT_ADMISSION_MS),
      );
      return succeeded();
    } catch (error) {
      if (operations.get(sessionId)?.operationId === operationId) operations.delete(sessionId);
      return failedWith(error);
    }
  }

  async function runSend(command) {
    const { sessionId, operationId, text } = command;
    if (!validMessage(command)) {
      return failed("invalid", "The message command is malformed");
    }
    const controller = service("sessionController");
    if (!has(controller, "prompt")) return failed("unsupported", "The host has no session controller that accepts a prompt");
    return prompt(controller, sessionId, operationId, text);
  }

  async function steerContent(text, files, agent, useController) {
    const media = [];
    const paths = [];
    for (const file of files) {
      const mediaType = file.isImage && IMAGE_TYPES[path.extname(file.path).toLowerCase()];
      if (!useController || (!mediaType && !(agent && has(ctx.fileUploads, "upload")))) {
        paths.push(file.path);
        continue;
      }
      // Bound reads even if the file grows during admission.
      const chunks = [];
      for await (const chunk of fs.createReadStream(file.path, { end: MAX_STEER_FILE_BYTES })) chunks.push(chunk);
      const bytes = Buffer.concat(chunks);
      if (bytes.length > MAX_STEER_FILE_BYTES) {
        paths.push(file.path);
        continue;
      }
      const data = bytes.toString("base64");
      if (mediaType) {
        media.push({ type: "image", mediaType, data, name: file.name });
      } else {
        const { receiptId } = await ctx.fileUploads.upload(agent, { data, name: file.name }, AbortSignal.timeout(PROMPT_ADMISSION_MS));
        media.push({ type: "file", receiptId });
      }
    }
    if (paths.length) {
      const block = `Files:\n${paths.join("\n")}`;
      text = text ? `${text}\n\n${block}` : block;
    }
    const content = [];
    if (text) content.push({ type: "text", text });
    content.push(...media);
    return content;
  }

  async function runSteer(command) {
    const { sessionId, operationId, files = [], senderAgent: sender } = command;
    if (
      !validId(sessionId) ||
      !validId(operationId) ||
      !validOptionalText(command.text) ||
      !Array.isArray(files) ||
      (!command.text.trim() && !files.length) ||
      !files.every((file) => validText(file?.path) && validText(file.name) && typeof file.isImage === "boolean") ||
      (sender != null && (!validId(sender.kind) || !validId(sender.sessionId) || (sender.title != null && !validTitle(sender.title))))
    ) {
      return failed("invalid", "The steer command is malformed");
    }
    const controller = service("sessionController");
    const useController = !sender && has(controller, "prompt");
    const agent = ctx.agents?.get?.(sessionId);
    if (!useController && !has(agent, "steer")) return failed("sessionNotFound", "Live session is not held by this host");

    let text = command.text.trim() ? command.text : "";
    let source = MESSAGE_SOURCE;
    if (sender) {
      source = sender.kind === "dsh"
        ? { kind: "agent-message", form: "relay", senderSessionId: sender.sessionId }
        : { kind: "askhuman-agent", fromKind: sender.kind, fromSessionId: sender.sessionId };
      const header = `[Message from Agent ${sender.kind}:${sender.sessionId.slice(0, 8)}${sender.title ? ` (${sender.title.trim()})` : ""}]`;
      if (!text.startsWith(header)) text = text ? `${header}\n${text}` : header;
    }
    const content = await steerContent(text, files, agent, useController);
    const now = Date.now();
    for (const [id, pending] of steers) {
      if (now - pending.at > OPERATION_TTL_MS) steers.delete(id);
    }
    steers.set(operationId, { sessionId, at: now });
    try {
      if (useController) {
        await controller.prompt({ requestId: operationId, sessionId, mode: "steer", content }, AbortSignal.timeout(PROMPT_ADMISSION_MS));
      } else {
        await agent.steer({ id: operationId, role: "user", source, content });
      }
      return succeeded({ accepted: true });
    } catch (error) {
      // A lost answer after submission does not rule out a later user/message event.
      const refusal = failedWith(error);
      if (refusal.code === "failed") return failed("unknown", refusal.message);
      steers.delete(operationId);
      return refusal;
    }
  }

  // `provider/model` is the id the catalog lists: the provider is what comes before the first slash.
  function modelSelection(id, effort, fallback) {
    const base = (() => {
      if (typeof id !== "string" || id === "") return fallback;
      const slash = id.indexOf("/");
      return slash > 0 ? { provider: id.slice(0, slash), model: id.slice(slash + 1) } : undefined;
    })();
    if (!base?.provider || !base?.model) return undefined;
    return { provider: base.provider, model: base.model, ...(effort ? { reasoningEffort: effort } : {}) };
  }

  function runCreate(command) {
    const id = String(command?.operationId);
    if (!COMMAND_ID_PATTERN.test(id)) return createTask(command);
    const now = Date.now();
    for (const [key, entry] of creates) {
      if (now - entry.at > CREATE_JOURNAL_TTL_MS || creates.size > CREATE_JOURNAL_MAX) creates.delete(key);
    }
    const known = creates.get(id);
    if (known) return known.answer;
    const entry = { at: now, answer: undefined };
    // A failure is not remembered: nothing was created, so the same request may run again.
    entry.answer = createTask(command).then(
      (outcome) => {
        if (!outcome.ok && creates.get(id) === entry) creates.delete(id);
        return outcome;
      },
      (error) => {
        if (creates.get(id) === entry) creates.delete(id);
        throw error;
      },
    );
    creates.set(id, entry);
    return entry.answer;
  }

  async function createTask(command) {
    const { operationId, directory, prompt: text, title, model, reasoningEffort, permission } = command;
    if (
      !COMMAND_ID_PATTERN.test(String(operationId)) ||
      !validText(text) ||
      typeof directory !== "string" ||
      !path.isAbsolute(directory) ||
      directory.includes("\0")
    ) {
      return failed("invalid", "The task command is malformed");
    }
    const controller = service("sessionController");
    const workspaces = service("workspaceRegistry");
    if (!has(controller, "create") || !has(controller, "prompt") || !has(workspaces, "create")) {
      return failed("unsupported", "The host cannot create a session in a project");
    }
    let isDirectory = false;
    try {
      isDirectory = fs.statSync(directory).isDirectory();
    } catch {
      // Reported below.
    }
    if (!isDirectory) return failed("invalid", `${directory} is not a directory that exists`);

    // A preset the host does not have is refused before anything is created: the presets are
    // configurable, so an id that was never offered would otherwise leave an empty session behind.
    const presets = service("permissionPresets");
    if (permission) {
      const offered = has(presets, "catalog") ? (presets.catalog().options ?? []) : [];
      if (!offered.some((option) => option.value === permission)) {
        return failed("invalid", `The host has no permission preset named ${permission}`);
      }
    }

    // The project is the one the host already shows for this directory, or a new entry for it.
    const workspace = await workspaces.create(directory);
    const { sessionId } = await controller.create({ workspaceId: workspace.id });

    if (model || reasoningEffort) {
      const fallback = reasoningEffort && !model ? (await controller.modelCatalog()).default : undefined;
      const selection = modelSelection(model, reasoningEffort, fallback);
      if (!selection) return failed("invalid", `${model} is not a model id of the form provider/model`);
      await controller.selectModel({ sessionId, ...selection });
    }
    if (permission) {
      const agent = ctx.agents.get(sessionId);
      if (!has(presets, "set") || !agent?.session) return failed("unsupported", "The host cannot set a permission preset");
      await presets.set(agent.session, permission);
    }
    if (typeof title === "string" && title.trim() && has(controller, "rename")) {
      // A title is a nicety: the task goes ahead without it.
      await controller.rename({ sessionId, title: title.trim() }).catch(() => undefined);
    }
    const sent = await prompt(controller, sessionId, operationId, text);
    return sent.ok ? succeeded({ sessionId }) : sent;
  }

  async function runCatalog() {
    const controller = service("sessionController");
    const workspaces = service("workspaceRegistry");
    const presets = service("permissionPresets");
    const data = {};
    if (has(workspaces, "list")) {
      data.workspaces = workspaces.list().map((workspace) => ({
        id: String(workspace.id),
        path: String(workspace.path),
        title: typeof workspace.title === "string" ? workspace.title : undefined,
      }));
    }
    if (has(controller, "modelCatalog")) {
      const catalog = await controller.modelCatalog();
      const fallback = catalog.default ? `${catalog.default.provider}/${catalog.default.model}` : undefined;
      data.models = {
        default: fallback,
        defaultEffort: catalog.default?.reasoningEffort,
        groups: (catalog.groups ?? []).map((group) => ({
          id: group.id,
          name: group.name,
          models: (group.models ?? []).map((model) => ({
            id: `${group.id}/${model.id}`,
            name: model.name,
            description: model.description,
            efforts: (model.reasoning?.efforts ?? []).map((effort) => ({ id: effort.id, name: effort.name })),
            defaultEffort: model.reasoning?.defaultEffort,
          })),
        })),
      };
    }
    if (has(presets, "catalog")) {
      const catalog = presets.catalog();
      data.permissions = {
        default: catalog.defaultPreset,
        options: (catalog.options ?? []).map((option) => ({ id: option.value, name: option.name, description: option.description })),
      };
    }
    return succeeded(data);
  }

  // The same call as a rename in the host's own screen: the host keeps the title with the session
  // (a session that is not live is renamed too) and treats it as the person's own name for it.
  async function runTitle(command) {
    const { sessionId, title } = command;
    if (!COMMAND_ID_PATTERN.test(String(sessionId)) || !validTitle(title)) {
      return failed("invalid", "The title command is malformed");
    }
    const controller = service("sessionController");
    if (!has(controller, "rename")) return failed("unsupported", "The host has no session controller that renames a session");
    try {
      await controller.rename({ sessionId, title: title.trim() });
      return succeeded();
    } catch (error) {
      return failedWith(error);
    }
  }

  async function execute(command) {
    switch (command?.kind) {
      case "steer":
        return runSteer(command);
      case "send":
        return runSend(command);
      case "create":
        return runCreate(command);
      case "catalog":
        return runCatalog();
      case "title":
        return runTitle(command);
      default:
        return failed("unsupported", `The plugin does not know the command ${JSON.stringify(String(command?.kind))}`);
    }
  }

  // MARK: the bridge process

  function onLine(line) {
    let frame;
    try {
      frame = JSON.parse(line);
    } catch {
      return;
    }
    if (frame?.type === "refused") debug("bridge-refused", { reason: frame.reason, restart: frame.restart });
    if (frame?.type !== "run" || typeof frame.commandId !== "string") return;
    execute(frame.command)
      .catch((error) => failedWith(error))
      .then((outcome) => write({ type: "done", commandId: frame.commandId, outcome }));
  }

  function onData(chunk) {
    link.buffer += chunk;
    for (let end = link.buffer.indexOf("\n"); end >= 0; end = link.buffer.indexOf("\n")) {
      const line = link.buffer.slice(0, end).trim();
      link.buffer = link.buffer.slice(end + 1);
      if (line) onLine(line);
    }
    if (link.buffer.length > MAX_BRIDGE_LINE_CHARS) {
      // A frame that never ends: start over with a fresh bridge rather than buffer without bound.
      link.buffer = "";
      try {
        link.child?.kill();
      } catch {
        // Already gone.
      }
    }
  }

  // The bridge handles the daemon coming and going by itself; it only exits when it is told to
  // (the daemon wants a bridge of a newer build) or when something killed it.
  function scheduleRestart() {
    if (link.stopped || link.timer) return;
    if (Date.now() - link.startedAt >= BRIDGE_STABLE_MS) link.attempt = 0;
    const delay = BRIDGE_RESTART_DELAYS_MS[Math.min(link.attempt, BRIDGE_RESTART_DELAYS_MS.length - 1)];
    link.attempt += 1;
    link.timer = setTimeout(() => {
      link.timer = undefined;
      spawnBridge();
    }, delay);
    link.timer.unref?.();
  }

  function spawnBridge() {
    if (link.stopped || link.child) return;
    let child;
    try {
      child = spawn(CONFIG.executable, ["__dsh-host"], {
        cwd: os.homedir(),
        env: process.env,
        stdio: ["pipe", "pipe", "pipe"],
        windowsHide: true,
      });
    } catch (error) {
      debug("bridge-spawn-error", { message: String(error?.message ?? error) });
      link.startedAt = Date.now();
      scheduleRestart();
      return;
    }
    link.child = child;
    link.buffer = "";
    link.startedAt = Date.now();
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", onData);
    child.stderr.resume();
    child.stdin.on("error", () => {});
    child.on("error", (error) => debug("bridge-error", { message: String(error?.message ?? error) }));
    child.on("close", (code) => {
      if (link.child !== child) return;
      link.child = undefined;
      debug("bridge-closed", { code });
      scheduleRestart();
    });
    write(hello());
  }

  return {
    // Starts once the host has finished starting, so the check-in describes services that exist.
    start() {
      if (link.started || link.stopped) return;
      link.started = true;
      const ready = service("appReady");
      if (has(ready, "onReady")) {
        try {
          ready.onReady(spawnBridge);
          return;
        } catch (error) {
          debug("ready-error", { message: String(error?.message ?? error) });
        }
      }
      spawnBridge();
    },
    stop() {
      link.stopped = true;
      clearTimeout(link.timer);
      const child = link.child;
      link.child = undefined;
      try {
        child?.kill();
      } catch {
        // Already gone.
      }
    },
    confirmSteer(sessionId, data) {
      for (const operationId of [data?.source?.rpcId, data?.id]) {
        if (steers.get(operationId)?.sessionId !== sessionId) continue;
        steers.delete(operationId);
        write({ type: "steerConfirmed", sessionId, operationId });
        return;
      }
    },
    // The operation that the next turn of `sessionId` answers, once.
    takeOperation(sessionId) {
      const entry = operations.get(sessionId);
      if (!entry) return undefined;
      operations.delete(sessionId);
      return Date.now() - entry.at <= OPERATION_TTL_MS ? entry.operationId : undefined;
    },
  };
}

// MARK: - The plugin

export function apply(ctx) {
  debug("apply", { pid: process.pid, config: CONFIG });

  const host = createHostLink(ctx);
  if (CONFIG.lifecycle) host.start();

  ctx.effect(() => () => {
    host.stop();
    for (const child of liveChildren) {
      try {
        child.kill();
      } catch {
        // Already gone.
      }
    }
    liveChildren.clear();
    sessions.clear();
  });

  // MARK: session lifecycle

  ctx.on("agent/created", async ({ agent, source }) => {
    try {
      let st = sessions.get(agent.id);
      if (st && st.agent === agent) {
        // The same agent announced a new start (for example after a compaction).
        st.epoch = ++epochCounter;
        st.detached = false;
      } else {
        st = createState(agent);
        sessions.set(agent.id, st);
        if (!st.subagent) {
          backfill(st);
          scanNative(st);
        }
      }
      debug("created", { id: st.id, root: st.rootId, subagent: st.subagent, source });
      if (st.subagent) {
        await injectGuard(st);
        return;
      }
      grantWritableRoots(st);
      report(st, "session-start", { hook_event_name: "SessionStart", source });
      reportNative(st);
    } catch (error) {
      debug("created-error", { message: String(error?.message ?? error) });
    }
  });

  ctx.on("agent/disposed", ({ agent }) => {
    try {
      const st = sessions.get(agent.id);
      if (!st) return;
      cancelStop(st);
      if (st.subagent) {
        sessions.delete(agent.id);
        return;
      }
      if (st.compacting) {
        // The agent is replaced by a fresh one of the same session right away.
        st.detached = true;
        return;
      }
      sessions.delete(agent.id);
      report(st, "session-end", { hook_event_name: "SessionEnd" });
    } catch (error) {
      debug("disposed-error", { message: String(error?.message ?? error) });
    }
  });

  // The shell sandbox only lets a command write inside the workspace. The grant is per live
  // session (it is not saved with the history), so it is made again whenever a session is announced.
  // Subagent sessions never get it, and neither do they call AskHuman.
  function grantWritableRoots(st) {
    const roots = Array.isArray(CONFIG.writableRoots) ? CONFIG.writableRoots : [];
    if (roots.length === 0) return;
    try {
      const policy = ctx.get("sandboxPolicy");
      if (typeof policy?.registerWritableRoot !== "function") {
        debug("grant-unavailable", { id: st.id });
        return;
      }
      for (const root of roots) {
        try {
          fs.mkdirSync(root, { recursive: true, mode: 0o700 });
          // The grant refuses symbolic links, so the real directory is registered instead.
          policy.registerWritableRoot(st.agent.session, fs.realpathSync(root));
        } catch (error) {
          debug("grant-error", { root, message: String(error?.message ?? error) });
        }
      }
    } catch (error) {
      debug("grant-error", { message: String(error?.message ?? error) });
    }
  }

  async function injectGuard(st) {
    if (!CONFIG.subagentGuard) return;
    const reply = await run(["__subagent-hook", "dsh"], payloadFor(st), options(st)).result;
    const text = reply?.hookSpecificOutput?.additionalContext;
    if (typeof text === "string" && text.trim()) {
      guardText = text;
      st.agent.inject(userMessage(text));
    }
  }

  // A finished compaction replaces the older history with a summary, so the reminder about the
  // last AskHuman exchange is queued again. `inject` never wakes an idle agent: the text rides on
  // the next request, and a compaction inside a turn delivers it at the next step.
  async function injectRecovery(st) {
    if (!CONFIG.contextRecovery) return;
    try {
      const reply = await run(
        ["__context-recovery-hook", "dsh", "session-start"],
        payloadFor(st, { hook_event_name: "SessionStart", source: "compact" }),
        options(st),
      ).result;
      const text = reply?.hookSpecificOutput?.additionalContext;
      if (typeof text === "string" && text.trim()) st.agent.inject(userMessage(text));
    } catch (error) {
      debug("recovery-error", { message: String(error?.message ?? error) });
    }
  }

  // MARK: session events (transcript, turn reports, model and context)

  ctx.on("session/event", (session, event) => {
    try {
      if (event.type === "user/message") host.confirmSteer(session.id, event.data);
      const st = sessions.get(session?.id);
      if (!st) return;
      if (event.type === "compaction/start") st.compacting = true;
      if (event.type === "compaction/end") {
        st.compacting = false;
        reportNative(st);
        if (!st.subagent && !event.data?.error) void injectRecovery(st);
      }
      if (st.subagent) return;
      switch (event.type) {
        case "turn/start":
          st.turn = event.data?.turn ?? st.turn + 1;
          st.lastText = "";
          return;
        case "step/start": {
          const turn = event.data?.turn ?? st.turn;
          if (st.reportedTurn !== turn) {
            st.reportedTurn = turn;
            const extra = { turn_id: turnId(st, turn) };
            // A turn that answers a message from AskHuman says which one, so it is not mistaken
            // for something the person typed in the host.
            const operation = host.takeOperation(st.id);
            if (operation) extra.control_operation_id = operation;
            report(st, "turn-start", extra);
          }
          return;
        }
        case "turn/end": {
          const turn = event.data?.turn ?? st.turn;
          if (st.reportedTurn === turn) {
            report(st, "turn-end", { turn_id: turnId(st, turn), ...stopFields(event.data?.reason) });
          }
          reportNative(st);
          return;
        }
        default:
      }
      recordEvent(st, event, { live: true });
      if (event.type === "request/header" || event.type === "request/context" || event.type === "assistant/message") {
        reportNative(st);
      }
    } catch (error) {
      debug("session-event-error", { type: event?.type, message: String(error?.message ?? error) });
    }
  });

  // MARK: tool calls (activity, interjections, guards, MCP binding)

  ctx.on("tools/pre-execute", async (exec, next) => {
    try {
      const st = sessions.get(exec.agent?.id);
      if (!st) return next();
      st.calls.set(exec.callId, { name: exec.name, args: boundedInput(exec.arguments) });
      const command = shellCommandOf(exec);
      const cliCall = command === undefined ? undefined : askHumanCommandKind(command);
      const askHumanCall = cliCall !== undefined || String(exec.name).startsWith(MCP_TOOL_PREFIX);

      if (st.subagent && CONFIG.subagentGuard && askHumanCall) {
        return { kind: "deny", reason: guardText ?? FALLBACK_GUARD_TEXT };
      }
      // Keep calls that may wait for a person in the foreground. The tool arguments are
      // frozen, so return the required timeout to the caller.
      if (CONFIG.cli && cliCall === "command") {
        const timeout = exec.arguments?.timeoutMs;
        if (typeof timeout !== "number" || timeout < ASK_TIMEOUT_MS) {
          return {
            kind: "deny",
            reason: `AskHuman waits for a person: run the same command again with the tool argument timeoutMs set to ${ASK_TIMEOUT_MS}.`,
          };
        }
      }
      if (CONFIG.mcp && String(exec.name).startsWith(MCP_TOOL_PREFIX)) {
        // The MCP server reads the identity of the calling session from this record.
        await st.chain;
        await run(
          ["__context-recovery-hook", "dsh", "pre-tool-use"],
          payloadFor(st, {
            hook_event_name: "PreToolUse",
            tool_name: exec.name,
            tool_input: boundedInput(exec.arguments),
          }),
          options(st),
        ).result;
      }
      if (reportsLifecycle()) {
        const payload = payloadFor(st, {
          hook_event_name: "PreToolUse",
          tool_name: exec.name,
          tool_input: boundedInput(exec.arguments),
        });
        if (st.subagent) {
          void enqueue(st, ["__agent-hook", "dsh", "activity"], payload);
        } else {
          await st.chain;
          const decision = await run(["__agent-hook", "dsh", "activity"], payload, options(st, { timeoutMs: ASK_TIMEOUT_MS })).result;
          if (decision?.block === true && typeof decision.reason === "string") {
            return { kind: "deny", reason: decision.reason };
          }
        }
      }
    } catch (error) {
      debug("pre-execute-error", { message: String(error?.message ?? error) });
    }
    return next();
  });

  ctx.on("tools/result", (exec) => {
    try {
      const st = sessions.get(exec.agent?.id);
      if (!st) return;
      st.calls.delete(exec.callId);
      report(st, "activity", {
        hook_event_name: "PostToolUse",
        tool_name: exec.name,
        tool_response: true,
      });
    } catch (error) {
      debug("result-error", { message: String(error?.message ?? error) });
    }
  });

  // MARK: Stop confirmation

  function cancelStop(st) {
    const hold = st.stop;
    st.stop = undefined;
    if (hold) {
      hold.cancelled = true;
      hold.kill?.();
    }
  }

  ctx.on("agent/turn-stopping", async ({ agent, signal }) => {
    const st = sessions.get(agent.id);
    if (!st || st.subagent || !CONFIG.stop) return;
    try {
      const hold = { cancelled: false, kill: undefined };
      st.stop = hold;
      // Reports queued earlier (turn start, tool activity) reach AskHuman before the confirmation.
      await st.chain;
      if (hold.cancelled || signal?.aborted) {
        if (st.stop === hold) st.stop = undefined;
        return;
      }
      const command = run(
        ["__stop-hook", "dsh", "confirm"],
        payloadFor(st, {
          hook_event_name: "Stop",
          stop_reason: "stop",
          last_assistant_message: st.lastText,
        }),
        options(st, { timeoutMs: ASK_TIMEOUT_MS, signal }),
      );
      hold.kill = command.kill;
      const reply = await command.result;
      if (st.stop === hold) st.stop = undefined;
      if (hold.cancelled || signal?.aborted) return;
      const followup = reply?.followup_message;
      if (typeof followup === "string" && followup.trim()) agent.steer(userMessage(followup));
    } catch (error) {
      debug("turn-stopping-error", { message: String(error?.message ?? error) });
    }
  });

  // Something else wrote to the session while the confirmation card was open: the person moved on,
  // so the card is withdrawn and the turn goes on with their message.
  ctx.on("agent/inbox/inserted", ({ agent }) => {
    const st = sessions.get(agent?.id);
    if (st?.stop) cancelStop(st);
  });

  // MARK: permission forwarding

  ctx.on(
    "approval/request",
    async (request, next) => {
      const st = CONFIG.permission ? sessions.get(request.agent?.id) : undefined;
      if (!st) return next();
      try {
        const call = request.callId === undefined ? undefined : st.calls.get(request.callId);
        const reply = await run(
          ["__permission-hook", "dsh"],
          payloadFor(st, {
            hook_event_name: "PermissionRequest",
            permission_mode: st.permissionMode ?? "default",
            tool_name: request.toolName,
            tool_input: call?.args ?? {},
            reason: request.reason,
          }),
          options(st, { timeoutMs: ASK_TIMEOUT_MS, signal: request.signal }),
        ).result;
        if (request.signal?.aborted) return "cancelled";
        const decision = reply?.hookSpecificOutput?.decision;
        if (decision?.behavior === "allow") return "allowed-once";
        if (decision?.behavior === "deny") {
          const message = typeof decision.message === "string" ? decision.message.trim() : "";
          if (message) st.agent.inject(userMessage(`The person denied this request: ${message}`));
          return "rejected";
        }
      } catch (error) {
        debug("approval-error", { message: String(error?.message ?? error) });
      }
      return next();
    },
    true,
  );

  // MARK: questions the model asks the person

  ctx.on(
    "user-questions/request",
    async (request, next) => {
      const st = CONFIG.askQuestion ? sessions.get(request.agent?.id) : undefined;
      // Approval cards belong to permission forwarding, and a timed wait belongs to a client that
      // counts the window down.
      const approval = request.questions?.some((question) => question?.intent?.kind === "approval");
      if (!st || st.subagent || approval || request.wait?.timed) return next();
      let reply;
      try {
        reply = await run(
          ["__ask-question-hook", "dsh"],
          payloadFor(st, { hook_event_name: "PreToolUse", tool_name: "ask_user_question", questions: request.questions }),
          options(st, { timeoutMs: ASK_TIMEOUT_MS, signal: request.signal }),
        ).result;
      } catch (error) {
        debug("ask-question-error", { message: String(error?.message ?? error) });
      }
      if (Array.isArray(reply?.answers)) return { answers: reply.answers };
      // The person dismissed the card (or an away-mode reply took its place): the model reads why.
      if (typeof reply?.declined === "string" && reply.declined.trim()) throw new Error(reply.declined);
      return next();
    },
    true,
  );
}
