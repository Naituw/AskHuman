import { inject, ref, type InjectionKey, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import type { ExperimentalConfig, PopupInboxRequest } from "../../lib/types";
import { clipPreview, previewLine } from "../../lib/previewLine";
import { inboxBody, inboxKind, inboxSummary, inboxTitle, isAwayReport } from "./inboxQueue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import { markOf } from "../../lib/sessionMarkStore";
import { pageCounts, type ProjectRows } from "./requestPageProjection";

export const workspaceKey: InjectionKey<Ref<boolean>> = Symbol("persistent inbox");
export function useWorkspace() {
  return inject(workspaceKey, () => ref(false), true);
}

// Native title-bar dragging on mousedown consumes button clicks. Hand over only a real drag.
export function workspaceTitleDrag(start: () => void) {
  return (event: PointerEvent) => {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    const button = event.target.closest<HTMLButtonElement>(
      ".workspace-heading button, .workspace-chrome > button, button.workspace-counts, button.workspace-toggle, " +
      ".attachment-preview-toolbar button, .host-notice button, .navbar .update-btn, .compact-inbox header button, .mini-message button"
    );
    if (!button || button.disabled) return;
    button.removeEventListener("click", suppress, true);
    const move = (next: PointerEvent) => {
      if (!(next.buttons & 1) || Math.hypot(next.screenX - event.screenX, next.screenY - event.screenY) < 4) return;
      button.removeEventListener("pointermove", move);
      // The window manager consumes mouse-up. End the WebView's capture before handing it the drag.
      button.releasePointerCapture(event.pointerId);
      button.addEventListener("click", suppress, { capture: true, once: true });
      start();
    };
    button.setPointerCapture(event.pointerId);
    button.addEventListener("pointermove", move);
    button.addEventListener("lostpointercapture", () => button.removeEventListener("pointermove", move), { once: true });
  };
  function suppress(event: MouseEvent) {
    if (event.detail === 0) return;
    event.stopImmediatePropagation();
    event.preventDefault();
  }
}

function messageParts(request: PopupInboxRequest) {
  const { interaction, kind } = request;
  const summary = inboxSummary(request);
  const req = interaction.type === "ask" ? interaction.request : null;
  const first = req && !req.async && !req.whatsNext && kind !== "stop" ? req.questions[0] : undefined;
  return {
    summary: summary.text,
    summaryClipped: summary.clipped,
    body: clipPreview(inboxBody(request)),
    question: previewLine(first?.message ?? ""),
    answers: first?.predefinedOptions.map(option => previewLine(option.text)).filter(Boolean) ?? [],
  };
}

export function compactList(groups: readonly ProjectRows[], droppable: ReadonlySet<string>) {
  const rows = groups.flatMap(group => {
    const mixedHost = group.rows.some(row => row.hostName !== group.rows[0].hostName);
    return group.rows.map(row => ({
      id: row.representativeId,
      members: row.memberIds,
      title: inboxTitle(row.face),
      ...messageParts(row.face),
      noteCount: row.noteCount,
      reportCount: row.reportCount,
      sequence: row.latestSequence,
      arrived: row.faceTime,
      agent: row.face.source,
      agentKind: row.face.agentKind,
      badge: resolveAgentBadgeId(row.face.agentKind),
      // The mark of a session (docs/specs/session-marks.md), of another Mac's too; the small window has no store of its own.
      mark: markOf(row.face.agentKind, row.face.agentSessionId, row.hostId),
      kind: isAwayReport(row.face) ? "report" : inboxKind(row.face),
      session: row.sessionTitle,
      project: row.displayProject || row.project.split(/[\\/]/).filter(Boolean).pop(),
      host: row.hostName,
      hostIcon: row.hostIcon,
      showHost: mixedHost && Boolean(row.hostName),
      draft: row.hasDraft,
      unread: row.unread,
      droppable: droppable.has(row.representativeId),
    }));
  });
  return { ...pageCounts(groups), rows, arrivals: [] as string[] };
}

export type CompactList = ReturnType<typeof compactList>;
export type PeekRow = Pick<CompactList["rows"][number],
  "id" | "badge" | "title" | "session" | "agent" | "agentKind" | "summary" | "summaryClipped" | "kind" | "mark" |
  "arrived" | "draft" | "unread" | "host" | "hostIcon" | "showHost" | "noteCount" | "reportCount">;
export type MiniSnapshot = CompactList & { style: ExperimentalConfig["inboxMiniStyle"] };
export type Delivery = "normal" | "quiet" | "raise";
export interface FlightRegion { x: number; y: number; width: number; height: number }
export type WorkspaceAction =
  | { kind: "settingsClosed" | "read" | "present" | "reveal" | "close" | "foreground" | "hide" | "peek" }
  | { kind: "endPeek"; minimized: boolean }
  | { kind: "resume"; open: boolean; minimized: boolean; mini: boolean }
  | { kind: "fly"; targets: { id: string; x: number; y: number; row?: FlightRegion; clipTop?: number }[]; sidebar?: FlightRegion }
  | { kind: "peekReady"; slot: number }
  | { kind: "peekShow" | "peekEnded"; id: string }
  | { kind: "flightReady" }
  | { kind: "flightEnded"; id: string; landed: boolean }
  | { kind: "select"; id: string }
  | { kind: "update"; list: CompactList; expanded: boolean; animate: boolean; arrival: string | null; delivery?: Delivery; reopenInPlace?: boolean };
export const workspace = (action: WorkspaceAction) => invoke<MiniSnapshot | null>("popup_workspace", { action });
