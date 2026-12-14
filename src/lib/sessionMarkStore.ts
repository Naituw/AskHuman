// The marks on sessions, as every window sees them (docs/specs/session-marks.md). The daemon owns the file; each window
// reads it, and reads it again when `session-marks-updated` says it changed. Nothing polls: the event is the only trigger.
import { shallowRef } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { sessionEditMark, sessionMarksLoad } from "./ipc";
import type { AgentKind } from "./types";
import { commonMarks, markKey, nextFreeColor, type MarkColor, type SessionMark, type StoredSessionMark } from "./sessionMarks";

/** What was last read from the store. */
export const sessionMarks = shallowRef<Readonly<Record<string, StoredSessionMark>>>({});

/** The file is rewritten in bursts (temporary file, rename): one read serves a burst. */
const BURST_MS = 120;
let users = 0;
let unlisten: UnlistenFn | null = null;
let listening: Promise<void> | null = null;
let burst: ReturnType<typeof setTimeout> | undefined;
let lookup = 0;

async function refresh(): Promise<void> {
  const token = ++lookup;
  let stored: Record<string, StoredSessionMark>;
  try {
    stored = await sessionMarksLoad();
  } catch {
    // The read failed: the lists keep the marks they show.
    return;
  }
  // An answer to an older read says nothing about what was written since.
  if (token !== lookup || !stored || typeof stored !== "object") return;
  sessionMarks.value = stored;
}

function schedule(delayMs: number): void {
  clearTimeout(burst);
  burst = setTimeout(() => void refresh(), delayMs);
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
  unlisten?.();
  unlisten = null;
  listening = null;
}

/** Start following the store; the returned function stops. Windows that draw marks hold one for as long as they live. */
export function watchSessionMarks(): () => void {
  users += 1;
  startListening();
  schedule(0);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    users -= 1;
    if (users === 0) stopListening();
  };
}

/** The mark of one session, `null` for none. Reactive: it reads the shared store. */
export function markOf(agentKind: string | null | undefined, sessionId: string | null | undefined): SessionMark | null {
  if (!agentKind || !sessionId?.trim()) return null;
  const stored = sessionMarks.value[markKey(agentKind, sessionId)];
  return stored ? { glyph: stored.glyph, color: stored.color, label: stored.label } : null;
}

/** The marks in use, most used first, for the quick-pick lists. */
export function commonSessionMarks(skip?: SessionMark | null, limit = 6): SessionMark[] {
  return commonMarks(sessionMarks.value, skip, limit);
}

/** A colour no session wears yet, for a mark that is about to be made. */
export function freeMarkColor(): MarkColor {
  return nextFreeColor(sessionMarks.value);
}

/**
 * Put a mark on a session or take it off. The daemon validates and stores it; what it answers is shown at once, without
 * waiting for the file event. Rejects with the daemon's reason.
 */
export async function setSessionMark(agentKind: AgentKind, sessionId: string, mark: SessionMark | null): Promise<void> {
  const answer = await sessionEditMark(agentKind, sessionId, mark);
  const key = markKey(agentKind, sessionId);
  const next = { ...sessionMarks.value };
  if (answer?.mark) next[key] = { ...answer.mark, updatedAtMs: Date.now() };
  else delete next[key];
  // A read that began before this write must not bring the old mark back.
  lookup += 1;
  sessionMarks.value = next;
}

/** Test hook: forget everything and every listener. */
export function resetSessionMarksForTest(): void {
  users = 0;
  stopListening();
  lookup += 1;
  sessionMarks.value = {};
}
