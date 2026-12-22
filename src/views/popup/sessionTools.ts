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

/**
 * The general tools for a session row in the Agent Console sidebar (omitting `console`, which is
 * already this window). Remote sessions omit local project actions (todos, folder, terminal).
 */
export function consoleSessionTools(opts: AgentToolOptions): SessionTool[] {
  return agentPopoverSessionTools(opts).filter(tool => tool !== "console");
}

interface AgentToolOptions {
  sessionId?: string | null;
  cwd?: string | null;
  isRemote: boolean;
  unknownProjectKey?: string;
}

export function agentPopoverSessionTools(opts: AgentToolOptions): SessionTool[] {
  const sessionId = opts.sessionId?.trim() ?? "";
  const cwd = opts.cwd?.trim() ?? "";
  const hasLocalProject = !opts.isRemote && !!cwd && cwd !== opts.unknownProjectKey;
  const tools: SessionTool[] = [];
  if (sessionId) tools.push("console", "history");
  if (hasLocalProject) tools.push("todos", "folder", "terminal");
  if (sessionId) tools.push("copyId");
  return tools;
}

/**
 * The general tools for a session or request row in the History window (omitting `history`, which
 * is already this window). Only rows carrying an Agent session id offer `console` and `copyId`;
 * remote entries omit local project actions (todos, folder, terminal).
 */
export function historySessionTools(opts: {
  sessionId?: string | null;
  project?: string | null;
  isRemote: boolean;
}): SessionTool[] {
  const sessionId = opts.sessionId?.trim() ?? "";
  const project = opts.project?.trim() ?? "";
  const tools: SessionTool[] = [];
  if (sessionId) tools.push("console");
  if (!opts.isRemote && project) tools.push("todos", "folder", "terminal");
  if (sessionId) tools.push("copyId");
  return tools;
}

/** The glyph of each tool, drawn by the menus (SessionToolMenuItems) and by the page heading's own buttons. */
export const SESSION_TOOL_ICONS: Record<SessionTool, string> = {
  console: "M4 6h16a1 1 0 011 1v11a1 1 0 01-1 1H4a1 1 0 01-1-1V7a1 1 0 011-1ZM12 6V3M8 11v2m8-2v2M1 11v4m22-4v4",
  history: "M2.75 8.75a9.8 9.8 0 1 1 .82 8.25M2.75 4.5v4.25H7M12 7.5V12l3.25 2",
  todos: "M3 6l2 2 3-4m4 2h9M3 13l2 2 3-4m4 2h9M3 20l2 2 3-4m4 2h9",
  folder: "M3 7V5a1 1 0 011-1h6l2 3h8a1 1 0 011 1v11H3ZM3 10h18",
  terminal: "m4 17 6-6-6-6M12 19h8",
  copyId: "M10 8h9a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2ZM16 8V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h3",
};
