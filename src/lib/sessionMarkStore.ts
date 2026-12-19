// The marks on sessions, as every window sees them (docs/specs/session-marks.md). The daemon owns the file; each window
// reads it, and reads it again when `session-marks-updated` says it changed. Nothing polls: the event is the only trigger.
// The file holds two things: the marks of this Mac's sessions, and a copy of what each other paired Mac last sent of the
// marks on its own sessions. Only the Mac that owns a session changes its mark; the copy is replaced by its next table.
import { shallowRef } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { sessionEditMark, sessionMarksLoad, sessionMarksRemoteLoad } from "./ipc";
import type { AgentKind } from "./types";
import { commonMarks, markKey, nextFreeColor, type MarkColor, type SessionMark, type StoredSessionMark } from "./sessionMarks";

/** What was last read from the store: the marks of this Mac's sessions. */
export const sessionMarks = shallowRef<Readonly<Record<string, StoredSessionMark>>>({});
/** The copy of the marks on the sessions of other paired Macs, by host id and then session key. */
export const remoteSessionMarks = shallowRef<Readonly<Record<string, Readonly<Record<string, StoredSessionMark>>>>>({});

/** Whether `hostId` names another Mac: this one is `local`, or no host at all. */
export const isOtherMac = (hostId: string | null | undefined): hostId is string => !!hostId && hostId !== "local";

/** The file is rewritten in bursts (temporary file, rename): one read serves a burst. */
const BURST_MS = 120;
let users = 0;
let unlisten: UnlistenFn | null = null;
let listening: Promise<void> | null = null;
let burst: ReturnType<typeof setTimeout> | undefined;
let lookup = 0;
let initialized = false;
let reading: Promise<void> | null = null;

async function refresh(): Promise<void> {
  const token = ++lookup;
  let stored: Record<string, StoredSessionMark>;
  let remote: Record<string, Record<string, StoredSessionMark>> | undefined;
  try {
    stored = await sessionMarksLoad();
  } catch {
    // The read failed: the lists keep the marks they show.
    return;
  }
  try {
    remote = await sessionMarksRemoteLoad();
  } catch {
    // The copy of the other Macs' marks could not be read: the lists keep the one they show.
    remote = undefined;
  }
  // An answer to an older read says nothing about what was written since.
  if (token !== lookup || !stored || typeof stored !== "object") return;
  sessionMarks.value = stored;
  if (remote && typeof remote === "object") {
    remoteSessionMarks.value = remote;
    initialized = true;
  }
}

function schedule(delayMs: number): void {
  clearTimeout(burst);
  burst = setTimeout(() => {
    burst = undefined;
    const read = refresh();
    reading = read;
    void read.finally(() => {
      if (reading === read) reading = null;
    });
  }, delayMs);
}

function startListening(): void {
  if (listening) return;
  let subscribed: Promise<UnlistenFn>;
  try {
    subscribed = Promise.resolve(listen("session-marks-updated", () => schedule(BURST_MS)));
  } catch {
    // No event channel (a page outside the app): the marks are read once, at the start.
    return;
  }
  const mine: Promise<void> = subscribed
    .then((off) => {
      if (typeof off !== "function") return;
      // Nobody uses the marks any more, or a newer listener took over while this one was being set up.
      if (users === 0 || listening !== mine) off();
      else unlisten = off;
    })
    .catch(() => {
      if (listening === mine) listening = null;
    });
  listening = mine;
}

function stopListening(): void {
  clearTimeout(burst);
  burst = undefined;
  initialized = false;
  reading = null;
  lookup++;
  unlisten?.();
  unlisten = null;
  listening = null;
}

/** Start following the store; the returned function stops. Windows that draw marks hold one for as long as they live. */
export function watchSessionMarks(): () => void {
  users += 1;
  startListening();
  // Defer the first read past popup startup. Later subscribers share this window's live store.
  if (!initialized && !reading && burst === undefined) schedule(0);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    users -= 1;
    if (users === 0) stopListening();
  };
}

/**
 * The mark of one session, `null` for none. Reactive: it reads the shared store. `hostId` is the paired Mac the session
 * belongs to when it is not this one; its mark is the copy of what that Mac sent.
 */
export function markOf(
  agentKind: string | null | undefined,
  sessionId: string | null | undefined,
  hostId?: string | null,
): SessionMark | null {
  if (!agentKind || !sessionId?.trim()) return null;
  const table = isOtherMac(hostId) ? remoteSessionMarks.value[hostId] : sessionMarks.value;
  const stored = table?.[markKey(agentKind, sessionId)];
  return stored ? { glyph: stored.glyph, color: stored.color, label: stored.label } : null;
}

/** Every mark the person can see, here and on the other Macs, each under a key of its own. */
function everyMark(): Record<string, StoredSessionMark> {
  const all: Record<string, StoredSessionMark> = { ...sessionMarks.value };
  for (const [hostId, table] of Object.entries(remoteSessionMarks.value)) {
    for (const [key, stored] of Object.entries(table)) all[`${hostId}\u0000${key}`] = stored;
  }
  return all;
}

/** The marks in use on any of the person's Macs, most used first, for the quick-pick lists. */
export function commonSessionMarks(skip?: SessionMark | null, limit = 6): SessionMark[] {
  return commonMarks(everyMark(), skip, limit);
}

/** A colour no session wears yet, for a mark that is about to be made. */
export function freeMarkColor(): MarkColor {
  return nextFreeColor(everyMark());
}

/** The colours worn by sessions other than `own` (a session of this Mac, or of the Mac `hostId`), for the swatches' dots. */
export function colorsInUse(own?: { agentKind: string; sessionId: string; hostId?: string | null }): ReadonlySet<MarkColor> {
  const skip = own ? (isOtherMac(own.hostId) ? `${own.hostId}\u0000` : "") + markKey(own.agentKind, own.sessionId) : null;
  const used = new Set<MarkColor>();
  for (const [key, mark] of Object.entries(everyMark())) if (key !== skip) used.add(mark.color);
  return used;
}

/**
 * Put a mark on a session or take it off. The daemon validates and stores it; what it answers is shown at once, without
 * waiting for the file event. Rejects with the daemon's reason.
 */
export async function setSessionMark(
  agentKind: AgentKind,
  sessionId: string,
  mark: SessionMark | null,
  hostId?: string | null,
): Promise<void> {
  const answer = isOtherMac(hostId)
    ? await sessionEditMark(agentKind, sessionId, mark, hostId)
    : await sessionEditMark(agentKind, sessionId, mark);
  const key = markKey(agentKind, sessionId);
  const stored = answer?.mark ? { ...answer.mark, updatedAtMs: Date.now() } : null;
  // A read that began before this write must not bring the old mark back.
  lookup += 1;
  if (isOtherMac(hostId)) {
    // The Mac that owns the session answered; its next table replaces this copy with what it holds.
    const table = { ...remoteSessionMarks.value[hostId] };
    if (stored) table[key] = stored;
    else delete table[key];
    remoteSessionMarks.value = { ...remoteSessionMarks.value, [hostId]: table };
    return;
  }
  const next = { ...sessionMarks.value };
  if (stored) next[key] = stored;
  else delete next[key];
  sessionMarks.value = next;
}

/** Test hook: forget everything and every listener. */
export function resetSessionMarksForTest(): void {
  users = 0;
  stopListening();
  sessionMarks.value = {};
  remoteSessionMarks.value = {};
}
