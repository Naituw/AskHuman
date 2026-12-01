// Test-only reference from dbe3ac12:
// src/views/popup/noteGroups.ts (types and implementation), src/views/popup/inboxQueue.ts (ordering, title and kind),
// src/views/popup/InboxSidebar.vue (listing, flags, face and session title),
// src/views/PopupInboxView.vue (collapseState). The enclosing functions supply the original bindings.

import { computed } from "vue";
import type { InboxState as CurrentInboxState } from "./inboxCollapse";

type InboxState = Omit<CurrentInboxState, "requests"> & {
  requests: { requestId: string; project: string; sequence: number; secondary: boolean; visited: boolean }[];
};
// Which requests form a note group: the notes one Agent session sent in a row and the user has not dealt with yet
// (docs/specs/agent-note-groups.md H1). A group exists only in the page: every note stays its own request.
import type { PopupInboxRequest } from "../../lib/types";

export interface NoteGroup {
  key: string;
  /** The oldest note represents the group in the inbox. */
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

/** The fields the queue ordering reads; `inboxCollapse` runs the same ordering over its own request records. */
interface Queued {
  requestId: string;
  project: string;
}
export function inboxGroups<T extends Queued & { sequence: number }>(requests: T[], order: string[]) {
  return order.map(path => ({ path, requests: requests.filter(r => r.project === path)
    .sort((a, b) => a.sequence - b.sequence || a.requestId.localeCompare(b.requestId)) }))
    .filter(group => group.requests.length);
}
/** Continue within the current project, then advance through stable project groups. */
export function nextInboxRequest(ordered: Queued[], active: string, removed: Set<string>): string | null {
  const index = ordered.findIndex(r => r.requestId === active);
  const project = ordered[index]?.project;
  const cycle = [...ordered.slice(index + 1), ...ordered.slice(0, index)];
  const survivors = cycle.filter(r => !removed.has(r.requestId));
  return (survivors.find(r => r.project === project) ?? survivors[0])?.requestId ?? null;
}
export function inboxTitle(request: PopupInboxRequest): string {
  const interaction = request.interaction;
  const text = interaction.type === "confirm" ? interaction.request.title
    : interaction.request.questions[0]?.message || interaction.request.message.text;
  const title = text.replace(/[#*_`\[\]>]/g, "").replace(/\s+/g, " ").trim();
  if (!title && interaction.type === "ask" && interaction.request.async) return interaction.request.message.files[0]?.name ?? "";
  return title;
}
export function inboxKind(request: PopupInboxRequest) {
  if (request.interaction.type === "ask" && request.interaction.request.async) return "note";
  return request.kind ?? (request.interaction.type === "confirm" ? "permission" : "ask");
}

export function legacySidebar(props: {
  groups: { path: string; requests: PopupInboxRequest[] }[];
  noteGroups?: readonly NoteGroup[];
  visited: ReadonlySet<string>;
  arriving: ReadonlySet<string>;
  flashed: ReadonlySet<string>;
  drafts: ReadonlySet<string>;
  secondary: ReadonlySet<string>;
  selectedId: string | null;
  droppable?: ReadonlySet<string>;
}) {
// A row is one request, or a session's notes folded into one (docs/specs/agent-note-groups.md H3). It is listed where its
// oldest note is, carries that note's id, and says what the whole group says: unread if any note is unseen, a draft if any
// holds unsent content, set aside once every note is. The project's number still counts requests, not rows.
interface Row {
  /** The request id that stands for the row: the single request, or the group's oldest note. */
  id: string;
  /** Every request of the row, oldest first. */
  members: PopupInboxRequest[];
  folded: boolean;
}
const listing = computed(() => {
  const byId = new Map(props.groups.flatMap(group => group.requests).map(request => [request.requestId, request] as const));
  const folded = new Map<string, PopupInboxRequest[]>();
  const covered = new Set<string>();
  for (const group of props.noteGroups ?? []) {
    const members = group.members.map(id => byId.get(id)).filter((member): member is PopupInboxRequest => !!member);
    // A group whose oldest note is not listed (or that shrank to one) is not a row of its own: its notes stand alone.
    if (members.length < 2 || members[0].requestId !== group.anchor) continue;
    folded.set(group.anchor, members);
    for (const member of members.slice(1)) covered.add(member.requestId);
  }
  return props.groups.map(group => ({
    path: group.path,
    count: group.requests.length,
    rows: group.requests.filter(request => !covered.has(request.requestId)).map<Row>(request => {
      const members = folded.get(request.requestId);
      return { id: request.requestId, members: members ?? [request], folded: !!members };
    }),
  }));
});
const any = (row: Row, test: (id: string) => boolean) => row.members.some(member => test(member.requestId));
const isSelected = (row: Row) => props.selectedId !== null && any(row, id => id === props.selectedId);
const isUnread = (row: Row) => any(row, id => !props.visited.has(id));
const isArriving = (row: Row) => any(row, id => props.arriving.has(id));
const isFlashed = (row: Row) => any(row, id => props.flashed.has(id));
const isDraft = (row: Row) => any(row, id => props.drafts.has(id));
const canDrop = (row: Row) => any(row, id => props.droppable?.has(id) === true);
const isSecondary = (row: Row) => row.members.every(member => props.secondary.has(member.requestId));
/** The request whose words the row shows: a group's newest note. */
const face = (row: Row) => row.members[row.members.length - 1];

/** The session's title, from the newest note that has one. */
function sessionTitle(row: Row) {
  for (let i = row.members.length - 1; i >= 0; i--) {
    const title = row.members[i].agentSessionTitle?.trim();
    if (title) return title;
  }
  return "";
}
return { listing: listing.value, isSelected, isUnread, isArriving, isFlashed, isDraft, canDrop, isSecondary, face, sessionTitle };
}

export function legacyCollapseState(
  requests: { value: readonly PopupInboxRequest[] },
  terminals: ReadonlySet<string>,
  secondary: { value: ReadonlySet<string> },
  visited: { value: ReadonlySet<string> },
  groupOrder: { value: string[] },
  active: { value: string | null },
  view: { value: InboxState["view"] },
  lastBrowsed: string | null,
  options: { keep?: string; without?: string } = {},
) {
function collapseState(options: { keep?: string; without?: string } = {}): InboxState {
  const live = requests.value.filter(r => r.requestId !== options.without && (!terminals.has(r.requestId) || r.requestId === options.keep));
  const folded = new Map(groupNotes(live).map(group => [group.anchor, group.members] as const));
  const covered = new Set([...folded.values()].flatMap(members => members.slice(1)));
  return {
    requests: live.filter(r => !covered.has(r.requestId)).map(r => {
      const members = folded.get(r.requestId) ?? [r.requestId];
      return { requestId: r.requestId, project: r.project, sequence: r.sequence,
        secondary: members.every(id => secondary.value.has(id)), visited: members.every(id => visited.value.has(id)) };
    }),
    groupOrder: groupOrder.value, active: active.value, view: view.value, lastBrowsed,
  };
}
return collapseState(options);
}
