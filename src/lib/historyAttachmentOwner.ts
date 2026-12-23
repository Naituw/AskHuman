// Shared owner-id helpers for recorded history attachments across the History window and the
// Popup's inline session history. Mirrors `src-tauri/src/app/attachment_owner.rs` so the
// backend resolves every recorded path from `history.jsonl` without trusting frontend paths.
import type { HistoryEntry } from "./types";

export const HISTORY_OWNER_PREFIX = "history:";
export const POPUP_HISTORY_PREFIX = "popup-history:";
export const POPUP_REMOTE_HISTORY_PREFIX = "popup-remote-history:";
const HISTORY_REPLY_PREFIX = "reply:";

export type HistoryReplyScope = "answer" | "draft";
export type HistoryReplyKind = "image" | "file";

export interface ParsedHistoryReplyTarget {
  entryId: string;
  scope: HistoryReplyScope;
  kind: HistoryReplyKind;
  questionIndex: number;
}

export type ParsedPopupHistoryOwner =
  | { parentRequestId: string; target: "attachments"; entryId: string }
  | ({ parentRequestId: string; target: "reply" } & ParsedHistoryReplyTarget);

export function historyOwnerId(entryId: string | null | undefined): string {
  return `${HISTORY_OWNER_PREFIX}${entryId ?? ""}`;
}

export function historyReplyOwnerId(
  entryId: string,
  scope: HistoryReplyScope,
  kind: HistoryReplyKind,
  questionIndex: number,
): string {
  return `${HISTORY_OWNER_PREFIX}${HISTORY_REPLY_PREFIX}${scope}:${kind}:${questionIndex}::${entryId}`;
}

export function popupHistoryOwnerId(requestId: string, entryId: string): string {
  return `${POPUP_HISTORY_PREFIX}${requestId}::${entryId}`;
}

export function popupHistoryReplyOwnerId(
  requestId: string,
  entryId: string,
  scope: HistoryReplyScope,
  kind: HistoryReplyKind,
  questionIndex: number,
): string {
  return `${POPUP_HISTORY_PREFIX}${requestId}::${HISTORY_REPLY_PREFIX}${scope}:${kind}:${questionIndex}::${entryId}`;
}

function parseReplyTarget(raw: string): ParsedHistoryReplyTarget | null {
  if (!raw.startsWith(HISTORY_REPLY_PREFIX)) return null;
  const rest = raw.slice(HISTORY_REPLY_PREFIX.length);
  const sep = rest.indexOf("::");
  if (sep <= 0 || sep + 2 >= rest.length) return null;
  const coords = rest.slice(0, sep).split(":");
  if (coords.length !== 3) return null;
  const [scope, kind, qRaw] = coords;
  if (scope !== "answer" && scope !== "draft") return null;
  if (kind !== "image" && kind !== "file") return null;
  if (!/^\d+$/.test(qRaw)) return null;
  const questionIndex = Number(qRaw);
  if (!Number.isSafeInteger(questionIndex)) return null;
  return {
    entryId: rest.slice(sep + 2),
    scope,
    kind,
    questionIndex,
  };
}

export function parseHistoryReplyOwner(ownerId: string): ParsedHistoryReplyTarget | null {
  if (!ownerId.startsWith(HISTORY_OWNER_PREFIX)) return null;
  return parseReplyTarget(ownerId.slice(HISTORY_OWNER_PREFIX.length));
}

export function parsePopupHistoryOwner(ownerId: string): ParsedPopupHistoryOwner | null {
  if (!ownerId.startsWith(POPUP_HISTORY_PREFIX)) return null;
  const rest = ownerId.slice(POPUP_HISTORY_PREFIX.length);
  const sep = rest.indexOf("::");
  if (sep <= 0 || sep + 2 >= rest.length) return null;
  const parentRequestId = rest.slice(0, sep);
  const rawTarget = rest.slice(sep + 2);
  if (rawTarget.startsWith(HISTORY_REPLY_PREFIX)) {
    const parsed = parseReplyTarget(rawTarget);
    if (!parsed) return null;
    return { parentRequestId, target: "reply", ...parsed };
  }
  return { parentRequestId, target: "attachments", entryId: rawTarget };
}

export function replyPathAt(
  entry: HistoryEntry,
  scope: HistoryReplyScope,
  kind: HistoryReplyKind,
  questionIndex: number,
  itemIndex: number,
): string | null {
  const answers = scope === "draft" ? (entry.draft?.answers ?? []) : entry.answers;
  const answer = answers[questionIndex];
  if (!answer) return null;
  const list = kind === "image" ? answer.images : answer.files;
  return list[itemIndex] ?? null;
}

export function fileNameOfPath(path: string): string {
  const parts = path.split(/[\\/]/);
  for (let i = parts.length - 1; i >= 0; i--) {
    if (parts[i]) return parts[i];
  }
  return path;
}

/** Matches `MAX_ATTACHMENTS_EXIST_PATHS` in `src-tauri/src/commands.rs`. */
export const ATTACHMENTS_EXIST_BATCH_SIZE = 256;

export function classifyBrowserOpenError(error: unknown): string {
  const text = String(error);
  return ["limit", "encoding", "readFailed", "unsupported"].includes(text) ? text : "browserFailed";
}

/**
 * Probe file existence in bounded batches so the backend's 256-path cap never turns valid paths
 * beyond index 255 into false missing flags. Returns null if any batch fails or mismatches length.
 */
export async function probeMissingPaths(
  paths: readonly string[],
  probe: (batch: string[]) => Promise<boolean[]>,
): Promise<Set<string> | null> {
  const missing = new Set<string>();
  for (let start = 0; start < paths.length; start += ATTACHMENTS_EXIST_BATCH_SIZE) {
    const batch = paths.slice(start, start + ATTACHMENTS_EXIST_BATCH_SIZE);
    const present = await probe(batch);
    if (!Array.isArray(present) || present.length !== batch.length) return null;
    for (let i = 0; i < batch.length; i++) {
      if (present[i] === false) missing.add(batch[i]);
    }
  }
  return missing;
}
