import { describe, expect, it } from "vitest";
import type { PopupInboxRequest } from "../../lib/types";
import { groupPages, type HeldPage, type PageMarks, type PageProjection, type PageRow } from "./noteGroups";
import { collapseRequests, defaultOpenTarget, finish, orderedRequests } from "./inboxCollapse";
import { inboxTitle, nextInboxRequest } from "./inboxQueue";
import {
  groupNotes, inboxGroups as legacyInboxGroups, inboxKind as legacyKind, inboxTitle as legacyTitle,
  legacyCollapseState, legacySidebar, nextInboxRequest as legacyNext, noteGroupKey,
} from "./legacyNoteGroups.testkit";

import { note, permission, question, PROJECT } from "./pageProjection.testkit";

const projectOrder = (requests: readonly PopupInboxRequest[]) => [...new Set(requests.map(r => r.project))];
const unmarked = { visited: new Set<string>(), drafts: new Set<string>(), secondary: new Set<string>() };
const project = (requests: PopupInboxRequest[], includeAsk = false, held: HeldPage | null = null, marks = unmarked) =>
  groupPages(requests, projectOrder(requests), { includeAsk, held }, marks);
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
    expect(ids(groupedRows([note("b", 5), note("a", 5)]))).toEqual([["a", "b"]]);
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

  it("takes only notes: a question or a permission request of the same session stands apart", () => {
    const requests = [note("n1", 1), question("q", 2), permission("p", 3), note("n2", 4)];
    expect(ids(groupedRows(requests))).toEqual([["n1", "n2"]]);
    expect(project(requests).byMember.get("q")!.sessionKey).toBeNull();
    expect(project(requests).byMember.get("p")!.sessionKey).toBeNull();
  });

  it("has no say about reading, setting aside or age: it looks at the requests it is given, nothing else", () => {
    // Read and Later marks describe a row without changing its membership.
    const old = note("old", 1, { createdAtMs: 1 }), fresh = note("fresh", 2, { createdAtMs: 9_999_999_999_999 });
    expect(ids(rows(project([fresh, old], false, null, { ...unmarked, visited: new Set(["fresh"]), secondary: new Set(["old"]) })))).toEqual([["old", "fresh"]]);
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

function permutations<T>(items: readonly T[]): T[][] {
  if (!items.length) return [[]];
  return items.flatMap((item, index) =>
    permutations(items.filter((_, i) => i !== index)).map(rest => [item, ...rest]));
}

function marksFromMasks(requests: readonly PopupInboxRequest[], visited: number, drafts: number, secondary: number): PageMarks {
  const flag = (mask: number) => new Set(requests.filter((_, i) => mask & (1 << i)).map(r => r.requestId));
  return { visited: flag(visited), drafts: flag(drafts), secondary: flag(secondary) };
}

function expectIndexes(pending: readonly PopupInboxRequest[], projection: PageProjection) {
  const projected = rows(projection);
  expect(projected.flatMap(row => row.memberIds).sort()).toEqual(pending.map(r => r.requestId).sort());
  expect(projection.byMember.size).toBe(pending.length);
  expect(projection.byRowKey.size).toBe(projected.length);
  for (const row of projected) {
    expect(projection.byRowKey.get(row.rowKey)).toBe(row);
    for (const id of row.memberIds) expect(projection.byMember.get(id)).toBe(row);
  }
}

function checkLegacy(pending: PopupInboxRequest[], order: string[], marks: PageMarks) {
  const actual = groupPages(pending, order, { includeAsk: false, held: null }, marks);
  const old = legacySidebar({
    groups: legacyInboxGroups(pending, order), noteGroups: groupNotes(pending), ...marks,
    arriving: new Set(), flashed: new Set(), selectedId: null,
  });

  expect(actual.projects.map(group => ({
    path: group.path,
    count: group.requestCount,
    rows: group.rows.map(row => ({
      id: row.representativeId, members: row.memberIds, folded: row.memberIds.length > 1,
      face: row.face, faceId: row.faceId, faceTime: row.faceTime, title: inboxTitle(row.face), sessionTitle: row.sessionTitle,
      project: row.project, sessionKey: row.sessionKey, noteIds: row.noteIds, askId: row.askId,
      noteCount: row.noteCount, unread: row.unread, draft: row.hasDraft, later: row.allLater,
      canAcknowledgeAll: row.canAcknowledgeAll, sortId: row.sortId, firstId: row.firstId, sortSequence: row.sortSequence,
    })),
  }))).toEqual(old.listing.map(group => ({
    path: group.path,
    count: group.count,
    rows: group.rows.map(row => ({
      id: row.id, members: row.members.map(r => r.requestId), folded: row.folded,
      face: old.face(row), faceId: old.face(row).requestId, faceTime: old.face(row).createdAtMs,
      title: legacyTitle(old.face(row)), sessionTitle: old.sessionTitle(row),
      project: group.path, sessionKey: noteGroupKey(row.members[0]),
      noteIds: row.members.filter(r => legacyKind(r) === "note").map(r => r.requestId),
      askId: legacyKind(old.face(row)) === "ask" ? row.id : null,
      noteCount: row.members.filter(r => legacyKind(r) === "note").length,
      unread: old.isUnread(row), draft: old.isDraft(row), later: old.isSecondary(row),
      canAcknowledgeAll: row.folded && !old.isDraft(row),
      sortId: row.id, firstId: row.id, sortSequence: row.members[0].sequence,
    })),
  })));

  const legacyOrder = old.listing.flatMap(group => group.rows.map((row) => ({ requestId: row.id, project: group.path })));
  const nextOrder = rows(actual).map(row => ({ requestId: row.representativeId, project: row.project }));
  for (const request of pending) {
    const clicked = actual.byMember.get(request.requestId)!.representativeId;
    const oldClicked = old.listing.flatMap(group => group.rows).find(row => row.members.includes(request))!.id;
    expect(clicked).toBe(oldClicked);
    const removed = new Set([clicked, ...old.listing.flatMap(group => group.rows.filter(old.isSecondary).map(row => row.id))]);
    expect(nextInboxRequest(nextOrder, clicked, removed)).toBe(legacyNext(legacyOrder, oldClicked, removed));
  }
  expectIndexes(pending, actual);
}

describe("page projection", () => {
  it("matches legacy rows with asks disabled", () => {
    const pending = [
      note("n-b", 2, { agentSessionTitle: "  " }),
      note("n-a", 2, { agentSessionTitle: "Earlier title" }),
      note("n-c", 3, { project: ` ${PROJECT} `, createdAtMs: 9 }),
      question("q", 2), question("stop", 1, { kind: "stop", project: "/other" }), permission("p", 3),
    ];
    const order = [` ${PROJECT} `, "/other", PROJECT, "/empty"];
    for (const perm of permutations(pending)) checkLegacy(perm, order, marksFromMasks(perm, 0b001101, 0b110010, 0b100111));
    for (const mask of [0, 1, 2, 3, 7, 21, 42, 63]) {
      for (const flag of [0, 1, 2]) {
        const masks = [0, 0, 0];
        masks[flag] = mask;
        checkLegacy(pending, order, marksFromMasks(pending, masks[0], masks[1], masks[2]));
      }
    }
    for (const patch of [{ project: "" }, { agentKind: null }, { agentSessionId: undefined }]) {
      checkLegacy([note("a", 1, patch), note("b", 1, patch)], [PROJECT, ""], unmarked);
    }

    let seed = 0x5031a;
    const pick = (max: number) => {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      return (seed >>> 8) % max;
    };
    for (let i = 0; i < 160; i++) {
      const generated = Array.from({ length: pick(12) }, (_, n) => {
        const id = `id${n}`, sequence = pick(5), kind = pick(5);
        const patch = {
          project: [PROJECT, ` ${PROJECT} `, "/other", ""][pick(4)],
          agentKind: [null, "codex", " codex ", "claude"][pick(4)] as PopupInboxRequest["agentKind"],
          agentSessionId: ["s1", " s1 ", "s2", null][pick(4)],
          agentSessionTitle: [" title ", " ", null][pick(3)],
          createdAtMs: pick(50),
        };
        if (kind === 0) return { ...permission(id, sequence), ...patch };
        if (kind === 1 || kind === 2) return question(id, sequence, { ...patch, kind: kind === 1 ? "ask" : "stop" });
        return note(id, sequence, patch);
      });
      checkLegacy(generated, projectOrder(generated).reverse(), marksFromMasks(generated, pick(4096), pick(4096), pick(4096)));
    }
  });

  it("separates sort point, representative and face", () => {
    const n1 = note("a-note", 2, { agentSessionTitle: "First", createdAtMs: 50 });
    const n2 = note("b-note", 2, { agentSessionTitle: "Latest note", createdAtMs: 2 });
    const other = question("c-side", 2, { agentSessionId: "elsewhere" });
    const q = question("q", 7, { agentSessionTitle: "  Question title  ", createdAtMs: 4 });
    const input = [q, n2, other, n1];
    const pending = project(input, true);
    expectIndexes(input, pending);
    expect(rows(pending).map(r => r.representativeId)).toEqual(["q", "c-side"]);
    const row = pending.byMember.get("q")!;
    expect(row).toMatchObject({
      firstId: "a-note", sortId: "a-note", sortSequence: 2, representativeId: "q", faceId: "q", faceTime: 4,
      memberIds: ["a-note", "b-note", "q"], noteIds: ["a-note", "b-note"], askId: "q", sessionTitle: "Question title",
    });
    expect(row.face).toBe(q);
    expect(row.rowKey).not.toBe(project([q], true).byMember.get("q")!.rowKey);
    expect(row.rowKey).not.toBe(q.requestId);
    const earlyQ = { ...q, sequence: 1, agentSessionTitle: "" };
    expect(project([n2, n1, earlyQ], true).byMember.get("q")).toMatchObject({
      firstId: "q", sortId: "q", sortSequence: 1, representativeId: "q", faceId: "q",
      memberIds: ["a-note", "b-note", "q"], sessionTitle: "Latest note",
    });
    expect(project([n2, n1]).byMember.get("a-note")).toMatchObject({
      firstId: "a-note", representativeId: "a-note", faceId: "b-note", faceTime: 2, sessionTitle: "Latest note",
    });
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
      const result = project(pending, true, null, { ...unmarked, secondary: new Set(["n2", "next"]) });
      expectIndexes(pending, result);
      expect(result.byMember.get("n1")!.memberIds).toEqual(count === 1 ? ["n1", "n2", "next"] : ["n1", "n2"]);
      for (const request of noise) expect(result.byMember.get(request.requestId)!.memberIds).toEqual([request.requestId]);
    }
    for (const ask of asks) expect(project([...notes, ask], true).byMember.get(ask.requestId)!.noteIds).toEqual(["n1", "n2"]);
  });

  it("keeps exactly the held members until release", () => {
    const n1 = note("n1", 1), n2 = note("n2", 2), q1 = question("q1", 3), q2 = question("q2", 4);
    const n3 = note("n3", 5), n4 = note("n4", 6), q3 = question("q3", 7);
    const sessionKey = project([n1, n2, q1], true).byMember.get("q1")!.sessionKey!;
    const held = { visitKey: "visit", sessionKey, askId: "q1", memberIds: ["n1", "n2", "q1"] };
    function check(pending: PopupInboxRequest[], lock: HeldPage | null, expected: string[][]) {
      const result = project(pending, true, lock);
      expect(ids(rows(result))).toEqual(expected);
      expectIndexes(pending, result);
    }
    check([n1, n2, q1, q2], held, [["n1", "n2", "q1"], ["q2"]]);
    check([n1, n2, q1, q2, n3, n4, q3], held, [["n1", "n2", "q1"], ["q2"], ["n3"], ["n4"], ["q3"]]);
    check([n2, q1, q2, n3, n4], held, [["n2", "q1"], ["q2"], ["n3"], ["n4"]]);
    check([q1, q2, n3, n4], held, [["q1"], ["q2"], ["n3", "n4"]]);
    check([n1, n2, q2, n3], held, [["n1", "n2", "n3", "q2"]]);
    check([n1, n2, q2, n3, q3], held, [["n1", "n2", "n3"], ["q2"], ["q3"]]);
    check([n1, n2, q1, n3], held, [["n1", "n2", "n3", "q1"]]);
    check([n1, n2, q1, q2, n3], null, [["n1", "n2", "n3"], ["q1"], ["q2"]]);
    check([n1, n2, q1, n3], null, [["n1", "n2", "n3", "q1"]]);
  });

  it("matches legacy collapse slices for keep, without, an outgoing row and notes held on screen after sending", () => {
    const requests = [question("out", 4), note("n2", 2), question("next", 5), note("n1", 1), note("n3", 3)];
    const groupOrder = projectOrder(requests);
    const active = "out", lastBrowsed = "n1", view = "expanded" as const;
    const marks = { visited: new Set(["n1", "out"]), secondary: new Set(["n2", "next"]), drafts: new Set(["n2"]) };
    const sample = (terminalIds: string[], options: { keep?: string; without?: string }) => {
      const terminals = new Set(terminalIds);
      const painted = groupPages(requests, groupOrder, { includeAsk: false, held: null }, marks);
      checkLegacy(requests, groupOrder, marks);
      const pending = requests.filter(r => r.requestId !== options.without && (!terminals.has(r.requestId) || r.requestId === options.keep));
      const projection = groupPages(pending, groupOrder, { includeAsk: false, held: null }, marks);
      const actual = { requests: collapseRequests(pending, projection), groupOrder, active, view, lastBrowsed };
      const legacy = legacyCollapseState({ value: requests }, terminals, { value: marks.secondary }, { value: marks.visited },
        { value: groupOrder }, { value: active }, { value: view }, lastBrowsed, options);
      expect({ ...actual, requests: actual.requests.map(({ sortSequence, sortId, ...r }) => {
        expect(sortId).toBe(r.requestId);
        return { ...r, sequence: sortSequence };
      }) }).toEqual(legacy);
      const ordered = legacyInboxGroups(legacy.requests, groupOrder).flatMap(group => group.requests);
      expect(orderedRequests(actual).map(r => r.requestId)).toEqual(ordered.map(r => r.requestId));
      expect(defaultOpenTarget(actual)).toBe((ordered.find(r => r.requestId === lastBrowsed) ?? ordered.find(r => !r.visited) ?? ordered[0])?.requestId ?? null);
      if (options.keep === "out") {
        const excluded = new Set(["out", ...ordered.filter(r => r.secondary).map(r => r.requestId)]);
        expect(finish(actual, active).state.active).toBe(legacyNext(ordered, active, excluded));
      }
      return { painted, projection };
    };

    sample([], { without: "next" });
    sample(["out", "n2"], { keep: "out", without: "next" });
    const outgoing = sample(["out"], { keep: "out" });
    expect(outgoing.painted.byMember.get("out")!.representativeId).toBe("out");
    expect(outgoing.projection.byMember.get("out")!.representativeId).toBe("out");
    const sent = sample(["n1", "n2"], {});
    expect(sent.painted.byMember.get("n3")!.memberIds).toEqual(["n1", "n2", "n3"]);
    expect(sent.projection.byMember.get("n3")!.memberIds).toEqual(["n3"]);
    expect(sent.projection.byMember.has("n1")).toBe(false);
    sample(["n1", "n2", "n3"], { keep: "n1" });
  });
});
