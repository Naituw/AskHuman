import { extractLocalAgents, extractRemoteAgents, recordSelectionKey, type ConsoleHost } from "../../lib/desktopV7";
import type { AgentQuiescence, AgentRecord } from "../../lib/types";
import { buildSessionTree, sessionProjects, type TreeRow } from "../console/tree";
import { basename, compareProjectGroups } from "../console/model";

export function effectiveQuiescence(a: AgentRecord): AgentQuiescence {
  if (a.state === "ended") return "ended";
  if (a.quiescence && a.quiescence !== "failed" && a.quiescence !== "idle") return a.quiescence;
  if (a.waitingRequestId) return "waitingHuman";
  if (a.quiescence) return a.quiescence;
  if (a.waitingSupervisor) return "waitingSupervisor";
  return a.state === "working" ? "working" : "idle";
}

export function isBackgroundRunning(a: AgentRecord): boolean {
  if (a.state === "ended") return false;
  const q = effectiveQuiescence(a);
  return q === "working" || q === "waitingChildren" || q === "parkedOnBackground" || q === "waitingSupervisor";
}

export function isWaitingHuman(a: AgentRecord): boolean {
  return a.state !== "ended" && effectiveQuiescence(a) === "waitingHuman";
}

export function extractOnlineAgents(hosts: readonly ConsoleHost[]): AgentRecord[] {
  return hosts.flatMap(host => host.hostId === "local" ? extractLocalAgents(host)
    : host.online ? extractRemoteAgents(host) : []);
}

export function supervisorInboxCount(supervisor: AgentRecord, allActive: readonly AgentRecord[]): number {
  return allActive.filter(s => (s.hostId ?? "local") === (supervisor.hostId ?? "local")
    && s.supervisorSessionId === supervisor.sessionId && effectiveQuiescence(s) === "waitingSupervisor").length;
}

export interface AgentPopoverRow {
  key: string;
  record: AgentRecord;
  quiescence: AgentQuiescence;
  active: boolean;
  tree: TreeRow;
  inboxCount: number;
}

export interface AgentProjectSection {
  key: string;
  label: string;
  path: string;
  hostId: string;
  rows: AgentPopoverRow[];
}

export interface AgentDeviceSection {
  hostId: string;
  isLocal: boolean;
  hostName: string;
  hostIcon?: string | null;
  count: number;
  projects: AgentProjectSection[];
}

export interface PopupAgentStatusSummary {
  runningCount: number;
  waitingCount: number;
  totalActive: number;
  showHostHeaders: boolean;
  devices: AgentDeviceSection[];
}

const EMPTY_FOLDED = new Set<string>();

export function summarizePopupAgents(hosts: readonly ConsoleHost[]): PopupAgentStatusSummary {
  const agents = extractOnlineAgents(hosts);
  const running = agents.filter(isBackgroundRunning);
  const waiting = agents.filter(isWaitingHuman);
  const allActive = [...running, ...waiting];
  const hostById = new Map(hosts.map(host => [host.hostId, host]));
  const active = new Set(allActive);
  const groups = sessionProjects(agents.filter(a => a.state !== "ended"), a => active.has(a));
  const devices: AgentDeviceSection[] = [];
  for (const { key, label, path, hostId, items } of groups.sort(compareProjectGroups)) {
    let device = devices[devices.length - 1];
    if (device?.hostId !== hostId) {
      const host = hostById.get(hostId)!;
      device = {
        hostId, hostName: host.hostName || items[0].hostName || hostId, hostIcon: host.hostIcon ?? items[0].hostIcon,
        isLocal: hostId === "local", count: 0, projects: [],
      };
      devices.push(device);
    }
    const rows = buildSessionTree(items, EMPTY_FOLDED).map(tree => {
      const { record } = tree;
      const count = record.pendingInboxCount;
      return {
        key: recordSelectionKey(record), record, tree, active: active.has(record), quiescence: effectiveQuiescence(record),
        inboxCount: count && count > 0 ? count : supervisorInboxCount(record, allActive),
      };
    });
    device.projects.push({ key, label, path, hostId, rows });
    device.count += rows.filter(row => row.active).length;
  }
  return {
    runningCount: running.length, waitingCount: waiting.length, totalActive: allActive.length,
    showHostHeaders: devices.length > 1 || devices.some(device => !device.isLocal),
    devices,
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
