import { recordSelectionKey, sessionSelectionKey } from "../../lib/desktopV7";
import { displayProjectPath } from "../../lib/projectPath";
import { basename, compareSessions, indState, stateWeight, UNKNOWN_PROJECT_KEY, type ProjectGroup } from "./model";
import type { AgentRecord } from "../../lib/types";

export const MAX_VISUAL_DEPTH = 3;

export interface TreeRow {
  record: AgentRecord;
  depth: number;
  childDirectory?: string;
  visualDepth: number;
  isAdoptedEdge: boolean;
  isCrossProjectSupervised: boolean;
  isDetachedFromParent: boolean;
  hasChildren: boolean;
  hasVisibleChildren: boolean;
  edgeContinuesDown: boolean;
  folded: boolean;
  descendantCount: number;
  activeDescendantCount: number;
  ancestorGuides: boolean[];
  isLastSibling: boolean;
}

export interface TreeFoldRow {
  parentKey: string;
  parentTitle: string;
  parentState: "working" | "waiting" | "idle" | "ended";
  depth: number;
  visualDepth: number;
  ancestorGuides: boolean[];
  isLastSibling: boolean;
  edgeContinuesDown: boolean;
  idleCount: number;
  endedCount: number;
  totalCount: number;
  isExpanded: boolean;
  previewAgents: string[];
}

export type SessionTreeEntry =
  | { kind: "session"; key: string; row: TreeRow }
  | { kind: "disclosure"; key: string; row: TreeFoldRow };

export interface SessionTreeOptions {
  /** Fold wholly inactive (idle / ended) child subtrees into a compact disclosure row by default. */
  foldInactive?: boolean;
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

const EMPTY_KEYS: ReadonlySet<string> = new Set();

interface SubtreeStats {
  total: number;
  active: number;
  idle: number;
  ended: number;
}

function continuesDown(
  depth: number,
  isLastSibling: boolean,
  hasVisibleChildren: boolean,
  ancestorGuides: readonly boolean[],
): boolean {
  if (!isLastSibling) return true;
  if (depth >= MAX_VISUAL_DEPTH && hasVisibleChildren) return true;
  for (let i = MAX_VISUAL_DEPTH - 1; i < ancestorGuides.length; i++) {
    if (ancestorGuides[i]) return true;
  }
  return false;
}

/**
 * Selects up to `limit` agent kinds from the folded subtrees in display order, prioritizing
 * distinct kinds first and filling any remaining slots from the remaining folded sessions.
 */
export function foldPreviewAgents(
  foldedRoots: readonly AgentRecord[],
  children: ReadonlyMap<AgentRecord | undefined, AgentRecord[]>,
  limit = 3,
): string[] {
  const all: string[] = [];
  function collect(item: AgentRecord) {
    all.push(item.kind);
    for (const child of children.get(item) ?? []) collect(child);
  }
  for (const item of foldedRoots) collect(item);

  const distinct: string[] = [];
  const remainder: string[] = [];
  const seen = new Set<string>();
  for (const kind of all) {
    const normalized = kind.trim().toLowerCase();
    if (!seen.has(normalized)) {
      seen.add(normalized);
      distinct.push(kind);
      if (distinct.length === limit) return distinct;
    } else {
      remainder.push(kind);
    }
  }
  const needed = Math.min(limit, all.length) - distinct.length;
  if (needed > 0) distinct.push(...remainder.slice(0, needed));
  return distinct;
}

export function buildSessionTreeEntries(
  items: AgentRecord[],
  folded: ReadonlySet<string>,
  expandedFolds: ReadonlySet<string> = EMPTY_KEYS,
  options: SessionTreeOptions = {},
): SessionTreeEntry[] {
  const foldInactive = options.foldInactive ?? true;
  const byId = indexSessions(items);
  const children = new Map<AgentRecord | undefined, AgentRecord[]>();
  for (const item of items) {
    const parent = lineage(item, byId)[1];
    const siblings = children.get(parent);
    if (siblings) siblings.push(item);
    else children.set(parent, [item]);
  }

  const statsByRecord = new Map<AgentRecord, SubtreeStats>();
  function measure(record: AgentRecord): SubtreeStats {
    const weight = stateWeight(record);
    const stats: SubtreeStats = {
      total: 1,
      active: weight === 0 ? 1 : 0,
      idle: weight === 1 ? 1 : 0,
      ended: weight === 2 ? 1 : 0,
    };
    for (const child of children.get(record) ?? []) {
      const sub = measure(child);
      stats.total += sub.total;
      stats.active += sub.active;
      stats.idle += sub.idle;
      stats.ended += sub.ended;
    }
    statsByRecord.set(record, stats);
    return stats;
  }

  const roots = children.get(undefined) ?? [];
  for (const root of roots) measure(root);

  const entries: SessionTreeEntry[] = [];
  function visit(
    record: AgentRecord,
    parent: AgentRecord | undefined,
    depth: number,
    ancestorGuides: boolean[],
    isLastSibling: boolean,
    revealAll: boolean,
  ): void {
    const key = recordSelectionKey(record);
    const nested = children.get(record) ?? [];
    const manuallyFolded = nested.length > 0 && folded.has(key);
    const stats = statsByRecord.get(record)!;
    const selfActive = stateWeight(record) === 0 ? 1 : 0;

    const visible: AgentRecord[] = [];
    const inactive: AgentRecord[] = [];
    let idleCount = 0;
    let endedCount = 0;
    if (!manuallyFolded) {
      for (const child of nested) {
        const childStats = statsByRecord.get(child)!;
        if (foldInactive && !revealAll && childStats.active === 0) {
          inactive.push(child);
          idleCount += childStats.idle;
          endedCount += childStats.ended;
        } else {
          visible.push(child);
        }
      }
    }

    const hasVisibleChildren = !manuallyFolded && (visible.length > 0 || inactive.length > 0);
    const parentId = treeParentId(record);
    const cwd = record.cwd && displayProjectPath(record.cwd);
    const row: TreeRow = {
      record,
      depth,
      visualDepth: Math.min(depth, MAX_VISUAL_DEPTH),
      ancestorGuides,
      isLastSibling,
      childDirectory: parent?.cwd && cwd && displayProjectPath(parent.cwd) !== cwd ? cwd : undefined,
      isAdoptedEdge: depth > 0 && parentId !== record.parentSessionId,
      isCrossProjectSupervised: !isEndedSpawn(record) && !!record.supervisorSessionId && !parent,
      isDetachedFromParent: !!record.parentSessionId && !parentId,
      hasChildren: nested.length > 0,
      hasVisibleChildren,
      edgeContinuesDown: depth > 0 && continuesDown(depth, isLastSibling, hasVisibleChildren, ancestorGuides),
      folded: manuallyFolded,
      descendantCount: stats.total - 1,
      activeDescendantCount: stats.active - selfActive,
    };
    entries.push({ kind: "session", key, row });
    if (!hasVisibleChildren) return;

    const guides = depth ? [...ancestorGuides, !isLastSibling] : [];
    visible.forEach((child, i) => {
      visit(child, record, depth + 1, guides, i === visible.length - 1 && inactive.length === 0, revealAll);
    });
    if (inactive.length === 0) return;

    const expanded = expandedFolds.has(key);
    const foldDepth = depth + 1;
    const foldLastSibling = !expanded;
    entries.push({
      kind: "disclosure",
      key: `fold::${key}`,
      row: {
        parentKey: key,
        parentTitle: record.title || "",
        parentState: indState(record),
        depth: foldDepth,
        visualDepth: Math.min(foldDepth, MAX_VISUAL_DEPTH),
        ancestorGuides: guides,
        isLastSibling: foldLastSibling,
        edgeContinuesDown: continuesDown(foldDepth, foldLastSibling, false, guides),
        idleCount,
        endedCount,
        totalCount: idleCount + endedCount,
        isExpanded: expanded,
        previewAgents: foldPreviewAgents(inactive, children),
      },
    });
    if (expanded) {
      inactive.forEach((child, i) => {
        visit(child, record, depth + 1, guides, i === inactive.length - 1, true);
      });
    }
  }

  roots.forEach((root, i) => visit(root, undefined, 0, [], i === roots.length - 1, false));
  return entries;
}

export function buildSessionTree(items: AgentRecord[], folded: ReadonlySet<string>): TreeRow[] {
  return buildSessionTreeEntries(items, folded, EMPTY_KEYS, { foldInactive: false }).map(entry => entry.row as TreeRow);
}
