// Agent 控制台共享模型与纯函数（spec gui-agent-console）。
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

/** 组内排序权重：工作中 → 等待回答 → 空闲 → 已结束（C6）。 */
export function stateWeight(a: AgentRecord): number {
  if (a.state === "working") return a.waitingRequestId ? 1 : 0;
  return a.state === "idle" ? 2 : 3;
}

/** 排序/相对时间的时间锚点（秒）。 */
export function anchor(a: AgentRecord): number {
  if (a.state === "ended") return a.endedAt ?? a.lastActivity;
  return a.lastActivity;
}

export function basename(p?: string | null): string {
  if (!p) return "";
  const parts = p.replace(/[\\/]+$/, "").split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

/** 会话行的指示器状态（等待覆盖工作中）。 */
export function indState(a: AgentRecord): "working" | "waiting" | "idle" | "ended" {
  if (a.state === "ended") return "ended";
  if (a.waitingRequestId) return "waiting";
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
