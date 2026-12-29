import { recordSelectionKey, sessionSelectionKey } from "../../lib/desktopV7";
import { displayProjectPath } from "../../lib/projectPath";
import { basename, compareSessions, stateWeight, UNKNOWN_PROJECT_KEY, type ProjectGroup } from "./model";
import type { AgentRecord } from "../../lib/types";

export interface TreeRow {
  record: AgentRecord;
  depth: number;
  childDirectory?: string;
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

const MAX_GRAPH_DEPTH = 16;

function indexSessions(items: AgentRecord[]) {
  return new Map(items.map(item => [recordSelectionKey(item), item]));
}

// Resolve the whole chain before grouping or filtering. A missing link leaves the visible subtree intact.
function lineage(record: AgentRecord, byId: ReadonlyMap<string, AgentRecord>): AgentRecord[] {
  const path = [record];
  for (;;) {
    const id = treeParentId(path[path.length - 1]);
    const parent = id && byId.get(sessionSelectionKey(record.hostId, id));
    if (!parent) return path;
    if (path.length > MAX_GRAPH_DEPTH || parent === record) return [record];
    path.push(parent);
  }
}

export function withAncestors(items: AgentRecord[], matches: (a: AgentRecord) => boolean, byId = indexSessions(items)): AgentRecord[] {
  const visible = new Set<AgentRecord>();
  for (const item of items) {
    if (!matches(item)) continue;
    for (const ancestor of lineage(item, byId)) visible.add(ancestor);
  }
  return items.filter(item => visible.has(item));
}

// Only the group inherits the root's directory. Row actions still use the original record.
export function sessionProjects(items: AgentRecord[], matches?: (a: AgentRecord) => boolean) {
  const byId = indexSessions(items);
  const groups = new Map<string, ProjectGroup & { hostId: string }>();
  for (const item of matches ? withAncestors(items, matches, byId) : items) {
    const path = lineage(item, byId);
    const root = path[path.length - 1];
    const hostId = root.hostId ?? "local";
    const cwd = root.cwd || UNKNOWN_PROJECT_KEY;
    const key = hostId === "local" ? displayProjectPath(cwd) : `${hostId}::${cwd}`;
    let group = groups.get(key);
    if (!group) {
      group = {
        key, hostId, hostName: root.hostName, hostIcon: root.hostIcon, items: [],
        label: cwd === UNKNOWN_PROJECT_KEY ? "" : root.projectName?.trim() || basename(cwd),
        path: cwd === UNKNOWN_PROJECT_KEY ? "" : cwd,
      };
      groups.set(key, group);
    }
    group.items.push(item);
  }
  for (const group of groups.values()) group.items.sort(compareSessions);
  return [...groups.values()];
}

export function buildSessionTree(items: AgentRecord[], folded: ReadonlySet<string>): TreeRow[] {
  const byId = indexSessions(items);
  const children = new Map<AgentRecord | undefined, AgentRecord[]>();
  for (const item of items) {
    const parent = lineage(item, byId)[1];
    const siblings = children.get(parent);
    if (siblings) siblings.push(item);
    else children.set(parent, [item]);
  }

  const rows: TreeRow[] = [];
  function visit(record: AgentRecord, parent: AgentRecord | undefined, depth: number, ancestorGuides: boolean[], isLastSibling: boolean, hidden: boolean): TreeRow {
    const nested = children.get(record) ?? [];
    const parentId = treeParentId(record);
    const cwd = record.cwd && displayProjectPath(record.cwd);
    const row: TreeRow = {
      record, depth, visualDepth: Math.min(depth, 3), ancestorGuides, isLastSibling,
      childDirectory: parent?.cwd && cwd && displayProjectPath(parent.cwd) !== cwd ? cwd : undefined,
      isAdoptedEdge: depth > 0 && parentId !== record.parentSessionId,
      isCrossProjectSupervised: !isEndedSpawn(record) && !!record.supervisorSessionId && !parent,
      isDetachedFromParent: !!record.parentSessionId && !parentId,
      hasChildren: nested.length > 0,
      folded: nested.length > 0 && folded.has(recordSelectionKey(record)),
      descendantCount: 0,
      activeDescendantCount: 0,
    };
    if (!hidden) rows.push(row);
    const guides = depth ? [...ancestorGuides, !isLastSibling] : [];
    nested.forEach((child, i) => {
      const sub = visit(child, record, depth + 1, guides, i === nested.length - 1, hidden || row.folded);
      row.descendantCount += 1 + sub.descendantCount;
      row.activeDescendantCount += Number(stateWeight(child) === 0) + sub.activeDescendantCount;
    });
    return row;
  }
  const roots = children.get(undefined) ?? [];
  roots.forEach((root, i) => visit(root, undefined, 0, [], i === roots.length - 1, false));
  return rows;
}
