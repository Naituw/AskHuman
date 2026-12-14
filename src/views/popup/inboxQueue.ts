import { clipPreview, flattenMarkdown, PREVIEW_LINE_MAX } from "../../lib/previewLine";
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
export function originHostIcon(request: PopupInboxRequest): string | null {
  return request.origin?.kind === "remote" ? request.origin.hostIcon ?? null : null;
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
/**
 * The line an inbox row leads with, which is also its tooltip: what the request says as one plain line, cut after
 * `PREVIEW_LINE_MAX` characters (`lib/previewLine.ts`). The row clamps its own text to two lines, but a tooltip does
 * not clamp anything, and the report of a whats-next or Stop card or a note can run to pages.
 */
export function inboxTitle(request: PopupInboxRequest): string {
  return clipPreview(inboxText(request));
}

/** The workspace fades the cut instead of printing the preview's generated ellipsis. */
export function inboxSummary(request: PopupInboxRequest) {
  const source = inboxText(request);
  const text = clipPreview(source);
  const clipped = text !== source;
  return { text: clipped ? text.slice(0, -1) : text, clipped };
}

/** While a remote body is loading, the origin Mac supplies an already flattened preview in its place. */
export function inboxBody({ interaction, origin }: PopupInboxRequest): string {
  if (interaction.type !== "ask") return "";
  const text = interaction.request.message.text;
  if (origin?.kind === "remote" && origin.bodyState !== "ready") return text;
  return flattenMarkdown(text, PREVIEW_LINE_MAX);
}

/** What a request says, as one plain line that is not cut yet. */
function inboxText(request: PopupInboxRequest): string {
  const interaction = request.interaction;
  if (interaction.type === "confirm") return flattenMarkdown(interaction.request.title, PREVIEW_LINE_MAX);
  const req = interaction.request;
  const flat = (text: string) => flattenMarkdown(text, PREVIEW_LINE_MAX);
  // What's next and Stop cards carry fixed boilerplate questions ("What should we do next?", etc.);
  // lead with the completion report or last response in `message.text` instead.
  const preferMessage = req.whatsNext === true || req.async === true || request.kind === "stop";
  const firstFile = req.message.files[0]?.name ?? "";
  if (preferMessage) {
    return inboxBody(request) || firstFile || flat(req.questions[0]?.message ?? "");
  }
  return flat(req.questions[0]?.message ?? "") || inboxBody(request) || firstFile;
}
export function inboxKind(request: PopupInboxRequest) {
  if (request.interaction.type === "ask" && request.interaction.request.async) return "note";
  return request.kind ?? (request.interaction.type === "confirm" ? "permission" : "ask");
}
/** The report an Agent left when it ended its turn while the user was away: a note the daemon marked (docs/specs/agent-notes.md D22). */
export function isAwayReport(request: PopupInboxRequest) {
  return request.interaction.type === "ask" && request.interaction.request.async === true && request.interaction.request.awayReport === true;
}
