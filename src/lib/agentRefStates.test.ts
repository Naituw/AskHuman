import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ConsoleHost, DesktopV7Client, DesktopV7Event } from "./desktopV7";
import type { AgentRefStateEntry, RemoteAgentRef } from "./types";

const tauriRuntime = vi.hoisted(() => ({ active: false }));
const connect = vi.hoisted(() => vi.fn<() => Promise<DesktopV7Client | null>>());
vi.mock("@tauri-apps/api/core", () => ({ isTauri: () => tauriRuntime.active }));
vi.mock("./desktopV7", () => ({ connectDesktopV7: connect }));

function stream() {
  let emit!: (event: DesktopV7Event) => void;
  const client = {
    send: vi.fn(async () => {}),
    close: vi.fn(),
    uploadFiles: vi.fn(),
    onEvent(handler: typeof emit) {
      emit = handler;
      return vi.fn();
    },
  };
  connect.mockResolvedValueOnce(client);
  return {
    ...client,
    snapshot: (...hosts: ConsoleHost[]) => emit({ event: "consoleState", hosts }),
    disconnect: () => emit({
      event: "operationError", hostId: "__daemon__", opId: "__disconnected__", error: "closed",
    }),
  };
}

function host(hostId: string, agents: unknown[] = []): ConsoleHost {
  return {
    hostId, hostName: hostId, online: true, agents,
    receivePaused: false, brokerConnected: true, recentProjects: [],
  };
}

const listeners = new Map<string, Array<{ handler: () => void; off: ReturnType<typeof vi.fn> }>>();
const lookups: Array<{ ids: string[]; hostId: string | null }> = [];
let answer: (ids: string[], hostId: string | null) => AgentRefStateEntry[] = () => [];

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, handler: () => void) => {
    const off = vi.fn();
    const list = listeners.get(event) ?? [];
    list.push({ handler, off });
    listeners.set(event, list);
    return off;
  }),
}));

vi.mock("./ipc", () => ({
  agentRefStates: vi.fn(async (ids: string[], hostId?: string | null) => {
    const normalized = hostId ?? null;
    lookups.push({ ids: [...ids], hostId: normalized });
    return answer(ids, normalized);
  }),
}));

function entry(
  id: string,
  state: AgentRefStateEntry["state"],
  overrides: Partial<AgentRefStateEntry> = {},
): AgentRefStateEntry {
  const kind = id.split(":", 1)[0] as AgentRefStateEntry["agentKind"];
  return {
    id,
    resolvedId: state === "gone" ? null : `${id}-full`,
    agentKind: kind,
    title: "Session title",
    state,
    ambiguous: false,
    ...overrides,
  };
}

function fire(event: string): void {
  for (const l of listeners.get(event) ?? []) l.handler();
}

async function load() {
  vi.resetModules();
  return import("./agentRefStates");
}

describe("agentRefStates", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    tauriRuntime.active = false;
    connect.mockReset().mockResolvedValue(null);
    listeners.clear();
    lookups.length = 0;
    answer = (ids) => ids.map((id) => entry(id, "working"));
  });

  afterEach(() => vi.useRealTimers());

  it("shares a stream only while remote hosts are watched and refreshes just the changed host", async () => {
    const { watchAgentRefs } = await load();
    const client = stream();
    const ids = ["codex:abcd"];
    const offLocal = watchAgentRefs(ids);
    await vi.advanceTimersByTimeAsync(0);
    expect(connect).not.toHaveBeenCalled();

    const offA = watchAgentRefs(ids, "mac-a");
    await vi.advanceTimersByTimeAsync(0);
    expect(client.send).toHaveBeenCalledWith({ op: "consoleSubscribeV7" });
    const agent = { key: "a", kind: "codex", sessionId: "abcd", title: "First", state: "working" };
    const other = { ...agent, key: "b", sessionId: "efgh" };
    const a = host("mac-a", [agent, other]);
    const b = host("mac-b", [agent]);
    client.snapshot(a, b);
    const offB = watchAgentRefs(ids, "mac-b");
    await vi.advanceTimersByTimeAsync(200);
    expect(connect).toHaveBeenCalledOnce();
    expect(lookups).toHaveLength(4);
    lookups.length = 0;

    client.snapshot(host("local", [agent]), host("mac-a", [other, agent]), b);
    await vi.advanceTimersByTimeAsync(200);
    expect(lookups).toEqual([]);
    client.snapshot(a, host("mac-b", [{ ...agent, state: "idle" }]));
    client.snapshot(a, host("mac-b", [{ ...agent, state: "ended" }]));
    await vi.advanceTimersByTimeAsync(200);
    expect(lookups).toEqual([{ ids, hostId: "mac-b" }]);

    offB();
    expect(client.close).not.toHaveBeenCalled();
    const renamed = host("mac-a", [{ ...agent, title: "Second" }, other]);
    for (const hosts of [[renamed], [{ ...renamed, online: false }], [], [renamed]]) {
      lookups.length = 0;
      client.snapshot(...hosts);
      await vi.advanceTimersByTimeAsync(200);
      expect(lookups).toEqual([{ ids, hostId: "mac-a" }]);
    }
    offA();
    expect(client.close).toHaveBeenCalledOnce();
    offLocal();
  });

  it("refreshes the recovered snapshot and cancels further retries on release", async () => {
    const { watchAgentRefs } = await load();
    const first = stream();
    const next = stream();
    const ids = ["codex:abcd"];
    const off = watchAgentRefs(ids, "mac-a");
    await vi.advanceTimersByTimeAsync(0);
    first.snapshot(host("mac-a"));
    first.disconnect();
    expect(first.close).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1000);
    expect(next.send).toHaveBeenCalledWith({ op: "consoleSubscribeV7" });
    expect(lookups).toHaveLength(2);
    next.snapshot(host("mac-a"));
    await vi.advanceTimersByTimeAsync(200);
    expect(lookups).toHaveLength(3);
    next.disconnect();
    off();
    await vi.advanceTimersByTimeAsync(5000);
    expect(connect).toHaveBeenCalledTimes(2);
  });

  it("retries an initial connectDesktopV7 failure in Tauri without spinning outside Tauri", async () => {
    const { watchAgentRefs, getAgentRefState } = await load();
    const ids = ["codex:abcd"];

    // Outside Tauri (browser preview), a null connection must not spin retries.
    const offPreview = watchAgentRefs(ids, "mac-a");
    await vi.advanceTimersByTimeAsync(5000);
    expect(connect).toHaveBeenCalledTimes(1);
    offPreview();

    // Inside Tauri (e.g. daemon restarting), an initial null connection retries with backoff.
    tauriRuntime.active = true;
    connect.mockReset().mockResolvedValueOnce(null);
    const recovered = stream();
    answer = () => [entry("codex:abcd", "working", { title: "Before restart" })];
    const offTauri = watchAgentRefs(ids, "mac-a");
    await vi.advanceTimersByTimeAsync(0);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(getAgentRefState("mac-a", "codex:abcd")?.state).toBe("working");

    answer = () => [entry("codex:abcd", "idle", { title: "After restart" })];
    await vi.advanceTimersByTimeAsync(1000);
    expect(connect).toHaveBeenCalledTimes(2);
    expect(recovered.send).toHaveBeenCalledWith({ op: "consoleSubscribeV7" });
    recovered.snapshot(host("mac-a", [{ key: "codex:abcd", kind: "codex", sessionId: "abcd", title: "After restart", state: "idle" }]));
    await vi.advanceTimersByTimeAsync(200);
    expect(getAgentRefState("mac-a", "codex:abcd")).toMatchObject({ state: "idle", title: "After restart" });
    offTauri();
  });

  it("reconciles a stale initial lookup when the first consoleState already holds a newer state", async () => {
    const { watchAgentRefs, getAgentRefState } = await load();
    const client = stream();
    const ids = ["codex:abcd"];
    answer = () => [entry("codex:abcd", "working", { title: "Working" })];
    const off = watchAgentRefs(ids, "mac-a");
    await vi.advanceTimersByTimeAsync(0);
    expect(getAgentRefState("mac-a", "codex:abcd")?.state).toBe("working");

    answer = () => [entry("codex:abcd", "ended", { title: "Finished" })];
    client.snapshot(host("mac-a", [{ key: "codex:abcd", kind: "codex", sessionId: "abcd", title: "Finished", state: "ended" }]));
    await vi.advanceTimersByTimeAsync(200);
    expect(getAgentRefState("mac-a", "codex:abcd")).toMatchObject({ state: "ended", title: "Finished" });
    off();
  });

  it("preserves origin ambiguity when a partial live snapshot resolves one match", async () => {
    const { resolveEffectiveAgentRef } = await load();
    const pinned: RemoteAgentRef = {
      kind: "agent", id: "codex:abcd", ambiguous: true, state: "gone",
    };
    expect(resolveEffectiveAgentRef(entry(pinned.id, "working"), pinned)).toMatchObject({
      ambiguous: true, state: "gone", resolvedId: null, title: null,
    });
  });

  it("batches simultaneous local watches into one IPC lookup and isolates keys per hostId", async () => {
    const { watchAgentRefs, getAgentRefState } = await load();
    watchAgentRefs(["codex:abcd1234", "claude:11112222"]);
    watchAgentRefs(["claude:11112222", "antigravity:99990000"], "local");
    watchAgentRefs(["codex:abcd1234"], "mac-studio");

    answer = (ids, hostId) =>
      ids.map((id) =>
        entry(id, hostId === "mac-studio" ? "waiting" : "working", {
          title: hostId === "mac-studio" ? "Remote title" : "Local title",
        }),
      );

    await vi.advanceTimersByTimeAsync(0);
    expect(lookups).toEqual([
      { ids: ["codex:abcd1234", "claude:11112222", "antigravity:99990000"], hostId: null },
      { ids: ["codex:abcd1234"], hostId: "mac-studio" },
    ]);
    expect(getAgentRefState(null, "codex:abcd1234")?.title).toBe("Local title");
    expect(getAgentRefState("local", "codex:abcd1234")?.state).toBe("working");
    expect(getAgentRefState("mac-studio", "codex:abcd1234")?.title).toBe("Remote title");
    expect(getAgentRefState("mac-studio", "codex:abcd1234")?.state).toBe("waiting");
    expect(listeners.has("agent-refs-updated")).toBe(true);
    expect(listeners.has("agents-updated")).toBe(true);
    expect(listeners.has("history-titles-updated")).toBe(true);
    expect(listeners.has("popup-inbox-show")).toBe(true);
    expect(listeners.has("popup-inbox-terminal")).toBe(true);
  });

  it("coalesces bursts of agent-refs-updated, agents-updated, and history-titles-updated events", async () => {
    const { watchAgentRefs, getAgentRefState } = await load();
    watchAgentRefs(["codex:abcd1234"]);
    await vi.advanceTimersByTimeAsync(0);
    expect(lookups).toHaveLength(1);

    answer = () => [entry("codex:abcd1234", "idle", { title: "Updated live title" })];
    fire("agent-refs-updated");
    fire("agents-updated");
    fire("history-titles-updated");
    fire("popup-inbox-show");
    fire("popup-inbox-terminal");
    await vi.advanceTimersByTimeAsync(200);
    expect(lookups).toHaveLength(2);
    expect(getAgentRefState(null, "codex:abcd1234")).toMatchObject({
      state: "idle",
      title: "Updated live title",
    });
  });

  it("does not replace the shallowRef map when nothing changed", async () => {
    const { watchAgentRefs, agentRefStates } = await load();
    watchAgentRefs(["codex:abcd1234"]);
    await vi.advanceTimersByTimeAsync(0);
    const snapshot = agentRefStates.value;
    fire("agent-refs-updated");
    await vi.advanceTimersByTimeAsync(200);
    expect(agentRefStates.value).toBe(snapshot);
  });

  it("releases listeners only when the last watcher across all hosts unsubscribes", async () => {
    const { watchAgentRefs } = await load();
    const offLocal = watchAgentRefs(["codex:abcd1234"]);
    const offRemote = watchAgentRefs(["codex:abcd1234"], "mac-a");
    await vi.advanceTimersByTimeAsync(0);

    offLocal();
    offLocal();
    for (const list of listeners.values()) {
      expect(list[0].off).not.toHaveBeenCalled();
    }

    offRemote();
    for (const list of listeners.values()) {
      expect(list[0].off).toHaveBeenCalledTimes(1);
    }
  });

  it("keeps last known state when IPC fails and ignores empty watch calls", async () => {
    const { watchAgentRefs, getAgentRefState } = await load();
    watchAgentRefs([]);
    await vi.advanceTimersByTimeAsync(0);
    expect(lookups).toEqual([]);
    expect(listeners.size).toBe(0);

    watchAgentRefs(["codex:abcd1234"]);
    await vi.advanceTimersByTimeAsync(0);
    answer = () => {
      throw new Error("daemon offline");
    };
    fire("agent-refs-updated");
    await vi.advanceTimersByTimeAsync(200);
    expect(getAgentRefState(null, "codex:abcd1234")?.state).toBe("working");
  });

  it("merges live agentRefStates over remote pinned RemoteAgentRef sidecars", async () => {
    const { resolveEffectiveAgentRef } = await load();
    const pinned: RemoteAgentRef = {
      kind: "agent",
      id: "codex:0195a1b2",
      state: "working",
      resolvedId: "codex:0195a1b2-full",
      agentKind: "codex",
      title: "Pinned origin title",
    };

    // Before live loads: falls back to pinned remote sidecar.
    expect(resolveEffectiveAgentRef(undefined, pinned)).toEqual({
      id: "codex:0195a1b2",
      resolvedId: "codex:0195a1b2-full",
      agentKind: "codex",
      title: "Pinned origin title",
      state: "working",
      ambiguous: false,
    });

    // Live entry is not gone: live wins with fresher state and title.
    const live = entry("codex:0195a1b2", "ended", {
      resolvedId: "codex:0195a1b2-full",
      title: "Renamed live title",
    });
    expect(resolveEffectiveAgentRef(live, pinned)).toEqual(live);

    // Live entry reports gone (peer offline or evicted): falls back to pinned remote sidecar.
    const liveGone = entry("codex:0195a1b2", "gone", { title: null, resolvedId: null });
    expect(resolveEffectiveAgentRef(liveGone, pinned)?.title).toBe("Pinned origin title");
    expect(resolveEffectiveAgentRef(liveGone, pinned)?.state).toBe("working");

    // Local entry without pinned sidecar returns live directly (including gone & ambiguous).
    const localAmbiguous = entry("claude:abcd", "gone", {
      title: null,
      resolvedId: null,
      ambiguous: true,
    });
    expect(resolveEffectiveAgentRef(localAmbiguous, undefined)).toEqual(localAmbiguous);
    expect(resolveEffectiveAgentRef(undefined, undefined)).toBeNull();
  });
});
