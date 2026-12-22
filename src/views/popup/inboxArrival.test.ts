// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { arrivalAnimator, arrivalFrame, arrivalTiming, flightDuration, flyOutDuration, type ArrivalFrame } from "./inboxArrival";
import iosMotionFrames from "../../../ios/Fixtures/arrival-motion.json";

const geometry = { origin: { x: 780, y: 310 }, target: { x: 383, y: 151 } };
const flyAt = arrivalTiming.appear + arrivalTiming.first + arrivalTiming.second;
const landedAt = flyAt + arrivalTiming.fly;
describe("arrival motion", () => {
  it("matches the approved frames shared with the iOS implementation", () => {
    expect(iosMotionFrames).toHaveLength(51);
    for (const sample of iosMotionFrames) {
      const actual = arrivalFrame(sample.elapsed, sample);
      expect(Object.keys(actual).sort()).toEqual(Object.keys(sample.frame).sort());
      expect(arrivalFrame(sample.elapsed, { ...sample, style: "window" })).toEqual(actual);
      expect(arrivalFrame(sample.elapsed, { ...sample, style: "peek" })).toEqual(actual);
      for (const [key, expected] of Object.entries(sample.frame)) {
        const value = actual[key as keyof ArrivalFrame];
        // JSON fixtures normalize negative zero; numerical values remain identical.
        if (typeof expected === "number") expect(value).toBeCloseTo(expected, 10);
        else expect(value).toBe(expected);
      }
    }
  });
  it("lands exactly on the live dot as an opaque 10px circle", () => {
    const moved = { ...geometry, target: { x: 405, y: 228 } };
    const frame = arrivalFrame(landedAt, moved);
    expect(frame).toMatchObject({ ...moved.target, opacity: 1, morph: 1, plateOpacity: 0, haloOpacity: 0, done: true });
    expect(frame.scale * 88 * 20 / 24).toBeCloseTo(10);
    expect(arrivalFrame(arrivalTiming.appear, geometry)).toMatchObject({ ...geometry.origin, scale: 1, opacity: 1, morph: 0 });
  });
  it("bounces twice before curling downward into the flight path", () => {
    expect(arrivalFrame(710, geometry).y).toBeCloseTo(geometry.origin.y - 52);
    expect(arrivalFrame(1180, geometry).stretchY).toBeCloseTo(.93);
    expect(arrivalFrame(1616, geometry).y).toBeCloseTo(geometry.origin.y - 32);
    expect(arrivalFrame(flyAt + 300, geometry).y).toBeGreaterThan(geometry.origin.y);
    expect(arrivalFrame(flyAt + 600, geometry).x).toBeLessThan(geometry.origin.x);
  });
  it("keeps position, shape and falling velocity continuous at both handoffs", () => {
    for (const time of [arrivalTiming.appear + arrivalTiming.first, flyAt]) {
      const before = arrivalFrame(time - .01, geometry), at = arrivalFrame(time, geometry), after = arrivalFrame(time + .01, geometry);
      expect(before.y).toBeCloseTo(at.y, 2); expect(after.y).toBeCloseTo(at.y, 2);
      expect((at.y - before.y) / .01).toBeCloseTo((after.y - at.y) / .01, 3);
      expect(before.stretchY).toBeCloseTo(after.stretchY, 5);
      expect((after.x - at.x) / .01).toBeCloseTo(0, 4);
    }
  });
  it("keeps the hook finite and descending when the live target moves far below the origin", () => {
    const lower = { ...geometry, target: { x: 150, y: 900 } };
    expect(arrivalFrame(flyAt + 1, lower).y).toBeGreaterThan(arrivalFrame(flyAt, lower).y);
    for (let time = flyAt; time <= landedAt; time += 10) {
      const frame = arrivalFrame(time, lower);
      expect([frame.x, frame.y, frame.scale].every(Number.isFinite)).toBe(true);
      expect(frame.x).toBeGreaterThanOrEqual(lower.target.x);
      expect(frame.x).toBeLessThanOrEqual(lower.origin.x);
    }
    expect(arrivalFrame(landedAt, lower)).toMatchObject({ ...lower.target, done: true });
  });
  it("runs concurrent timelines and cancels one without changing the other", () => {
    let now = 0, sequence = 0;
    const callbacks = new Map<number, FrameRequestCallback>();
    const painted = new Map<string, ArrivalFrame>();
    const settle = vi.fn();
    const animator = arrivalAnimator({ measure: () => geometry, paint: (id, state) => painted.set(id, state), settle,
      now: () => now, schedule: cb => { callbacks.set(++sequence, cb); return sequence; }, cancel: id => { callbacks.delete(id); } });
    function step(time: number) { now = time; const batch = [...callbacks.values()]; callbacks.clear(); batch.forEach(cb => cb(time)); }
    animator.play("a"); step(500); animator.play("b"); step(flyAt + 100);
    expect(painted.get("a")!.x).toBeLessThan(geometry.origin.x);
    expect(painted.get("b")!.x).toBe(geometry.origin.x);
    animator.cancel("a"); step(landedAt + 500);
    expect(settle.mock.calls).toEqual([["a", "cancelled"], ["b", "landed"]]);
    expect(callbacks.size).toBe(0);
    step(landedAt + 1000); expect(settle).toHaveBeenCalledTimes(2);
  });
  it("settles unavailable targets and releases all pending callbacks", () => {
    const schedule = vi.fn((_callback: FrameRequestCallback) => 9), cancel = vi.fn(), settle = vi.fn();
    const animator = arrivalAnimator({ measure: () => null, paint: vi.fn(), settle, now: () => 0, schedule, cancel });
    animator.play("removed"); schedule.mock.calls[0][0](100);
    expect(settle).toHaveBeenCalledWith("removed", "unavailable");
    animator.play("c"); animator.play("d"); animator.clear();
    expect(cancel).toHaveBeenCalledWith(9);
    expect(settle.mock.calls.slice(1)).toEqual([["c", "cancelled"], ["d", "cancelled"]]);
  });
  it("scales long-distance flight duration smoothly while keeping handoff velocity continuous", () => {
    const origin = { x: 1504, y: 846 };
    expect(flightDuration(origin, { x: 1000, y: 400 })).toBe(arrivalTiming.fly);
    const farTarget = { x: 2671, y: 15 };
    const longMs = flightDuration(origin, farTarget);
    expect(longMs).toBeGreaterThan(1150);
    expect(longMs).toBeLessThanOrEqual(1300);
    expect(flightDuration(origin, { x: 4000, y: 15 })).toBe(1300);
    const longFlight = { origin, target: farTarget, flyMs: longMs };
    const before = arrivalFrame(flyAt - .01, longFlight);
    const at = arrivalFrame(flyAt, longFlight);
    const after = arrivalFrame(flyAt + .01, longFlight);
    expect((at.y - before.y) / .01).toBeCloseTo((after.y - at.y) / .01, 3);
    expect((after.x - at.x) / .01).toBeCloseTo(0, 4);
    expect(arrivalFrame(flyAt + arrivalTiming.fly, longFlight).done).toBe(false);
    expect(arrivalFrame(flyAt + longMs, longFlight)).toMatchObject({ ...farTarget, done: true });
    // Default path without flyMs keeps exact iOS parity even on tall upward climbs (> 460pt).
    const tallClimb = { origin: { x: 512, y: 715 }, target: { x: 512, y: 75 } };
    expect(arrivalFrame(flyAt + 300, tallClimb).y).toBeGreaterThan(760);
    // Adapted downward flights never overshoot past the edge
    // and stay well clear of the bottom boundary before the 180ms covered fade begins.
    const lowerWindow = { origin: { x: 846, y: 1504 }, target: { x: 846, y: 3006 } };
    const downMs = flightDuration(lowerWindow.origin, lowerWindow.target);
    const downFlight = { ...lowerWindow, flyMs: downMs };
    for (let ms = 0; ms <= downMs; ms += 10) {
      expect(arrivalFrame(flyAt + ms, downFlight).y).toBeLessThanOrEqual(lowerWindow.target.y + 1e-6);
    }
    expect(lowerWindow.target.y - arrivalFrame(flyAt + downMs - 240, downFlight).y).toBeGreaterThan(20);
  });
});

describe("active display arrivals", () => {
  it("scales exit time from a short hop to half a 6K display", () => {
    const from = { x: 0, y: 0 };
    const duration = (x: number) => flyOutDuration(from, { x, y: 0 });
    expect([NaN, 0, 520, 1020, 3072].map(duration)).toEqual([640, 640, 640, 810, 1050]);
  });

  it("keeps the second hop velocity into the exit and fades over the final 38% without a ring", () => {
    const at = (ms: number) => arrivalFrame(ms, { ...geometry, style: "flyOut" });
    for (const ms of [0, 710, 1616, flyAt - 1]) {
      expect(at(ms)).toEqual({ ...arrivalFrame(ms, geometry), directScale: true });
    }
    for (const key of ["x", "y"] as const) {
      expect((at(flyAt)[key] - at(flyAt - .01)[key]) / .01)
        .toBeCloseTo((at(flyAt + .01)[key] - at(flyAt)[key]) / .01, 3);
    }
    expect(at(flyAt + 320).angle).toBeCloseTo(-10);
    expect(at(flyAt + 640 * .62).opacity).toBe(1);
    expect(at(flyAt + 640 * .81).opacity).toBeCloseTo(.5);
    expect(at(flyAt + 639).done).toBe(false);
    expect(at(flyAt + 640)).toMatchObject({ ...geometry.target, scale: .68, opacity: 0, done: true });
    expect(at(flyAt + 640).ringOpacity).toBeUndefined();
  });

  it.each(["peek", "flyOut", "window"] as const)("locks %s duration at takeoff and reveals only a peek once", style => {
    const takeoff = vi.fn(), settle = vi.fn();
    let tick: FrameRequestCallback, flyMs = 800;
    const animator = arrivalAnimator({
      measure: () => ({ ...geometry, style, flyMs }), takeoff, paint: vi.fn(), settle,
      now: () => 0, schedule: cb => { tick = cb; return 1; }, cancel: vi.fn(),
    });
    animator.play("badge");
    tick!(flyAt - 1);
    expect(takeoff).not.toHaveBeenCalled();
    tick!(flyAt);
    if (style === "peek") expect(takeoff).toHaveBeenCalledWith("badge");
    flyMs = 650;
    tick!(flyAt + 799);
    expect(settle).not.toHaveBeenCalled();
    tick!(flyAt + 800);
    expect(takeoff).toHaveBeenCalledTimes(style === "peek" ? 1 : 0);
    expect(settle).toHaveBeenCalledWith("badge", "landed");
  });

  it("lands the second hop smoothly and dissolves at the lane origin", () => {
    const at = (ms: number) => arrivalFrame(ms, { ...geometry, style: "inPlace" });
    for (const ms of [0, 110, 220, 710, 1219]) {
      expect(at(ms)).toEqual({ ...arrivalFrame(ms, geometry), directScale: true });
    }
    expect(at(1220 + 880 * .45).y).toBeCloseTo(geometry.origin.y - 32);
    for (const ms of [1220, 1220 + 880 * .9, 2100]) {
      for (const key of ["y", "stretchY", "scale", "haloOpacity"] as const) {
        const left = (at(ms)[key] - at(ms - .01)[key]) / .01;
        const right = (at(ms + .01)[key] - at(ms)[key]) / .01;
        expect(left).toBeCloseTo(right, 3);
      }
    }
    expect(at(2100)).toMatchObject({ ...geometry.origin, scale: 1, stretchY: 1, ringOpacity: 0, ringScale: .75 });
    expect(at(2310)).toMatchObject({ ...geometry.origin, opacity: .5, haloOpacity: .5, ringX: 780, ringY: 310, ringSize: 68, ringOpacity: .9 });
    expect(at(2310).scale).toBeCloseTo(.86);
    expect(at(2519).done).toBe(false);
    expect(at(2520)).toMatchObject({ ...geometry.origin, opacity: 0, scale: .72, ringScale: 1.95, done: true });
    expect(at(2520).ringOpacity).toBeCloseTo(0);
  });

  it.each(["peek", "flyOut", "inPlace"] as const)("skips coverage and fade for %s", style => {
    const covered = vi.fn(async () => true), paint = vi.fn(), settle = vi.fn();
    let tick: FrameRequestCallback;
    const animator = arrivalAnimator({
      measure: () => ({ ...geometry, style }), covered, paint, settle,
      now: () => 0, schedule: cb => { tick = cb; return 1; }, cancel: vi.fn(),
    });
    animator.play("badge");
    const total = style === "peek" ? landedAt : style === "flyOut" ? flyAt + 640 : 2520;
    for (const ms of [total - 230, total - 90, total]) tick!(ms);
    expect(covered).not.toHaveBeenCalled();
    expect(paint.mock.calls.map(call => call[2])).toEqual([0, 0, 0]);
    expect(settle).toHaveBeenCalledWith("badge", "landed");
  });
});
