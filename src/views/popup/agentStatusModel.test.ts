import { describe, expect, it } from "vitest";
import type { ConsoleHost } from "../../lib/desktopV7";
import type { AgentRecord } from "../../lib/types";
import {
  agentDurationMinutes, buildPopoverTree, effectiveQuiescence, formatAgentAction, formatAgentProject,
  isBackgroundRunning, isWaitingHuman, summarizePopupAgents, treeParentKey,
} from "./agentStatusModel";

function agent(sessionId: string, extra: Partial<AgentRecord> = {}): AgentRecord {
  return { sessionId, kind: "codex", state: "working", startedAt: 60, lastActivity: 120, ...extra };
}
function host(hostId: string, agents: unknown[], online = true): ConsoleHost {
  return { hostId, hostName: "Mac Studio", online, receivePaused: false, brokerConnected: false, recentProjects: [], agents };
}

describe("popup agent status", () => {
  it("uses explicit quiescence before legacy waiting and run state", () => {
    const legacy = agent("a", { waitingRequestId: "q" });
    expect(isWaitingHuman(legacy)).toBe(true);
    expect(isBackgroundRunning(legacy)).toBe(false);
    expect(effectiveQuiescence({ ...legacy, state: "ended" })).toBe("ended");
    expect(isWaitingHuman({ ...legacy, state: "ended", quiescence: "waitingHuman" })).toBe(false);
    for (const quiescence of ["working", "parkedOnBackground", "waitingChildren", "waitingSupervisor"] as const) {
      expect(isBackgroundRunning({ ...legacy, quiescence })).toBe(true);
    }
  });

  it("counts every active session on local and online peers and partitions before nesting", () => {
    const remote = { sessionId: "a", kind: "codex", startedAt: 10, lastActivityAt: 110, state: "working" };
    const result = summarizePopupAgents([
      host("local", [agent("a"), agent("b", { parentSessionId: "a" }),
        agent("c", { parentSessionId: "a", waitingRequestId: "q" }), agent("d", { state: "idle" })], false),
      host("peer", [remote, { ...remote, sessionId: "e", supervisorSessionId: "a", quiescence: "waitingSupervisor" }]),
      host("offline", [remote], false),
    ]);
    expect(result).toMatchObject({ runningCount: 4, waitingCount: 1, totalActive: 5 });
    expect(result.runningNodes).toMatchObject([
      { key: "peer::a", inboxCount: 1, children: [{ key: "peer::e", edge: "adopted" }] },
      { key: "a", inboxCount: 0, children: [{ key: "b", edge: "spawned" }] },
    ]);
    expect(result.waitingNodes).toMatchObject([{ key: "c", depth: 0, edge: null }]);
  });

  it("never reparents missing or detached spawned children to a supervisor", () => {
    const keys = new Set(["parent", "boss"]);
    const child = agent("a", { parentSessionId: "parent", supervisorSessionId: "boss" });
    expect(treeParentKey(child, keys)).toBe("parent");
    expect(treeParentKey({ ...child, detached: true }, keys)).toBeNull();
    expect(treeParentKey({ ...child, parentSessionId: "absent" }, keys)).toBeNull();
    expect(treeParentKey({ ...child, hostId: "peer" }, keys)).toBeNull();
  });

  it("sorts families stably by startedAt ascending across activity spikes and caps visual indentation", () => {
    const cwd = "/Users/me/sample-app";
    const rows = [
      agent("z", { startedAt: 60, lastActivity: 999 }),
      agent("a", { startedAt: 60, lastActivity: 100 }),
      agent("p", { cwd, startedAt: 30, lastActivity: 100 }),
      agent("b", { parentSessionId: "p", startedAt: 80, lastActivity: 999 }),
      agent("c", { cwd, parentSessionId: "p", startedAt: 70, lastActivity: 130 }),
      agent("d", { parentSessionId: "c", startedAt: 90 }),
      agent("e", { parentSessionId: "d", startedAt: 100 }),
      agent("f", { parentSessionId: "e", startedAt: 110 }),
    ];
    const roots = buildPopoverTree(rows, rows);
    expect(roots.map(n => n.key)).toEqual(["p", "a", "z"]);
    const [c, b] = roots[0].children;
    expect(c).toMatchObject({ key: "c", sameProjectAsParent: true, isLast: false });
    expect(b.isLast).toBe(true);
    expect(c.children[0].ancestorRails).toEqual(["spawned"]);
    expect(c.children[0].children[0].children[0]).toMatchObject({ key: "f", depth: 4, visualDepth: 3 });

    // Spiking lastActivity on newer siblings must not reorder active rows.
    const spiked = rows.map(r => r.sessionId === "z" || r.sessionId === "b" ? { ...r, lastActivity: 99999 } : r);
    const rootsAfter = buildPopoverTree(spiked, spiked);
    expect(rootsAfter.map(n => n.key)).toEqual(["p", "a", "z"]);
    expect(rootsAfter[0].children.map(n => n.key)).toEqual(["c", "b"]);
  });

  it("formats project, action and duration according to the audience", () => {
    const row = agent("a", { cwd: "/Users/me/sample-app", currentTool: { name: "Read", object: "src/main.ts", at: 120 },
      activeElapsedSecs: 125, waitingPreview: " Reply ", pendingRequest: { reqId: "q", summary: " Review " } });
    expect(formatAgentAction(row)).toBe("Read main.ts");
    expect(formatAgentProject(row, "?")).toBe("sample-app");
    expect(formatAgentProject({ ...row, projectName: " Demo " }, "?")).toBe("Demo");
    expect(formatAgentAction({ ...row, quiescence: "waitingSupervisor" })).toBe("Review");
    const waiting = { ...row, waitingRequestId: "q" };
    expect(formatAgentAction(waiting)).toBe("Reply");
    expect(agentDurationMinutes(waiting, 300000)).toBe(3);
    expect(agentDurationMinutes(waiting, 0)).toBe(0);
    expect(agentDurationMinutes(row, 300000)).toBe(2);
    expect(agentDurationMinutes(row, 300000 + 180000, 300000)).toBe(5);
    expect(agentDurationMinutes({ ...row, activeElapsedSecs: -1 }, 300000)).toBe(4);
  });

  it("breaks self-referential and cyclic parent links safely", () => {
    const a = agent("a", { parentSessionId: "b" });
    const b = agent("b", { parentSessionId: "a" });
    const self = agent("self", { parentSessionId: "self" });
    expect(treeParentKey(self, new Set(["self"]))).toBeNull();
    const roots = buildPopoverTree([a, b, self], [a, b, self]);
    expect(roots.map(n => n.key)).toEqual(["self", "a"]);
    expect(roots[1].children.map(n => n.key)).toEqual(["b"]);
    expect(roots[1].children[0].children).toEqual([]);
  });
});
