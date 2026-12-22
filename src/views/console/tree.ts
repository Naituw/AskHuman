import { recordSelectionKey } from "../../lib/desktopV7";
import type { AgentRecord } from "../../lib/types";

export interface TreeRow {
  record: AgentRecord;
  depth: number;
  visualDepth: number;
  isAdoptedEdge: boolean;
  isCrossProjectSupervised: boolean;
  isDetachedFromParent: boolean;
  hasChildren: boolean;
  folded: boolean;
  descendantCount: number;
  activeDescendantCount: number;
  ancestorGuides: boolean[];
  isLastSibling: boolean;
}

export function treeParentId(record: AgentRecord) {
  return record.supervisorSessionId || (record.silent ? record.parentSessionId : undefined);
}

// The index belongs to one project on one host.
export function treeParentOf(record: AgentRecord, byId: ReadonlyMap<string, AgentRecord>): AgentRecord | undefined {
  const parentId = treeParentId(record);
  const parent = parentId && byId.get(parentId);
  if (!parent) return;
  let cursor: AgentRecord | undefined = parent;
  for (let hop = 0; cursor; hop++) {
    if (hop >= 16 || cursor === record) return;
    const nextId = treeParentId(cursor);
    cursor = nextId ? byId.get(nextId) : undefined;
  }
  return parent;
}

export function withAncestors(items: AgentRecord[], matches: (a: AgentRecord) => boolean): AgentRecord[] {
  const byId = new Map(items.map(a => [a.sessionId, a]));
  const visible = new Set<AgentRecord>();
  for (const item of items) {
    if (!matches(item)) continue;
    let current: AgentRecord | undefined = item;
    while (current && !visible.has(current)) {
      visible.add(current);
      current = treeParentOf(current, byId);
    }
  }
  return items.filter(item => visible.has(item));
}

export function buildSessionTree(items: AgentRecord[], folded: ReadonlySet<string>): TreeRow[] {
  const byId = new Map(items.map(a => [a.sessionId, a]));
  const children = new Map<AgentRecord | undefined, AgentRecord[]>();
  for (const item of items) {
    const parent = treeParentOf(item, byId);
    const siblings = children.get(parent);
    if (siblings) siblings.push(item);
    else children.set(parent, [item]);
  }

  const rows: TreeRow[] = [];
  function visit(record: AgentRecord, depth: number, ancestorGuides: boolean[], isLastSibling: boolean, hidden: boolean): TreeRow {
    const nested = children.get(record) ?? [];
    const row: TreeRow = {
      record, depth, visualDepth: Math.min(depth, 3), ancestorGuides, isLastSibling,
      isAdoptedEdge: depth > 0 && !!record.supervisorSessionId && record.supervisorSessionId !== record.parentSessionId,
      isCrossProjectSupervised: !!record.supervisorSessionId && !byId.has(record.supervisorSessionId),
      isDetachedFromParent: !!record.parentSessionId && !record.supervisorSessionId && !record.silent,
      hasChildren: nested.length > 0,
      folded: nested.length > 0 && folded.has(recordSelectionKey(record)),
      descendantCount: 0,
      activeDescendantCount: 0,
    };
    if (!hidden) rows.push(row);
    const guides = depth ? [...ancestorGuides, !isLastSibling] : [];
    nested.forEach((child, i) => {
      const sub = visit(child, depth + 1, guides, i === nested.length - 1, hidden || row.folded);
      row.descendantCount += 1 + sub.descendantCount;
      row.activeDescendantCount += Number(child.state === "working") + sub.activeDescendantCount;
    });
    return row;
  }
  const roots = children.get(undefined) ?? [];
  roots.forEach((root, i) => visit(root, 0, [], i === roots.length - 1, false));
  return rows;
}
