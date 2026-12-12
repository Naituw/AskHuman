// @vitest-environment node
import { describe, expect, it } from "vitest";
import type { PopupInboxRequest } from "../../lib/types";
import { groupPages, pageCounts, type HeldPage, type PageProjection, type PageRow } from "./requestPageProjection";
import { awayReport, note, permission, question } from "./pageProjection.testkit";

const projectOrder = (requests: readonly PopupInboxRequest[]) => [...new Set(requests.map(r => r.project))];
const unmarked = { visited: new Set<string>(), drafts: new Set<string>(), secondary: new Set<string>() };
const project = (requests: PopupInboxRequest[], held: HeldPage | null = null, marks = unmarked) =>
  groupPages(requests, projectOrder(requests), held, marks);
const rows = (projection: PageProjection) => projection.projects.flatMap(g => g.rows);
const groupedRows = (requests: PopupInboxRequest[]) => rows(project(requests)).filter(row => row.memberIds.length > 1);
const ids = (groups: readonly PageRow[]) => groups.map(g => g.memberIds);

describe("which notes form a group (docs/specs/agent-note-groups.md H1)", () => {
  it("joins two notes of one session, oldest first, and the oldest stands for the group", () => {
    const groups = groupedRows([note("n3", 3), note("n1", 1), note("n2", 2)]);
    expect(ids(groups)).toEqual([["n1", "n2", "n3"]]);
    expect(groups[0].representativeId).toBe("n1");
  });

  it("orders notes that arrived together by their id", () => {
    const ordered = ["B", "a", "a1", "b", "\uE000", "\u{10000}"];
    expect(ids(groupedRows([...ordered].reverse().map(id => note(id, 5))))).toEqual([ordered]);
  });

  it("does not group a single note: the page stays the single-note page", () => {
    expect(groupedRows([note("n1", 1)])).toEqual([]);
    expect(groupedRows([])).toEqual([]);
  });

  it("keeps different sessions apart, whichever of the three identifiers differs", () => {
    const requests = [
      note("a1", 1), note("a2", 2),
      note("b1", 3, { agentSessionId: "s2" }), note("b2", 4, { agentSessionId: "s2" }),
      note("c1", 5, { agentKind: "claude" }), note("c2", 6, { agentKind: "claude" }),
      note("d1", 7, { project: "/work/other" }), note("d2", 8, { project: "/work/other" }),
    ];
    expect(ids(groupedRows(requests))).toEqual([["a1", "a2"], ["b1", "b2"], ["c1", "c2"], ["d1", "d2"]]);
  });

  it("leaves a note alone when its project, Agent or session id cannot be told", () => {
    for (const patch of [{ agentSessionId: null }, { agentSessionId: "  " }, { agentKind: null }, { agentKind: "" }, { project: "" }] as const) {
      const requests = [note("a", 1, patch), note("b", 2, patch), note("c", 3)];
      expect(groupedRows(requests), JSON.stringify(patch)).toEqual([]);
      expect(project(requests).byMember.get("a")!.sessionKey, JSON.stringify(patch)).toBeNull();
    }
    const missing = note("m", 4);
    delete missing.agentSessionId;
    expect(project([missing]).byMember.get("m")!.sessionKey).toBeNull();
  });

  it("has no say about reading, setting aside or age: it looks at the requests it is given, nothing else", () => {
    // Read and Later marks describe a row without changing its membership.
    const old = note("old", 1, { createdAtMs: 1 }), fresh = note("fresh", 2, { createdAtMs: 9_999_999_999_999 });
    expect(ids(rows(project([fresh, old], null, { ...unmarked, visited: new Set(["fresh"]), secondary: new Set(["old"]) })))).toEqual([["old", "fresh"]]);
  });

  it("keeps the anchor when a newer note arrives, and hands it to the next oldest when the anchor leaves", () => {
    const first = [note("n1", 1), note("n2", 2)];
    expect(groupedRows(first)[0].representativeId).toBe("n1");
    expect(groupedRows([...first, note("n3", 3)])[0].representativeId).toBe("n1");
    expect(groupedRows([note("n2", 2), note("n3", 3)])[0].representativeId).toBe("n2");
  });

  it("grows and shrinks with the requests: the group is gone once one note is left", () => {
    expect(ids(groupedRows([note("n1", 1), note("n2", 2), note("n3", 3)]))).toEqual([["n1", "n2", "n3"]]);
    expect(ids(groupedRows([note("n1", 1), note("n3", 3)]))).toEqual([["n1", "n3"]]);
    expect(groupedRows([note("n3", 3)])).toEqual([]);
  });

  it("trims the identifiers, so a stray space does not split a session", () => {
    expect(ids(groupedRows([note("a", 1, { agentSessionId: " s1 " }), note("b", 2)]))).toEqual([["a", "b"]]);
  });

  it("is a pure function of its input", () => {
    const requests = [note("n2", 2), note("n1", 1)];
    const before = JSON.stringify(requests);
    groupedRows(requests);
    expect(JSON.stringify(requests)).toBe(before);
  });
});

function expectIndexes(pending: readonly PopupInboxRequest[], projection: PageProjection) {
  const projected = rows(projection);
  expect(projected.flatMap(row => row.memberIds).sort()).toEqual(pending.map(r => r.requestId).sort());
  expect(projection.byMember.size).toBe(pending.length);
  expect(projection.byRowKey.size).toBe(projected.length);
  for (const row of projected) {
    expect(projection.byRowKey.get(row.rowKey)).toBe(row);
    expect(row.memberIds[row.memberIds.length - 1]).toBe(row.faceId);
    for (const id of row.memberIds) expect(projection.byMember.get(id)).toBe(row);
  }
}

describe("page projection", () => {
  it("counts the away reports among a row's notes without taking them out of the notes", () => {
    const [folded] = groupedRows([note("n1", 1), awayReport("r2", 2), awayReport("r3", 3)]);
    expect([folded.noteCount, folded.reportCount]).toEqual([3, 2]);
    const [mixed] = rows(project([awayReport("r1", 1), note("n2", 2), question("q1", 3)]));
    expect([mixed.noteCount, mixed.reportCount]).toEqual([2, 1]);
    // A question is not a report, and a row of ordinary notes has none.
    expect(rows(project([question("q9", 1)]))[0].reportCount).toBe(0);
    expect(groupedRows([note("n1", 1), note("n2", 2)])[0].reportCount).toBe(0);
  });

  it("separates sort point, representative and face", () => {
    const n1 = note("a-note", 2, { agentSessionTitle: "First", createdAtMs: 50 });
    const n2 = note("b-note", 2, { agentSessionTitle: "Latest note", createdAtMs: 2 });
    const other = question("c-side", 2, { agentSessionId: "elsewhere" });
    const q = question("q", 7, { agentSessionTitle: "  Question title  ", createdAtMs: 4 });
    const input = [q, n2, other, n1];
    const pending = project(input);
    expectIndexes(input, pending);
    expect(rows(pending).map(r => r.representativeId)).toEqual(["q", "c-side"]);
    const row = pending.byMember.get("q")!;
    expect(row).toMatchObject({
      firstId: "a-note", sortId: "a-note", sortSequence: 2, representativeId: "q", faceId: "q", faceTime: 4,
      memberIds: ["a-note", "b-note", "q"], noteIds: ["a-note", "b-note"], askId: "q", sessionTitle: "Question title",
    });
    expect(row.face).toBe(q);
    expect(row.rowKey).toBe(project([q]).byMember.get("q")!.rowKey);
    expect(row.rowKey).toBe(JSON.stringify(["ask", "q"]));
    const earlyQ = { ...q, sequence: 1, agentSessionTitle: "" };
    expect(project([n2, n1, earlyQ]).byMember.get("q")).toMatchObject({
      firstId: "q", sortId: "q", sortSequence: 1, representativeId: "q", faceId: "q",
      memberIds: ["q"], sessionTitle: "",
    });
    expect(project([n2, n1]).byMember.get("a-note")).toMatchObject({
      firstId: "a-note", representativeId: "a-note", faceId: "b-note", faceTime: 2, sessionTitle: "Latest note",
    });
  });

  it("gives both sides of an equal-sequence question independent keys and marks", () => {
    const n1 = note("B", 5), q = question("a", 5), n3 = note("a1", 5), n4 = note("b", 5);
    const pending = [n4, n1, n3, q];
    const result = project(pending, null, {
      visited: new Set(["B", "a"]), drafts: new Set(["b"]), secondary: new Set(["B", "a"]),
    });
    expectIndexes(pending, result);
    expect(ids(rows(result))).toEqual([["B", "a"], ["a1", "b"]]);
    expect(pageCounts(result.projects)).toEqual({ pending: 1, notes: 1 });
    expect(result.byMember.get("a")).toMatchObject({ representativeId: "a", faceId: "a", unread: false, allLater: true, hasDraft: false });
    expect(result.byMember.get("b")).toMatchObject({ representativeId: "a1", faceId: "b", unread: true, allLater: false, hasDraft: true });
    expect(result.byMember.get("b")!.rowKey).toBe(project([q, n3]).byMember.get("a1")!.rowKey);
    expect(result.byMember.get("b")!.rowKey).toBe(JSON.stringify(["notes", "a1"]));
    expect(ids(rows(project([n4, n3, question("q2", 6)])))).toEqual([["a1", "b", "q2"]]);
  });

  it("projects 0–3 asks by display eligibility", () => {
    const notes = [note("n1", 1), note("n2", 2)];
    const next = question("next", 3);
    if (next.interaction.type !== "ask") throw new Error("Expected an ask interaction");
    next.interaction.request.todoQueue = true;
    const asks = [next, question("native", 4, { kind: "ask" }), question("no-source-guarantee", 5, { source: "" })];
    const noise = [question("stop", 6, { kind: "stop" }), permission("permission", 7),
      question("no-project", 8, { project: " " }), question("no-agent", 9, { agentKind: null }),
      question("no-session", 10, { agentSessionId: "" })];
    for (let count = 0; count <= asks.length; count++) {
      const pending = [...notes, ...asks.slice(0, count), ...noise];
      const result = project(pending, null, { ...unmarked, secondary: new Set(["n2", "next"]) });
      expectIndexes(pending, result);
      expect(result.byMember.get("n1")!.memberIds).toEqual(count === 1 ? ["n1", "n2", "next"] : ["n1", "n2"]);
      for (const request of noise) expect(result.byMember.get(request.requestId)!.memberIds).toEqual([request.requestId]);
    }
    for (const ask of asks) expect(project([...notes, ask]).byMember.get(ask.requestId)!.noteIds).toEqual(["n1", "n2"]);
  });

  it("keeps exactly the held members until release", () => {
    const n1 = note("n1", 1), n2 = note("n2", 2), q1 = question("q1", 3), q2 = question("q2", 4);
    const n3 = note("n3", 5), n4 = note("n4", 6), q3 = question("q3", 7);
    const sessionKey = project([n1, n2, q1]).byMember.get("q1")!.sessionKey!;
    const held = { visitKey: "visit", sessionKey, askId: "q1", memberIds: ["n1", "n2", "q1"] };
    function check(pending: PopupInboxRequest[], lock: HeldPage | null, expected: string[][]) {
      const result = project(pending, lock);
      expect(ids(rows(result))).toEqual(expected);
      expectIndexes(pending, result);
    }
    check([n1, n2, q1, q2], held, [["n1", "n2", "q1"], ["q2"]]);
    check([n1, n2, q1, q2, n3, n4, q3], held, [["n1", "n2", "q1"], ["q2"], ["n3", "n4"], ["q3"]]);
    check([n2, q1, q2, n3, n4], held, [["n2", "q1"], ["q2"], ["n3", "n4"]]);
    check([q1, q2, n3, n4], held, [["q1"], ["q2"], ["n3", "n4"]]);
    check([n1, n2, q2, n3], held, [["n1", "n2", "q2"], ["n3"]]);
    check([n1, n2, q2, n3, q3], held, [["n1", "n2", "n3"], ["q2"], ["q3"]]);
    check([n1, n2, q1, n3], held, [["n1", "n2", "q1"], ["n3"]]);
    check([n1, n2, q1, q2, n3], null, [["n1", "n2", "n3"], ["q1"], ["q2"]]);
    check([n1, n2, q1, n3], null, [["n1", "n2", "q1"], ["n3"]]);
  });
});
