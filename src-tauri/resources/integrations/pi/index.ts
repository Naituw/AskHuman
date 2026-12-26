// Generated and managed by AskHuman. Changes inside this file will be replaced.
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import type { ImageContent, TextContent } from "@earendil-works/pi-ai";
import { readFileSync } from "node:fs";
import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { randomUUID } from "node:crypto";

const CONFIG = /* ASKHUMAN_CONFIG_BEGIN */ __ASKHUMAN_CONFIG_JSON__ /* ASKHUMAN_CONFIG_END */;
const ASK_TIMEOUT_MS = 24 * 60 * 60 * 1000;
const SHORT_TIMEOUT_MS = 30 * 1000;
const RECOVERY_PROMPT =
  "[ASKHUMAN CONTEXT RECOVERY] Continue following the AskHuman mandatory interaction protocol from AGENTS.md. Ask questions only through the AskHuman CLI. If the exact prior AskHuman question or answer is uncertain after compaction, run AskHuman --show-last before continuing.";

type JsonObject = Record<string, unknown>;
type RunningCommand = {
  child: ChildProcessWithoutNullStreams;
  result: Promise<JsonObject | undefined>;
};

let generation = 0;
let recoveryPending = false;
let controlGeneration = randomUUID();
let bridge: ChildProcessWithoutNullStreams | undefined;
let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
const pendingOperations = new Map<string, {
  text: string; images: string; timestamp: number; custom: boolean; idle: boolean; delivered: boolean;
}>();
let pendingControlId: string | undefined;
let activeReportTurnId: string | undefined;
let pendingContinuation: { turnId: string; text: string } | undefined;
let lastRun:
  | { generation: number; stopReason?: string; message?: string; errorDetails?: string }
  | undefined;
let pendingStop:
  | { generation: number; child: ChildProcessWithoutNullStreams }
  | undefined;

function sessionPayload(ctx: ExtensionContext, extra: JsonObject = {}): JsonObject {
  const manager = ctx.sessionManager;
  const managerId = manager.getSessionId();
  const sessionId = managerId || process.env.PI_SESSION_ID;
  const sameAsEnv = !managerId || managerId === process.env.PI_SESSION_ID;
  const sessionFile = manager.getSessionFile() || (sameAsEnv ? process.env.PI_SESSION_FILE : undefined);
  return {
    session_id: sessionId,
    transcript_path: sessionFile ?? null,
    cwd: ctx.cwd,
    ...extra,
  };
}

function commandEnv(ctx: ExtensionContext): NodeJS.ProcessEnv {
  const payload = sessionPayload(ctx);
  return {
    ...process.env,
    PI_CODING_AGENT: "true",
    PI_SESSION_ID: String(payload.session_id ?? ""),
    PI_SESSION_FILE: String(payload.transcript_path ?? ""),
  };
}

function spawnJson(
  args: string[],
  payload: JsonObject,
  ctx: ExtensionContext,
  timeoutMs: number,
): RunningCommand {
  const child = spawn(CONFIG.executable, args, {
    cwd: ctx.cwd,
    env: commandEnv(ctx),
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  });
  const result = new Promise<JsonObject | undefined>((resolve) => {
    let stdout = "";
    let settled = false;
    const finish = (value?: JsonObject) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(value);
    };
    const timer = setTimeout(() => {
      child.kill();
      finish();
    }, timeoutMs);
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => {
      if (stdout.length < 1024 * 1024) stdout += chunk;
    });
    child.stderr.resume();
    child.on("error", () => finish());
    child.on("close", () => {
      const trimmed = stdout.trim();
      if (!trimmed) return finish();
      try {
        const parsed = JSON.parse(trimmed);
        finish(parsed && typeof parsed === "object" ? parsed : undefined);
      } catch {
        finish();
      }
    });
  });
  child.stdin.on("error", () => {});
  child.stdin.end(JSON.stringify(payload));
  return { child, result };
}

async function reportNative(pi: ExtensionAPI, ctx: ExtensionContext): Promise<void> {
  if (!CONFIG.cli && !CONFIG.lifecycle) return;
  const usage = typeof ctx.getContextUsage === "function" ? ctx.getContextUsage() : undefined;
  await spawnJson(["__session-info", "pi"], sessionPayload(ctx, {
    native_context: {
      model: ctx.model?.id || ctx.model?.name || null,
      reasoning: pi.getThinkingLevel(),
      usage: usage ?? null,
    },
  }), ctx, SHORT_TIMEOUT_MS).result;
}

function report(ctx: ExtensionContext, event: string, extra: JsonObject = {}): void {
  const command = spawnJson(
    ["__agent-hook", "pi", event],
    sessionPayload(ctx, {
      ...(["turn-start", "activity", "turn-end"].includes(event)
        ? { turn_id: activeReportTurnId ?? `${controlGeneration}:${generation}` } : {}),
      ...extra,
    }),
    ctx,
    SHORT_TIMEOUT_MS,
  );
  void command.result;
}

function isExternallyControlled(): boolean {
  // The thread-id variable an external host sets for the agents it launches.
  if (process.env?.T3CODE_THREAD_ID) return true;
  const argv = Array.isArray(process.argv) ? process.argv : [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--mode=rpc") return true;
    if (arg === "--mode" && argv[i + 1] === "rpc") return true;
  }
  return false;
}

type PiFile = { path: string; name: string; isImage: boolean };
type PiAgentSender = { kind: string; sessionId: string; title?: string };
type SendCommand = {
  kind: "send"; sessionId: string; operationId: string; text: string; files: PiFile[];
  mode: "steer" | "idle"; noWake?: boolean; senderAgent?: PiAgentSender;
};
type RenameCommand = { kind: "rename"; sessionId: string; title: string; previous?: string };
const IMAGE_TYPES: Record<string, string> = {
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", webp: "image/webp", gif: "image/gif",
};

function isIdle(ctx: ExtensionContext): boolean {
  return ctx.isIdle() && !ctx.hasPendingMessages();
}

function imageSignature(parts?: readonly { type?: string; mimeType?: string; data?: string }[]): string {
  if (!Array.isArray(parts) || !parts.length) return "";
  return parts
    .filter((part) => !part.type || part.type === "image")
    .map((part) => `${part.mimeType ?? ""}:${typeof part.data === "string" ? part.data : ""}`)
    .join("\0");
}

function messageContent(command: SendCommand) {
  let text = command.text.trim() ? command.text : "";
  const { senderAgent } = command;
  if (senderAgent) {
    const { kind, sessionId, title } = senderAgent;
    const header = `[Message from Agent ${kind}:${sessionId.slice(0, 8)}${title ? ` (${title.trim()})` : ""}]`;
    if (!text.startsWith(header)) text = text ? `${header}\n${text}` : header;
  }
  const images: ImageContent[] = [], paths: string[] = [];
  for (const file of command.files) {
    const extension = /\.(png|jpe?g|webp|gif)$/i.exec(file.path)?.[1].toLowerCase();
    if (file.isImage && extension) {
      images.push({ type: "image", data: readFileSync(file.path, "base64"), mimeType: IMAGE_TYPES[extension] });
    } else {
      paths.push(`- ${file.name}: ${file.path}`);
    }
  }
  if (paths.length) {
    const label = senderAgent ? "Agent attachments" : "User attachments";
    const block = `${label} (read the files as needed):\n${paths.join("\n")}`;
    text = text ? `${text}\n\n${block}` : block;
  }
  const parts: (TextContent | ImageContent)[] = [];
  if (text) parts.push({ type: "text", text });
  parts.push(...images);
  return { text, images: imageSignature(images), content: images.length ? parts : text };
}

function writeBridge(frame: JsonObject): void {
  bridge?.stdin.write(`${JSON.stringify(frame)}\n`);
}

function hostEvent(ctx: ExtensionContext, operationId: string, status: "delivered" | "started"): void {
  writeBridge({ type: "event", sessionId: sessionPayload(ctx).session_id, operationId, status });
}

function matchingUser(text: string, timestamp: number, input = false, images?: string): string | undefined {
  for (const [id, op] of pendingOperations) {
    if (op.custom || op.text !== text || timestamp < op.timestamp || (input && op.delivered)) continue;
    if (images !== undefined) {
      if (op.images !== images) continue;
    } else if (!text && op.images) {
      continue;
    }
    return id;
  }
}

function customOperation(details: unknown): string | undefined {
  const id = (details as JsonObject | undefined)?.operationId;
  if (typeof id === "string" && pendingOperations.get(id)?.custom) return id;
}

function observeDelivery(ctx: ExtensionContext, id: string, ended: boolean): void {
  const op = pendingOperations.get(id)!;
  if (!op.delivered) hostEvent(ctx, id, "delivered");
  op.delivered = true;
  if (op.idle) pendingControlId = id;
  else if (ended) pendingOperations.delete(id);
}

function runCommand(pi: ExtensionAPI, ctx: ExtensionContext, command: SendCommand | RenameCommand): JsonObject {
  if (command.sessionId !== sessionPayload(ctx).session_id) {
    return { ok: false, code: "sessionNotFound", message: "Pi switched sessions" };
  }
  if (command.kind === "rename") {
    const current = pi.getSessionName();
    if (current && current !== command.previous) {
      return { ok: true, data: { status: "protected", name: current } };
    }
    if (current !== command.title) pi.setSessionName(command.title);
    if (pi.getSessionName() !== command.title) throw new Error("Pi did not apply the title");
    return { ok: true, data: { status: "applied" } };
  }
  if (command.kind !== "send") return { ok: false, code: "unsupported", message: "Unknown Pi command" };
  if (!command.text.trim() && !command.files.length) {
    return { ok: false, code: "invalid", message: "Empty Pi message" };
  }
  const { operationId, senderAgent } = command;
  const sessionIdle = ctx.isIdle();
  if (command.mode === "steer" && sessionIdle) {
    return { ok: false, code: "notWorking", message: "Pi session is idle" };
  }
  const idle = sessionIdle && !ctx.hasPendingMessages();
  const custom = !!senderAgent || (command.mode === "steer" && command.noWake === true);
  const { text, images, content } = messageContent(command);
  // Both Pi calls return void. Record the operation before invoking them, including when
  // input fires synchronously, and keep it for the later native delivery or turn event.
  pendingOperations.set(operationId, { text, images, timestamp: Date.now(), custom, idle, delivered: false });
  if (idle) pendingControlId ??= operationId;
  try {
    if (custom) {
      // Pi steers synchronously only when triggerTurn is omitted. False defers the message.
      pi.sendMessage({
        customType: senderAgent ? "askhuman-agent-message" : "askhuman-interject",
        content, display: true,
        details: senderAgent ? { sender: senderAgent, operationId } : { operationId },
      }, command.mode === "idle" ? { triggerTurn: true, deliverAs: "steer" } : { deliverAs: "steer" });
    } else {
      pi.sendUserMessage(content, idle ? undefined : { deliverAs: "steer" });
    }
    return { ok: true, data: { accepted: true } };
  } catch (error) {
    pendingOperations.delete(operationId);
    if (pendingControlId === operationId) pendingControlId = undefined;
    return { ok: false, code: "unknown", message: String(error) };
  }
}

function stopBridge(): void {
  clearTimeout(reconnectTimer);
  reconnectTimer = undefined;
  const child = bridge;
  bridge = undefined;
  child?.kill();
  pendingOperations.clear();
  pendingControlId = undefined;
}

function startBridge(pi: ExtensionAPI, ctx: ExtensionContext): void {
  if ((!CONFIG.lifecycle && !CONFIG.stop) || isExternallyControlled() || ctx.mode === "rpc") return;
  const lease = controlGeneration;
  let delay = 1000;
  function reconnect() {
    reconnectTimer = setTimeout(connect, delay);
    reconnectTimer.unref?.();
    delay = Math.min(delay * 2, 10000);
  }
  function connect() {
    if (lease !== controlGeneration) return;
    reconnectTimer = undefined;
    let child: ChildProcessWithoutNullStreams;
    try {
      child = spawn(CONFIG.executable, ["__pi-host"], {
        cwd: ctx.cwd, env: commandEnv(ctx), stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
      });
    } catch {
      return reconnect();
    }
    bridge = child;
    let buffer = "";
    child.stdout.setEncoding("utf8");
    child.stderr.resume();
    child.stdin.on("error", () => {});
    child.on("error", () => {}); // A failed spawn also emits close.
    child.on("close", () => {
      if (bridge !== child) return;
      bridge = undefined;
      reconnect();
    });
    child.stdout.on("data", (chunk: string) => {
      if (bridge !== child) return;
      buffer += chunk;
      for (let end = buffer.indexOf("\n"); end >= 0; end = buffer.indexOf("\n")) {
        const line = buffer.slice(0, end);
        buffer = buffer.slice(end + 1);
        let frame;
        try { frame = JSON.parse(line); } catch { continue; }
        if (frame?.type === "welcome") delay = 1000;
        if (frame?.type !== "run" || typeof frame.commandId !== "string") continue;
        let outcome;
        try {
          outcome = runCommand(pi, ctx, frame.command);
        } catch (error) {
          outcome = { ok: false, code: "failed", message: String(error) };
        }
        writeBridge({ type: "done", commandId: frame.commandId, outcome });
      }
    });
    writeBridge({
      type: "hello", id: randomUUID(), pid: process.pid, generation: lease,
      sessionId: sessionPayload(ctx).session_id, idle: isIdle(ctx), strictSteer: true,
    });
  }
  connect();
}

function shellTokens(segment: string): string[] {
  const tokens: string[] = [];
  const pattern = /"([^"]*)"|'([^']*)'|([^\s]+)/g;
  for (const match of segment.matchAll(pattern)) {
    tokens.push(match[1] ?? match[2] ?? match[3] ?? "");
  }
  return tokens;
}

function basename(value: string): string {
  const unquoted = value.replace(/^['"]|['"]$/g, "");
  const name = unquoted.split(/[\\/]/).pop()?.toLowerCase() ?? "";
  return name.endsWith(".exe") ? name.slice(0, -4) : name;
}

function isAskHumanCommand(command: string): boolean {
  const allowed = new Set([
    "askhuman",
    "humaninloop",
    basename(CONFIG.programName),
    basename(CONFIG.executable),
  ]);
  for (const segment of command.split(/&&|\|\||[;|\n]/)) {
    const tokens = shellTokens(segment.trim());
    let index = 0;
    while (index < tokens.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[index])) index += 1;
    if (["command", "exec"].includes(tokens[index]?.toLowerCase())) index += 1;
    if (tokens[index]?.toLowerCase() === "env") {
      index += 1;
      while (index < tokens.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[index])) index += 1;
    }
    if (allowed.has(basename(tokens[index] ?? ""))) return true;
  }
  return false;
}

function boundedInput(input: unknown): unknown {
  try {
    const encoded = JSON.stringify(input);
    return encoded.length <= 64 * 1024 ? input : {};
  } catch {
    return {};
  }
}

function assistantSummary(messages: unknown[]): { stopReason?: string; message?: string; errorDetails?: string } {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index] as JsonObject;
    if (message?.role !== "assistant") continue;
    const content = Array.isArray(message.content) ? message.content : [];
    const text = content
      .filter((part): part is { type: "text"; text: string } =>
        Boolean(part && typeof part === "object" && (part as JsonObject).type === "text"),
      )
      .map((part) => part.text)
      .join("\n")
      .trim();
    return {
      stopReason: typeof message.stopReason === "string" ? message.stopReason : undefined,
      message: text || undefined,
      errorDetails: typeof message.errorMessage === "string" ? message.errorMessage.slice(0, 2000) : undefined,
    };
  }
  return {};
}

function cancelPendingStop(): void {
  const pending = pendingStop;
  pendingStop = undefined;
  if (pending && !pending.child.killed) pending.child.kill();
}

export default function askHumanExtension(pi: ExtensionAPI) {
  pi.on("model_select", async (_event, ctx) => { await reportNative(pi, ctx); });
  pi.on("thinking_level_select", async (_event, ctx) => { await reportNative(pi, ctx); });
  pi.on("session_start", async (_event, ctx) => {
    stopBridge();
    controlGeneration = randomUUID();
    const lease = controlGeneration;
    activeReportTurnId = undefined;
    pendingContinuation = undefined;
    generation += 1;
    recoveryPending = false;
    lastRun = undefined;
    cancelPendingStop();
    await reportNative(pi, ctx);
    if (lease !== controlGeneration) return;
    if (CONFIG.lifecycle || CONFIG.stop) report(ctx, "session-start");
    startBridge(pi, ctx);
  });

  pi.on("input", (event, ctx) => {
    const eventImages = event.images === undefined ? undefined : imageSignature(event.images);
    if (event.source && event.source !== "extension") {
      // A manual retry can have exactly the text of an extension prompt that never ran.
      const pending = pendingControlId ? pendingOperations.get(pendingControlId) : undefined;
      if (
        pending &&
        pending.text === event.text &&
        (eventImages === undefined ? !pending.images : pending.images === eventImages)
      ) {
        pendingOperations.delete(pendingControlId!);
      }
      pendingControlId = undefined;
      pendingContinuation = undefined;
      return;
    }
    const id = matchingUser(event.text, Date.now(), true, eventImages);
    if (id) observeDelivery(ctx, id, false);
    else if (!event.streamingBehavior) pendingControlId = undefined;
  });

  pi.on("message_end", ({ message }, ctx) => {
    if (!pendingOperations.size) return;
    let id;
    if (message.role === "custom" && (message.customType === "askhuman-agent-message" || message.customType === "askhuman-interject")) {
      id = customOperation(message.details);
    } else if (message.role === "user") {
      const text = typeof message.content === "string" ? message.content
        : message.content.filter(part => part.type === "text").map(part => part.text).join("\n");
      const images = Array.isArray(message.content) ? imageSignature(message.content) : "";
      id = matchingUser(text, message.timestamp ?? Date.now(), false, images);
    }
    if (id) observeDelivery(ctx, id, true);
  });

  pi.on("before_agent_start", async (event) => {
    // Unlike agent_start, this event identifies the actual prompt that won the idle turn.
    if (event.messageType === "user") {
      const eventImages = (event as { images?: readonly { type?: string; mimeType?: string; data?: string }[] }).images;
      const images = eventImages === undefined ? undefined : imageSignature(eventImages);
      if (pendingControlId) pendingControlId = matchingUser(event.prompt, Date.now(), false, images);
      if (event.prompt !== pendingContinuation?.text) pendingContinuation = undefined;
    } else if (event.messageType === "custom") {
      pendingControlId = customOperation(event.message.details);
      pendingContinuation = undefined;
    }
    if (!CONFIG.cli || !recoveryPending) return;
    recoveryPending = false;
    return { systemPrompt: `${event.systemPrompt}\n\n${RECOVERY_PROMPT}` };
  });

  pi.on("session_compact", async (_event, ctx) => {
    await reportNative(pi, ctx);
    if (CONFIG.cli) recoveryPending = true;
  });

  pi.on("agent_start", async (_event, ctx) => {
    generation += 1;
    activeReportTurnId = pendingContinuation?.turnId ?? `${controlGeneration}:${generation}`;
    pendingContinuation = undefined;
    const token = generation, operationId = pendingControlId;
    pendingControlId = undefined;
    if (operationId) {
      hostEvent(ctx, operationId, "started");
      pendingOperations.delete(operationId);
    }
    writeBridge({ type: "state", sessionId: sessionPayload(ctx).session_id, idle: false });
    lastRun = undefined;
    cancelPendingStop();
    await reportNative(pi, ctx);
    if (generation !== token) return;
    if (CONFIG.lifecycle || CONFIG.stop) report(ctx, "turn-start", operationId ? { control_operation_id: operationId } : {});
  });

  pi.on("tool_call", async (event, ctx) => {
    await reportNative(pi, ctx);
    const input = event.input as JsonObject;
    if (
      CONFIG.cli &&
      event.toolName === "bash" &&
      typeof input.command === "string" &&
      isAskHumanCommand(input.command)
    ) {
      input.timeout = 86400;
    }
    if (!CONFIG.lifecycle && !CONFIG.stop) return;
    const command = spawnJson(
      ["__agent-hook", "pi", "activity"],
      sessionPayload(ctx, {
        hook_event_name: "PreToolUse",
        tool_name: event.toolName,
        tool_input: boundedInput(event.input),
      }),
      ctx,
      ASK_TIMEOUT_MS,
    );
    const decision = await command.result;
    if (decision?.block === true && typeof decision.reason === "string") {
      return { block: true, reason: decision.reason };
    }
  });

  pi.on("tool_result", async (event, ctx) => {
    if (!CONFIG.lifecycle && !CONFIG.stop) return;
    report(ctx, "activity", {
      hook_event_name: "PostToolUse",
      tool_name: event.toolName,
      tool_response: true,
    });
  });

  pi.on("agent_end", async (event) => {
    lastRun = { generation, ...assistantSummary(event.messages as unknown[]) };
  });

  pi.on("agent_settled", async (_event, ctx) => {
    const settledGeneration = generation, run = lastRun;
    writeBridge({ type: "state", sessionId: sessionPayload(ctx).session_id, idle: isIdle(ctx) });
    pendingOperations.clear();
    pendingControlId = undefined;
    await reportNative(pi, ctx);
    if (settledGeneration !== generation) return;
    if (
      !CONFIG.stop ||
      isExternallyControlled() ||
      ctx.mode === "rpc" ||
      !run ||
      run.generation !== generation ||
      run.stopReason !== "stop"
    ) {
      // Tell AskHuman why the turn ended so a failed run is not announced as finished.
      const reason = run && run.generation === generation ? run.stopReason : undefined;
      if (CONFIG.lifecycle || CONFIG.stop) report(ctx, "turn-end", reason ? { stop_reason: reason, error_details: reason === "error" ? run?.errorDetails : undefined } : {});
      return;
    }

    const token = generation, logicalTurnId = activeReportTurnId;
    cancelPendingStop();
    const command = spawnJson(
      ["__stop-hook", "pi", "confirm"],
      sessionPayload(ctx, {
        hook_event_name: "Stop",
        stop_reason: run.stopReason,
        last_assistant_message: run.message ?? "",
      }),
      ctx,
      ASK_TIMEOUT_MS,
    );
    pendingStop = { generation: token, child: command.child };
    void command.result.then((decision) => {
      if (
        !pendingStop ||
        pendingStop.child !== command.child ||
        pendingStop.generation !== token ||
        generation !== token
      ) {
        return;
      }
      pendingStop = undefined;
      const prompt = decision?.followup_message;
      if (typeof prompt === "string" && prompt.trim() && isIdle(ctx)) {
        try {
          // A managed Stop continuation is still the same unreported logical round.
          // Ordinary later user messages always receive a fresh identity in agent_start.
          if (logicalTurnId) pendingContinuation = { turnId: logicalTurnId, text: prompt };
          pi.sendUserMessage(prompt);
          return;
        } catch {
          pendingContinuation = undefined;
          // Fail open and report the settled turn below.
        }
      }
      if (CONFIG.lifecycle || CONFIG.stop) report(ctx, "turn-end", { stop_reason: run.stopReason });
    });
  });

  pi.on("session_shutdown", async (_event, ctx) => {
    stopBridge();
    controlGeneration = randomUUID();
    generation += 1;
    lastRun = undefined;
    cancelPendingStop();
    if (CONFIG.lifecycle || CONFIG.stop) report(ctx, "session-end");
  });
}
