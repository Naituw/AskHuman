import { describe, expect, it, vi } from "vitest";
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

  it("keeps the original local date format and constructs it once per locale", () => {
    const dates = [now - 7 * DAY, now - 30 * DAY];
    const locales = ["en-GB", "zh-CN"];
    const expected = locales.map(locale => {
      const formatter = new Intl.DateTimeFormat(locale, {
        month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit",
      });
      return dates.map(ms => formatter.format(ms));
    });
    const Original = Intl.DateTimeFormat;
    const constructor = vi.spyOn(Intl, "DateTimeFormat").mockImplementation(function (locale, options) {
      return new Original(locale, options);
    });
    try {
      for (const index of [0, 1, 0]) {
        expect(dates.map(ms => relativeTimeLabel(ms, t, locales[index], now))).toEqual(expected[index]);
      }
      expect(constructor).toHaveBeenCalledTimes(2);
    } finally {
      constructor.mockRestore();
    }
  });

  it("falls back to the full local time for an invalid locale", () => {
    const ms = now - 10 * DAY;
    expect(relativeTimeLabel(ms, t, "not_a_locale", now)).toBe(new Date(ms).toLocaleString());
  });

  it("never reports a time in the future as negative", () => {
    expect(relativeTimeLabel(now + 5 * MINUTE, t, "en", now)).toBe("todosWin.time.justNow");
  });
});

describe("absoluteTimeLabel", () => {
  it("is empty for an unset time and the full local date and time otherwise", () => {
    expect(absoluteTimeLabel(0)).toBe("");
    expect(absoluteTimeLabel(now)).toBe(new Date(now).toLocaleString());
    const constructor = vi.spyOn(Intl, "DateTimeFormat");
    try {
      expect(absoluteTimeLabel(now - DAY)).toBe(new Date(now - DAY).toLocaleString());
      expect(constructor).not.toHaveBeenCalled();
    } finally {
      constructor.mockRestore();
    }
  });
});
