import { extractLocalAgents, extractRemoteAgents, recordSelectionKey, type ConsoleHost } from "../../lib/desktopV7";
import type { AgentQuiescence, AgentRecord } from "../../lib/types";
import { basename } from "../console/model";

export function effectiveQuiescence(a: AgentRecord): AgentQuiescence {
  if (a.quiescence) return a.quiescence;
  if (a.state === "ended") return "ended";
  if (a.waitingRequestId) return "waitingHuman";
  return a.state === "working" ? "working" : "idle";
}

export function isBackgroundRunning(a: AgentRecord): boolean {
  return a.state === "working" && effectiveQuiescence(a) !== "waitingHuman";
}

export function isWaitingHuman(a: AgentRecord): boolean {
  return a.state !== "ended" && effectiveQuiescence(a) === "waitingHuman";
}

export function extractOnlineAgents(hosts: readonly ConsoleHost[]): AgentRecord[] {
  return hosts.flatMap(host => host.hostId === "local" ? extractLocalAgents(host)
    : host.online ? extractRemoteAgents(host) : []);
}

export function treeParentKey(a: AgentRecord, presentKeys: ReadonlySet<string>): string | null {
  if (a.parentSessionId && a.detached) return null;
  const sessionId = a.parentSessionId || a.supervisorSessionId;
  if (!sessionId || sessionId === a.sessionId) return null;
  const key = recordSelectionKey({ hostId: a.hostId, sessionId });
  return presentKeys.has(key) ? key : null;
}

export function supervisorInboxCount(supervisor: AgentRecord, allActive: readonly AgentRecord[]): number {
  return allActive.filter(s => (s.hostId ?? "local") === (supervisor.hostId ?? "local")
    && s.supervisorSessionId === supervisor.sessionId && effectiveQuiescence(s) === "waitingSupervisor").length;
}

type Edge = "spawned" | "adopted" | null;
export interface AgentTreeNode {
  key: string;
  record: AgentRecord;
  quiescence: AgentQuiescence;
  depth: number;
  visualDepth: number;
  edge: Edge;
  isLast: boolean;
  ancestorRails: Edge[];
  inboxCount: number;
  sameProjectAsParent: boolean;
  children: AgentTreeNode[];
}

export function buildPopoverTree(rows: readonly AgentRecord[], allActive: readonly AgentRecord[]): AgentTreeNode[] {
  const keys = new Set(rows.map(recordSelectionKey));
  const groups = new Map<string | null, AgentRecord[]>();
  for (const row of rows) {
    const parent = treeParentKey(row, keys);
    if (!groups.has(parent)) groups.set(parent, []);
    groups.get(parent)!.push(row);
  }

  const visited = new Set<string>();
  function branch(parent: AgentTreeNode | null): AgentTreeNode[] {
    const siblings = (groups.get(parent?.key ?? null) ?? []).filter(r => !visited.has(recordSelectionKey(r)));
    siblings.sort((a, b) => b.lastActivity - a.lastActivity || b.startedAt - a.startedAt
      || recordSelectionKey(a).localeCompare(recordSelectionKey(b)));
    const depth = parent ? parent.depth + 1 : 0;
    const ancestorRails = parent?.edge ? [...parent.ancestorRails, parent.isLast ? null : parent.edge] : [];
    return siblings.map((record, i) => {
      const key = recordSelectionKey(record);
      visited.add(key);
      const node: AgentTreeNode = {
        key, record, quiescence: effectiveQuiescence(record),
        depth, visualDepth: Math.min(depth, 3), ancestorRails, isLast: i === siblings.length - 1,
        edge: !parent ? null : record.parentSessionId ? "spawned" : "adopted",
        inboxCount: supervisorInboxCount(record, allActive),
        sameProjectAsParent: !!parent && (record.cwd ? record.cwd === parent.record.cwd
          : !!record.projectName && record.projectName === parent.record.projectName),
        children: [],
      };
      node.children = branch(node);
      return node;
    });
  }
  const roots = branch(null);
  // Surface any cycle members as roots instead of dropping active sessions.
  const leftover = rows.filter(r => !visited.has(recordSelectionKey(r)));
  if (leftover.length) {
    leftover.sort((a, b) => b.lastActivity - a.lastActivity || b.startedAt - a.startedAt
      || recordSelectionKey(a).localeCompare(recordSelectionKey(b)));
    for (const record of leftover) {
      const key = recordSelectionKey(record);
      if (visited.has(key)) continue;
      visited.add(key);
      const node: AgentTreeNode = {
        key, record, quiescence: effectiveQuiescence(record),
        depth: 0, visualDepth: 0, ancestorRails: [], isLast: false,
        edge: null, inboxCount: supervisorInboxCount(record, allActive),
        sameProjectAsParent: false, children: [],
      };
      node.children = branch(node);
      roots.push(node);
    }
    if (roots.length) roots[roots.length - 1].isLast = true;
  }
  return roots;
}

export interface PopupAgentStatusSummary {
  runningCount: number;
  waitingCount: number;
  totalActive: number;
  runningNodes: AgentTreeNode[];
  waitingNodes: AgentTreeNode[];
}

export function summarizePopupAgents(hosts: readonly ConsoleHost[]): PopupAgentStatusSummary {
  const agents = extractOnlineAgents(hosts);
  const running = agents.filter(isBackgroundRunning);
  const waiting = agents.filter(isWaitingHuman);
  const allActive = [...running, ...waiting];
  return {
    runningCount: running.length, waitingCount: waiting.length, totalActive: allActive.length,
    runningNodes: buildPopoverTree(running, allActive), waitingNodes: buildPopoverTree(waiting, allActive),
  };
}

export function formatAgentAction(a: AgentRecord): string {
  const state = effectiveQuiescence(a);
  if (state === "waitingHuman") return a.waitingPreview?.trim() || a.pendingRequest?.summary?.trim() || "";
  if (state === "waitingSupervisor") return a.pendingRequest?.summary?.trim() || a.waitingPreview?.trim() || "";
  const tool = a.currentTool;
  if (!tool?.name) return "";
  const object = basename(tool.object?.trim());
  return object ? `${tool.name} ${object}` : tool.name;
}

export function formatAgentProject(a: AgentRecord, unknownLabel: string): string {
  return a.projectName?.trim() || basename(a.cwd) || unknownLabel;
}

export function agentDurationMinutes(
  a: AgentRecord,
  nowMs: number,
  observedAtMs = nowMs,
  waitingSinceSecs?: number,
): number {
  if (isWaitingHuman(a)) {
    const raw = waitingSinceSecs ?? a.pendingRequest?.createdAt ?? a.lastActivity;
    const sinceSecs = raw > 1e12 ? Math.floor(raw / 1000) : raw;
    return Math.max(0, Math.floor((nowMs / 1000 - sinceSecs) / 60));
  }
  if (a.activeElapsedSecs != null && a.activeElapsedSecs >= 0) {
    const extraSecs = Math.max(0, (nowMs - observedAtMs) / 1000);
    return Math.floor((a.activeElapsedSecs + extraSecs) / 60);
  }
  return Math.max(0, Math.floor((nowMs / 1000 - (a.startedAt || a.lastActivity)) / 60));
}
