import { inject, ref, type InjectionKey, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { inboxKind, inboxTitle, isAwayReport } from "./inboxQueue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import type { ProjectRows } from "./requestPageProjection";

export const workspaceKey: InjectionKey<Ref<boolean>> = Symbol("persistent inbox");
export function useWorkspace() {
  return inject(workspaceKey, () => ref(false), true);
}

// Native title-bar dragging on mousedown consumes button clicks. Hand over only a real drag.
export function workspaceTitleDrag(start: () => void) {
  return (event: PointerEvent) => {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    const button = event.target.closest<HTMLButtonElement>(
      ".workspace-heading button, .workspace-chrome > button, button.workspace-counts, button.workspace-toggle, .attachment-preview-toolbar button"
    );
    if (!button || button.disabled) return;
    button.removeEventListener("click", suppress, true);
    const move = (next: PointerEvent) => {
      if (!(next.buttons & 1) || Math.hypot(next.screenX - event.screenX, next.screenY - event.screenY) < 4) return;
      button.removeEventListener("pointermove", move);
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

export function compactList(groups: readonly ProjectRows[], pending: number, notes: number, droppable: ReadonlySet<string>) {
  const rows = groups.flatMap(group => group.rows.map(row => ({
    id: row.representativeId,
    members: row.memberIds,
    title: inboxTitle(row.face),
    badge: resolveAgentBadgeId(row.face.agentKind),
    kind: isAwayReport(row.face) ? "report" : inboxKind(row.face),
    session: row.sessionTitle,
    project: row.displayProject || row.project.split(/[\\/]/).filter(Boolean).pop(),
    host: row.hostName,
    draft: row.hasDraft,
    unread: row.unread,
    droppable: droppable.has(row.representativeId),
  })));
  return { pending, notes, rows, arrivals: [] as string[] };
}

export type CompactList = ReturnType<typeof compactList>;
export type WorkspaceAction =
  | { kind: "read" | "present" | "reveal" | "close" | "foreground" | "hide" | "peek" }
  | { kind: "endPeek"; minimized: boolean }
  | { kind: "resume"; open: boolean; minimized: boolean; mini: boolean }
  | { kind: "select"; id: string }
  | { kind: "update"; list: CompactList; foreground: boolean; arrival: string | null };
export const workspace = (action: WorkspaceAction) => invoke<CompactList | null>("popup_workspace", { action });
