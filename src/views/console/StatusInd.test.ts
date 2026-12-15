import { mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SWEEP_MS, sweepPhase } from "./model";
import StatusInd from "./StatusInd.vue";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("StatusInd", () => {
  it("shows three dots with a sweep for a working session", () => {
    const w = mount(StatusInd, { props: { state: "working" } });
    expect(w.findAll(".sweep i")).toHaveLength(3);
    expect(w.findAll(".sweep i").map((dot) => dot.attributes("style"))).toEqual([
      expect.stringContaining("--i: 0"),
      expect.stringContaining("--i: 1"),
      expect.stringContaining("--i: 2"),
    ]);
    expect(w.find(".bell").exists()).toBe(false);
  });

  it("shows a bell for a session that waits for an answer", () => {
    const w = mount(StatusInd, { props: { state: "waiting" } });
    expect(w.find(".bell").exists()).toBe(true);
    expect(w.find(".sweep").exists()).toBe(false);
  });

  it("shows nothing for a quiet or an ended session", () => {
    for (const state of ["idle", "ended"]) {
      const w = mount(StatusInd, { props: { state } });
      expect(w.find(".sweep").exists()).toBe(false);
      expect(w.find(".bell").exists()).toBe(false);
    }
  });

  it("starts every sweep on the same beat of the page clock", () => {
    const now = vi.spyOn(performance, "now");
    now.mockReturnValue(5 * SWEEP_MS + 300);
    expect(sweepPhase()).toBe("-300ms");
    // A sweep that appears a whole number of periods later has the same phase.
    now.mockReturnValue(9 * SWEEP_MS + 300);
    expect(sweepPhase()).toBe("-300ms");
    const w = mount(StatusInd, { props: { state: "working" } });
    expect(w.get(".sweep").attributes("style")).toContain("--phase: -300ms");
  });
});
