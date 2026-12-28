// Shared desktop IPC v7 control stream client for multi-Mac Console, New Task, and Interject.
import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  AgentDetailFrame,
  AgentKind,
  AgentRecord,
  AgentRunState,
  ImageAttachment,
  TaskSkillItem,
  TranscriptEventJson,
} from "./types";

export const REVIEW_REQUIRED_REMOTE_REASONS = new Set([
  "controlUnknown", "desktopUnknown", "interrupted", "conflict", "terminalLeftover",
]);
export const UNRESOLVED_REMOTE_REASONS = new Set(["timeout", ...REVIEW_REQUIRED_REMOTE_REASONS]);

export interface RemoteProjectRef {
  key: string;
  name: string;
  repo?: string | null;
}

export interface RemoteAgentView {
  key: string;
  kind: string;
  kindLabel: string;
  sessionId: string;
  title: string;
  project: RemoteProjectRef;
  cwd?: string | null;
  state: string;
  startedAt: number;
  lastActivityAt: number;
  activeElapsedSecs: number;
  turnSteps: number;
  currentTool?: string | null;
  waitingRequestId?: string | null;
  waitingPreview?: string | null;
  pendingInterject?: number;
  lastTurnFailed?: boolean;
  canInterject?: { ok?: boolean; allowed?: boolean; reason?: string | null };
  followed?: boolean;
  /** Optional collaboration lineage & supervision fields (D3/D13 forward compatibility). */
  parentSessionId?: string | null;
  parentKind?: string | null;
  spawnLabel?: string | null;
  spawnedByCollab?: boolean;
  silent?: boolean;
  spawnDepth?: number | null;
  supervisorSessionId?: string | null;
  waitingSupervisor?: boolean;
  supervisorKind?: string | null;
  quiescence?: AgentRecord["quiescence"] | null;
  detached?: boolean;
  adopted?: boolean;
  pendingRequest?: AgentRecord["pendingRequest"] | null;
}

export interface RemoteAwayState {
  on: boolean;
  muteAll?: boolean;
  sinceMs?: number | null;
  note?: string | null;
  replies?: number;
  escalatedWaiting?: number;
}

export interface ConsoleHost {
  hostId: string;
  hostName: string;
  hostIcon?: string | null;
  online: boolean;
  receivePaused: boolean;
  brokerConnected: boolean;
  epoch?: string | null;
  caps?: Record<string, unknown> | null;
  recentProjects: RemoteProjectRef[];
  agents: unknown;
  away?: RemoteAwayState | Record<string, unknown> | null;
}

/** The local launcher is reported separately. Pausing incoming popups does not pause outgoing tasks. */
export function canStartRemoteTask(host: ConsoleHost | null | undefined): boolean {
  return !!host && host.hostId !== "local" && host.online && host.brokerConnected && host.caps?.newTask === true;
}

export type AwayResult =
  | { status: "applied"; state: unknown }
  | { status: "offline" }
  | { status: "failed"; state: string };

export interface RemoteTranscriptPage {
  agentKey: string;
  opId: string;
  events: TranscriptEventJson[];
  nextCursor?: string | null;
  error?: string | null;
}

export interface RemoteWorkspaceOption {
  id: string;
  label: string;
  path?: string;
  pinned?: boolean;
  todoCount?: number;
}

export interface RemoteAgentModelOption {
  id: string;
  label: string;
  note?: string | null;
  efforts?: string[];
  defaultEffort?: string | null;
  fastSupported?: boolean;
  supportsFast?: boolean;
  maxRequired?: boolean | null;
}

export interface RemoteDefaultModel {
  label?: string | null;
  efforts?: string[];
  defaultEffort?: string | null;
  fastSupported?: boolean;
  maxRequired?: boolean | null;
}

export interface RemoteAgentOption {
  kind: AgentKind;
  label: string;
  ready: boolean;
  reason?: string | null;
  defaultModel?: RemoteDefaultModel | string | null;
  defaultEffort?: string | null;
  models?: RemoteAgentModelOption[];
  speedControl?: boolean;
  supportsFast?: boolean;
  maxControl?: boolean;
  /** A task started now on this Agent can carry a mark (`mark` of the create body): it runs in a terminal. */
  markPreset?: boolean;
}

export interface RemoteTaskOptions {
  attachmentsSupported?: boolean;
  enabled: boolean;
  blocked?: string | null;
  permissionMode: string;
  workspaces: RemoteWorkspaceOption[];
  agents: RemoteAgentOption[];
}

export interface RemoteTaskTodoOption {
  id: string;
  text: string;
  attachments: number;
}

export interface RemoteTaskTodos {
  workspaceId: string;
  todos: RemoteTaskTodoOption[];
  overflow: number;
}

export interface RemoteTaskSkills {
  reqId: string;
  workspaceId: string;
  agentKind: string;
  status: string;
  deliveryMode: "nativeMulti" | "firstNativeRestGuided" | "guidedAll";
  skills: TaskSkillItem[];
  truncated?: boolean;
  reason?: string | null;
}

export interface RemoteTaskStatus {
  clientMsgId: string;
  stage: "accepted" | "launching" | "launched" | "watching" | "unmatched" | "failed" | string;
  reason?: string | null;
  agentKey?: string | null;
  launchTarget?: "terminal" | "desktop" | null;
}

export type DesktopV7Event =
  | { event: "consoleState"; hosts: ConsoleHost[] }
  | {
      event: "consoleDetail";
      hostId: string;
      agentKey: string;
      epoch?: string | null;
      generation: number;
      seq?: number | null;
      closed: boolean;
      frame: Record<string, unknown>;
    }
  | ({
      event: "transcriptPage";
      hostId: string;
      generation: number;
    } & RemoteTranscriptPage)
  | { event: "interjectResult"; hostId: string; opId: string; body: Record<string, unknown> }
  | { event: "targetTaskResult"; hostId: string; opId: string; generation: number; body: Record<string, unknown> }
  | { event: "targetAwayResult"; opId: string; resultsByHost: Record<string, AwayResult> }
  | { event: "operationError"; hostId: string; opId: string; error: string }
  | { event: "uploadResult"; hostId: string; body: Record<string, unknown> };

interface ServerMsgEnvelope {
  type?: string;
  event?: string;
  [key: string]: unknown;
}

export function sessionSelectionKey(hostId: string | undefined, sessionId: string): string {
  return !hostId || hostId === "local" ? sessionId : `${hostId}::${sessionId}`;
}

export function recordSelectionKey(record: Pick<AgentRecord, "hostId" | "sessionId">): string {
  return sessionSelectionKey(record.hostId, record.sessionId);
}

export function remoteAgentToRecord(host: ConsoleHost, view: RemoteAgentView): AgentRecord {
  const state: AgentRunState =
    view.state === "ended"
      ? "ended"
      : view.state === "idle"
      ? "idle"
      : "working";
  const startedAt = view.startedAt > 1e12 ? Math.floor(view.startedAt / 1000) : view.startedAt;
  const lastActivity = view.lastActivityAt > 1e12 ? Math.floor(view.lastActivityAt / 1000) : view.lastActivityAt;
  return {
    kind: view.kind as AgentKind,
    sessionId: view.sessionId,
    title: view.title || null,
    cwd: view.cwd || view.project?.key || null,
    projectName: view.project?.name || undefined,
    startedAt,
    lastActivity,
    state,
    endedAt: state === "ended" ? lastActivity : null,
    currentTool: view.currentTool ? { name: view.currentTool, at: lastActivity } : null,
    pendingInterject: (view.pendingInterject ?? 0) > 0,
    pendingInterjectCount: view.pendingInterject,
    waitingRequestId: view.waitingRequestId ?? null,
    waitingPreview: view.waitingPreview ?? null,
    activeElapsedSecs: view.activeElapsedSecs ?? null,
    hostId: host.hostId,
    hostName: host.hostName || host.hostId,
    hostIcon: host.hostIcon ?? null,
    agentKey: view.key || `${view.kind}:${view.sessionId}`,
    canInterject: view.canInterject,
    ...(view.parentSessionId !== undefined ? { parentSessionId: view.parentSessionId } : {}),
    ...(view.parentKind !== undefined ? { parentKind: view.parentKind as AgentKind | null } : {}),
    ...(view.spawnLabel !== undefined ? { spawnLabel: view.spawnLabel } : {}),
    ...(view.spawnedByCollab !== undefined ? { spawnedByCollab: view.spawnedByCollab } : {}),
    ...(view.silent !== undefined ? { silent: view.silent } : {}),
    ...(view.spawnDepth !== undefined ? { spawnDepth: view.spawnDepth } : {}),
    ...(view.supervisorSessionId !== undefined ? { supervisorSessionId: view.supervisorSessionId } : {}),
    ...(view.waitingSupervisor !== undefined ? { waitingSupervisor: view.waitingSupervisor } : {}),
    ...(view.supervisorKind !== undefined ? { supervisorKind: view.supervisorKind as AgentKind | null } : {}),
    ...(view.quiescence !== undefined ? { quiescence: view.quiescence } : {}),
    ...(view.detached !== undefined ? { detached: view.detached } : {}),
    ...(view.adopted !== undefined ? { adopted: view.adopted } : {}),
    ...(view.pendingRequest !== undefined ? { pendingRequest: view.pendingRequest } : {}),
  };
}

export function extractRemoteAgents(host: ConsoleHost): AgentRecord[] {
  if (!Array.isArray(host.agents)) return [];
  return (host.agents as RemoteAgentView[]).map((view) => remoteAgentToRecord(host, view));
}

/** Extract local Mac `AgentRecord[]` from `consoleState`'s `hostId === "local"` host entry. */
export function extractLocalAgents(host: ConsoleHost): AgentRecord[] {
  if (!Array.isArray(host.agents)) return [];
  return (host.agents as AgentRecord[])
    .filter((entry): entry is AgentRecord => Boolean(entry && typeof entry === "object" && entry.sessionId))
    .map((entry) => ({
      ...entry,
      hostId: "local",
      hostName: host.hostName || entry.hostName,
      hostIcon: host.hostIcon ?? entry.hostIcon ?? null,
    }));
}

export function watchFrameToDetail(
  record: AgentRecord,
  raw: Record<string, unknown>,
): AgentDetailFrame {
  const inner = (raw.frame && typeof raw.frame === "object" ? raw.frame : raw) as Record<string, unknown>;
  return {
    ...(inner as unknown as AgentDetailFrame),
    sessionId: record.sessionId,
  };
}

/**
 * One control stream to the daemon. Every `connectDesktopV7()` opens its own, and a window may hold
 * several (the Agents window and the new-task form it embeds do), so operations and uploads go
 * through the client that should carry them rather than through the window.
 */
export interface DesktopV7Client {
  send: (operation: Record<string, unknown>) => Promise<void>;
  /** Uploads attachments for a remote Mac over this stream and resolves to the upload ids. */
  uploadFiles: (
    targetHost: string,
    scope: { agentKey?: string; taskId?: string },
    filePaths: string[],
    pastedImages: ImageAttachment[],
  ) => Promise<string[]>;
  onEvent: (handler: (event: DesktopV7Event) => void) => () => void;
  /** Ends the stream; no further event reaches a handler. Closing twice is harmless. */
  close: () => void;
}

export async function connectDesktopV7(): Promise<DesktopV7Client | null> {
  const handlers = new Set<(event: DesktopV7Event) => void>();
  let closed = false;
  let connection: number;
  try {
    if (typeof Channel !== "function") return null;
    const channel = new Channel<ServerMsgEnvelope>((msg) => {
      if (closed || !msg) return;
      const payload =
        msg.type === "desktopV7"
          ? (msg as unknown as DesktopV7Event)
          : msg.event
          ? (msg as unknown as DesktopV7Event)
          : null;
      if (!payload || !("event" in payload)) return;
      for (const handler of [...handlers]) {
        try {
          handler(payload);
        } catch (err) {
          console.warn("desktopV7 handler failed", err);
        }
      }
    });
    connection = await invoke<number>("desktop_v7_connect", { events: channel });
  } catch {
    return null;
  }
  return {
    send: (operation: Record<string, unknown>) =>
      invoke<void>("desktop_v7_send", { connection, operation }),
    uploadFiles: (targetHost, scope, filePaths, pastedImages) =>
      invoke<string[]>("desktop_v7_upload_files", {
        connection,
        targetHost,
        agentKey: scope.agentKey ?? null,
        taskId: scope.taskId ?? null,
        filePaths,
        pastedImages,
      }),
    onEvent: (handler) => {
      handlers.add(handler);
      return () => {
        handlers.delete(handler);
      };
    },
    close: () => {
      if (closed) return;
      closed = true;
      handlers.clear();
      invoke<void>("desktop_v7_disconnect", { connection }).catch(() => {});
    },
  };
}
