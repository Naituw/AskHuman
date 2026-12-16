// How the history window was left: its scope, search words and attachment conditions. A window opened without
// a target of its own (the persistent window's sidebar button) comes back to this instead of to the session
// of whoever opened it.

import { ALL_HISTORY_PROJECTS, ALL_HISTORY_SESSIONS, historySessionOf, historySessionToken } from "../../lib/history";
import { emptyAttachmentFilter, type AttachmentFilter } from "../../lib/historyAttachments";
import type { HistoryEntry } from "../../lib/types";
import { readViewMemory, writeViewMemory } from "../../lib/viewMemory";

const STORAGE_KEY = "askhuman.history.view";

export interface HistoryViewMemory {
  /** Project token of the scope, `ALL_HISTORY_PROJECTS` for every project. */
  project: string;
  /** Session token of the scope, `ALL_HISTORY_SESSIONS` for every session. */
  session: string;
  query: string;
  attach: AttachmentFilter;
}

/** The first visit, and the answer for anything that cannot be restored: every project, every session. */
export function emptyHistoryMemory(): HistoryViewMemory {
  return {
    project: ALL_HISTORY_PROJECTS,
    session: ALL_HISTORY_SESSIONS,
    query: "",
    attach: emptyAttachmentFilter(),
  };
}

function parseAttachmentFilter(raw: unknown): AttachmentFilter {
  if (!raw || typeof raw !== "object") return emptyAttachmentFilter();
  const value = raw as Record<string, unknown>;
  return {
    source: value.source === "question" || value.source === "reply" ? value.source : "all",
    withAttachments: value.withAttachments === true,
    exts: Array.isArray(value.exts) ? value.exts.filter((ext): ext is string => typeof ext === "string") : [],
  };
}

/** Whatever was stored, read back as a memory; `null` when it is not one. */
export function parseHistoryMemory(raw: unknown): HistoryViewMemory | null {
  if (!raw || typeof raw !== "object") return null;
  const value = raw as Record<string, unknown>;
  if (typeof value.project !== "string" || typeof value.session !== "string") return null;
  return {
    project: value.project,
    session: value.session,
    query: typeof value.query === "string" ? value.query : "",
    attach: parseAttachmentFilter(value.attach),
  };
}

/**
 * What of the memory still exists in the loaded history. A project or session that has no request left falls back to
 * "all": the window must not open onto an empty list the reader never asked for. Search words and attachment
 * conditions need nothing to exist and stay as they were.
 */
export function fitHistoryMemory(
  memory: HistoryViewMemory | null,
  entries: readonly HistoryEntry[],
): HistoryViewMemory {
  if (!memory) return emptyHistoryMemory();
  const projectKnown =
    memory.project === ALL_HISTORY_PROJECTS || entries.some((entry) => entry.project === memory.project);
  if (!projectKnown) return { ...memory, project: ALL_HISTORY_PROJECTS, session: ALL_HISTORY_SESSIONS };
  const inProject =
    memory.project === ALL_HISTORY_PROJECTS ? entries : entries.filter((entry) => entry.project === memory.project);
  const sessionKnown =
    memory.session === ALL_HISTORY_SESSIONS ||
    inProject.some((entry) => historySessionToken(historySessionOf(entry)) === memory.session);
  return sessionKnown ? memory : { ...memory, session: ALL_HISTORY_SESSIONS };
}

export function readHistoryMemory(): HistoryViewMemory | null {
  return parseHistoryMemory(readViewMemory(STORAGE_KEY));
}

export function writeHistoryMemory(memory: HistoryViewMemory): void {
  writeViewMemory(STORAGE_KEY, memory);
}
