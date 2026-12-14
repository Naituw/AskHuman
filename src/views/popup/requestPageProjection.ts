// Inbox rows group pending requests by session without changing their individual request identities.
import type { PopupInboxRequest } from "../../lib/types";
import {
  compareInboxPosition,
  compareSessionRequests,
  displayProjectName,
  inboxKind,
  isAwayReport,
  originHostIcon,
  originHostKey,
  originHostName,
} from "./inboxQueue";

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
  hostId: string | null;
  hostName: string | null;
  hostIcon: string | null;
  displayProject: string | null;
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
  latestSequence: number;
  sessionTitle: string;
  noteCount: number;
  /** How many of the notes are an Agent's away report (counted in `noteCount` too). */
  reportCount: number;
  unread: boolean;
  hasDraft: boolean;
  allLater: boolean;
  canAcknowledgeAll: boolean;
}

export interface ProjectRows {
  path: string;
  hostId: string | null;
  hostName: string | null;
  hostIcon: string | null;
  displayProject: string | null;
  rows: readonly PageRow[];
}

/** A mixed row belongs to its question. Only standalone note rows add to the notes total. */
export function pageCounts(projects: readonly ProjectRows[]) {
  let pending = 0, notes = 0;
  for (const { rows } of projects) {
    for (const row of rows) {
      if (inboxKind(row.face) === "note") notes++;
      else pending++;
    }
  }
  return { pending, notes };
}

export interface PageProjection {
  projects: readonly ProjectRows[];
  byMember: ReadonlyMap<string, PageRow>;
  byRowKey: ReadonlyMap<string, PageRow>;
}

function sessionKeyFor(request: PopupInboxRequest, kind: ReturnType<typeof inboxKind>): string | null {
  if (kind !== "note" && kind !== "ask") return null;
  const host = originHostKey(request);
  const project = request.project.trim(), agent = request.agentKind?.trim(), session = request.agentSessionId?.trim();
  return project && agent && session ? JSON.stringify([host, project, agent, session]) : null;
}

export function groupPages(
  pending: readonly PopupInboxRequest[],
  projectOrder: readonly string[],
  held: HeldPage | null,
  marks: PageMarks,
): PageProjection {
  const projects = new Map<string, { path: string; hostId: string | null; hostName: string | null; hostIcon: string | null; displayProject: string | null; rows: PageRow[] }>(
    projectOrder.map(path => [path, { path, hostId: null, hostName: null, hostIcon: null, displayProject: null, rows: [] }]),
  );
  const sessions = new Map<string, { notes: PopupInboxRequest[]; asks: PopupInboxRequest[] }>();
  const byMember = new Map<string, PageRow>();
  const byRowKey = new Map<string, PageRow>();

  function addRow(
    sessionKey: string | null, members: readonly PopupInboxRequest[], notes: readonly PopupInboxRequest[], ask: PopupInboxRequest | null,
  ) {
    const first = members[0];
    const representative = ask ?? first;
    const face = ask ?? members[members.length - 1];
    const memberIds = members.map(request => request.requestId);
    const noteIds = notes.map(request => request.requestId);
    const hasDraft = memberIds.some(id => marks.drafts.has(id));
    let sessionTitle = "";
    for (let i = members.length - 1; i >= 0 && !sessionTitle; i--) sessionTitle = members[i].agentSessionTitle?.trim() || "";
    const hostId = first.origin?.kind === "remote" ? first.origin.hostId : null;
    const hostName = originHostName(first);
    const hostIcon = originHostIcon(first);
    const displayProject = displayProjectName(first);
    const row: PageRow = {
      rowKey: JSON.stringify([ask ? "ask" : notes.length ? "notes" : "request", representative.requestId]),
      sessionKey, project: first.project, hostId, hostName, hostIcon, displayProject, firstId: first.requestId, sortSequence: first.sequence, sortId: first.requestId,
      memberIds, noteIds, askId: ask?.requestId ?? null, representativeId: representative.requestId,
      latestSequence: Math.max(...members.map(member => member.sequence)),
      faceId: face.requestId, face, faceTime: face.createdAtMs, sessionTitle, noteCount: noteIds.length,
      reportCount: notes.filter(isAwayReport).length,
      unread: memberIds.some(id => !marks.visited.has(id)), hasDraft, allLater: memberIds.every(id => marks.secondary.has(id)),
      canAcknowledgeAll: ask === null && noteIds.length > 1 && !hasDraft,
    };
    const group = projects.get(row.project)!;
    if (row.project && hostId && !group.hostId) {
      group.hostId = hostId;
      group.hostName = hostName;
      group.hostIcon = hostIcon;
      group.displayProject = displayProject;
    }
    group.rows.push(row);
    byRowKey.set(row.rowKey, row);
    for (const id of memberIds) byMember.set(id, row);
  }

  for (const request of pending) {
    const kind = inboxKind(request);
    const key = sessionKeyFor(request, kind);
    if (key === null) {
      addRow(null, [request], kind === "note" ? [request] : [], kind === "ask" ? request : null);
      continue;
    }
    let session = sessions.get(key);
    if (!session) sessions.set(key, session = { notes: [], asks: [] });
    (kind === "note" ? session.notes : session.asks).push(request);
  }

  for (const [key, { notes, asks }] of sessions) {
    notes.sort(compareSessionRequests);
    const addNotes = (members: PopupInboxRequest[]) => {
      if (members.length) addRow(key, members, members, null);
    };
    if (held?.sessionKey === key && asks.length > 1) {
      const ask = asks.find(request => request.requestId === held.askId);
      const heldNotes = notes.filter(request => held.memberIds.includes(request.requestId));
      if (ask && heldNotes.length) {
        addRow(key, [...heldNotes, ask], heldNotes, ask);
        addNotes(notes.filter(note => !held.memberIds.includes(note.requestId)));
        for (const other of asks) if (other !== ask) addRow(key, [other], [], other);
        continue;
      }
    }
    if (asks.length === 1) {
      const [ask] = asks;
      const boundary = notes.findIndex(note => compareSessionRequests(note, ask) >= 0);
      const older = boundary < 0 ? notes : notes.slice(0, boundary);
      addRow(key, [...older, ask], older, ask);
      if (boundary >= 0) addNotes(notes.slice(boundary));
    } else {
      addNotes(notes);
      for (const ask of asks) addRow(key, [ask], [], ask);
    }
  }

  const listed = [...projects.values()].filter(project => project.rows.length > 0);
  for (const project of listed) {
    project.rows.sort((a, b) => compareInboxPosition(a.sortSequence, a.sortId, b.sortSequence, b.sortId));
  }
  return { projects: listed, byMember, byRowKey };
}
