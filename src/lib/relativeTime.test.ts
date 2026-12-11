import { describe, expect, it } from "vitest";
import { absoluteTimeLabel, relativeTimeLabel } from "./relativeTime";

const t = (key: string, named?: Record<string, unknown>) => (named ? `${key}:${named.n}` : key);
// Noon, local time: the "yesterday" rule compares calendar days in the reader's own zone.
const now = new Date(2026, 11, 11, 12, 0, 0).getTime();
const ago = (ms: number) => relativeTimeLabel(now - ms, t, "en", now);
const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

describe("relativeTimeLabel", () => {
  it("says nothing for a time that was never set", () => {
    expect(relativeTimeLabel(0, t, "en", now)).toBe("");
  });

  it("counts in the largest unit that fits", () => {
    expect(ago(2 * SECOND)).toBe("todosWin.time.justNow");
    expect(ago(30 * SECOND)).toBe("todosWin.time.secondsAgo:30");
    expect(ago(5 * MINUTE)).toBe("todosWin.time.minutesAgo:5");
    expect(ago(3 * HOUR)).toBe("todosWin.time.hoursAgo:3");
  });

  it("names yesterday, then counts days up to a week", () => {
    expect(ago(25 * HOUR)).toBe("todosWin.time.yesterday");
    expect(ago(3 * DAY)).toBe("todosWin.time.daysAgo:3");
  });

  it("gives a date once a week has passed", () => {
    const label = ago(10 * DAY);
    expect(label).not.toBe("");
    expect(label).not.toContain("todosWin");
  });

  it("never reports a time in the future as negative", () => {
    expect(relativeTimeLabel(now + 5 * MINUTE, t, "en", now)).toBe("todosWin.time.justNow");
  });
});

describe("absoluteTimeLabel", () => {
  it("is empty for an unset time and the full local date and time otherwise", () => {
    expect(absoluteTimeLabel(0)).toBe("");
    expect(absoluteTimeLabel(now)).toBe(new Date(now).toLocaleString());
  });
});
