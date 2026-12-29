// Agent 控制台共享模型与纯函数（spec gui-agent-console）。
import { recordSelectionKey } from "../../lib/desktopV7";
import type { AgentRecord } from "../../lib/types";

export type ConsoleFilter = "all" | "working" | "idle";

/** 边栏分组（R3 通用 key 分组）：项目组 key=cwd 路径（远端带 hostId 前缀）；未知项目组用固定 key。 */
export interface ProjectGroup {
  key: string;
  label: string;
  /** 项目路径（「＋」新建任务用；未知项目组为空串）。 */
  path: string;
  items: AgentRecord[];
  /** Multi-Mac host identity (`"local"` or remote hostId). Absent = local. */
  hostId?: string;
  hostName?: string;
  hostIcon?: string | null;
  online?: boolean;
  hostStatus?: "online" | "paused" | "offline" | "disconnected";
}

export const UNKNOWN_PROJECT_KEY = "__unknown__";

/** Ordering tier inside a project group: active -> idle -> ended. */
export function stateWeight(a: AgentRecord): number {
  const state = indState(a);
  return state === "ended" ? 2 : state === "idle" ? 1 : 0;
}

/** 排序/相对时间的时间锚点（秒）。 */
export function anchor(a: AgentRecord): number {
  if (a.state === "ended") return a.endedAt ?? a.lastActivity;
  return a.lastActivity;
}

/**
 * Stable session order inside a project group:
 * - Active sessions sort by immutable creation time ascending,
 *   so tool calls and Q&A transitions never bounce rows around.
 * - Idle and ended sessions sort by most recent activity / end time descending.
 * - Deterministic selection key breaks all ties.
 */
export function compareSessions(x: AgentRecord, y: AgentRecord): number {
  const weight = stateWeight(x) - stateWeight(y);
  if (weight !== 0) return weight;
  const time = stateWeight(x) === 0
    ? (x.startedAt || 0) - (y.startedAt || 0)
    : anchor(y) - anchor(x);
  if (time !== 0) return time;
  return recordSelectionKey(x).localeCompare(recordSelectionKey(y));
}

/** Whether a project group currently contains at least one active session. */
export function groupHasActive(group: ProjectGroup): boolean {
  return group.items.some((item) => stateWeight(item) === 0);
}

/**
 * Stable project group order: local Mac first, remote Macs alphabetically, unknown project last,
 * active projects before idle/ended-only projects, and alphabetical by project label within each tier.
 */
export function compareProjectGroups(x: ProjectGroup, y: ProjectGroup): number {
  const xLocal = !x.hostId || x.hostId === "local";
  const yLocal = !y.hostId || y.hostId === "local";
  if (xLocal !== yLocal) return xLocal ? -1 : 1;
  if ((x.hostId ?? "local") !== (y.hostId ?? "local")) {
    return (x.hostName ?? x.hostId ?? "").localeCompare(y.hostName ?? y.hostId ?? "")
      || (x.hostId ?? "").localeCompare(y.hostId ?? "");
  }
  const xUnknown = x.path === "";
  const yUnknown = y.path === "";
  if (xUnknown !== yUnknown) return xUnknown ? 1 : -1;
  const xActive = groupHasActive(x);
  const yActive = groupHasActive(y);
  if (xActive !== yActive) return xActive ? -1 : 1;
  return x.label.localeCompare(y.label) || x.key.localeCompare(y.key);
}

export function basename(p?: string | null): string {
  if (!p) return "";
  const parts = p.replace(/[\\/]+$/, "").split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

/** 会话行的指示器状态（等待覆盖工作中）。 */
export function indState(a: AgentRecord): "working" | "waiting" | "idle" | "ended" {
  if (a.state === "ended") return "ended";
  const q = a.quiescence;
  if (a.waitingRequestId || q === "waitingHuman") return "waiting";
  if (q === "waitingChildren" || q === "parkedOnBackground" || q === "waitingSupervisor") return "working";
  return a.state === "working" ? "working" : "idle";
}

// ── The working indicator ──
// Its dots sweep with a period of 1.2 s (see `StatusInd.vue`).
export const SWEEP_MS = 1200;

/**
 * The delay that puts a sweep that starts now on the beat of every other one: the animation clock of the page is shared,
 * so a start at a negative offset of the clock modulo the period is the same phase for all of them.
 */
export function sweepPhase(): string {
  return `-${Math.round(performance.now() % SWEEP_MS)}ms`;
}
