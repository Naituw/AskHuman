import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRefStateEntry, RemoteAgentRef } from "./types";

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
    listeners.clear();
    lookups.length = 0;
    answer = (ids) => ids.map((id) => entry(id, "working"));
  });

  afterEach(() => vi.useRealTimers());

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
