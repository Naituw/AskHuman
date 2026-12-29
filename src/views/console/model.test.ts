import { describe, expect, it } from "vitest";
import type { AgentRecord } from "../../lib/types";
import { compareProjectGroups, compareSessions, groupHasActive, indState, stateWeight, type ProjectGroup } from "./model";

function session(sessionId: string, extra: Partial<AgentRecord> = {}): AgentRecord {
  return {
    kind: "codex",
    sessionId,
    state: "working",
    startedAt: 100,
    lastActivity: 200,
    ...extra,
  };
}

function group(label: string, items: AgentRecord[], extra: Partial<ProjectGroup> = {}): ProjectGroup {
  return {
    key: `/work/${label.toLowerCase()}`,
    label,
    path: `/work/${label.toLowerCase()}`,
    items,
    hostId: "local",
    ...extra,
  };
}

describe("console sidebar ordering", () => {
  it("groups working and waitingHuman into one active tier ahead of idle and ended", () => {
    expect(stateWeight(session("w", { state: "working" }))).toBe(0);
    expect(stateWeight(session("q", { state: "working", waitingRequestId: "req-1" }))).toBe(0);
    expect(stateWeight(session("q-idle", { state: "idle", waitingRequestId: "req-2" }))).toBe(0);
    expect(stateWeight(session("i", { state: "idle" }))).toBe(1);
    expect(stateWeight(session("e", { state: "ended", waitingRequestId: "stale" }))).toBe(2);
  });

  it.each(["waitingChildren", "parkedOnBackground", "waitingSupervisor"] as const)(
    "includes idle sessions with %s in the active tier", quiescence => {
      const active = session("active", { state: "idle", quiescence });
      const idle = session("idle", { state: "idle", lastActivity: 999 });
      expect(indState(idle)).toBe("idle");
      expect(indState(active)).toBe("working");
      expect(stateWeight(active)).toBe(0);
      expect(groupHasActive(group("Project", [active]))).toBe(true);
      expect([idle, active].sort(compareSessions)).toEqual([active, idle]);
      expect(indState({ ...active, waitingRequestId: "req" })).toBe("waiting");
      expect(stateWeight({ ...active, state: "ended" })).toBe(2);
    },
  );

  it("recognizes a human wait without a legacy request ID", () => {
    const human = session("human", { state: "idle", quiescence: "waitingHuman" });
    expect(indState(human)).toBe("waiting");
    expect(stateWeight(human)).toBe(0);
  });

  it("keeps active sessions anchored by startedAt ascending across activity spikes and Q&A transitions", () => {
    const first = session("s-1", { startedAt: 100, lastActivity: 200 });
    const second = session("s-2", { startedAt: 150, lastActivity: 500, waitingRequestId: "req-1" });
    const third = session("s-3", { startedAt: 200, lastActivity: 900 });
    const idleRecent = session("i-new", { state: "idle", startedAt: 50, lastActivity: 800 });
    const idleOld = session("i-old", { state: "idle", startedAt: 300, lastActivity: 400 });
    const endedRecent = session("e-new", { state: "ended", startedAt: 10, lastActivity: 300, endedAt: 700 });
    const endedOld = session("e-old", { state: "ended", startedAt: 400, lastActivity: 999, endedAt: 500 });

    const ordered = [endedOld, third, idleOld, second, endedRecent, first, idleRecent].sort(compareSessions);
    expect(ordered.map(s => s.sessionId)).toEqual([
      "s-1", "s-2", "s-3", "i-new", "i-old", "e-new", "e-old",
    ]);

    // Flipping waitingRequestId and spiking lastActivity on active rows does not change their order.
    const flipped = [
      { ...third, lastActivity: 9999, waitingRequestId: "req-3" },
      { ...first, lastActivity: 1000, waitingRequestId: "req-1" },
      { ...second, lastActivity: 5000, waitingRequestId: null },
    ].sort(compareSessions);
    expect(flipped.map(s => s.sessionId)).toEqual(["s-1", "s-2", "s-3"]);
  });

  it("uses recordSelectionKey as a deterministic tie-breaker", () => {
    const rows = [
      session("b", { startedAt: 100, lastActivity: 300 }),
      session("a", { startedAt: 100, lastActivity: 999 }),
      session("a", { hostId: "mac-a", startedAt: 100, lastActivity: 100 }),
    ].sort(compareSessions);
    expect(rows.map(s => `${s.hostId ?? "local"}:${s.sessionId}`)).toEqual([
      "local:a",
      "local:b",
      "mac-a:a",
    ]);
  });

  it("sorts project groups by host, active tier, alphabetical label, and unknown last", () => {
    const activeZ = group("Zeta", [session("z", { lastActivity: 100 })]);
    const activeA = group("Alpha", [session("a", { waitingRequestId: "req-1", lastActivity: 999 })]);
    const idleB = group("Beta", [session("b", { state: "idle", lastActivity: 9999 })]);
    const idleA = group("Aardvark", [session("aa", { state: "idle", lastActivity: 10 })]);
    const unknownActive = group("Unknown", [session("u", { lastActivity: 99999 })], { key: "__unknown__", path: "" });
    const remoteStudio = group("Beta", [session("rs", { hostId: "mac-2" })], { hostId: "mac-2", hostName: "Studio Mac" });
    const remoteAir = group("Alpha", [session("ra", { hostId: "mac-1" })], { hostId: "mac-1", hostName: "Air Mac" });

    expect(groupHasActive(activeA)).toBe(true);
    expect(groupHasActive(idleB)).toBe(false);

    const ordered = [remoteStudio, unknownActive, idleB, activeZ, remoteAir, idleA, activeA].sort(compareProjectGroups);
    expect(ordered.map(g => `${g.hostId}:${g.label}`)).toEqual([
      "local:Alpha",
      "local:Zeta",
      "local:Aardvark",
      "local:Beta",
      "local:Unknown",
      "mac-1:Alpha",
      "mac-2:Beta",
    ]);
  });
});
