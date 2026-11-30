// Which requests form a note group: the notes one Agent session sent in a row and the user has not dealt with yet
// (docs/specs/agent-note-groups.md H1). A group exists only in the page: every note stays its own request.
import type { PopupInboxRequest } from "../../lib/types";
import { inboxKind } from "./inboxQueue";

/**
 * Staged delivery (docs/plans/agent-note-groups.md §2): while the phases are being built the page behaves as it does today.
 * P4 turns it on and deletes it with its branches. It is an object so that tests and the prototype can switch it on.
 */
export const noteGroupsStage = { enabled: false };

export interface NoteGroup {
  key: string;
  /** The oldest note: its page is the group's shell, and it stands for the row. */
  anchor: string;
  /** Every note of the group, oldest first, the anchor included. */
  members: string[];
}

/** The session a note belongs to, or null when it cannot be told (no project, Agent or session id): it then stands alone (H1). */
export function noteGroupKey(request: PopupInboxRequest): string | null {
  if (inboxKind(request) !== "note") return null;
  const project = request.project?.trim(), agent = request.agentKind?.trim(), session = request.agentSessionId?.trim();
  return project && agent && session ? JSON.stringify([project, agent, session]) : null;
}

const byAge = (a: PopupInboxRequest, b: PopupInboxRequest) => a.sequence - b.sequence || a.requestId.localeCompare(b.requestId);

/** The groups among `requests`: two or more notes of one session. Pass only the requests still waiting. */
export function groupNotes(requests: readonly PopupInboxRequest[]): NoteGroup[] {
  const sessions = new Map<string, PopupInboxRequest[]>();
  for (const request of requests) {
    const key = noteGroupKey(request);
    if (!key) continue;
    const members = sessions.get(key);
    if (members) members.push(request); else sessions.set(key, [request]);
  }
  const groups: NoteGroup[] = [];
  for (const [key, members] of sessions) {
    if (members.length < 2) continue;
    members.sort(byAge);
    groups.push({ key, anchor: members[0].requestId, members: members.map(m => m.requestId) });
  }
  return groups;
}
