import { mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { prepareWindow } from "../../SecondaryApp.vue";
import watchCss from "./WatchPane.vue?raw";
import { i18n } from "../../i18n";
import type { ActivityTimelineItem, AgentDetailFrame } from "../../lib/types";
import ActivityRail from "./ActivityRail.vue";
import WatchPane from "./WatchPane.vue";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

const global = { plugins: [i18n] };
function step(seq: number, overrides: Partial<ActivityTimelineItem> = {}): ActivityTimelineItem {
  return {
    seq, at: Date.now(), kind: "tool", name: "Read", status: "ok",
    brief: `Step ${seq}`, durationMs: 450, ...overrides,
  };
}

beforeEach(() => { i18n.global.locale.value = "en"; });

describe("ActivityRail", () => {
  it("uses a static halo with only scale and opacity changing, disabled for reduced motion", () => {
    const pulse = watchCss.split("@keyframes pulse-green")[1].split("\n}")[0];
    expect(pulse).not.toContain("box-shadow");
    expect(pulse).toContain("scale(");
    expect(pulse).toContain("opacity:");
    expect(watchCss).toMatch(/\.step-dot\.running::before\s*\{[^}]*animation: pulse-green/);
    expect(watchCss).toMatch(/@media \(prefers-reduced-motion: reduce\)[^@]*\.step-dot\.running::before[^}]*animation: none/);
  });

  it("only ticks for visible, expanded live entries and catches up on return", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    prepareWindow("agents", new URLSearchParams());
    const entries = [step(1, { status: "running", durationMs: null })];
    const rail = mount(ActivityRail, { props: { entries }, global });
    try {
      expect(vi.getTimerCount()).toBe(1);
      hidden.mockReturnValue(true);
      document.dispatchEvent(new Event("visibilitychange"));
      await rail.vm.$nextTick();
      expect(vi.getTimerCount()).toBe(0);
      vi.advanceTimersByTime(120000);
      hidden.mockReturnValue(false);
      document.dispatchEvent(new Event("visibilitychange"));
      await rail.vm.$nextTick();
      expect(rail.get(".duration").text()).toBe(i18n.global.t("todosWin.time.minutesAgo", { n: 2 }));
      expect(vi.getTimerCount()).toBe(1);
      await rail.get(".rail-head").trigger("click");
      expect(vi.getTimerCount()).toBe(0);
      await rail.get(".rail-head").trigger("click");
      await rail.setProps({ entries: [step(1)] });
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      rail.unmount();
      hidden.mockRestore();
      document.dispatchEvent(new Event("visibilitychange"));
      vi.useRealTimers();
    }
  });

  it("renders monochrome status marks, targets, repeats and compact timing", () => {
    const entries = [
      step(1, { brief: "Read", target: "index.ts", count: 3 }),
      step(2, { status: "error", durationMs: 1234 }),
      step(3, { kind: "message", durationMs: 0 }),
      step(4, { status: "running", durationMs: null, at: Date.now() - 120000 }),
    ];
    const rail = mount(ActivityRail, { props: { entries }, global });
    expect(rail.find(".running .spinner").exists()).toBe(true);
    expect(rail.findAll(".ok svg")).toHaveLength(2);
    expect(rail.find(".error svg").exists()).toBe(true);
    expect(rail.find("svg.swap").exists()).toBe(true);
    expect(rail.get("code").text()).toBe("index.ts");
    expect(rail.get(".repeat").text()).toBe("×3");
    expect(rail.findAll(".duration").map((el) => el.text())).toEqual(["450ms", "1.2s", "0ms", i18n.global.t("todosWin.time.minutesAgo", { n: 2 })]);
    expect(rail.text()).not.toMatch(/[\p{Extended_Pictographic}\p{Regional_Indicator}\u2600-\u27bf\ufe0f]/u);
    rail.unmount();
  });

  it("starts closed on long settled turns and preserves manual toggles across updates", async () => {
    const entries = Array.from({ length: 6 }, (_, i) => step(i + 1));
    const rail = mount(ActivityRail, { props: { entries }, global });
    const header = rail.get(".rail-head");
    expect(header.text()).toContain("6 steps");
    expect(header.attributes("aria-expanded")).toBe("false");
    await rail.setProps({ entries: [...entries, step(7, { status: "running" })] });
    expect(rail.findAll("li")).toHaveLength(5);
    await header.trigger("click");
    expect(header.text()).toContain("Step 7");
    await rail.setProps({ entries: [step(8, { status: "running" })] });
    expect(rail.find("ol").exists()).toBe(false);
    await header.trigger("click");
    expect(rail.get("li").text()).toContain("Step 8");
    rail.unmount();
  });

  it("honors a closed default and localizes the summary", () => {
    i18n.global.locale.value = "zh";
    const rail = mount(ActivityRail, { props: { entries: [step(1)], defaultExpanded: false }, global });
    expect(rail.get(".rail-head").text()).toBe("1 步");
    expect(rail.find("ol").exists()).toBe(false);
    rail.unmount();
  });

  it("expands the latest five to at most twenty and back", async () => {
    const entries = Array.from({ length: 22 }, (_, i) => step(i + 1));
    const rail = mount(ActivityRail, { props: { entries, defaultExpanded: true }, global });
    expect(rail.findAll("li")).toHaveLength(5);
    expect(rail.get("li").text()).toContain("Step 18");
    expect(rail.get(".more").text()).toBe("Show all 20 steps");
    await rail.get(".more").trigger("click");
    expect(rail.findAll("li")).toHaveLength(20);
    expect(rail.get("li").text()).toContain("Step 3");
    await rail.get(".more").trigger("click");
    expect(rail.findAll("li")).toHaveLength(5);
    rail.unmount();
  });

  it("replaces the empty state before transcript flush and keeps legacy steps and todos", async () => {
    const frame: AgentDetailFrame = {
      type: "watchFrame", sessionId: "one", seq: 1, kindLabel: "Agent", phase: "working",
      steps: [], stepsOmitted: 0, todos: [],
    };
    const pane = mount(WatchPane, { props: { frame }, global });
    expect(pane.get(".act-none").text()).toBe("No activity yet");
    const live = { ...frame, activityTimeline: [step(1)] };
    await pane.setProps({ frame: live });
    expect(pane.find(".act-none").exists()).toBe(false);
    await pane.get(".rail-head").trigger("click");
    await pane.setProps({ frame: { ...live, sessionId: "two" } });
    expect(pane.get(".activity-rail li").text()).toContain("Step 1");
    await pane.setProps({ frame: { ...frame, activityTimeline: [] } });
    expect(pane.find(".act-none").exists()).toBe(true);
    await pane.setProps({ frame: { ...frame, steps: [{ kind: "read", object: "index.ts", state: "running" }],
      todos: [{ content: "Review", state: "pending" }] } });
    expect(pane.findComponent(ActivityRail).exists()).toBe(false);
    expect(pane.get(".steps").text()).toContain("index.ts");
    expect(pane.get(".todos").text()).toContain("Review");
    pane.unmount();
  });
});
