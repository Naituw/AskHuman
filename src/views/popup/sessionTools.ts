// The general actions of a session's menus: the right-click menu of a list row and the "more" menu of the page. Which of them
// a request offers is decided here; the menus (SessionToolMenuItems) only report a choice, and what each one does is the page's.
import type { PopupInboxRequest } from "../../lib/types";

export type SessionTool = "console" | "history" | "todos" | "folder" | "terminal" | "copyId";

/** The order a menu draws them in; a rule sets each group apart: the windows that show the session, then what is behind it. */
export const SESSION_TOOL_GROUPS: readonly (readonly SessionTool[])[] = [
  ["console", "history", "todos"],
  ["folder", "terminal", "copyId"],
];

/**
 * The tools of a list row, from the request it shows. History is always there. The Agent window needs the session the daemon
 * matched, or, for a session of another Mac (`hostId`), that Mac's own id for it: the window then opens on that Mac. The project
 * of a request from another Mac is on that Mac, so its folder, its terminal and its todos are not offered. The session id is
 * copied from whichever request carries one.
 */
export function rowSessionTools(request: Pick<PopupInboxRequest, "project" | "agentSessionId" | "agentConsoleSessionId">, hostId: string | null): SessionTool[] {
  const sessionId = request.agentSessionId?.trim();
  const tools: SessionTool[] = [];
  if (hostId ? sessionId : request.agentConsoleSessionId?.trim()) tools.push("console");
  tools.push("history");
  if (!hostId && request.project.trim()) tools.push("todos", "folder", "terminal");
  if (sessionId) tools.push("copyId");
  return tools;
}
