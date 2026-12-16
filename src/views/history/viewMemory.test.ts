// @vitest-environment node
import { describe, expect, it } from "vitest";
import { ALL_HISTORY_PROJECTS, ALL_HISTORY_SESSIONS } from "../../lib/history";
import { emptyAttachmentFilter } from "../../lib/historyAttachments";
import type { HistoryEntry } from "../../lib/types";
import { emptyHistoryMemory, fitHistoryMemory, parseHistoryMemory, type HistoryViewMemory } from "./viewMemory";

function entry(project: string, sessionId: string): HistoryEntry {
  return { project, agentKind: "cursor", agentSessionId: sessionId, mcpInstanceId: null } as HistoryEntry;
}
const token = (sessionId: string) => JSON.stringify(["agent", "cursor", sessionId]);
const entries = [entry("/p/a", "a1"), entry("/p/a", "a2"), entry("/p/b", "b1")];

function memory(patch: Partial<HistoryViewMemory>): HistoryViewMemory {
  return { ...emptyHistoryMemory(), ...patch };
}

describe("parseHistoryMemory", () => {
  it("reads what the window stores", () => {
    const stored = {
      project: "/p/a",
      session: token("a1"),
      query: "zeta",
      attach: { source: "reply", withAttachments: true, exts: ["md", ""] },
    };
    expect(parseHistoryMemory(stored)).toEqual(stored);
  });

  it("refuses what is not a memory, and repairs the parts that are damaged", () => {
    expect(parseHistoryMemory(null)).toBeNull();
    expect(parseHistoryMemory("text")).toBeNull();
    expect(parseHistoryMemory({ project: 1, session: "x" })).toBeNull();
    expect(parseHistoryMemory({ project: "/p/a" })).toBeNull();
    expect(parseHistoryMemory({ project: "/p/a", session: "s", query: 3, attach: { source: "bogus", exts: [1, "md"] } })).toEqual({
      project: "/p/a",
      session: "s",
      query: "",
      attach: { source: "all", withAttachments: false, exts: ["md"] },
    });
    expect(parseHistoryMemory({ project: "/p/a", session: "s" })?.attach).toEqual(emptyAttachmentFilter());
  });
});

describe("fitHistoryMemory", () => {
  it("is everything when nothing is remembered", () => {
    expect(fitHistoryMemory(null, entries)).toEqual(emptyHistoryMemory());
    expect(emptyHistoryMemory()).toMatchObject({ project: ALL_HISTORY_PROJECTS, session: ALL_HISTORY_SESSIONS, query: "" });
  });

  it("keeps a project and a session that still have requests", () => {
    const kept = memory({ project: "/p/a", session: token("a2"), query: "zeta" });
    expect(fitHistoryMemory(kept, entries)).toEqual(kept);
    const everywhere = memory({ session: token("b1") });
    expect(fitHistoryMemory(everywhere, entries)).toEqual(everywhere);
  });

  it("drops a session that is gone but keeps its project, and drops a project that is gone with its session", () => {
    const sessionGone = memory({ project: "/p/a", session: token("b1"), query: "q" });
    expect(fitHistoryMemory(sessionGone, entries)).toEqual({ ...sessionGone, session: ALL_HISTORY_SESSIONS });
    const projectGone = memory({ project: "/p/z", session: token("a1"), query: "q" });
    expect(fitHistoryMemory(projectGone, entries)).toEqual({
      ...projectGone,
      project: ALL_HISTORY_PROJECTS,
      session: ALL_HISTORY_SESSIONS,
    });
  });
});
