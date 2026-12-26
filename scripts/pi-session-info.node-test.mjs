import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import { randomUUID } from "node:crypto";
import vm from "node:vm";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import ts from "typescript";

const template = fs.readFileSync(new URL("../src-tauri/resources/integrations/pi/index.ts", import.meta.url), "utf8");
export function fixture(flags, control = {}) {
  const calls = [], handlers = new Map(), sent = [], custom = [], names = [], hosts = [], timers = new Map();
  let name = control.name, stopReply = control.stopReply;
  const source = template.replace("__ASKHUMAN_CONFIG_JSON__", JSON.stringify({ executable: "/test/AskHuman", programName: "AskHuman", ...flags }));
  const compiled = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS }, reportDiagnostics: true });
  assert.equal(compiled.diagnostics.length, 0);
  const fakeSpawn = (executable, args, options) => {
    const child = new EventEmitter();
    child.stdout = new EventEmitter();
    child.stdout.setEncoding = () => {};
    child.stderr = { resume() {} };
    child.stdin = new EventEmitter();
    child.kill = () => { child.killed = true; child.emit("close", 0); };
    if (args[0] === "__pi-host") {
      const frames = [];
      child.stdin.write = raw => {
        assert.ok(raw.endsWith("\n"));
        frames.push(JSON.parse(raw));
        return true;
      };
      hosts.push({ executable, args: [...args], options, child, frames });
      return child;
    }
    child.stdin.end = raw => {
      calls.push({ executable, args, options, payload: JSON.parse(raw) });
      queueMicrotask(() => {
        if (args[0] === "__stop-hook") {
          child.stdout.emit("data", JSON.stringify(stopReply ?? {}));
          stopReply = undefined;
        }
        if (args[2] === "activity" && control.activity) child.stdout.emit("data", JSON.stringify(control.activity));
        child.emit("close", 0);
      });
    };
    return child;
  };
  const exports = {};
  vm.runInNewContext(compiled.outputText, {
    exports,
    require(module) {
      if (module === "node:crypto") return { randomUUID };
      if (module === "node:fs") return fs;
      assert.equal(module, "node:child_process");
      return { spawn: fakeSpawn };
    },
    process: { env: control.env ?? {}, argv: control.argv ?? ["node", "pi"], pid: 123 },
    setTimeout(fn, ms) { const id = {}; timers.set(id, { fn, ms }); return id; },
    clearTimeout(id) { timers.delete(id); },
  });
  let reasoning = "high", usage = { tokens: 12345, contextWindow: 200000, percent: 6.1725 };
  const ctx = {
    cwd: "/project/a", mode: control.mode ?? "tui", model: { id: "native-model", name: "Display name" },
    sessionManager: { getSessionId: () => "exact-session", getSessionFile: () => "/sessions/exact.jsonl" },
    getContextUsage: () => usage, isIdle: () => true, hasPendingMessages: () => false,
  };
  exports.default({
    on: (event, handler) => handlers.set(event, handler),
    getThinkingLevel: () => reasoning,
    getSessionName: () => name,
    setSessionName(value) {
      if (control.failRename) throw new Error("failed to write session");
      names.push(value);
      name = value;
    },
    // Pi returns void. Tests choose when the native events follow.
    sendUserMessage(content, options) {
      if (control.failSend) throw new Error("failed to send");
      sent.push(structuredClone({ content, options }));
    },
    sendMessage(message, options) { custom.push(structuredClone({ message, options })); },
  });
  let sequence = 0;
  return {
    calls, ctx, sent, custom, names, timers, hosts,
    get host() { return hosts.at(-1); },
    run(command) {
      const commandId = `c${++sequence}`;
      const frame = { type: "run", commandId, command: { sessionId: "exact-session", ...command } };
      this.host.child.stdout.emit("data", JSON.stringify(frame) + "\n");
      const done = this.host.frames.filter(frame => frame.type === "done" && frame.commandId === commandId);
      assert.equal(done.length, 1);
      return done[0].outcome;
    },
    send(text, operationId, extra = {}) {
      return this.run({ kind: "send", text, operationId, files: [], mode: "idle", ...extra });
    },
    emit: (event, payload = {}) => handlers.get(event)?.(payload, ctx),
    setUsage: value => { usage = value; },
    setReasoning: value => { reasoning = value; },
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  test("Pi uses the session manager before inherited values for hook stdin and command env", async () => {
    const env = { PI_SESSION_ID: "outer", PI_SESSION_FILE: "/sessions/outer.jsonl" };
    for (const [id, file, expectedId, expectedFile] of [
      ["child", "/sessions/child.jsonl", "child", "/sessions/child.jsonl"],
      // A nested --no-session child has its own ID and no file; never pair it with the outer file.
      ["ephemeral-child", undefined, "ephemeral-child", null],
      ["outer", undefined, "outer", "/sessions/outer.jsonl"],
      ["", undefined, "outer", "/sessions/outer.jsonl"],
    ]) {
      const f = fixture({ lifecycle: true }, { env });
      f.ctx.sessionManager = { getSessionId: () => id, getSessionFile: () => file };
      await f.emit("session_start");
      assert.deepEqual(f.calls.map(call => call.args[0]), ["__session-info", "__agent-hook"]);
      for (const { payload, options } of f.calls) {
        assert.equal(payload.session_id, expectedId);
        assert.equal(payload.transcript_path, expectedFile);
        assert.equal(options.env.PI_SESSION_ID, expectedId);
        assert.equal(options.env.PI_SESSION_FILE, expectedFile ?? "");
      }
    }
  });

  test("Pi reports exact native context even with lifecycle disabled and preserves AskHuman bash timeout", async () => {
    const f = fixture({ cli: true, lifecycle: false, stop: false });
    await f.emit("session_start");
    assert.equal(f.hosts.length, 0);
    const report = f.calls.at(-1);
    assert.deepEqual(Array.from(report.args), ["__session-info", "pi"]);
    assert.equal(report.payload.session_id, "exact-session");
    assert.equal(report.payload.cwd, "/project/a");
    assert.equal(report.payload.native_context.model, "native-model");
    assert.equal(report.payload.native_context.usage.tokens, 12345);
    assert.equal(report.options.env.PI_SESSION_ID, "exact-session");
    const ask = { toolName: "bash", input: { command: "cd /tmp && AskHuman -q test", timeout: 5 } };
    await f.emit("tool_call", ask); assert.equal(ask.input.timeout, 86400);
    const other = { toolName: "bash", input: { command: "echo test", timeout: 5 } };
    await f.emit("tool_call", other); assert.equal(other.input.timeout, 5);
    f.setUsage(undefined); await f.emit("session_compact");
    assert.equal(f.calls.at(-1).payload.native_context.usage, null);
    f.ctx.model = { id: "next-model" }; await f.emit("model_select");
    assert.equal(f.calls.at(-1).payload.native_context.model, "next-model");
    f.setReasoning("low"); await f.emit("thinking_level_select");
    assert.equal(f.calls.at(-1).payload.native_context.reasoning, "low");
  });

  test("Pi native reports follow the existing extension capabilities", async () => {
    const disabled = fixture({ cli: false, lifecycle: false, stop: false });
    await disabled.emit("session_start"); assert.equal(disabled.calls.length, 0);
    assert.equal(disabled.hosts.length, 0);
    const lifecycle = fixture({ cli: false, lifecycle: true, stop: false });
    await lifecycle.emit("session_start");
    await lifecycle.emit("session_shutdown");
    assert.deepEqual(lifecycle.calls.map(call => call.args[0]), ["__session-info", "__agent-hook", "__agent-hook"]);
  });


  test("Pi managed Stop continuation preserves the phone round until its actual result", async () => {
    const f = fixture({ lifecycle: true, stop: true }, { stopReply: { followup_message: "Continue the existing task" } });
    await f.emit("session_start");
    f.send("Continue", "phone-operation");
    await f.emit("agent_start");
    const original = f.calls.find(call => call.args[2] === "turn-start").payload.turn_id;
    const finished = { messages: [{ role: "assistant", stopReason: "stop", content: [] }] };
    await f.emit("agent_end", finished); await f.emit("agent_settled"); await new Promise(setImmediate);
    assert.equal(f.sent.at(-1).content, "Continue the existing task");
    await f.emit("input", { source: "extension", text: f.sent.at(-1).content });
    await f.emit("before_agent_start", { messageType: "user", prompt: f.sent.at(-1).content });
    await f.emit("agent_start");
    const starts = f.calls.filter(call => call.args[2] === "turn-start");
    assert.equal(starts[0].payload.control_operation_id, "phone-operation");
    assert.equal(starts[1].payload.control_operation_id, undefined);
    assert.equal(starts.length, 2); assert.equal(starts[1].payload.turn_id, original);
    assert.equal(f.calls.filter(call => call.args[2] === "turn-end").length, 0);
    await f.emit("agent_end", finished); await f.emit("agent_settled"); await new Promise(setImmediate);
    const result = f.calls.findLast(call => call.args[2] === "turn-end");
    assert.equal(result.payload.turn_id, original); assert.equal(result.payload.stop_reason, "stop");
    await f.emit("session_shutdown");
  });

  test("Pi error confirmation observes errors and supports control with full lifecycle disabled", async () => {
    const f = fixture({ lifecycle: false, stop: true, cli: true });
    await f.emit("session_start"); await f.emit("agent_start");
    const turn = f.calls.findLast(call => call.args[2] === "turn-start").payload.turn_id;
    await f.emit("agent_end", { messages: [{ role: "assistant", stopReason: "error", errorMessage: "selected model is at capacity", content: [] }] });
    await f.emit("agent_settled"); await new Promise(setImmediate);
    const result = f.calls.findLast(call => call.args[2] === "turn-end");
    assert.equal(result.payload.stop_reason, "error"); assert.equal(result.payload.turn_id, turn);
    assert.equal(result.payload.error_details, "selected model is at capacity");
    assert.equal(f.calls.filter(call => call.args[0] === "__stop-hook").length, 0);
    assert.equal(f.host.frames[0].type, "hello");
    await f.emit("session_shutdown");
  });

  test("Pi disables the push bridge and Stop continuation under external control", async () => {
    for (const hostControl of [
      { mode: "rpc" },
      { argv: ["node", "pi", "--mode", "rpc"] },
      { argv: ["node", "pi", "--mode=rpc"] },
      { argv: ["node", "pi"], env: { T3CODE_THREAD_ID: "thread-123" } },
    ]) {
      const f = fixture(
        { lifecycle: true, stop: true, cli: true },
        { ...hostControl, stopReply: { followup_message: "Keep going" } },
      );
      await f.emit("session_start");
      assert.equal(f.hosts.length, 0);
      assert.equal(f.timers.size, 0);
      await f.emit("agent_start");
      await f.emit("agent_end", { messages: [{ role: "assistant", stopReason: "stop", content: [{ type: "text", text: "Done" }] }] });
      await f.emit("agent_settled");
      await new Promise(setImmediate);
      // Does not invoke __stop-hook or sendUserMessage; reports turn-end directly.
      assert.equal(f.sent.length, 0);
      assert.equal(f.calls.filter(call => call.args[0] === "__stop-hook").length, 0);
      assert.equal(f.calls.filter(call => call.args[0] === "__agent-control").length, 0);
      assert.ok(f.calls.some(call => call.args[0] === "__agent-hook" && call.args[2] === "turn-end"));
      await f.emit("session_shutdown");
    }
  });
}
