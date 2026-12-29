import { describe, expect, it } from "vitest";
import type { ConsoleHost } from "../../lib/desktopV7";
import type { AgentRecord } from "../../lib/types";
import {
  agentDurationMinutes, effectiveQuiescence, formatAgentAction, formatAgentProject,
  isBackgroundRunning, isWaitingHuman, summarizePopupAgents,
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
    const failedConfirm = agent("fail", { state: "idle", quiescence: "failed", waitingRequestId: "req-fail" });
    expect(effectiveQuiescence(failedConfirm)).toBe("waitingHuman");
    expect(isWaitingHuman(failedConfirm)).toBe(true);
    expect(summarizePopupAgents([host("local", [failedConfirm])])).toMatchObject({
      runningCount: 0, waitingCount: 1, totalActive: 1,
    });
  });

  it("counts idle sessions awaiting work and excludes ended and legacy idle sessions", () => {
    const status = summarizePopupAgents([host("local", [
      agent("parent", { state: "idle", quiescence: "waitingChildren" }),
      agent("background", { state: "idle", quiescence: "parkedOnBackground" }),
      agent("ended", { state: "ended", quiescence: "waitingChildren" }),
      agent("idle", { state: "idle" }),
    ])]);
    expect(status).toMatchObject({ runningCount: 2, waitingCount: 0, totalActive: 2, devices: [{ count: 2 }] });
  });

  it("groups by device then project, sorting local first and unknown projects last", () => {
    const cwd = "/Users/me/sample-app";
    const remote = { ...agent("a"), lastActivityAt: 110, project: { key: cwd, name: "SampleApp" } };
    const peers = [
      host("peer", [remote, { ...remote, sessionId: "e", supervisorSessionId: "a", waitingSupervisor: true }]),
      { ...host("other", [remote]), hostName: "Mac Mini", hostIcon: "macmini" },
    ];
    const local = host("local", [
      agent("a", { cwd, projectName: " SampleApp " }), agent("b"), agent("c", { cwd: "/Users/me/app", waitingRequestId: "q" }),
      agent("d", { state: "idle" }), agent("f", { state: "ended" }),
    ], false);
    const result = summarizePopupAgents([...peers, local, host("offline", [remote], false)]);
    expect(result).toMatchObject({ runningCount: 5, waitingCount: 1, totalActive: 6, showHostHeaders: true });
    expect(result.devices).toMatchObject([
      { isLocal: true, count: 3, projects: [
        { label: "app", rows: [{ key: "c" }] },
        { key: cwd, label: "SampleApp", path: cwd, rows: [{ key: "a", inboxCount: 0 }] },
        { label: "", path: "", rows: [{ key: "b" }] },
      ] },
      { hostId: "other", hostName: "Mac Mini", hostIcon: "macmini", count: 1 },
      { hostId: "peer", count: 2, projects: [{ key: `peer::${cwd}`, rows: [
        { key: "peer::a", inboxCount: 1 },
        { key: "peer::e", quiescence: "waitingSupervisor", record: { waitingSupervisor: true }, tree: { isAdoptedEdge: true, depth: 1 } },
      ] }] },
    ]);
    expect(summarizePopupAgents([local]).showHostHeaders).toBe(false);
    expect(summarizePopupAgents([peers[0]]).showHostHeaders).toBe(true);
    expect(summarizePopupAgents([]).devices).toEqual([]);
  });

  it("keeps just the necessary idle ancestors without counting them, including remote directories", () => {
    const remote = { project: { key: "/work", name: "Work" }, lastActivityAt: 120 };
    const result = summarizePopupAgents([host("peer", [
      { ...agent("p", { state: "idle" }), ...remote },
      { ...agent("mid", { state: "idle", cwd: "/work/tests", supervisorSessionId: "p" }), ...remote },
      { ...agent("leaf", { cwd: "/work/tests", parentSessionId: "mid", silent: true, waitingRequestId: "q" }), ...remote },
      { ...agent("other", { state: "idle", supervisorSessionId: "p" }), ...remote },
    ])]);
    expect(result).toMatchObject({ runningCount: 0, waitingCount: 1, totalActive: 1 });
    expect(result.devices).toMatchObject([{ count: 1, projects: [{ path: "/work", rows: [
      { key: "peer::p", active: false, quiescence: "idle", tree: { depth: 0 } },
      { key: "peer::mid", active: false, tree: { depth: 1, childDirectory: "/work/tests" } },
      { key: "peer::leaf", active: true, tree: { depth: 2, childDirectory: undefined } },
    ] }] }]);
  });

  it("preserves mixed waits, silent children and supervision changes in one project tree", () => {
    const parent = { parentSessionId: "p", supervisorSessionId: "p" };
    const { devices } = summarizePopupAgents([host("local", [
      agent("p", { startedAt: 10, pendingInboxCount: 4 }),
      agent("a", { ...parent, quiescence: "waitingHuman" }),
      agent("b", { ...parent, quiescence: "waitingSupervisor" }),
      agent("c", { silent: true, parentSessionId: "p" }),
      agent("d", { parentSessionId: "old", supervisorSessionId: "p", adopted: true }),
      agent("e", { parentSessionId: "p", detached: true }),
      agent("f", { cwd: "/Users/me/sample-app", supervisorSessionId: "p" }),
    ].map(row => ({ cwd: "/Users/me/app", ...row })))]);
    expect(devices[0].projects[0].rows).toMatchObject([
      { key: "p", inboxCount: 4, tree: { depth: 0, descendantCount: 5 } },
      { key: "a", quiescence: "waitingHuman", tree: { depth: 1, isAdoptedEdge: false } },
      { key: "b", quiescence: "waitingSupervisor", tree: { depth: 1 } },
      { key: "c", tree: { depth: 1, isDetachedFromParent: false } },
      { key: "d", tree: { depth: 1, isAdoptedEdge: true, isLastSibling: false } },
      { key: "f", tree: { depth: 1, isAdoptedEdge: true, isLastSibling: true, childDirectory: "/Users/me/sample-app" } },
      { key: "e", tree: { depth: 0, isDetachedFromParent: true } },
    ]);
    expect(devices[0].projects).toHaveLength(1);
  });

  it("carries the capped rail past a depth-four leaf to its parent's sibling", () => {
    const { devices } = summarizePopupAgents([host("local", [
      agent("root"), agent("a", { supervisorSessionId: "root" }), agent("b", { supervisorSessionId: "a" }),
      agent("c", { supervisorSessionId: "b" }), agent("leaf", { supervisorSessionId: "c" }),
      agent("last", { supervisorSessionId: "b" }), agent("quiet", { supervisorSessionId: "last", state: "idle" }),
    ])]);
    expect(devices[0].projects[0].rows).toMatchObject([
      { key: "root", tree: { depth: 0, hasVisibleChildren: true, edgeContinuesDown: false } },
      { key: "a", tree: { depth: 1, hasVisibleChildren: true, edgeContinuesDown: false } },
      { key: "b", tree: { depth: 2, hasVisibleChildren: true, edgeContinuesDown: false } },
      { key: "c", tree: { depth: 3, hasVisibleChildren: true, edgeContinuesDown: true } },
      { key: "leaf", tree: { depth: 4, hasVisibleChildren: false, edgeContinuesDown: true } },
      { key: "last", tree: { depth: 3, hasVisibleChildren: false, edgeContinuesDown: false } },
    ]);
  });

  it("keeps startedAt order across activity spikes and state transitions and caps indentation", () => {
    const rows = [
      agent("z"), agent("a"), agent("p", { startedAt: 30 }),
      agent("b", { supervisorSessionId: "p", startedAt: 80 }),
      agent("c", { supervisorSessionId: "p", startedAt: 70 }),
      agent("d", { supervisorSessionId: "c" }), agent("e", { supervisorSessionId: "d" }),
      agent("f", { supervisorSessionId: "e" }),
    ];
    for (const waiting of [false, true]) {
      const changed = rows.map(row => waiting && ["a", "c"].includes(row.sessionId)
        ? { ...row, waitingRequestId: "q", lastActivity: 99999 } : row);
      const result = summarizePopupAgents([host("local", changed)]).devices[0].projects[0].rows;
      expect(result.map(row => row.key)).toEqual(["p", "c", "d", "e", "f", "b", "a", "z"]);
      expect(result[2].tree.ancestorGuides).toEqual([true]);
      expect(result[4].tree).toMatchObject({ depth: 4, visualDepth: 3 });
    }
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
    const result = summarizePopupAgents([host("local", [
      agent("a", { supervisorSessionId: "b" }), agent("b", { supervisorSessionId: "a" }),
      agent("self", { supervisorSessionId: "self" }),
    ])]);
    expect(result.devices[0].projects[0].rows.map(row => row.tree.depth)).toEqual([0, 0, 0]);
  });
});
