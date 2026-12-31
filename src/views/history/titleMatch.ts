// Searching History by the titles a session once had (docs/specs/session-title-sync.md §7.3). A request is found by the
// title its session showed when the request was recorded, which the title history knows even where the request kept no
// snapshot of its own; a hit that needed such a former title is marked, and a session whose other requests fell under other
// titles says so. These are the decisions the window makes, apart from the window.

import { historyPartitionOf, historySessionToken } from "../../lib/history";
import { currentTitleOf, periodAt, sameTitle } from "../../lib/titleHistory";
import type { HistoryRow } from "./historyRows";
import type { HistoryListEntry, SessionTitlePeriod, SessionTitleSearchHit } from "../../lib/types";

/** The title periods of each session of the window, by the session token of `lib/history.ts`. */
export type TimelineMap = Readonly<Record<string, readonly SessionTitlePeriod[]>>;

export function sessionTokenOf(entry: HistoryListEntry): string {
  return historyPartitionOf(entry).token;
}

/** The session token of a session found by its titles alone. */
export function tokenOfHit(hit: Pick<SessionTitleSearchHit, "agentKind" | "sessionId">): string {
  return historySessionToken({ type: "agent", agentKind: hit.agentKind, sessionId: hit.sessionId });
}

/** The title the entry's session showed when the entry was recorded. A request another Mac asked has no timeline here. */
export function titleAtEntry(timelines: TimelineMap, entry: HistoryListEntry): string {
  if (entry.remote) return "";
  return periodAt(timelines[sessionTokenOf(entry)], entry.timestampMs)?.title ?? "";
}

/** What a session is called now: the title the window resolved for it, else the last one on record. */
export function currentTitleFor(
  token: string,
  resolved: Readonly<Record<string, string>>,
  timelines: TimelineMap,
): string {
  return resolved[token] || currentTitleOf(timelines[token]);
}

/** The titles the entry's session had when the entry was recorded and no longer has: the timeline's, then the snapshot's. */
export function formerTitlesAt(
  entry: HistoryListEntry,
  timelines: TimelineMap,
  currentTitle: string,
  then = titleAtEntry(timelines, entry),
): string[] {
  // With no title to compare with, nothing can be called a former one.
  if (!currentTitle) return [];
  const former: string[] = [];
  for (const candidate of [then, entry.sessionTitle?.trim() ?? ""]) {
    if (!candidate || sameTitle(candidate, currentTitle)) continue;
    if (!former.some((title) => sameTitle(title, candidate))) former.push(candidate);
  }
  return former;
}

/** The small mutable part of the search index, invalidated only by entries or title changes. */
export function indexTitles(
  entries: readonly HistoryListEntry[],
  resolved: Readonly<Record<string, string>>,
  timelines: TimelineMap,
) {
  return new Map(entries.map(entry => {
    const current = currentTitleFor(sessionTokenOf(entry), resolved, timelines);
    const then = titleAtEntry(timelines, entry);
    const snapshot = entry.sessionTitle?.trim() ?? "";
    return [entry.id, {
      current: current.toLowerCase(),
      recorded: (then + "\n" + snapshot).toLowerCase(),
      former: formerTitlesAt(entry, timelines, current, then).map(title => ({ title, lower: title.toLowerCase() })),
    }];
  }));
}

/** Match each word once. Only a word missing from all current fields can require a former title. */
export function searchHistory(
  scope: HistoryListEntry[],
  keywords: readonly string[],
  rows: ReadonlyMap<string, HistoryRow>,
  labels: ReadonlyMap<string, string>,
  titles: ReturnType<typeof indexTitles>,
  bodyHitsByWord: ReadonlyMap<string, ReadonlySet<HistoryListEntry>>,
) {
  const aliases = new Map<string, string>();
  const entries = scope.filter((entry) => {
    const { id } = entry;
    const { meta } = rows.get(id)!;
    const label = labels.get(id)!;
    const title = titles.get(id)!;
    let neededRecorded = false;
    for (const word of keywords) {
      if (
        title.current.includes(word) || label.includes(word) || meta.includes(word) ||
        (bodyHitsByWord.get(word)?.has(entry) ?? false)
      ) continue;
      if (!title.recorded.includes(word)) return false;
      neededRecorded = true;
    }
    if (neededRecorded) {
      const alias = title.former.find(({ lower }) => keywords.some(word => lower.includes(word)));
      if (alias) aliases.set(id, alias.title);
    }
    return true;
  });
  return { entries, aliases };
}

/** A session that has more requests than the search shows, because they fell under other titles. */
export interface OtherPeriodsHint {
  token: string;
  agentKind: string;
  sessionId: string;
  /** Requests of the session in the current scope that are not among the results and had another title. */
  count: number;
  currentTitle: string;
}

/**
 * One hint for each session that has a result found by a former title and further requests under other titles. `scope` is
 * every request the window's project, session and period choices leave; `results` is what the search kept of them.
 */
export function otherPeriodsHints(args: {
  results: readonly HistoryListEntry[];
  scope: readonly HistoryListEntry[];
  aliasHits: ReadonlyMap<string, string>;
  timelines: TimelineMap;
  resolved: Readonly<Record<string, string>>;
}): OtherPeriodsHint[] {
  if (!args.aliasHits.size) return [];
  const matchedTitles = new Map<string, Set<string>>();
  const sessions = new Map<string, HistoryListEntry>();
  for (const entry of args.results) {
    const title = args.aliasHits.get(entry.id);
    if (!title) continue;
    const token = sessionTokenOf(entry);
    if (!matchedTitles.has(token)) matchedTitles.set(token, new Set());
    matchedTitles.get(token)!.add(title);
    if (!sessions.has(token)) sessions.set(token, entry);
  }
  if (!matchedTitles.size) return [];
  const shown = new Set(args.results.map((entry) => entry.id));
  const counts = new Map<string, number>();
  for (const entry of args.scope) {
    if (entry.remote || shown.has(entry.id)) continue;
    const token = sessionTokenOf(entry);
    const titles = matchedTitles.get(token);
    if (!titles) continue;
    const at = titleAtEntry(args.timelines, entry) || entry.sessionTitle?.trim() || "";
    if (at && [...titles].some((title) => sameTitle(title, at))) continue;
    counts.set(token, (counts.get(token) ?? 0) + 1);
  }
  const hints: OtherPeriodsHint[] = [];
  for (const [token, entry] of sessions) {
    const count = counts.get(token) ?? 0;
    const { ref } = historyPartitionOf(entry);
    if (!count || ref.type !== "agent") continue;
    hints.push({
      token,
      agentKind: ref.agentKind,
      sessionId: ref.sessionId,
      count,
      currentTitle: currentTitleFor(token, args.resolved, args.timelines),
    });
  }
  return hints;
}

/** A session listed by its titles alone: none of its requests is among the results. */
export interface SessionRow {
  token: string;
  hit: SessionTitleSearchHit;
  /** How many requests the window holds for the session; 0 when it never asked here. */
  requests: number;
}

/**
 * The sessions whose titles matched but that show no request of their own among the results: one that never asked, or
 * whose requests all fell outside the stretch of the matching title. `project` is the window's project choice (`all`
 * for none): a session of another project, or of an unknown one, is left out under a project choice.
 */
export function sessionRowsOf(args: {
  hits: readonly SessionTitleSearchHit[];
  results: readonly HistoryListEntry[];
  localCounts: ReadonlyMap<string, number>;
  project: string;
  allProjects: string;
  limit?: number;
}): SessionRow[] {
  if (!args.hits.length) return [];
  const shown = new Set<string>();
  for (const entry of args.results) if (!entry.remote) shown.add(sessionTokenOf(entry));
  const rows: SessionRow[] = [];
  for (const hit of args.hits) {
    const token = tokenOfHit(hit);
    if (!hit.matches.length || shown.has(token)) continue;
    if (args.project !== args.allProjects && hit.project !== args.project) continue;
    rows.push({ token, hit, requests: args.localCounts.get(token) ?? 0 });
    if (rows.length >= (args.limit ?? 20)) break;
  }
  return rows;
}

/** Whether the entry was recorded within `[fromMs, toMs)`; with no end, from `fromMs` on. */
export function inPeriod(entry: HistoryListEntry, fromMs: number, toMs: number | null): boolean {
  return entry.timestampMs >= fromMs && (toMs === null || entry.timestampMs < toMs);
}
