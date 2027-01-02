import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import { i18n } from "../../i18n";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  newTaskInit: vi.fn(async () => ({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" })),
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionEditMark: vi.fn(),
}));

const connect = vi.hoisted(() => vi.fn());
vi.mock("../../lib/desktopV7", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: connect,
}));

type Request = {
  opId: string;
  generation: number;
  targetHost: string;
  operation: { kind: string };
};

function makeClient() {
  // Retain the callback so tests can deliver an event already queued before off().
  let handler: (event: unknown) => void;
  const off = vi.fn();
  async function result({ opId, generation }: Request, body: object) {
    handler({ event: "targetTaskResult", opId, generation, body });
    await flushPromises();
  }
  const send = vi.fn(async (request: Request) => {
    if (request.operation?.kind === "todos") {
      await result(request, { workspaceId: "w1", todos: [], overflow: 0 });
    }
  });
  const requests = (kind: string) =>
    send.mock.calls.map(([req]) => req).filter(req => req.operation?.kind === kind);
  return {
    send, off, close: vi.fn(), uploadFiles: vi.fn(async () => []),
    onEvent(callback: typeof handler) {
      handler = callback;
      return off;
    },
    requests, result,
    async error({ opId }: Request, error: string) {
      handler({ event: "operationError", opId, error });
      await flushPromises();
    },
  };
}

const catalog = {
  enabled: true,
  permissionMode: "agentDefault",
  workspaces: [{ id: "w1", label: "App", path: "/work/app" }],
  agents: [{ kind: "claude", label: "Claude", ready: true, models: [{ id: "first", label: "First" }] }],
};
const matched = { stage: "launched", agentKey: "claude:s9" };
const unknown = '[data-testid="nt-launch-unknown"]';
const ok = '[data-testid="nt-progress-ok"]';
const advance = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const wrappers = new Set<VueWrapper>();

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  let id = 0;
  vi.spyOn(crypto, "randomUUID").mockImplementation(() =>
    `00000000-0000-4000-8000-${String(++id).padStart(12, "0")}`);
  localStorage.clear();
  resetSessionMarksForTest();
  i18n.global.locale.value = "en";
});

afterEach(async () => {
  for (const wrapper of wrappers) wrapper.unmount();
  wrappers.clear();
  await flushPromises();
  resetSessionMarksForTest();
  connect.mockReset();
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

async function form(tracked = false) {
  const client = makeClient();
  connect.mockResolvedValueOnce(client);
  const w = mount(NewTaskForm, {
    props: { initialHost: "mac-a", sheetMode: tracked, trackSessionMatch: tracked },
    global: { plugins: [i18n], stubs: { teleport: true } },
  });
  wrappers.add(w);
  await flushPromises();
  return { w, client };
}

type Setup = { tracked?: boolean; pendingSkills?: boolean };

async function ready({ tracked = false, pendingSkills = false }: Setup = {}) {
  const { w, client } = await form(tracked);
  await client.result(client.requests("options")[0], catalog);
  const [skills] = client.requests("skills");
  if (!pendingSkills) await client.result(skills, { status: "ok", skills: [], deliveryMode: "nativeMulti" });
  await w.get("textarea").setValue("Task");
  return { w, client, skills };
}

async function start(options?: Setup) {
  const { w, client, skills } = await ready(options);
  await w.get(".nt-btn-launch").trigger("click");
  await flushPromises();
  const [create] = client.requests("create");
  expect(create).toBeDefined();
  return { w, client, create, skills };
}

function expectPending(w: VueWrapper) {
  expect(w.get(".nt-btn-launch").attributes("disabled")).toBeDefined();
  expect(w.find(unknown).exists()).toBe(false);
  expect(w.find(".nt-error").exists()).toBe(false);
  expect(w.emitted("launched")).toBeUndefined();
}

it("reports an unanswered create at 20 seconds and ignores a late success", async () => {
  const { w, client, create } = await start();
  await advance(19_999);
  expectPending(w);
  await advance(1);
  expect(w.find(unknown).exists()).toBe(true);
  await client.result(create, matched);
  expect(w.emitted("launched")).toBeUndefined();
  expect(w.find(unknown).exists()).toBe(true);
});

it("treats a daemon timeout as an unknown outcome", async () => {
  const { w, client, create } = await start();
  await client.error(create, "timeout");
  expect(w.find(unknown).exists()).toBe(true);
  expect(w.find(".nt-error").exists()).toBe(false);
});

it("reports an ordinary operation error as a refusal", async () => {
  const { w, client, create } = await start();
  await client.error(create, "peerOffline");
  expect(w.get(".nt-error").text()).toContain("peerOffline");
  expect(w.find(unknown).exists()).toBe(false);
});

it("clears the create waiter when sending fails", async () => {
  const { w, client } = await ready();
  const timers = watchTimers();
  client.send.mockRejectedValueOnce(new Error("Stream closed"));
  await w.get(".nt-btn-launch").trigger("click");
  await flushPromises();
  expect(w.get(".nt-error").text()).toContain("Stream closed");
  timers.expectCleared(20_000);
  await client.result(client.requests("create")[0], matched);
  await advance(20_000);
  expect(w.find(unknown).exists()).toBe(false);
  expect(w.emitted("launched")).toBeUndefined();
});

it.each([false, true])("resets the full 45 second deadline on accepted and launching (launching=%s)", async launching => {
  const { w, client, create } = await start();
  await advance(19_000);
  await client.result(create, { stage: "accepted" });
  if (launching) {
    await advance(44_000);
    expectPending(w);
    await client.result(create, { stage: "launching" });
  }
  await advance(44_999);
  expectPending(w);
  await advance(1);
  expect(w.find(unknown).exists()).toBe(true);
});

it("waits 65 seconds for a tracked launch to match before reporting unmatched", async () => {
  const { w, client, create } = await start({ tracked: true });
  const runningStep = () => w.get('[data-step-state="running"]').attributes("data-step-id");
  expect(runningStep()).toBe("send");
  await client.result(create, { stage: "accepted" });
  expect(runningStep()).toBe("create");
  await client.result(create, { stage: "launching" });
  expect(runningStep()).toBe("create");
  await client.result(create, { stage: "launched" });
  expect(runningStep()).toBe("wait");
  await advance(64_999);
  expect(runningStep()).toBe("wait");
  await advance(1);
  expect(w.find('[data-testid="nt-progress-unmatched"]').exists()).toBe(true);
  expect(w.emitted("launched")).toBeUndefined();
});

it("settles an untracked launch without a key after exactly 2.5 seconds", async () => {
  const { w, client, create } = await start();
  await client.result(create, { stage: "launched" });
  await advance(2499);
  expectPending(w);
  await advance(1);
  expect(w.emitted("launched")).toEqual([["mac-a", null, expect.any(String), "/work/app"]]);
});

it("uses a watching key immediately and emits only once across the fallback deadline", async () => {
  const { w, client, create } = await start();
  await client.result(create, { stage: "launched" });
  await advance(2499);
  await client.result(create, { stage: "watching", agentKey: matched.agentKey });
  expect(w.emitted("launched")).toEqual([["mac-a", matched.agentKey, expect.any(String), "/work/app"]]);
  await advance(1);
  expect(w.emitted("launched")).toHaveLength(1);
});

it.each([false, true])("settles a keyed launch immediately (tracked=%s)", async tracked => {
  const { w, client, create } = await start({ tracked });
  await client.result(create, matched);
  if (tracked) {
    expect(w.find(ok).exists()).toBe(true);
    await advance(500); // The sheet shows success briefly before handing off.
  }
  expect(w.emitted("launched")).toEqual([["mac-a", matched.agentKey, expect.any(String), "/work/app"]]);
});

it("ignores a wrong wire generation without consuming the waiter", async () => {
  const { w, client, create } = await start();
  await client.result({ ...create, generation: create.generation + 1 }, matched);
  expectPending(w);
  await client.result(create, matched);
  expect(w.emitted("launched")).toHaveLength(1);
});

it("ignores a create result after switching away from its host", async () => {
  const { w, client, create } = await start();
  void w.vm.applyPreselect("/work/app", null, "mac-b");
  await flushPromises();
  expect(client.requests("options")[1].targetHost).toBe("mac-b");
  await client.result(create, matched);
  expect(w.emitted("launched")).toBeUndefined();
});


it("shares pending options per host and retries a timed-out read", async () => {
  const { w, client } = await form();
  async function select(host: string) {
    void w.vm.applyPreselect(null, null, host);
    await flushPromises();
  }
  const hosts = () => client.requests("options").map(req => req.targetHost);
  await select("mac-b");
  await select("mac-a");
  expect(hosts()).toEqual(["mac-a", "mac-b"]);
  await advance(19_999);
  expect(w.find(".nt-error").exists()).toBe(false);
  await advance(1);
  expect(w.get(".nt-error").text()).toContain("Remote task request timed out");
  await select("mac-b");
  await select("mac-a");
  expect(hosts()).toEqual(["mac-a", "mac-b", "mac-b", "mac-a"]);
  await client.result(client.requests("options")[3], catalog);
  expect(w.find("textarea").exists()).toBe(true);
});

async function refresh(w: VueWrapper) {
  await w.get('[data-testid="nt-model-pill"]').trigger("click");
  await w.get(".nt-refresh-options").trigger("click");
  await flushPromises();
}

it("gives a forced agent refresh its own 25 second timeout", async () => {
  const { w, client } = await ready();
  await refresh(w);
  expect(client.requests("options")[1].operation).toMatchObject({ forceReload: true, agentKind: "claude" });
  await advance(24_999);
  expect(w.get(".nt-refresh-options").attributes("disabled")).toBeDefined();
  expect(w.find(".nt-error").exists()).toBe(false);
  await advance(1);
  expect(w.get(".nt-error").text()).toContain("Remote task request timed out");
  expect(w.get(".nt-refresh-options").attributes("disabled")).toBeUndefined();
});

it("bypasses a pending ordinary catalog read when forcing a refresh", async () => {
  const { w, client, create } = await start();
  await client.result(create, { stage: "failed", reason: "workspaceExpired" });
  // Reselecting the workspace restores the composer while the recovery read is pending.
  await w.vm.applyPreselect("w1", null, "mac-a");
  await refresh(w);
  expect(client.requests("options").slice(1).map(req => req.operation)).toEqual([
    { kind: "options", reqId: expect.any(String) },
    { kind: "options", reqId: expect.any(String), forceReload: true, agentKind: "claude" },
  ]);
});

it("cancels only the tracked create on external match, leaving skills usable", async () => {
  const { w, client, create, skills } = await start({ tracked: true, pendingSkills: true });
  const timers = watchTimers();
  await client.result(create, { stage: "launched" });
  await w.setProps({ launchMatchedKey: matched.agentKey });
  expect(w.find(ok).exists()).toBe(true);
  timers.expectCleared(65_000);
  await client.result(skills, { status: "ok", deliveryMode: "nativeMulti", skills: [{ name: "review", scope: "project" }] });
  await advance(65_000);
  expect(w.find(ok).exists()).toBe(true);
  expect(w.emitted("launched")).toHaveLength(1);
  await w.vm.applyPreselect("w1", null, "mac-a");
  await w.get(".nt-add-skill").trigger("click");
  expect(w.get(".skill-name").text()).toBe("/review");
});

it("unsubscribes before closing and cancels both skills and create on unmount", async () => {
  const timers = watchTimers();
  const { w, client, create, skills } = await start({ pendingSkills: true });
  await client.result(create, { stage: "accepted" });
  w.unmount();
  wrappers.delete(w);
  expect(client.off).toHaveBeenCalledBefore(client.close);
  timers.expectCleared(20_000);
  timers.expectCleared(45_000);
  await client.result(create, matched);
  await client.result(skills, { status: "ok", skills: [] });
  await advance(65_000);
  expect(w.emitted("launched")).toBeUndefined();
});

it("closes only the unmounted form's stream", async () => {
  const first = await start();
  const second = await start();
  await first.client.result(second.create, matched);
  expectPending(second.w);
  first.w.unmount();
  wrappers.delete(first.w);
  expect(first.client.close).toHaveBeenCalledOnce();
  expect(second.client.off).not.toHaveBeenCalled();
  expect(second.client.close).not.toHaveBeenCalled();
  await second.client.result(second.create, matched);
  expect(second.w.emitted("launched")).toHaveLength(1);
});

function watchTimers() {
  const scheduled = vi.spyOn(window, "setTimeout");
  const cleared = vi.spyOn(window, "clearTimeout");
  return {
    expectCleared(ms: number) {
      const ids = scheduled.mock.calls.flatMap(([, delay], index) =>
        delay === ms ? [scheduled.mock.results[index].value] : []);
      expect(ids.length).toBeGreaterThan(0);
      for (const id of ids) expect(cleared).toHaveBeenCalledWith(id);
    },
  };
}
