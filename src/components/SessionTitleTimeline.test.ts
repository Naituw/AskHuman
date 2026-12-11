import { flushPromises, mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { beforeEach, describe, expect, it, vi } from "vitest";
import en from "../i18n/en";
import type { SessionTitlePeriod } from "../lib/types";

const mocks = vi.hoisted(() => ({ open: vi.fn() }));
vi.mock("../lib/ipc", () => ({ openHistorySession: mocks.open }));
import SessionTitleTimeline from "./SessionTitleTimeline.vue";

function period(over: Partial<SessionTitlePeriod> & { title: string; fromMs: number }): SessionTitlePeriod {
  return { src: "agent", toMs: null, ...over };
}

function mountTimeline(periods: SessionTitlePeriod[], props: Record<string, unknown> = {}) {
  return mount(SessionTitleTimeline, {
    props: { periods, agentKind: "codex", sessionId: "s1", ...props },
    global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
  });
}

const three = [
  period({ title: "Fix popup", fromMs: 1_000, toMs: 2_000, src: "backfill", requests: 3 }),
  period({ title: "Hopper analysis", fromMs: 2_000, toMs: 3_000, src: "manual", requests: 1 }),
  period({ title: "Ship it", fromMs: 3_000, toMs: null, src: "agent", requests: 0 }),
];

describe("SessionTitleTimeline", () => {
  beforeEach(() => {
    mocks.open.mockReset();
    mocks.open.mockResolvedValue(undefined);
  });

  it("lists the titles newest first under a heading with their number, marking the one in force", () => {
    const wrapper = mountTimeline(three);
    expect(wrapper.get(".stl-heading").text()).toBe("Title history · 3");
    const rows = wrapper.findAll("[data-testid=session-title-row]");
    expect(rows.map((row) => row.get(".stl-title").text())).toEqual(["Ship it", "Hopper analysis", "Fix popup"]);
    expect(rows[0].classes()).toContain("now");
    expect(rows[0].get(".stl-now").text()).toBe("Now");
    expect(rows[1].find(".stl-now").exists()).toBe(false);
  });

  it("says who gave a title and how many requests it saw, and stays silent where that is not known", () => {
    const rows = mountTimeline(three).findAll("[data-testid=session-title-row]");
    expect(rows[0].get(".stl-src").text()).toBe("Agent");
    expect(rows[0].text()).not.toContain("request");
    expect(rows[1].get(".stl-src").text()).toBe("Renamed by you");
    expect(rows[1].text()).toContain("1 request");
    // A title only seen in the request history has no known author.
    expect(rows[2].find(".stl-src").exists()).toBe(false);
    expect(rows[2].text()).toContain("3 requests");
  });

  it("can leave the heading to its host", () => {
    expect(mountTimeline(three, { heading: false }).find(".stl-heading").exists()).toBe(false);
  });

  it("shows only the newest rows until the list is expanded", async () => {
    const many = Array.from({ length: 9 }, (_, index) =>
      period({ title: `Title ${index}`, fromMs: (index + 1) * 1_000, toMs: index === 8 ? null : (index + 2) * 1_000 }),
    );
    const wrapper = mountTimeline(many);
    expect(wrapper.findAll("[data-testid=session-title-row]")).toHaveLength(6);
    expect(wrapper.get("[data-testid=session-title-expand]").text()).toBe("Show all 9 titles");
    await wrapper.get("[data-testid=session-title-expand]").trigger("click");
    expect(wrapper.findAll("[data-testid=session-title-row]")).toHaveLength(9);
    expect(wrapper.get("[data-testid=session-title-expand]").text()).toBe("Show fewer");
  });

  it("folds again for another session", async () => {
    const many = Array.from({ length: 8 }, (_, index) =>
      period({ title: `Title ${index}`, fromMs: (index + 1) * 1_000, toMs: index === 7 ? null : (index + 2) * 1_000 }),
    );
    const wrapper = mountTimeline(many);
    await wrapper.get("[data-testid=session-title-expand]").trigger("click");
    expect(wrapper.findAll("[data-testid=session-title-row]")).toHaveLength(8);
    await wrapper.setProps({ sessionId: "s2" });
    expect(wrapper.findAll("[data-testid=session-title-row]")).toHaveLength(6);
  });

  it("opens History onto the stretch of a title, and tells the host", async () => {
    const wrapper = mountTimeline(three);
    const row = wrapper.findAll("[data-testid=session-title-row]")[1];
    await row.get('button[aria-label="View this period’s requests in History"]').trigger("click");
    await flushPromises();
    expect(mocks.open).toHaveBeenCalledWith("codex", "s1", 2_000, 3_000);
    expect(wrapper.emitted("opened")).toHaveLength(1);
  });

  it("opens History onto the whole session from the footer", async () => {
    const wrapper = mountTimeline(three);
    await wrapper.get("[data-testid=session-title-open-session]").trigger("click");
    await flushPromises();
    expect(mocks.open).toHaveBeenCalledWith("codex", "s1", undefined, undefined);
    expect(wrapper.emitted("opened")).toHaveLength(1);
  });

  it("offers no lookup for a title that saw no request", () => {
    const rows = mountTimeline(three).findAll("[data-testid=session-title-row]");
    expect(rows[0].find('button[aria-label="View this period’s requests in History"]').exists()).toBe(false);
    expect(rows[1].find('button[aria-label="View this period’s requests in History"]').exists()).toBe(true);
  });

  it("reports a History that would not open and stays open", async () => {
    mocks.open.mockRejectedValueOnce(new Error("no window"));
    const wrapper = mountTimeline(three);
    await wrapper.get("[data-testid=session-title-open-session]").trigger("click");
    await flushPromises();
    expect(wrapper.get("[role=alert]").text()).toBe("Could not open History.");
    expect(wrapper.emitted("opened")).toBeUndefined();
  });

  it("copies the title of a row", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const wrapper = mountTimeline(three);
    const row = wrapper.findAll("[data-testid=session-title-row]")[1];
    await row.get('button[aria-label="Copy title"]').trigger("click");
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("Hopper analysis");
    expect(row.find('button[title="Copied"]').exists()).toBe(true);
  });
});
