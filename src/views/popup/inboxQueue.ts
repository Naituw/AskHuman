import type { PopupInboxRequest } from "../../lib/types";

/** The fields the queue ordering reads; `inboxCollapse` runs the same ordering over its own request records. */
interface Queued {
  requestId: string;
  project: string;
}
export function compareInboxPosition(aSequence: number, aId: string, bSequence: number, bId: string): number {
  return aSequence - bSequence || aId.localeCompare(bId);
}
export function compareInboxRequests(a: Queued & { sequence: number }, b: Queued & { sequence: number }): number {
  return compareInboxPosition(a.sequence, a.requestId, b.sequence, b.requestId);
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
