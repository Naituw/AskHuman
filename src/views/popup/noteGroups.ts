// Inbox rows group pending requests by session without changing their individual request identities.
import type { PopupInboxRequest } from "../../lib/types";
import { compareInboxPosition, compareInboxRequests, inboxKind } from "./inboxQueue";

export interface HeldPage {
  visitKey: string;
  sessionKey: string;
  askId: string;
  memberIds: readonly string[];
}

export interface PageMarks {
  visited: ReadonlySet<string>;
  drafts: ReadonlySet<string>;
  secondary: ReadonlySet<string>;
}

export interface PageRow {
  rowKey: string;
  sessionKey: string | null;
  project: string;
  firstId: string;
  sortSequence: number;
  sortId: string;
  memberIds: readonly string[];
  noteIds: readonly string[];
  askId: string | null;
  representativeId: string;
  faceId: string;
  face: PopupInboxRequest;
  faceTime: number;
  sessionTitle: string;
  noteCount: number;
  unread: boolean;
  hasDraft: boolean;
  allLater: boolean;
  canAcknowledgeAll: boolean;
}

export interface ProjectRows {
  path: string;
  requestCount: number;
  rows: readonly PageRow[];
}

export interface PageProjection {
  projects: readonly ProjectRows[];
  byMember: ReadonlyMap<string, PageRow>;
  byRowKey: ReadonlyMap<string, PageRow>;
}

function sessionKeyFor(request: PopupInboxRequest, kind: ReturnType<typeof inboxKind>, includeAsk: boolean): string | null {
  if (kind !== "note" && !(includeAsk && kind === "ask")) return null;
  const project = request.project.trim(), agent = request.agentKind?.trim(), session = request.agentSessionId?.trim();
  return project && agent && session ? JSON.stringify([project, agent, session]) : null;
}

export function groupPages(
  pending: readonly PopupInboxRequest[],
  projectOrder: readonly string[],
  { includeAsk, held }: { includeAsk: boolean; held: HeldPage | null },
  marks: PageMarks,
): PageProjection {
  const projects = new Map<string, { path: string; requestCount: number; rows: PageRow[] }>(
    projectOrder.map(path => [path, { path, requestCount: 0, rows: [] }]),
  );
  const sessions = new Map<string, { notes: PopupInboxRequest[]; asks: PopupInboxRequest[] }>();
  const byMember = new Map<string, PageRow>();
  const byRowKey = new Map<string, PageRow>();

  function addRow(
    sessionKey: string | null, members: readonly PopupInboxRequest[], notes: readonly PopupInboxRequest[], ask: PopupInboxRequest | null,
  ) {
    // Card order puts the question last even when it arrived first.
    const first = ask && compareInboxRequests(ask, members[0]) < 0 ? ask : members[0];
    const representative = ask ?? first;
    const face = ask ?? members[members.length - 1];
    const memberIds = members.map(request => request.requestId);
    const noteIds = notes.map(request => request.requestId);
    const hasDraft = memberIds.some(id => marks.drafts.has(id));
    let sessionTitle = "";
    for (let i = members.length - 1; i >= 0 && !sessionTitle; i--) sessionTitle = members[i].agentSessionTitle?.trim() || "";
    const row: PageRow = {
      rowKey: members.length === 1 ? JSON.stringify(["request", first.requestId]) : JSON.stringify(["session", sessionKey]),
      sessionKey, project: first.project, firstId: first.requestId, sortSequence: first.sequence, sortId: first.requestId,
      memberIds, noteIds, askId: ask?.requestId ?? null, representativeId: representative.requestId,
      faceId: face.requestId, face, faceTime: face.createdAtMs, sessionTitle, noteCount: noteIds.length,
      unread: memberIds.some(id => !marks.visited.has(id)), hasDraft, allLater: memberIds.every(id => marks.secondary.has(id)),
      canAcknowledgeAll: ask === null && noteIds.length > 1 && !hasDraft,
    };
    projects.get(row.project)!.rows.push(row);
    byRowKey.set(row.rowKey, row);
    for (const id of memberIds) byMember.set(id, row);
  }

  for (const request of pending) {
    projects.get(request.project)!.requestCount++;
    const kind = inboxKind(request);
    const key = sessionKeyFor(request, kind, includeAsk);
    if (key === null) {
      addRow(null, [request], kind === "note" ? [request] : [], kind === "ask" ? request : null);
      continue;
    }
    let session = sessions.get(key);
    if (!session) sessions.set(key, session = { notes: [], asks: [] });
    (kind === "note" ? session.notes : session.asks).push(request);
  }

  for (const [key, { notes, asks }] of sessions) {
    notes.sort(compareInboxRequests);
    if (held?.sessionKey === key && asks.length > 1) {
      const ask = asks.find(request => request.requestId === held.askId);
      const heldNotes = notes.filter(request => held.memberIds.includes(request.requestId));
      if (ask && heldNotes.length) {
        addRow(key, [...heldNotes, ask], heldNotes, ask);
        for (const note of notes) if (!held.memberIds.includes(note.requestId)) addRow(key, [note], [note], null);
        for (const other of asks) if (other !== ask) addRow(key, [other], [], other);
        continue;
      }
    }
    if (notes.length > 0 && asks.length === 1) {
      addRow(key, [...notes, asks[0]], notes, asks[0]);
    } else {
      if (notes.length > 0) addRow(key, notes, notes, null);
      for (const ask of asks) addRow(key, [ask], [], ask);
    }
  }

  const listed = [...projects.values()].filter(project => project.requestCount > 0);
  for (const project of listed) {
    project.rows.sort((a, b) => compareInboxPosition(a.sortSequence, a.sortId, b.sortSequence, b.sortId));
  }
  return { projects: listed, byMember, byRowKey };
}
