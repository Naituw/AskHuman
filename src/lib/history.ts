// Shared helpers for the history window (list + read-only detail).

import type {
  HistoryAnswer,
  HistoryDraft,
  HistoryEntry,
  HistoryListRemote,
  HistorySessionGroup,
  HistorySessionRef,
  HistorySessionTitleRequest,
  NoteReply,
} from "./types";

/** Default caller source name (backend `models::DEFAULT_SOURCE_NAME`). */
export const DEFAULT_SOURCE_NAME = "the Loop";
export const ALL_HISTORY_SESSIONS = "__all_history_sessions__";
/** The project token that stands for every project in the window's scope. */
export const ALL_HISTORY_PROJECTS = "__all__";

// History arrives as JSON. Compare nested fields directly to avoid serializing large messages again.
export function sameHistoryValue(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a)) {
    return Array.isArray(b) && a.length === b.length && a.every((value, i) => sameHistoryValue(value, b[i]));
  }
  if (Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every(key =>
    key in b && sameHistoryValue((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key]));
}

/** Preserve the detail's image URLs and derived row data across unchanged snapshots and insertions. */
export function reconcileHistoryEntries<T extends { id: string }>(previous: T[], next: T[]): T[] {
  if (!previous.length) return next;
  const byId = new Map(previous.map(entry => [entry.id, entry]));
  const entries = next.map(entry => {
    const old = byId.get(entry.id);
    if (old && sameHistoryValue(old, entry)) {
      // Never alias two duplicate-ID entries onto the same object reference.
      byId.delete(entry.id);
      return old;
    }
    return entry;
  });
  return entries.length === previous.length && entries.every((entry, i) => entry === previous[i]) ? previous : entries;
}

// Known agent-family display names (as recorded in `source` by older versions,
// identical in zh/en) → family id. Lets legacy entries without `agentKind`
// still resolve to an agent family.
const SOURCE_TO_KIND: Record<string, string> = {
  "claude code": "claude",
  codex: "codex",
  cursor: "cursor",
  grok: "grok",
  pi: "pi",
  antigravity: "antigravity",
  "deepseek harness": "dsh",
};

/**
 * Effective agent family of an entry: persisted `agentKind`, falling back to a
 * `source` that matches a known family display name (legacy entries).
 */
export function agentKindOf(e: Pick<HistoryEntry, "agentKind" | "source">): string {
  if (e.agentKind) return e.agentKind;
  return SOURCE_TO_KIND[e.source.trim().toLowerCase()] ?? "";
}

/** Workspace display name (folder basename of the project root path). */
export function workspaceNameOf(e: Pick<HistoryEntry, "project">): string {
  if (!e.project) return "";
  const parts = e.project.replace(/[\\/]+$/, "").split(/[\\/]/);
  return parts[parts.length - 1] || e.project;
}

/**
 * Custom caller source name worth showing next to the agent badge: non-empty,
 * not the built-in default, and not just the agent family label itself.
 */
export function customSourceOf(e: HistoryEntry, agentLabel: string): string {
  const s = e.source.trim();
  if (!s || s === DEFAULT_SOURCE_NAME) return "";
  if (agentLabel && s.toLowerCase() === agentLabel.trim().toLowerCase()) return "";
  return s;
}

/** The marks of a request another Mac asked, or null for an entry of this Mac's own. */
export function remoteOf<T extends HistoryListRemote>(e: { remote?: T | null }): T | null {
  return e.remote ?? null;
}

/**
 * Whether the reply to a remote request is a text the window cannot show: another device sent it and this Mac never
 * received a copy. Other endings have no reply at all, and an answer this Mac sent is kept in the entry.
 */
export function replyIsElsewhere(e: { remote?: HistoryListRemote | null }): boolean {
  return remoteOf(e)?.outcome === "answeredElsewhere";
}

/** The reply the user wrote to a note, or null for an ordinary entry and for a note that was only received. */
export function noteReplyOf(e: HistoryEntry): NoteReply | null {
  return e.async ? (e.noteReply ?? null) : null;
}

/** The unsent content a cancelled ask kept (docs/specs/popup-draft-on-cancel.md D8), or null. */
export function draftOf(e: HistoryEntry): HistoryDraft | null {
  return e.action === "cancel" ? (e.draft ?? null) : null;
}

/**
 * What the window shows as the reply to each question: the answers that were sent or, for a cancelled ask that kept what
 * was typed, that draft. A cancel entry has no answers of its own, so the two never compete for a question.
 */
export function shownReplies(e: HistoryEntry): HistoryAnswer[] {
  return draftOf(e)?.answers ?? e.answers;
}

function nonempty(value: string | null | undefined): string {
  return value?.trim() ?? "";
}

type SessionFields = Pick<HistoryEntry, "agentKind" | "agentSessionId" | "project" | "mcpInstanceId">;
type SessionRecord = SessionFields & { timestampMs: number };

/**
 * Return the strongest trustworthy session partition stored on an entry.
 * Legacy source-name inference is deliberately not used for identity.
 */
export function historySessionOf(e: SessionFields): HistorySessionRef {
  const agentKind = nonempty(e.agentKind);
  const sessionId = nonempty(e.agentSessionId);
  if (agentKind && sessionId) {
    return { type: "agent", agentKind, sessionId };
  }
  const project = nonempty(e.project);
  const instanceId = nonempty(e.mcpInstanceId);
  if (project && instanceId) {
    return { type: "mcp", project, instanceId };
  }
  return { type: "unbound" };
}

/** Stable collision-free token for a structured history session partition. */
export function historySessionToken(ref: HistorySessionRef): string {
  switch (ref.type) {
    case "agent":
      return JSON.stringify(["agent", ref.agentKind, ref.sessionId]);
    case "mcp":
      return JSON.stringify(["mcp", ref.project, ref.instanceId]);
    case "unbound":
      return JSON.stringify(["unbound"]);
  }
}

// History snapshots are immutable. Keep the structured partition and its token together for the
// lifetime of the entry, including when it appears in several filtered lists.
const partitions = new WeakMap<SessionFields, Readonly<{ ref: HistorySessionRef; token: string }>>();

export function historyPartitionOf(entry: SessionFields) {
  let partition = partitions.get(entry);
  if (!partition) {
    const ref = historySessionOf(entry);
    partition = { ref, token: historySessionToken(ref) };
    partitions.set(entry, partition);
  }
  return partition;
}

/** Aggregate session options from entries already constrained by the project picker. */
export function groupHistorySessions(entries: readonly SessionRecord[]): HistorySessionGroup[] {
  const groups = new Map<string, HistorySessionGroup>();
  for (const entry of entries) {
    const { ref, token } = historyPartitionOf(entry);
    const existing = groups.get(token);
    if (existing) {
      existing.count += 1;
      existing.lastMs = Math.max(existing.lastMs, entry.timestampMs);
    } else {
      groups.set(token, { token, ref, count: 1, lastMs: entry.timestampMs });
    }
  }
  return [...groups.values()].sort(
    (a, b) => b.lastMs - a.lastMs || a.token.localeCompare(b.token)
  );
}

/** One set of partitions serves the picker, title lookups and title-only search counts. */
export function indexHistorySessions<T extends SessionRecord & { remote?: HistoryListRemote | null }>(entries: T[]) {
  const byProject = new Map<string, T[]>();
  const localCounts = new Map<string, number>();
  for (const entry of entries) {
    let project = byProject.get(entry.project);
    if (!project) {
      project = [];
      byProject.set(entry.project, project);
    }
    project.push(entry);
    if (!entry.remote) {
      const { token } = historyPartitionOf(entry);
      localCounts.set(token, (localCounts.get(token) ?? 0) + 1);
    }
  }
  function entriesFor(project: string) {
    return project === ALL_HISTORY_PROJECTS ? entries : byProject.get(project) ?? [];
  }
  const groups = new Map<string, HistorySessionGroup[]>();
  function groupsFor(project: string) {
    let result = groups.get(project);
    if (!result) {
      result = groupHistorySessions(entriesFor(project));
      groups.set(project, result);
    }
    return result;
  }
  const requests: HistorySessionTitleRequest[] = [];
  for (const { ref, token } of groupsFor(ALL_HISTORY_PROJECTS)) {
    if (ref.type === "agent") requests.push({ token, agentKind: ref.agentKind, sessionId: ref.sessionId });
  }
  const timelineRequests = requests.filter(({ token }) => localCounts.has(token));
  return { entriesFor, groupsFor, localCounts, requests, timelineRequests };
}

export function matchesHistorySession(entry: SessionFields, token: string): boolean {
  return token === ALL_HISTORY_SESSIONS || historyPartitionOf(entry).token === token;
}

/** Short stable suffix for labels; full ids remain searchable and available in tooltips. */
export function shortSessionId(id: string): string {
  const value = id.trim();
  if (value.length <= 8) return value;
  return `${value.slice(0, 8)}…`;
}
