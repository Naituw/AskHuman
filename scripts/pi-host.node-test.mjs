import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fixture } from "./pi-session-info.node-test.mjs";

const accepted = { ok: true, data: { accepted: true } };
const sessionId = "exact-session";
const events = f => f.host.frames.filter(frame => frame.type === "event");
const turn = f => f.calls.findLast(call => call.args[2] === "turn-start").payload;

test("Pi checks in once, accepts an idle send and attributes the later native start", async () => {
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  const { child, executable, args, options, frames } = f.host;
  assert.equal(executable, "/test/AskHuman");
  assert.deepEqual(args, ["__pi-host"]);
  assert.equal(options.env.PI_SESSION_ID, sessionId);
  const [hello] = frames;
  assert.match(hello.id, /^[a-f0-9-]+$/);
  assert.match(hello.generation, /^[a-f0-9-]+$/);
  assert.deepEqual(hello, { type: "hello", id: hello.id, generation: hello.generation, pid: 123, sessionId, idle: true, strictSteer: true });
  assert.equal(f.timers.size, 0);

  const command = { kind: "send", sessionId, operationId: "phone", text: "Continue", files: [], mode: "idle" };
  child.stdout.emit("data", '{"type":"welcome"}\n{"type":"ru');
  assert.equal(f.sent.length, 0);
  child.stdout.emit("data", `n","commandId":"c1","command":${JSON.stringify(command)}}\n`);
  assert.deepEqual(frames.at(-1), { type: "done", commandId: "c1", outcome: accepted });
  assert.deepEqual(f.sent, [{ content: "Continue", options: undefined }]);
  await new Promise(setImmediate);
  assert.deepEqual(events(f), []);
  await f.emit("input", { source: "extension", text: "Continue" });
  await f.emit("before_agent_start", { messageType: "user", prompt: "Continue" });
  await f.emit("agent_start");
  await f.emit("message_end", { message: { role: "user", content: "Continue", timestamp: Date.now() } });
  assert.deepEqual(events(f), ["delivered", "started"].map(status => ({ type: "event", sessionId, operationId: "phone", status })));
  assert.equal(turn(f).control_operation_id, "phone");
  assert.ok(turn(f).turn_id.startsWith(hello.generation + ":"));
  assert.deepEqual(frames.at(-1), { type: "state", sessionId, idle: false });
  await f.emit("agent_end", { messages: [{ role: "assistant", stopReason: "aborted", content: [] }] });
  await f.emit("agent_settled");
  assert.deepEqual(frames.at(-1), { type: "state", sessionId, idle: true });
  const end = f.calls.findLast(call => call.args[2] === "turn-end").payload;
  assert.equal(end.stop_reason, "aborted");
  assert.equal(end.turn_id, turn(f).turn_id);
  assert.ok(!f.calls.some(call => call.args[0] === "__agent-control"));
  await f.emit("session_shutdown");
  assert.equal(child.killed, true);
  assert.equal(f.timers.size, 0);
});

test("Pi rejects idle steers without sending or attributing the next turn", async () => {
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  const refusal = { ok: false, code: "notWorking", message: "Pi session is idle" };
  const senderAgent = { kind: "codex", sessionId: "origin" };
  assert.deepEqual(f.send("Continue", "human", { mode: "steer" }), refusal);
  assert.deepEqual(f.send("Continue", "agent", { mode: "steer", senderAgent }), refusal);
  f.ctx.hasPendingMessages = () => true;
  assert.deepEqual(f.send("Continue", "queued", { mode: "steer", noWake: true }), refusal);
  assert.deepEqual(f.sent, []);
  assert.deepEqual(f.custom, []);
  await f.emit("agent_start");
  assert.equal(turn(f).control_operation_id, undefined);
  assert.deepEqual(events(f), []);
  await f.emit("session_shutdown");
});

test("Pi delivers a no-wake human steer synchronously and tracks its custom operation", async () => {
  const f = fixture({ lifecycle: true });
  f.ctx.isIdle = () => false;
  await f.emit("session_start");
  assert.deepEqual(f.send("Keep going", "human", { mode: "steer", noWake: true }), accepted);
  assert.deepEqual(f.sent, []);
  const message = { customType: "askhuman-interject", content: "Keep going", display: true, details: { operationId: "human" } };
  assert.deepEqual(f.custom, [{ message, options: { deliverAs: "steer" } }]);
  await f.emit("message_end", { message: { role: "user", content: "Keep going" } });
  assert.deepEqual(events(f), []);
  await f.emit("message_end", { message: { role: "custom", ...message } });
  assert.deepEqual(events(f), [{ type: "event", sessionId, operationId: "human", status: "delivered" }]);
  await f.emit("session_shutdown");
});

test("Pi retains an idle operation across a void return even without an input hook", async () => {
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  assert.deepEqual(f.send("Continue", "op"), accepted);
  await new Promise(setImmediate);
  await f.emit("agent_start");
  assert.equal(turn(f).control_operation_id, "op");
  assert.deepEqual(events(f), [{ type: "event", sessionId, operationId: "op", status: "started" }]);
  await f.emit("agent_start");
  assert.equal(turn(f).control_operation_id, undefined);
  await f.emit("session_shutdown");
});

test("A manual prompt never inherits the id of a pending extension send", async () => {
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  assert.deepEqual(f.send("Continue", "op"), accepted);
  await f.emit("input", { source: "interactive", text: "Continue" });
  await f.emit("before_agent_start", { messageType: "user", prompt: "Continue" });
  await f.emit("agent_start");
  await f.emit("message_end", { message: { role: "user", content: "Continue" } });
  assert.equal(turn(f).control_operation_id, undefined);
  assert.deepEqual(events(f), []);
  await f.emit("session_shutdown");
});

for (const mode of ["idle", "steer"]) {
  test(`Pi delivers an image-only ${mode} without an empty caption`, async t => {
    const dir = mkdtempSync(join(tmpdir(), "pi-image-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const path = join(dir, "a.png");
    writeFileSync(path, Buffer.from([1, 2, 3]));
    const f = fixture({ lifecycle: true });
    f.ctx.isIdle = () => mode === "idle";
    await f.emit("session_start");
    const files = [{ path, name: "a.png", isImage: true }];
    assert.deepEqual(f.send("", "photo", { mode, files }), accepted);
    const content = [{ type: "image", data: "AQID", mimeType: "image/png" }];
    assert.deepEqual(f.sent, [{ content, options: mode === "idle" ? undefined : { deliverAs: "steer" } }]);
    assert.deepEqual(events(f), []);
    if (mode === "idle") {
      await f.emit("input", { source: "extension", text: "", images: content });
      await f.emit("before_agent_start", { messageType: "user", prompt: "", images: content });
      await f.emit("agent_start");
      assert.equal(turn(f).control_operation_id, "photo");
    }
    await f.emit("message_end", { message: { role: "user", content } });
    const statuses = mode === "idle" ? ["delivered", "started"] : ["delivered"];
    assert.deepEqual(events(f), statuses.map(status => ({ type: "event", sessionId, operationId: "photo", status })));
    await f.emit("session_shutdown");
  });
}

test("Pi correlates distinct image-only sends by image content", async t => {
  const dir = mkdtempSync(join(tmpdir(), "pi-images-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const firstPath = join(dir, "first.png");
  const secondPath = join(dir, "second.png");
  writeFileSync(firstPath, Buffer.from([1, 2, 3]));
  writeFileSync(secondPath, Buffer.from([4, 5, 6]));
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  assert.deepEqual(f.send("", "img-1", { mode: "idle", files: [{ path: firstPath, name: "first.png", isImage: true }] }), accepted);
  assert.deepEqual(f.send("", "img-2", { mode: "idle", files: [{ path: secondPath, name: "second.png", isImage: true }] }), accepted);
  const secondImage = [{ type: "image", data: Buffer.from([4, 5, 6]).toString("base64"), mimeType: "image/png" }];
  await f.emit("before_agent_start", { messageType: "user", prompt: "", images: secondImage });
  await f.emit("agent_start");
  assert.equal(turn(f).control_operation_id, "img-2");

  f.ctx.isIdle = () => false;
  assert.deepEqual(f.send("", "steer-1", { mode: "steer", files: [{ path: firstPath, name: "first.png", isImage: true }] }), accepted);
  assert.deepEqual(f.send("", "steer-2", { mode: "steer", files: [{ path: secondPath, name: "second.png", isImage: true }] }), accepted);
  await f.emit("message_end", { message: { role: "user", content: secondImage } });
  assert.deepEqual(events(f), [
    { type: "event", sessionId, operationId: "img-2", status: "started" },
    { type: "event", sessionId, operationId: "steer-2", status: "delivered" },
  ]);
  await f.emit("session_shutdown");
});

test("Pi steers a file path without leading blank lines", async () => {
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  f.ctx.isIdle = () => false;
  const files = [{ path: "/tmp/a.txt", name: "a.txt", isImage: false }];
  assert.deepEqual(f.send("", "file", { mode: "steer", files }), accepted);
  const content = "User attachments (read the files as needed):\n- a.txt: /tmp/a.txt";
  assert.deepEqual(f.sent, [{ content, options: { deliverAs: "steer" } }]);
  await f.emit("message_end", { message: { role: "user", content } });
  assert.deepEqual(events(f), [{ type: "event", sessionId, operationId: "file", status: "delivered" }]);
  await f.emit("session_shutdown");
});

test("Pi rejects blank messages without files", async () => {
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  for (const text of ["", "  "]) {
    assert.deepEqual(f.send(text, "empty"), { ok: false, code: "invalid", message: "Empty Pi message" });
  }
  assert.deepEqual(f.sent, []);
  await f.emit("session_shutdown");
});

test("Pi steers while busy with caption first, native images and other paths in the text", async t => {
  const dir = mkdtempSync(join(tmpdir(), "pi-files-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const f = fixture({ lifecycle: true });
  await f.emit("session_start");
  f.ctx.isIdle = () => false;
  const files = ["PNG", "jpeg", "jpg", "webp", "gif", "txt"].map(ext => {
    const name = "photo." + ext;
    const path = join(dir, name);
    writeFileSync(path, Buffer.from([1, 2, 3]));
    return { path, name, isImage: ext !== "txt", size: 3 };
  });
  assert.deepEqual(f.send("Please review", "photos", { mode: "steer", files }), accepted);
  const text = `Please review\n\nUser attachments (read the files as needed):\n- photo.txt: ${files.at(-1).path}`;
  assert.deepEqual(f.sent[0], {
    content: [
      { type: "text", text },
      ...["png", "jpeg", "jpeg", "webp", "gif"].map(type => ({ type: "image", data: "AQID", mimeType: "image/" + type })),
    ],
    options: { deliverAs: "steer" },
  });
  await f.emit("message_end", { message: { role: "user", content: f.sent[0].content, timestamp: 1 } });
  await f.emit("message_end", { message: { role: "user", content: "unrelated" } });
  assert.deepEqual(events(f), []);
  await f.emit("message_end", { message: { role: "user", content: f.sent[0].content, timestamp: Date.now() } });
  assert.deepEqual(events(f), [{ type: "event", sessionId, operationId: "photos", status: "delivered" }]);
  f.ctx.isIdle = () => true;
  f.ctx.hasPendingMessages = () => true;
  assert.deepEqual(f.send("Later", "queued"), accepted);
  assert.deepEqual(f.sent.at(-1).options, { deliverAs: "steer" });
  await f.emit("input", { source: "extension", text: "Later", streamingBehavior: "steer" });
  await f.emit("message_end", { message: { role: "user", content: "Later" } });
  await f.emit("agent_start");
  assert.equal(turn(f).control_operation_id, undefined);
  assert.deepEqual(events(f).map(e => e.operationId), ["photos", "queued"]);
  await f.emit("session_shutdown");
});

test("Pi custom messages carry agent identity and match by operation even when text repeats", async () => {
  const f = fixture({ lifecycle: true });
  f.ctx.isIdle = () => false;
  await f.emit("session_start");
  const senderAgent = { kind: "codex", sessionId: "123456789", title: "Build" };
  const text = "[Message from Agent codex:12345678 (Build)]\nReady";
  assert.deepEqual(f.send(text, "one", { mode: "steer", senderAgent }), accepted);
  assert.deepEqual(f.send("Ready", "two", { senderAgent }), accepted);
  assert.deepEqual(f.sent, []);
  assert.deepEqual(f.custom[0].options, { deliverAs: "steer" });
  assert.equal(f.custom[0].message.content, text);
  assert.deepEqual(f.custom[1], {
    message: { customType: "askhuman-agent-message", content: text, display: true, details: { sender: senderAgent, operationId: "two" } },
    options: { triggerTurn: true, deliverAs: "steer" },
  });
  await f.emit("input", { source: "interactive", text });
  assert.deepEqual(events(f), []);
  for (const { message } of f.custom.reverse()) await f.emit("message_end", { message: { role: "custom", ...message } });
  assert.deepEqual(events(f).map(e => [e.operationId, e.status]), [["two", "delivered"], ["one", "delivered"]]);
  await f.emit("session_shutdown");
});

test("Pi protects manual names and applies only verified changes without sending a message", async () => {
  for (const [name, previous, status, writes] of [
    [undefined, null, "applied", ["Next"]],
    ["First", "First", "applied", ["Next"]],
    ["Next", "Next", "applied", []],
    ["Personal", "First", "protected", []],
    ["Next", null, "protected", []],
  ]) {
    const f = fixture({ lifecycle: true }, { name });
    f.ctx.isIdle = () => false;
    await f.emit("session_start");
    assert.deepEqual(f.run({ kind: "rename", title: "Next", previous }),
      { ok: true, data: status === "protected" ? { status, name } : { status } });
    assert.deepEqual(f.names, writes);
    assert.deepEqual(f.sent, []);
    assert.deepEqual(events(f), []);
    await f.emit("session_shutdown");
  }
});

test("A failed rename cannot consume an operation, and a failed send cannot own a later turn", async () => {
  const f = fixture({ lifecycle: true }, { failRename: true });
  await f.emit("session_start");
  assert.equal(f.run({ kind: "rename", title: "Next" }).ok, false);
  assert.equal(f.send("wrong session", "bad", { sessionId: "other" }).code, "sessionNotFound");
  assert.deepEqual(f.send("Continue", "op"), accepted);
  assert.equal(f.sent.length, 1);
  await f.emit("session_shutdown");

  const failed = fixture({ lifecycle: true }, { failSend: true });
  await failed.emit("session_start");
  assert.equal(failed.send("Continue", "failed").code, "unknown");
  await failed.emit("agent_start");
  assert.equal(turn(failed).control_operation_id, undefined);
  await failed.emit("session_shutdown");
});

test("Pi reconnects with backoff, keeps hook fallback and never replays on switch or shutdown", async () => {
  const f = fixture({ lifecycle: true }, { activity: { block: true, reason: "Interjection" } });
  await f.emit("session_start");
  const first = f.host;
  f.send("Continue", "original");
  for (const wait of [1000, 2000, 4000, 8000, 10000, 10000]) {
    f.host.child.emit("close", 1);
    const result = await f.emit("tool_call", { toolName: "bash", input: { command: "pwd" } });
    assert.equal(result.block, true);
    assert.equal(result.reason, "Interjection");
    assert.equal(f.timers.size, 1);
    const [[id, timer]] = f.timers;
    assert.equal(timer.ms, wait);
    f.timers.delete(id);
    timer.fn();
    assert.equal(f.host.frames[0].generation, first.frames[0].generation);
    assert.notEqual(f.host.frames[0].id, first.frames[0].id);
  }
  const old = f.host;
  f.ctx.sessionManager.getSessionId = () => "new-session";
  await f.emit("session_start", { reason: "resume" });
  assert.equal(old.child.killed, true);
  assert.equal(f.host.frames[0].sessionId, "new-session");
  assert.notEqual(f.host.frames[0].generation, first.frames[0].generation);
  old.child.stdout.emit("data", '{"type":"run","commandId":"late","command":{"kind":"send","sessionId":"new-session","text":"old","files":[]}}\n');
  assert.equal(f.sent.length, 1);
  await f.emit("agent_start");
  assert.equal(turn(f).control_operation_id, undefined);
  f.host.child.emit("close", 1);
  await f.emit("session_shutdown", { reason: "reload" });
  assert.equal(f.timers.size, 0);
});
