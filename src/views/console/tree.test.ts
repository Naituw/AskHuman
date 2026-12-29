import { describe, expect, it } from "vitest";
import type { AgentRecord } from "../../lib/types";
import sidebarSource from "./Sidebar.vue?raw";
import agentsSource from "../AgentsView.vue?raw";
import { buildSessionTree, buildSessionTreeEntries, sessionCollaboration, sessionProjects, withAncestors } from "./tree";

function session(sessionId: string, parent?: string, patch: Partial<AgentRecord> = {}): AgentRecord {
  return {
    kind: "codex", sessionId, startedAt: 1, lastActivity: 2, state: "idle",
    parentSessionId: parent, supervisorSessionId: parent, ...patch,
  };
}
const project = (items: AgentRecord[], ...folded: string[]) => buildSessionTree(items, new Set(folded));

describe("console session tree", () => {
  it("preserves root and sibling order and caps indentation without losing depth", () => {
    const rows = project([
      session("d", "c"), session("a", "root"), session("other"), session("root"),
      session("b", "a"), session("c", "b"), session("last", "root"),
    ]);
    expect(rows.map(r => r.record.sessionId)).toEqual(["other", "root", "a", "b", "c", "d", "last"]);
    expect(rows.map(r => r.depth)).toEqual([0, 0, 1, 2, 3, 4, 1]);
    expect(rows.map(r => r.visualDepth)).toEqual([0, 0, 1, 2, 3, 3, 1]);
    expect(rows[2]).toMatchObject({ isLastSibling: false, isAdoptedEdge: false });
    expect(rows[5].ancestorGuides).toEqual([true, false, false]);
    expect(rows[6].isLastSibling).toBe(true);
  });

  it("keeps active branches and their idle ancestors ahead of one inactive disclosure", () => {
    const items = [
      session("root", undefined, { state: "working" }),
      session("quiet", "root"), session("nested", "quiet", { state: "ended" }),
      session("mid", "root"), session("active", "mid", { state: "working" }),
      session("done", "root", { state: "ended" }),
    ];
    expect(buildSessionTreeEntries(items, new Set())).toMatchObject([
      { key: "root", row: { hasVisibleChildren: true } },
      { key: "mid", row: { hasVisibleChildren: true, isLastSibling: false, edgeContinuesDown: true } },
      { key: "active", row: { hasVisibleChildren: false, isLastSibling: true } },
      { kind: "disclosure", row: {
        parentKey: "root", depth: 1, idleCount: 1, endedCount: 2, totalCount: 3,
        isExpanded: false, isLastSibling: true, edgeContinuesDown: false,
      } },
    ]);
    expect(buildSessionTreeEntries(items, new Set(["root"]))).toMatchObject([
      { key: "root", row: { folded: true, hasVisibleChildren: false, descendantCount: 5 } },
    ]);
  });

  it.each(["idle", "ended"] as const)("reveals a whole %s subtree except for manual folds", state => {
    const items = [session("root", undefined, { state }), session("mid", "root", { state }), session("leaf", "mid", { state })];
    const expanded = new Set(["root"]);
    expect(buildSessionTreeEntries(items, new Set())).toMatchObject([
      { key: "root", row: { hasVisibleChildren: true } },
      { kind: "disclosure", row: {
        parentState: state, totalCount: 2, isExpanded: false, isLastSibling: true, edgeContinuesDown: false,
      } },
    ]);
    expect(buildSessionTreeEntries(items, new Set(), expanded)).toMatchObject([
      { key: "root" },
      { kind: "disclosure", row: { isExpanded: true, isLastSibling: false, edgeContinuesDown: true } },
      { key: "mid", row: { depth: 1, hasVisibleChildren: true } },
      { key: "leaf", row: { depth: 2, hasVisibleChildren: false } },
    ]);
    expect(buildSessionTreeEntries(items, new Set(["mid"]), expanded)).toMatchObject([
      { key: "root" }, { kind: "disclosure" }, { key: "mid", row: { folded: true, hasVisibleChildren: false } },
    ]);
  });

  it("previews distinct normalized kinds in display order before capping the stack", () => {
    const entries = buildSessionTreeEntries([
      session("root"), session("first", "root"),
      session("duplicate", "root", { kind: " Codex " as AgentRecord["kind"] }),
      session("second", "root", { kind: "pi" }), session("third", "root", { kind: "grok" }),
      session("nested", "first", { kind: "claude" }),
    ], new Set());
    expect(entries[1].row).toMatchObject({ totalCount: 5, previewAgents: ["codex", "claude", "pi"] });
  });

  it.each([
    { kinds: ["pi"], preview: ["pi"] },
    { kinds: ["pi", "pi"], preview: ["pi", "pi"] },
    { kinds: ["pi", "pi", "claude"], preview: ["pi", "claude", "pi"] },
    { kinds: ["pi", "pi", "pi", "pi", "pi"], preview: ["pi", "pi", "pi"] },
  ] as const)("fills preview slots from nested sessions for $kinds", ({ kinds, preview }) => {
    const items = kinds.map((kind, i) => session(String(i), i ? "0" : "root", { kind }));
    const [, disclosure] = buildSessionTreeEntries([session("root"), ...items], new Set());
    expect(disclosure.row).toMatchObject({ totalCount: kinds.length, previewAgents: preview });
  });

  it.each([false, true])("continues the capped rail through depth four with a following sibling: %s", sibling => {
    const items = [session("root"), session("a", "root"), session("b", "a"), session("c", "b"), session("leaf", "c")];
    if (sibling) items.push(session("last", "b"));
    const rows = project(items);
    expect(rows[3]).toMatchObject({ depth: 3, isLastSibling: !sibling, hasVisibleChildren: true, edgeContinuesDown: true });
    expect(rows[4]).toMatchObject({ depth: 4, isLastSibling: true, hasVisibleChildren: false, edgeContinuesDown: sibling });
    if (sibling) expect(rows[5]).toMatchObject({ depth: 3, hasVisibleChildren: false, edgeContinuesDown: false });
  });

  it("counts nested idle sessions waiting on work in a folded subtree", () => {
    const [root] = project([
      session("root"),
      session("parent", "root", { quiescence: "waitingChildren" }),
      session("background", "parent", { quiescence: "parkedOnBackground" }),
      session("idle", "root"),
    ], "root");
    expect(root).toMatchObject({ folded: true, descendantCount: 3, activeDescendantCount: 2 });
  });

  it("counts silent children under their birth parent with a solid edge", () => {
    const child = session("child", "parent", { silent: true, supervisorSessionId: null, state: "working" });
    const parent = session("parent");
    const rows = project([child, parent]);
    expect(rows[0]).toMatchObject({ record: parent, descendantCount: 1, activeDescendantCount: 1 });
    expect(rows[1]).toMatchObject({ record: child, depth: 1, isAdoptedEdge: false, isDetachedFromParent: false });
  });

  it("keeps silent children with missing or cyclic parents at the root without a detached tag", () => {
    const silent = { silent: true, supervisorSessionId: null };
    const items = [session("child", "outside", silent), session("a", "b", silent), session("b", "a", silent)];
    const rows = project(items);
    expect(rows.map(r => r.record)).toEqual(items);
    for (const row of rows) expect(row).toMatchObject({ depth: 0, isDetachedFromParent: false });
  });

  it("promotes detached children and moves adopted sessions away from their birth parent", () => {
    const rows = project([
      session("parent"), session("detached", "parent", { spawnedByCollab: true, supervisorSessionId: null }),
      session("adopted", "parent", { spawnedByCollab: true, supervisorSessionId: "new" }), session("new"),
      session("independent", undefined, { supervisorSessionId: "new" }),
    ]);
    expect(rows[0].hasChildren).toBe(false);
    expect(rows[1]).toMatchObject({ depth: 0, isDetachedFromParent: true });
    expect(rows[2].descendantCount).toBe(2);
    for (const r of rows.slice(3)) expect(r).toMatchObject({ depth: 1, isAdoptedEdge: true, isDetachedFromParent: false });
  });

  it("mounts ended collaboration children under their birth parent without a detached or adopted tag", () => {
    const parent = session("parent", undefined, { state: "working" });
    const ended = session("child", "parent", { state: "ended", spawnedByCollab: true, supervisorSessionId: null });
    const adopted = { ...ended, sessionId: "adopted", supervisorSessionId: "other" };
    const rows = project([ended, adopted, parent, session("other")]);
    expect(rows[0]).toMatchObject({ record: parent, descendantCount: 2, activeDescendantCount: 0 });
    for (const row of rows.slice(1, 3)) {
      expect(row).toMatchObject({ depth: 1, isDetachedFromParent: false, isAdoptedEdge: false });
    }
    expect(withAncestors([parent, ended], a => a === ended)).toEqual([parent, ended]);
    expect(project([parent, ended], "parent")).toHaveLength(1);
  });

  it.each(["working", "ended"] as const)("links a %s child across projects only on its own host", state => {
    const parent = session("parent", undefined, { cwd: "/work/one", title: "Coordinator" });
    const child = session("child", "parent", {
      cwd: "/work/two", spawnedByCollab: true, state, supervisorSessionId: state === "ended" ? null : "parent",
    });
    const remote = { ...parent, hostId: "remote" };
    expect(project([child])[0]).toMatchObject({ depth: 0, isDetachedFromParent: false });
    expect(sessionCollaboration(child, [remote, parent, child])?.links).toEqual([
      { role: "parent", label: "Coordinator", target: parent },
    ]);
    expect(sessionCollaboration(child, [remote, child])?.links[0].target).toBeUndefined();
  });

  it("groups by the visible root on each host, preserving actual row directories and direct edges", () => {
    const parent = session("p", "missing", { cwd: "/work/app", projectName: "App" });
    const child = session("c", "p", { cwd: "/work/feature" });
    const items = [
      session("leaf", "c", { cwd: child.cwd, silent: true, supervisorSessionId: null, state: "working" }),
      session("done", "c", { cwd: parent.cwd, state: "ended", spawnedByCollab: true, supervisorSessionId: "other" }),
      child, parent, session("unknown", "p"), session("detached", "p", { cwd: child.cwd, supervisorSessionId: null }),
      session("p", undefined, { hostId: "remote", cwd: child.cwd }),
    ];
    const groups = sessionProjects(items);
    expect(groups.map(g => g.key)).toEqual(["/work/app", "/work/feature", "remote::/work/feature"]);
    expect(groups[0]).toMatchObject({ path: parent.cwd, label: "App" });
    expect(project(groups[0].items).map(r => [r.record.sessionId, r.depth, r.childDirectory])).toEqual([
      ["p", 0, undefined], ["c", 1, child.cwd], ["leaf", 2, undefined], ["done", 2, parent.cwd], ["unknown", 1, undefined],
    ]);
    expect(project(groups[1].items)[0].isDetachedFromParent).toBe(true);
    const filtered = sessionProjects(items, a => a.state === "working");
    expect(filtered).toHaveLength(1);
    expect(project(filtered[0].items).map(r => r.record)).toEqual([parent, child, items[0]]);
    expect(child.cwd).toBe("/work/feature");
  });

  it("keeps cross-project supervision visible at the root", () => {
    const rows = project([
      session("independent", undefined, { supervisorSessionId: "outside" }),
      session("born", "outside"), session("local"), session("child", "local"),
    ]);
    expect(rows.map(r => [r.depth, r.isCrossProjectSupervised])).toEqual([
      [0, true], [0, true], [0, false], [1, false],
    ]);
  });

  it("counts hidden descendants across nested folds and scopes keys to the host", () => {
    const items = [session("root"), session("a", "root"), session("b", "a", { state: "working" })]
      .map(a => ({ ...a, hostId: "remote" }));
    expect(project(items, "root")).toHaveLength(3);
    const rows = project(items, "remote::root", "remote::a");
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({ folded: true, descendantCount: 2, activeDescendantCount: 1 });
  });

  it("keeps missing parents, self edges and cycles at the root", () => {
    const items = [session("a", "b"), session("b", "a"), session("self", "self"), session("missing", "outside")];
    const rows = project(items);
    expect(rows.map(r => r.record)).toEqual(items);
    expect(rows.every(r => r.depth === 0 && !r.hasChildren)).toBe(true);
  });

  it("bounds supervision walks at sixteen hops", () => {
    const rows = project(Array.from({ length: 18 }, (_, i) => session(String(i), i ? String(i - 1) : undefined)));
    expect(rows[16].depth).toBe(16);
    expect(rows[17].depth).toBe(0);
  });

  it.each(["working", "idle"] as const)("retains only matching sessions and their ancestors for %s", state => {
    const other = state === "working" ? "idle" : "working";
    const items = [
      session("a", undefined, { state: other }), session("b", "a", { state: other }),
      session("c", "b", { state }), session("sibling", "a", { state: other }),
    ];
    expect(withAncestors(items, a => a.state === state)).toEqual(items.slice(0, 3));
  });
});

it("uses no emoji or dingbats in the console templates or styles", () => {
  for (const source of [sidebarSource, agentsSource]) {
    expect(source.slice(source.indexOf("<template>"))).not.toMatch(/[\p{Extended_Pictographic}\u2700-\u27bf]/u);
  }
});
