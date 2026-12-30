import { mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SWEEP_MS, sweepPhase } from "./model";
import StatusInd from "./StatusInd.vue";

afterEach(() => {
  vi.restoreAllMocks();
});

describe("StatusInd", () => {
  it("pauses the sweep, bell and spinners without pausing finite transitions", async () => {
    const sheet = document.createElement("style");
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    sheet.textContent = readFileSync("src/styles/base.css", "utf8");
    document.head.append(sheet);
    const host = document.createElement("div");
    host.className = "agent-ws";
    host.innerHTML = '<span class="spinner"></span><span class="ws-spinner"></span><div class="inbox-row flash"></div>';
    document.body.append(host);
    const indicators = ["working", "waiting"].map(state => mount(StatusInd, { props: { state }, attachTo: host }));
    try {
      const decorations = host.querySelectorAll(".sweep i, .ind.waiting, .spinner, .ws-spinner");
      expect(decorations).toHaveLength(6);
      // jsdom computes element styles but does not render pseudo-elements.
      const paused = Array.from(sheet.sheet!.cssRules)
        .filter(rule => rule.cssText.includes("animation-play-state: paused"))
        .map(rule => rule.cssText).join(" ");
      for (const selector of [".step-dot.running::before", ".brand-dot", ".brand-dot::after", ".inbox-dot.unread::after",
        ".inbox-unread-ripple", ".inbox-unread-ripple::before", ".inbox-unread-ripple::after"]) {
        expect(paused).toContain("[data-motion-paused] " + selector);
      }
      for (const pause of [true, false]) {
        document.documentElement.toggleAttribute("data-motion-paused", pause);
        for (const el of decorations) expect(getComputedStyle(el).animationPlayState === "paused").toBe(pause);
        expect(getComputedStyle(host.querySelector(".flash")!).animationPlayState).not.toBe("paused");
      }
    } finally {
      document.documentElement.removeAttribute("data-motion-paused");
      indicators.forEach(w => w.unmount());
      host.remove();
      sheet.remove();
    }
  });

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

  it("draws its dots at the levels of the rows of Rex, not fainter", async () => {
    // Vitest hands style blocks no styles to compute, so the component's source is read from disk.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const source = readFileSync("src/views/console/StatusInd.vue", "utf8");
    const keyframes = source.slice(source.indexOf("@keyframes dot-sweep"), source.indexOf("@keyframes bell-bounce"));
    const levels = [...keyframes.matchAll(/opacity: ([\d.]+);/g)].map((match) => Number(match[1]));
    // Measured on Rex's sidebar: a resting dot is 30% of the text colour and the highlight 85% of it. At 16% and 44% the
    // sweep was so faint that the working rows looked as if they showed nothing.
    expect(Math.min(...levels)).toBe(0.3);
    expect(Math.max(...levels)).toBe(0.85);
    expect(source).toMatch(/\.sweep i \{[^}]*\n {2}opacity: 0\.3;/);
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
