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

function isEndedSpawn(record: AgentRecord) {
  return record.state === "ended" && !!record.spawnedByCollab && !!record.parentSessionId;
}

export function treeParentId(record: AgentRecord) {
  if (isEndedSpawn(record)) return record.parentSessionId;
  return record.supervisorSessionId || (record.silent ? record.parentSessionId : undefined);
}

// Resolve detail links across all projects on this host, including folded and filtered rows.
export function sessionCollaboration(current: AgentRecord, records: AgentRecord[]) {
  const peers = records.filter(a => (a.hostId ?? "local") === (current.hostId ?? "local"));
  const { sessionId, parentSessionId, placementLabel } = current;
  const supervisorSessionId = isEndedSpawn(current) ? undefined : current.supervisorSessionId;
  const children = sessionId ? peers.filter(a => a.state !== "ended" && treeParentId(a) === sessionId).length : 0;
  if (!parentSessionId && !supervisorSessionId && !placementLabel && !children) return null;
  const links = [];
  for (const role of ["parent", "supervisor"] as const) {
    const id = role === "parent" ? parentSessionId : supervisorSessionId;
    if (!id || (role === "supervisor" && id === parentSessionId)) continue;
    const target = peers.find(a => a.sessionId === id);
    links.push({ role, target, label: target?.title || id.slice(0, 8) });
  }
  return { links, children, placementLabel };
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
    const parentId = treeParentId(record);
    const row: TreeRow = {
      record, depth, visualDepth: Math.min(depth, 3), ancestorGuides, isLastSibling,
      isAdoptedEdge: depth > 0 && parentId !== record.parentSessionId,
      isCrossProjectSupervised: !isEndedSpawn(record) && !!record.supervisorSessionId && !byId.has(record.supervisorSessionId),
      isDetachedFromParent: !!record.parentSessionId && !parentId,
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
