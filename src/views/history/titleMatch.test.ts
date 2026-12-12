// @vitest-environment node
import { describe, expect, it } from "vitest";
import type { HistoryEntry, SessionTitlePeriod, SessionTitleSearchHit } from "../../lib/types";
import {
  aliasHitsOf,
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

function entry(over: Partial<HistoryEntry> & { id: string }): HistoryEntry {
  return {
    timestampMs: 0,
    project: "/work/HumanInLoop",
    source: "Codex",
    agentKind: "codex",
    agentSessionId: "s1",
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    isMarkdown: false,
    message: { text: "body", files: [] },
    questions: [],
    answers: [],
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

describe("aliasHitsOf", () => {
  const keywords = ["hopper"];
  // Looks through the current title alone, or also through the title of the request's day.
  const matches = (current: string) => (e: HistoryEntry, withFormer: boolean) =>
    [current, withFormer ? titleAtEntry(timelines, e) : ""].some((text) => text.toLowerCase().includes("hopper"));

  it("marks a request found only through a title its session has since lost", () => {
    const hits = aliasHitsOf({
      entries: [entry({ id: "old", timestampMs: 150 })],
      keywords,
      timelines,
      resolved: {},
      matches: matches("Ship it"),
    });
    expect([...hits]).toEqual([["old", "Hopper analysis"]]);
  });

  it("does not mark a request the current title finds as well", () => {
    const hits = aliasHitsOf({
      entries: [entry({ id: "old", timestampMs: 150 })],
      keywords,
      timelines,
      resolved: { [S1]: "Hopper wrap-up" },
      matches: matches("Hopper wrap-up"),
    });
    expect(hits.size).toBe(0);
  });

  it("marks nothing without words to search for", () => {
    const hits = aliasHitsOf({
      entries: [entry({ id: "old", timestampMs: 150 })],
      keywords: [],
      timelines,
      resolved: {},
      matches: () => true,
    });
    expect(hits.size).toBe(0);
  });

  it("names the former title that holds a searched word when the request had several", () => {
    const e = entry({ id: "old", timestampMs: 150, sessionTitle: "Unrelated draft" });
    const hits = aliasHitsOf({ entries: [e], keywords, timelines, resolved: {}, matches: matches("Ship it") });
    expect(hits.get("old")).toBe("Hopper analysis");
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

  it("lists the sessions that matched by title but show no request among the results, with their request counts", () => {
    const rows = sessionRowsOf({
      hits: [hit("s1"), hit("s2"), hit("s3")],
      results: [all[2]],
      all,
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
      all,
      project: "/work/HumanInLoop",
      allProjects: "all",
    });
    expect(rows.map((row) => row.hit.sessionId)).toEqual(["s1"]);
  });

  it("does not count the requests another Mac asked, and stops at the limit", () => {
    const rows = sessionRowsOf({
      hits: [hit("s9"), hit("s1"), hit("s2")],
      results: [],
      all,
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
    expect(sessionRowsOf({ hits: [empty], results: [], all, project: "all", allProjects: "all" })).toEqual([]);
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
