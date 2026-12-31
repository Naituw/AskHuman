import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import NewTaskForm from "./NewTaskForm.vue";

type Request = {
  op: string;
  opId: string;
  generation: number;
  operation: { kind: string; body: { clientMsgId: string; files?: string[] } };
};

const api = vi.hoisted(() => ({
  launch: vi.fn(),
  status: vi.fn(),
  init: vi.fn(),
  send: vi.fn<(request: Request) => Promise<void>>(),
  upload: vi.fn(),
  handlers: new Set<(event: unknown) => void>(),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => ["/docs/spec.md"] }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: async () =>
    ["codex", "cursor", "antigravity", "dsh", "claude", "pi", "grok"].map((kind) => ({
      kind, label: kind, ready: true, binaryReady: true, integrationReady: true,
      lifecycleReady: true, integrationMode: "mcp", launchSupported: true,
    })),
  codexLaunchStatus: api.status,
  cursorLaunchStatus: api.status,
  antigravityLaunchStatus: api.status,
  dshLaunchStatus: api.status,
  newTaskInit: api.init,
  newTaskLaunch: api.launch,
  newTaskOptions: async (kind: string) => ({
    listed: true, speedControl: kind === "codex", maxControl: kind === "cursor",
    default: { efforts: ["high"], maxRequired: false },
    models: [{ id: "small", label: "Small", efforts: ["high"], maxRequired: false }],
  }),
  newTaskSkills: async () => ({
    skills: [{ name: "review", scope: "user" }], deliveryMode: "nativeMulti", truncated: false,
  }),
  newTaskProjects: async () => [],
  newTaskProjectsRefreshed: async () => [],
  projectKeyOf: async (path: string) => path,
  todosList: async () => [{ id: "todo1", text: "Check logs", attachments: [] }],
  sessionMarksLoad: async () => sessionMarks.value,
  sessionMarksRemoteLoad: async () => ({}),
}));
vi.mock("../../lib/desktopV7", async (original) => ({
  ...(await original<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: async () => ({
    send: api.send,
    uploadFiles: api.upload,
    onEvent(handler: (event: unknown) => void) {
      api.handlers.add(handler);
      return () => api.handlers.delete(handler);
    },
    close: () => {},
  }),
}));

const workspace = "/work/app";
const since = 1_700_000_000;
const catalog = {
  enabled: true, permissionMode: "agentDefault", attachmentsSupported: true,
  workspaces: [{ id: "ws", label: "App", path: workspace }],
  agents: [
    { kind: "claude", label: "claude", ready: true, markPreset: true },
    { kind: "codex", label: "codex", ready: true, markPreset: false },
    { kind: "cursor", label: "cursor", ready: true },
  ],
};

function deliver({ opId, generation }: Request, result: object) {
  for (const handler of api.handlers) handler({ hostId: "mac-2", opId, generation, ...result });
}
function requests(kind: string) {
  return api.send.mock.calls.map(([request]) => request)
    .filter((request) => request.op === "targetTask" && request.operation.kind === kind);
}
async function reply(result: string | object) {
  const creates = requests("create");
  deliver(creates[creates.length - 1], typeof result === "string"
    ? { event: "operationError", error: result }
    : { event: "targetTaskResult", body: result });
  await flushPromises();
}

let w: VueWrapper<InstanceType<typeof NewTaskForm>>;
const onLaunched = vi.fn();
const originalLocale = i18n.global.locale.value;
const scroll = HTMLElement.prototype.scrollIntoView;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  vi.setSystemTime(since * 1000);
  localStorage.clear();
  resetSessionMarksForTest();
  i18n.global.locale.value = "en";
  HTMLElement.prototype.scrollIntoView = vi.fn();
  api.launch.mockResolvedValue(undefined);
  api.status.mockResolvedValue({ preference: "desktop", target: "desktop", integrated: true });
  api.init.mockResolvedValue({ permissionPrompt: "agent-default", popupSubmitKey: "cmdEnter" });
  api.send.mockImplementation(async (request) => {
    if (request.op !== "targetTask" || request.operation.kind === "create") return;
    const body = request.operation.kind === "options" ? catalog
      : request.operation.kind === "todos" ? { workspaceId: "ws", todos: [], overflow: 0 }
      : { status: "ok", skills: [], deliveryMode: "nativeMulti" };
    deliver(request, { event: "targetTaskResult", body });
  });
});
afterEach(() => {
  w?.unmount();
  api.handlers.clear();
  if (scroll) HTMLElement.prototype.scrollIntoView = scroll;
  else Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  i18n.global.locale.value = originalLocale;
  vi.useRealTimers();
  vi.resetAllMocks();
  vi.restoreAllMocks();
  localStorage.clear();
  resetSessionMarksForTest();
});

const id = (name: string) => `[data-testid="nt-${name}"]`;
const visible = (name: string) => w.find(id(name)).exists();
const task = (value: string) => w.get("#nt-input").setValue(value);
async function click(selector: string) {
  await w.get(selector).trigger("click");
  await flushPromises();
}
async function choose(kind: string) {
  const row = w.findAll(".nt-agent").find((el) => el.get(".nt-agent-name").text() === kind)!;
  await row.trigger("click");
  await flushPromises();
}
async function form(kind: string, { remote = false, project = workspace, matched = false, text = "Task" } = {}) {
  w = mount(NewTaskForm, {
    attachTo: document.body,
    props: {
      sheetMode: true, trackSessionMatch: true, launchMatchedKey: matched ? "codex:s1" : null, onLaunched,
      ...(remote ? { initialHost: "mac-2", initialProject: "ws" } : { lockProject: project }),
    },
    global: { plugins: [i18n] },
  });
  await flushPromises();
  await choose(kind);
  if (text) await task(text);
}
async function launch() {
  expect(w.get(".nt-btn-launch").attributes("disabled")).toBeUndefined();
  await click(".nt-btn-launch");
}
async function label(value: string) {
  if (!visible("mark")) await click(id("mark-pill"));
  await w.get(".smf-lbl input").setValue(value);
}
async function skill() {
  await click(".nt-add-skill");
  document.querySelector<HTMLButtonElement>(".skill-option")!.click();
  await flushPromises();
  expect(w.get(".nt-skill-chip").text()).toContain("review");
}
async function setting(selector: string) {
  await click(id("model-pill"));
  await click(selector);
}
function guard(value: boolean) {
  const events = w.emitted("draftGuardChange")!;
  expect(events[events.length - 1]).toEqual([value]);
}
function steps(...states: string[]) {
  expect(w.findAll("[data-step-id]").map((el) =>
    [el.attributes("data-step-id"), el.attributes("data-step-state")].join(" "))).toEqual(states);
}
function route(title: string) {
  expect(w.get("[data-step-id=create] .ntc-prog-label").text()).toBe(i18n.global.t("newTask.progress." + title));
}

describe("local create receipts", () => {
  const legacyId = "10000000-0000-4000-8000-000000000001";
  function seed(kind: string, ...extra: unknown[]) {
    const key = JSON.stringify([workspace, "Task", "agent-default", undefined, undefined, undefined, ...extra]);
    localStorage.setItem(kind + "-desktop-pending-create", JSON.stringify({ key, id: legacyId }));
  }
  async function failAndClose() {
    api.launch.mockRejectedValueOnce(new Error("Response lost"));
    await launch();
    expect(visible("progress-err")).toBe(true);
    const { operationId } = api.launch.mock.calls[0][0];
    expect(operationId).toBeTruthy();
    w.unmount();
    return operationId;
  }

  it.each(["codex", "cursor", "antigravity", "dsh"])("recovers %s across remount only until success", async (kind) => {
    await form(kind);
    const operationId = await failAndClose();
    const key = kind + "-desktop-pending-create";
    expect(JSON.parse(localStorage.getItem(key)!)).toMatchObject({ id: operationId });
    await form(kind);
    await launch();
    expect(api.launch.mock.calls[1][0]).toMatchObject({ kind, operationId });
    expect(localStorage.getItem(key)).toBeNull();
    w.unmount();
    await form(kind);
    await launch();
    expect(api.launch.mock.calls[2][0].operationId).not.toBe(operationId);
  });

  it("inherits the speed of a six-field Codex receipt", async () => {
    seed("codex");
    await form("codex");
    expect(visible("legacy-retry")).toBe(true);
    await launch();
    expect(api.launch.mock.calls[0][0]).toMatchObject({ operationId: legacyId, speed: undefined });
  });
  it.each(["skill", "effort"])("disqualifies legacy Codex after adding a %s", async (change) => {
    seed("codex");
    await form("codex");
    expect(visible("legacy-retry")).toBe(true);
    if (change === "skill") await skill();
    else await setting("[data-effort-id=high]");
    expect(visible("legacy-retry")).toBe(false);
    await launch();
    const payload = api.launch.mock.calls[0][0];
    expect(payload.operationId).not.toBe(legacyId);
    expect(payload).toMatchObject({
      operationId: expect.any(String), speed: "standard",
      ...(change === "skill" ? { skills: ["review"] } : { effort: "high" }),
    });
  });
  it("recovers Cursor's legacy model and Max tuple", async () => {
    seed("cursor", "small", true);
    await form("cursor");
    await setting("[data-model-id=small]");
    await click(".nt-allow-max");
    await launch();
    expect(api.launch.mock.calls[0][0]).toMatchObject({ operationId: legacyId, model: "small", allowMax: true });
  });
  it("ignores malformed receipt JSON", async () => {
    localStorage.setItem("codex-desktop-pending-create", "{");
    await form("codex");
    await launch();
    expect(api.launch.mock.calls[0][0].operationId).toBeTruthy();
    expect(localStorage.getItem("codex-desktop-pending-create")).toBeNull();
  });

  it.each([
    ["permission", "yolo"], ["model", "small"], ["effort", "high"],
    ["allowMax", true], ["workspace", "/work/other"],
  ] as const)("rotates the receipt when %s changes", async (field, value) => {
    const kind = field === "allowMax" ? "cursor" : "codex";
    await form(kind);
    const original = await failAndClose();
    if (field === "permission") api.init.mockResolvedValue({ permissionPrompt: "yolo" });
    await form(kind, { project: field === "workspace" ? value : workspace });
    if (field === "model") await setting("[data-model-id=small]");
    if (field === "effort") await setting("[data-effort-id=high]");
    if (field === "allowMax") await setting(".nt-allow-max");
    await launch();
    const second = api.launch.mock.calls[1][0];
    expect(second[field]).toBe(value);
    expect(second.operationId).not.toBe(original);
  });

  it.each(["abc", "def"])("compares equal-length pastes by content (abc then %s)", async (data) => {
    async function paste(data: string) {
      const file = new File([data], "screen.png", { type: "image/png" });
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "clipboardData", {
        value: { items: [{ kind: "file", type: file.type, getAsFile: () => file }] },
      });
      w.get(".ntc-composer").element.dispatchEvent(event);
      await vi.waitFor(() => expect(w.find(".thumb").exists()).toBe(true));
    }
    await form("codex");
    await paste("abc");
    const original = await failAndClose();
    await form("codex");
    await paste(data);
    await launch();
    const [first, second] = api.launch.mock.calls.map(([req]) => req.pastedImages[0]);
    expect(second.data).toHaveLength(first.data.length);
    const next = api.launch.mock.calls[1][0].operationId;
    if (data === "abc") expect(next).toBe(original);
    else {
      expect(second.data).not.toBe(first.data);
      expect(next).not.toBe(original);
    }
  });
});

describe("remote create identity and progress", () => {
  it.each(["retry", "edit"])("handles uploaded files and tracking time on %s after timeout", async (action) => {
    api.upload.mockResolvedValueOnce(["file-1"]).mockResolvedValueOnce(["file-2"]);
    await form("claude", { remote: true });
    await click(id("attach-btn"));
    await launch();
    const first = requests("create")[0];
    const { clientMsgId } = first.operation.body;
    expect(clientMsgId).toBeTruthy();
    expect(first.operation.body.files).toEqual(["file-1"]);
    expect(api.upload).toHaveBeenCalledTimes(1);
    expect(api.upload).toHaveBeenCalledWith("mac-2", { taskId: clientMsgId }, ["/docs/spec.md"], []);
    expect(w.emitted("launchStart")).toEqual([[false]]);
    guard(false);

    await reply("timeout");
    expect(w.get(id("progress-err")).text()).toContain(i18n.global.t("newTask.progress.unknownTitle"));
    expect(visible("progress-retry")).toBe(true);
    expect(visible("progress-edit")).toBe(true);
    guard(true);
    await vi.advanceTimersByTimeAsync(12_000);
    await click(id("progress-" + action));
    const retry = action === "retry";
    if (!retry) {
      expect(w.get(".rf-name").text()).toBe("spec.md");
      await task("Edited");
      await launch();
    }
    expect(w.emitted("launchStart")).toEqual([[false], [retry]]);
    const second = requests("create")[1];
    expect(second.opId).not.toBe(first.opId);
    const body = second.operation.body;
    expect(api.upload).toHaveBeenCalledTimes(retry ? 1 : 2);
    if (retry) expect(body).toEqual(first.operation.body);
    else {
      expect(body.clientMsgId).not.toBe(clientMsgId);
      expect(body).toMatchObject({ text: "Edited", files: ["file-2"] });
      expect(api.upload).toHaveBeenLastCalledWith("mac-2", { taskId: body.clientMsgId }, ["/docs/spec.md"], []);
    }
    expect(w.emitted("launchTracking")).toBeUndefined();
    await reply({ stage: "launched" });
    expect(w.emitted("launchTracking")).toEqual([[expect.objectContaining({
      hostId: "mac-2", opId: body.clientMsgId, sinceSecs: retry ? since : since + 12,
    })]]);
  });

  it.each(["failed", "peerOffline"])("retries with the appropriate create identity after %s", async (error) => {
    await form("claude", { remote: true });
    await launch();
    const original = requests("create")[0].operation.body.clientMsgId;
    await reply(error === "failed" ? { stage: "failed", reason: "Rejected" } : error);
    expect(w.get(id("progress-err")).text()).toContain(i18n.global.t("newTask.progress.failedTitle"));
    guard(true);
    await click(id("progress-retry"));
    const next = requests("create")[1].operation.body.clientMsgId;
    expect(w.emitted("launchStart")).toEqual([[false], [error === "peerOffline"]]);
    if (error === "failed") expect(next).not.toBe(original);
    else expect(next).toBe(original);
  });

  it.each(["unmatched", "timeout", "watching"])("orders send, create and wait before %s", async (end) => {
    await form("codex", { remote: true });
    await launch();
    steps("send running", "create waiting", "wait waiting");
    route("routeGeneric");
    await reply({ stage: "accepted", launchTarget: "desktop" });
    steps("send done", "create running", "wait waiting");
    route("routeCodexDesktop");
    await reply({ stage: "launching", launchTarget: "desktop" });
    steps("send done", "create running", "wait waiting");
    expect(w.emitted("launchTracking")).toBeUndefined();
    await reply({ stage: "launched" });
    steps("send done", "create done", "wait running");
    expect(w.emitted("launchTracking")).toHaveLength(1);
    await reply({ stage: "launched" });
    expect(w.emitted("launchTracking")).toHaveLength(1);
    await reply(end === "timeout" ? end : { stage: end, agentKey: end === "watching" ? "codex:s1" : null });
    if (end === "watching") {
      steps("send done", "create done", "wait done");
      expect(visible("progress-ok")).toBe(true);
      await vi.advanceTimersByTimeAsync(500);
      expect(w.emitted("launched")).toEqual([["mac-2", "codex:s1", requests("create")[0].operation.body.clientMsgId, workspace]]);
    } else {
      steps("send done", "create done", "wait failed");
      expect(visible("progress-unmatched")).toBe(true);
      expect(visible("progress-err")).toBe(false);
    }
    guard(false);
  });

  it.each(["create", "upload"])("refreshes the catalog and requires Edit on workspaceExpired during %s", async (phase) => {
    await form("claude", { remote: true });
    const reads = requests("options").length;
    if (phase === "upload") {
      api.upload.mockRejectedValueOnce(new Error("workspaceExpired"));
      await click(id("attach-btn"));
    }
    await launch();
    if (phase === "create") await reply({ stage: "failed", reason: "workspaceExpired" });
    else expect(requests("create")).toHaveLength(0);
    expect(requests("options")).toHaveLength(reads + 1);
    expect(visible("progress-err")).toBe(true);
    expect(visible("progress-retry")).toBe(false);
    expect(visible("progress-edit")).toBe(true);
    guard(true);
    await click(id("progress-edit"));
    expect(w.get<HTMLTextAreaElement>("#nt-input").element.value).toBe("Task");
    if (phase === "upload") expect(w.get(".rf-name").text()).toBe("spec.md");
  });
});

describe("local progress and handoff", () => {
  it.each([
    ["codex", "terminal", "routeTerminal"],
    ["codex", "desktop", "routeCodexDesktop"],
    ["cursor", "desktop", "routeCursorAgents"],
    ["antigravity", "desktop", "routeAntigravityApp"],
    ["dsh", "desktop", "routeConnectedHarness"],
    ["dsh", "terminal", "routeConnectedHarness"],
  ])("reports the %s %s route before waiting for the session", async (kind, target, title) => {
    api.status.mockResolvedValue({ preference: "desktop", target, integrated: true });
    let finish!: () => void;
    api.launch.mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }));
    await form(kind);
    guard(true);
    await launch();
    guard(false);
    steps("create running", "wait waiting");
    route(title);
    expect(w.emitted("launchTracking")).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1000);
    finish();
    await flushPromises();
    steps("create done", "wait running");
    expect(w.get("[data-step-id=create] .ntc-prog-time").text()).toBe("1.0s");
    expect(w.emitted("launchTracking")).toEqual([[{
      hostId: "local", projectPath: workspace, agentKind: kind, agentKey: null,
      opId: api.launch.mock.calls[0][0].operationId, sinceSecs: since,
    }]]);
  });

  it.each([true, false])("hands off once after exactly 500ms (already matched = %s)", async (matched) => {
    await form("codex", { matched });
    await launch();
    if (!matched) await w.setProps({ launchMatchedKey: "codex:s1" });
    steps("create done", "wait done");
    expect(visible("progress-ok")).toBe(true);
    guard(false);
    await vi.advanceTimersByTimeAsync(499);
    expect(w.emitted("launched")).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1);
    expect(w.emitted("launched")).toEqual([["local", null, api.launch.mock.calls[0][0].operationId, workspace]]);
    expect(onLaunched).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(w.emitted("launched")).toHaveLength(1);
    expect(visible("progress-ok")).toBe(true);
  });

  it.each(["unmount", "applyPreselect"])("cancels pending handoff on %s", async (action) => {
    await form("codex", { matched: true });
    await launch();
    expect(visible("progress-ok")).toBe(true);
    await vi.advanceTimersByTimeAsync(250);
    if (action === "unmount") w.unmount();
    else await w.vm.applyPreselect(workspace, null);
    await vi.advanceTimersByTimeAsync(250);
    expect(onLaunched).not.toHaveBeenCalled();
  });

  it("waits exactly 60 seconds for a local match", async () => {
    await form("codex");
    await launch();
    await vi.advanceTimersByTimeAsync(59_999);
    steps("create done", "wait running");
    expect(visible("progress-unmatched")).toBe(false);
    await vi.advanceTimersByTimeAsync(1);
    steps("create done", "wait failed");
    expect(visible("progress-unmatched")).toBe(true);
    guard(false);
    expect(w.emitted("launched")).toBeUndefined();
  });
});

it.each(["text", "todo", "skill", "mark", "attachment"])("guards a compose draft containing only %s", async (source) => {
  await form("codex", { text: "" });
  guard(false);
  if (source === "text") await task("Draft");
  if (source === "todo") await click("[data-todo-id=todo1]");
  if (source === "skill") await skill();
  if (source === "mark") {
    await choose("claude");
    await label("Draft");
  }
  if (source === "attachment") await click(id("attach-btn"));
  guard(true);
});

describe("launch mark eligibility", () => {
  it.each([
    ["codex", "terminal", true],
    ["codex", "desktop", false],
    ["cursor", "terminal", true],
    ["cursor", "desktop", false],
    ["antigravity", "terminal", true],
    ["antigravity", "desktop", false],
    ["dsh", "desktop", false],
    ["dsh", "terminal", false],
    ["claude", "terminal", true],
    ["pi", "terminal", true],
    ["grok", "terminal", true],
  ] as const)("%s on %s allows a launch mark = %s", async (kind, target, allowed) => {
    api.status.mockResolvedValue({ preference: "desktop", target, integrated: true });
    // Carry a real draft into the hidden routes to check the submitted payload too.
    await form(allowed ? kind : "claude");
    await label("Review");
    if (!allowed) await choose(kind);
    expect(visible("mark-pill")).toBe(allowed);
    expect(w.find(".ntc-mark-chip").exists()).toBe(allowed);
    await launch();
    const payload = api.launch.mock.calls[0][0];
    expect(payload.kind).toBe(kind);
    if (allowed) expect(payload.mark).toMatchObject({ label: "Review", color: "red" });
    else expect(payload).not.toHaveProperty("mark");
  });

  it("sends the draft when the remote agent advertises markPreset", async () => {
    await form("claude", { remote: true });
    await label("Review");
    await launch();
    expect(requests("create")[0].operation.body).toMatchObject({
      agentKind: "claude", mark: { color: "red", label: "Review" },
    });
  });

  it.each([["codex", "false"], ["cursor", "omitted"]])("isolates an invalid draft on %s (markPreset %s)", async (kind) => {
    await form("claude", { remote: true });
    const invalid = "Label too long";
    await label(invalid);
    expect(w.get(".ntc-mark-chip").text()).toContain(invalid);
    expect(w.get(".nt-btn-launch").attributes("disabled")).toBeDefined();
    await choose(kind);
    expect(visible("mark-pill")).toBe(false);
    expect(w.find(".ntc-mark-chip").exists()).toBe(false);
    expect(w.get(".nt-btn-launch").attributes("disabled")).toBeUndefined();
    await choose("claude");
    expect(visible("mark-pill")).toBe(true);
    expect(w.get(".ntc-mark-chip").text()).toContain(invalid);
    expect(w.get(".nt-btn-launch").attributes("disabled")).toBeDefined();
    await choose(kind);
    await launch();
    const body = requests("create")[0].operation.body;
    expect(body).toMatchObject({ agentKind: kind });
    expect(body).not.toHaveProperty("mark");
  });

  it("freezes automatic color until erasure or preselection", async () => {
    const color = () => w.get('.smf-color[aria-pressed="true"]').attributes("aria-label");
    await form("claude");
    await label("Draft");
    expect(color()).toBe("Red");
    sessionMarks.value = { "claude:s2": { label: "Other", glyph: "", color: "red", updatedAtMs: 1 } };
    await flushPromises();
    expect(color()).toBe("Red");

    await label("");
    expect(w.find(".ntc-mark-chip").exists()).toBe(false);
    await label("Again");
    expect(color()).toBe("Orange");
    sessionMarks.value = {};
    await flushPromises();
    expect(color()).toBe("Orange");

    await w.vm.applyPreselect(workspace, null);
    await flushPromises();
    expect(w.find(".ntc-mark-chip").exists()).toBe(false);
    guard(false);
    await label("Fresh");
    expect(color()).toBe("Red");
    await task("Task");
    await launch();
    expect(api.launch.mock.calls[0][0].mark).toMatchObject({ label: "Fresh", color: "red" });
  });
});
