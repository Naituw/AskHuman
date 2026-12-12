// @vitest-environment node
import { describe, expect, it } from "vitest";
import { currentTitleOf, formatStamp, formerTitlesOf, periodAt, sameTitle, sourceLabelKey } from "./titleHistory";
import type { SessionTitlePeriod, SessionTitleSource } from "./types";

function period(title: string, fromMs: number, toMs: number | null, src: SessionTitleSource = "agent"): SessionTitlePeriod {
  return { title, src, fromMs, toMs };
}

describe("periodAt", () => {
  const periods = [period("Fix popup", 100, 200), period("Hopper analysis", 200, 300), period("Ship it", 300, null)];

  it("finds the title in force at a moment, a stretch starting at its first millisecond", () => {
    expect(periodAt(periods, 100)?.title).toBe("Fix popup");
    expect(periodAt(periods, 199)?.title).toBe("Fix popup");
    expect(periodAt(periods, 200)?.title).toBe("Hopper analysis");
    expect(periodAt(periods, 10_000)?.title).toBe("Ship it");
  });

  it("knows no title before the first one was recorded", () => {
    expect(periodAt(periods, 99)).toBeUndefined();
    expect(periodAt(undefined, 150)).toBeUndefined();
    expect(periodAt([], 150)).toBeUndefined();
  });

  it("does not stretch a title over a gap its own end leaves", () => {
    const gapped = [period("A", 0, 10), period("B", 20, null)];
    expect(periodAt(gapped, 15)).toBeUndefined();
    expect(periodAt(gapped, 20)?.title).toBe("B");
  });
});

describe("currentTitleOf", () => {
  it("is the last stretch's title, or nothing", () => {
    expect(currentTitleOf([period("A", 0, 10), period("B", 10, null)])).toBe("B");
    expect(currentTitleOf([])).toBe("");
    expect(currentTitleOf(undefined)).toBe("");
  });
});

describe("sameTitle", () => {
  it("ignores case and runs of whitespace, as the history does", () => {
    expect(sameTitle("Fix  the Popup", " fix the popup ")).toBe(true);
    expect(sameTitle("Fix the popup", "Fix the popups")).toBe(false);
  });
});

describe("formerTitlesOf", () => {
  it("lists each earlier title once, newest first, leaving out the one in force", () => {
    const periods = [
      period("A", 0, 10),
      period("B", 10, 20),
      period("a", 20, 30),
      period("C", 30, null),
    ];
    expect(formerTitlesOf(periods)).toEqual(["a", "B"]);
  });

  it("does not call the current title a former one when the session came back to it", () => {
    expect(formerTitlesOf([period("A", 0, 10), period("B", 10, 20), period("A", 20, null)])).toEqual(["B"]);
  });

  it("has none for a session with a single title", () => {
    expect(formerTitlesOf([period("A", 0, null)])).toEqual([]);
    expect(formerTitlesOf(undefined)).toEqual([]);
  });
});

describe("formatStamp", () => {
  const stamp = new Date(2026, 11, 8, 9, 5).getTime();

  it("leaves the year out for this year", () => {
    expect(formatStamp(stamp, new Date(2026, 11, 11).getTime())).toBe("12-08 09:05");
  });

  it("puts the year in front for another one", () => {
    expect(formatStamp(stamp, new Date(2027, 0, 2).getTime())).toBe("2026-12-08 09:05");
  });
});

describe("sourceLabelKey", () => {
  it("names who gave a title, and nothing for one that was only seen in the request history", () => {
    expect(sourceLabelKey("agent")).toBe("titleHistory.source.agent");
    expect(sourceLabelKey("manual")).toBe("titleHistory.source.manual");
    expect(sourceLabelKey("auto")).toBe("titleHistory.source.auto");
    expect(sourceLabelKey("backfill")).toBeNull();
  });
});
