import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { acquireSharedClock } from "./sharedClock";

describe("acquireSharedClock", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("shares one interval across multiple subscribers and stops when the last releases", () => {
    const setIntervalSpy = vi.spyOn(window, "setInterval");
    const clearIntervalSpy = vi.spyOn(window, "clearInterval");

    const a = acquireSharedClock();
    const b = acquireSharedClock();
    expect(a.nowMs).toBe(b.nowMs);
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    const before = a.nowMs.value;
    vi.advanceTimersByTime(1000);
    expect(a.nowMs.value).toBeGreaterThan(before);

    a.release();
    expect(clearIntervalSpy).not.toHaveBeenCalled();

    b.release();
    expect(clearIntervalSpy).toHaveBeenCalledTimes(1);
  });
});
