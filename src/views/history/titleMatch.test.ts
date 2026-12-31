// @vitest-environment node
import { describe, expect, it } from "vitest";
import { indexHistorySessions } from "../../lib/history";
import { buildHistoryRows } from "./historyRows";
import type { HistoryListEntry, SessionTitlePeriod, SessionTitleSearchHit } from "../../lib/types";
import {
  indexTitles,
  searchHistory,
  currentTitleFor,
  formerTitlesAt,
  inPeriod,
  otherPeriodsHints,
  sessionRowsOf,
  sessionTokenOf,
  titleAtEntry,
  tokenOfHit,
  type TimelineMap,
} from "./titleMatch";

function entry(over: Partial<HistoryListEntry> & { id: string }): HistoryListEntry {
  return {
    timestampMs: 0,
    project: "/work/HumanInLoop",
    source: "Codex",
    agentKind: "codex",
    agentSessionId: "s1",
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    summary: "body",
    ...over,
  };
}

const REMOTE = { hostId: "h", hostName: "Mac", outcome: "answered" as const };

function period(title: string, fromMs: number, toMs: number | null): SessionTitlePeriod {
  return { title, src: "agent", fromMs, toMs };
}

const S1 = sessionTokenOf(entry({ id: "probe" }));
const S2 = sessionTokenOf(entry({ id: "probe2", agentSessionId: "s2" }));

// s1 was "Hopper analysis" until 200 and "Ship it" since.
const timelines: TimelineMap = {
  [S1]: [period("Hopper analysis", 100, 200), period("Ship it", 200, null)],
};

describe("titleAtEntry", () => {
  it("is the title in force when the request was recorded", () => {
    expect(titleAtEntry(timelines, entry({ id: "a", timestampMs: 150 }))).toBe("Hopper analysis");
    expect(titleAtEntry(timelines, entry({ id: "b", timestampMs: 250 }))).toBe("Ship it");
  });

  it("knows nothing before the first title, for another session, or for a request another Mac asked", () => {
    expect(titleAtEntry(timelines, entry({ id: "a", timestampMs: 50 }))).toBe("");
    expect(titleAtEntry(timelines, entry({ id: "a", timestampMs: 150, agentSessionId: "s2" }))).toBe("");
    const remote = entry({ id: "a", timestampMs: 150, remote: REMOTE });
    expect(titleAtEntry(timelines, remote)).toBe("");
  });
});

describe("currentTitleFor", () => {
  it("prefers the title the window resolved, then the last one on record", () => {
    expect(currentTitleFor(S1, { [S1]: "Renamed in Cursor" }, timelines)).toBe("Renamed in Cursor");
    expect(currentTitleFor(S1, {}, timelines)).toBe("Ship it");
    expect(currentTitleFor(S2, {}, timelines)).toBe("");
  });
});

describe("formerTitlesAt", () => {
  it("lists the titles the request's day had that the session no longer has", () => {
    const e = entry({ id: "a", timestampMs: 150, sessionTitle: "Hopper analysis (draft)" });
    expect(formerTitlesAt(e, timelines, "Ship it")).toEqual(["Hopper analysis", "Hopper analysis (draft)"]);
  });

  it("leaves out a title the session still has, and counts each title once", () => {
    const same = entry({ id: "a", timestampMs: 250, sessionTitle: "ship  IT" });
    expect(formerTitlesAt(same, timelines, "Ship it")).toEqual([]);
    const twice = entry({ id: "b", timestampMs: 150, sessionTitle: "hopper analysis" });
    expect(formerTitlesAt(twice, timelines, "Ship it")).toEqual(["Hopper analysis"]);
  });

  it("calls nothing former when the current title is not known", () => {
    expect(formerTitlesAt(entry({ id: "a", timestampMs: 150, sessionTitle: "Old" }), timelines, "")).toEqual([]);
  });
});

describe("searchHistory", () => {
  const old = entry({ id: "old", timestampMs: 150, sessionTitle: "Unrelated draft" });
  const fresh = entry({ id: "new", timestampMs: 250 });
  const entries = [old, fresh];
  const rows = buildHistoryRows(entries);
  const labels = new Map(entries.map(e => [e.id, "translated"]));
  const bodyHits = new Map([["body", new Set(entries)]]);
  function search(keywords: string[], current = "Ship it") {
    return searchHistory(entries, keywords, rows, labels, indexTitles(entries, { [S1]: current }, timelines), bodyHits);
  }

  it("requires all words and marks the former title that contributed to the match", () => {
    const result = search(["hopper", "body", "translated", "ship"]);
    expect(result.entries).toEqual([old]);
    expect([...result.aliases]).toEqual([["old", "Hopper analysis"]]);
    expect(search(["draft", "body"]).aliases.get("old")).toBe("Unrelated draft");
    expect(search(["hopper", "missing"]).entries).toEqual([]);
  });

  it("does not mark matches already explained by current fields, or an empty query", () => {
    expect(search(["hopper"], "Hopper wrap-up").aliases.size).toBe(0);
    expect(search(["body"]).aliases.size).toBe(0);
    expect(search([]).aliases.size).toBe(0);
  });

  it("combines independent per-word hits with metadata and only uses an alias when necessary", () => {
    const hits = new Map([["hopper", new Set([old])], ["report", new Set([fresh])]]);
    const titles = indexTitles(entries, {}, timelines);
    const result = searchHistory(entries, ["codex", "hopper"], rows, labels, titles, hits);
    expect(result.entries).toEqual([old]);
    expect(result.aliases.size).toBe(0);
    expect(searchHistory(entries, ["hopper", "report"], rows, labels, titles, hits).entries).toEqual([]);
    expect(searchHistory(entries, ["body"], rows, labels, titles, hits).entries).toEqual([]);
  });

  it("keeps per-word body hits isolated per occurrence even when entries share an id", () => {
    const first = entry({ id: "dup", timestampMs: 250, project: "/work/AppA" });
    const second = entry({ id: "dup", timestampMs: 150, project: "/work/AppB" });
    const dupEntries = [first, second];
    const dupRows = buildHistoryRows(dupEntries);
    const dupLabels = new Map(dupEntries.map(e => [e.id, "translated"]));
    const dupTitles = indexTitles(dupEntries, {}, timelines);
    const dupHits = new Map([["alpha", new Set([first])], ["beta", new Set([second])]]);
    expect(searchHistory(dupEntries, ["alpha", "beta"], dupRows, dupLabels, dupTitles, dupHits).entries).toEqual([]);
    expect(searchHistory([first], ["beta"], dupRows, dupLabels, dupTitles, dupHits).entries).toEqual([]);
    expect(searchHistory(dupEntries, ["alpha"], dupRows, dupLabels, dupTitles, dupHits).entries).toEqual([first]);
    expect(searchHistory(dupEntries, ["beta"], dupRows, dupLabels, dupTitles, dupHits).entries).toEqual([second]);
  });
});

describe("otherPeriodsHints", () => {
  const found = entry({ id: "found", timestampMs: 150 });
  const sameTitleButFiltered = entry({ id: "filtered", timestampMs: 160 });
  const later = entry({ id: "later", timestampMs: 250 });
  const later2 = entry({ id: "later2", timestampMs: 260 });
  const aliasHits = new Map([["found", "Hopper analysis"]]);

  it("counts the session's other requests that fell under other titles", () => {
    const hints = otherPeriodsHints({
      results: [found],
      scope: [found, sameTitleButFiltered, later, later2],
      aliasHits,
      timelines,
      resolved: {},
    });
    expect(hints).toEqual([{ token: S1, agentKind: "codex", sessionId: "s1", count: 2, currentTitle: "Ship it" }]);
  });

  it("says nothing when every other request had the matched title anyway", () => {
    expect(
      otherPeriodsHints({ results: [found], scope: [found, sameTitleButFiltered], aliasHits, timelines, resolved: {} }),
    ).toEqual([]);
  });

  it("says nothing when no result needed a former title", () => {
    expect(
      otherPeriodsHints({ results: [found], scope: [found, later], aliasHits: new Map(), timelines, resolved: {} }),
    ).toEqual([]);
  });
});

describe("sessionRowsOf", () => {
  const hit = (sessionId: string, project?: string): SessionTitleSearchHit => ({
    agentKind: "codex",
    sessionId,
    project,
    currentTitle: "Ship it",
    lastActiveMs: 300,
    titleCount: 2,
    matches: [period("Hopper analysis", 100, 200)],
  });
  const all = [
    entry({ id: "a", agentSessionId: "s1" }),
    entry({ id: "b", agentSessionId: "s1" }),
    entry({ id: "c", agentSessionId: "s2" }),
    entry({ id: "r", agentSessionId: "s9", remote: REMOTE }),
  ];

  const { localCounts } = indexHistorySessions(all);

  it("lists the sessions that matched by title but show no request among the results, with their request counts", () => {
    const rows = sessionRowsOf({
      hits: [hit("s1"), hit("s2"), hit("s3")],
      results: [all[2]],
      localCounts,
      project: "all",
      allProjects: "all",
    });
    expect(rows.map((row) => [row.hit.sessionId, row.requests])).toEqual([
      ["s1", 2],
      ["s3", 0],
    ]);
    expect(rows[0].token).toBe(tokenOfHit(hit("s1")));
  });

  it("keeps to the project the window is on, leaving out sessions of another or an unknown one", () => {
    const rows = sessionRowsOf({
      hits: [hit("s1", "/work/HumanInLoop"), hit("s3", "/work/Other"), hit("s4")],
      results: [],
      localCounts,
      project: "/work/HumanInLoop",
      allProjects: "all",
    });
    expect(rows.map((row) => row.hit.sessionId)).toEqual(["s1"]);
  });

  it("does not count the requests another Mac asked, and stops at the limit", () => {
    const rows = sessionRowsOf({
      hits: [hit("s9"), hit("s1"), hit("s2")],
      results: [],
      localCounts,
      project: "all",
      allProjects: "all",
      limit: 2,
    });
    expect(rows.map((row) => [row.hit.sessionId, row.requests])).toEqual([
      ["s9", 0],
      ["s1", 2],
    ]);
  });

  it("skips a hit that carries no matching stretch", () => {
    const empty = { ...hit("s1"), matches: [] };
    expect(sessionRowsOf({ hits: [empty], results: [], localCounts, project: "all", allProjects: "all" })).toEqual([]);
  });
});

describe("inPeriod", () => {
  it("takes a request from the first millisecond of a stretch up to, not including, the next one", () => {
    expect(inPeriod(entry({ id: "a", timestampMs: 100 }), 100, 200)).toBe(true);
    expect(inPeriod(entry({ id: "a", timestampMs: 199 }), 100, 200)).toBe(true);
    expect(inPeriod(entry({ id: "a", timestampMs: 200 }), 100, 200)).toBe(false);
    expect(inPeriod(entry({ id: "a", timestampMs: 99 }), 100, 200)).toBe(false);
  });

  it("runs on without an end for the stretch in force now", () => {
    expect(inPeriod(entry({ id: "a", timestampMs: 9_999_999 }), 100, null)).toBe(true);
  });
});
