import type { PopupInboxRequest } from "../../lib/types";

/** The fields the queue ordering reads; `inboxCollapse` runs the same ordering over its own request records. */
interface Queued {
  requestId: string;
  project: string;
}
export function compareInboxPosition(aSequence: number, aId: string, bSequence: number, bId: string): number {
  const sequence = aSequence - bSequence;
  if (sequence || aId === bId) return sequence;
  // Match the daemon's UTF-8 ordering, including IDs with supplementary code points.
  for (let i = 0; i < Math.min(aId.length, bId.length);) {
    const a = aId.codePointAt(i)!;
    const b = bId.codePointAt(i)!;
    if (a !== b) return a - b;
    i += a > 0xffff ? 2 : 1;
  }
  return aId.length - bId.length;
}
export function originHostKey(request: PopupInboxRequest): string {
  return request.origin?.kind === "remote" ? request.origin.hostId : "local";
}
export function originHostName(request: PopupInboxRequest): string | null {
  return request.origin?.kind === "remote" ? request.origin.hostName || request.origin.hostId : null;
}
export function displayProjectName(request: PopupInboxRequest): string | null {
  return request.origin?.kind === "remote" && request.origin.displayProject
    ? request.origin.displayProject
    : null;
}
export function compareInboxRequests(a: Queued & { sequence: number }, b: Queued & { sequence: number }): number {
  return compareInboxPosition(a.sequence, a.requestId, b.sequence, b.requestId);
}
export function compareSessionRequests(a: PopupInboxRequest, b: PopupInboxRequest): number {
  if (originHostKey(a) === originHostKey(b)) {
    const aSeq = a.origin?.kind === "remote" && a.origin.originSequence != null ? a.origin.originSequence : a.sequence;
    const bSeq = b.origin?.kind === "remote" && b.origin.originSequence != null ? b.origin.originSequence : b.sequence;
    const aId = a.origin?.kind === "remote" ? a.origin.originRequestId : a.requestId;
    const bId = b.origin?.kind === "remote" ? b.origin.originRequestId : b.requestId;
    return compareInboxPosition(aSeq, aId, bSeq, bId);
  }
  return compareInboxRequests(a, b);
}
export function inboxGroups<T extends Queued>(requests: readonly T[], order: readonly string[], compare: (a: T, b: T) => number) {
  return order.map(path => ({ path, requests: requests.filter(r => r.project === path).sort(compare) }))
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
/** Convert a Markdown snippet into a compact single-line summary for sidebar rows and tooltips. */
function plainInboxText(raw: string): string {
  const lines = raw
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map(line => line.trim())
    // Drop fenced-code delimiters, standalone thematic breaks, and Markdown table divider rows.
    .filter(
      line =>
        line.length > 0
        && !/^```/.test(line)
        && !/^(?:[-*_]\s*){3,}$/.test(line)
        && !/^\|?(?:\s*:?-{3,}:?\s*\|)+\s*(?::?-{3,}:?\s*\|?)?$/.test(line),
    )
    .map(line =>
      line
        .replace(/^(?:>\s*)+/, "")
        .replace(/^#{1,6}\s+/, "")
        .replace(/^[-*+]\s+(?:\[[ xX]\]\s+)?/, "")
        .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
        .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
        .replace(/`([^`]+)`/g, "$1")
        .replace(/~~([^~]+)~~/g, "$1")
        .replace(/\*\*([^*]+)\*\*/g, "$1")
        .replace(/(^|[^\w])__([^_]+)__(?=[^\w]|$)/g, "$1$2")
        .replace(/\*([^*]+)\*/g, "$1")
        .replace(/(^|[^\w])_([^_]+)_(?=[^\w]|$)/g, "$1$2")
        .replace(/[`*]/g, "")
        .trim(),
    )
    .filter(Boolean);
  return lines.join(" ").replace(/\s+/g, " ").trim();
}

/** The longest title an inbox row carries (characters). The row shows two lines of it and its tooltip shows all of it. */
export const INBOX_TITLE_MAX = 100;

/**
 * Cut `text` after `max` characters and mark the cut with an ellipsis, the way the daemon cuts a session title. It counts
 * characters rather than UTF-16 units, so an emoji is never split.
 */
function clipInboxText(text: string, max: number): string {
  if (text.length <= max) return text;
  let end = 0;
  let count = 0;
  for (const char of text) {
    if (count === max) return `${text.slice(0, end).trimEnd()}…`;
    end += char.length;
    count += 1;
  }
  return text;
}

/**
 * The line an inbox row leads with, which is also its tooltip: what the request says, cut after `INBOX_TITLE_MAX`
 * characters. The row clamps its own text to two lines, but a tooltip does not clamp anything, and the report of a
 * whats-next or Stop card or a note can run to pages.
 */
export function inboxTitle(request: PopupInboxRequest): string {
  return clipInboxText(inboxText(request), INBOX_TITLE_MAX);
}

/** What a request says, in full and as one plain line. */
function inboxText(request: PopupInboxRequest): string {
  const interaction = request.interaction;
  if (interaction.type === "confirm") return plainInboxText(interaction.request.title);
  const req = interaction.request;
  // What's next and Stop cards carry fixed boilerplate questions ("What should we do next?", etc.);
  // lead with the completion report or last response in `message.text` instead.
  const preferMessage = req.whatsNext === true || req.async === true || request.kind === "stop";
  const firstFile = req.message.files[0]?.name ?? "";
  if (preferMessage) {
    return plainInboxText(req.message.text) || firstFile || plainInboxText(req.questions[0]?.message ?? "");
  }
  return plainInboxText(req.questions[0]?.message ?? "") || plainInboxText(req.message.text) || firstFile;
}
export function inboxKind(request: PopupInboxRequest) {
  if (request.interaction.type === "ask" && request.interaction.request.async) return "note";
  return request.kind ?? (request.interaction.type === "confirm" ? "permission" : "ask");
}
/** The report an Agent left when it ended its turn while the user was away: a note the daemon marked (docs/specs/agent-notes.md D22). */
export function isAwayReport(request: PopupInboxRequest) {
  return request.interaction.type === "ask" && request.interaction.request.async === true && request.interaction.request.awayReport === true;
}
