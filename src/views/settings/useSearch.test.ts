import { mount } from "@vue/test-utils";
import { defineComponent, h, nextTick, ref } from "vue";
import { describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { AppConfig } from "../../lib/types";
import type { Tab } from "./context";
import { useSettingsSearch } from "./useSearch";

describe("useSettingsSearch", () => {
  it.each([
    ["zh", "窗口置顶", ["窗口置顶"], ["提问窗口模式", "独立窗口", "合并窗口"]],
    ["en", "Always on top", ["Always on top"], ["Question window mode", "window mode"]],
  ] as const)("navigates to a visible General row and omits retired window mode in %s", async (locale, title, queries, retiredQueries) => {
    i18n.global.locale.value = locale;
    let search!: ReturnType<typeof useSettingsSearch>;
    const activeTab = ref<Tab>("channel");
    const wrapper = mount(defineComponent({
      setup() {
        search = useSettingsSearch({ config: ref<AppConfig | null>(null), activeTab });
        return () => h("div", { class: "settings-body" }, activeTab.value === "general"
          ? h("div", { class: "row" }, h("span", { class: "label" }, title)) : []);
      },
    }), { attachTo: document.body, global: { plugins: [i18n] } });
    const scroll = vi.fn();
    const previous = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scroll;
    vi.useFakeTimers();
    try {
      for (const query of retiredQueries) {
        search.searchQuery.value = query;
        await nextTick();
        expect(search.searchResults.value).toEqual([]);
      }
      for (const query of queries) {
        search.searchQuery.value = query;
        await nextTick();
        expect(search.searchResults.value).toContainEqual({ tab: "general", title, extra: expect.any(Array) });
      }
      await search.gotoSearchResult(search.searchResults.value.find(entry => entry.title === title)!);
      expect(activeTab.value).toBe("general");
      expect(wrapper.find(".row").classes()).toContain("search-hit-highlight");
      expect(scroll).toHaveBeenCalledWith({ behavior: "smooth", block: "center" });
      vi.runAllTimers();
    } finally {
      wrapper.unmount();
      HTMLElement.prototype.scrollIntoView = previous;
      vi.useRealTimers();
      i18n.global.locale.value = "en";
    }
  });
  it("indexes collaboration controls only while the Agent integration is available", async () => {
    i18n.global.locale.value = "en";
    const available = ref(false);
    let search!: ReturnType<typeof useSettingsSearch>;
    const wrapper = mount(defineComponent({
      setup() {
        search = useSettingsSearch({
          config: ref<AppConfig | null>(null),
          activeTab: ref<Tab>("integration"),
          collaborationAvailable: (agent) => agent === "codex" && available.value,
        });
        return () => null;
      },
    }), { global: { plugins: [i18n] } });
    search.searchQuery.value = "codex collaboration";
    await nextTick();
    expect(search.searchResults.value).toEqual([]);
    available.value = true;
    await nextTick();
    expect(search.searchResults.value).toContainEqual(expect.objectContaining({ target: "collaboration-codex" }));
    available.value = false;
    await nextTick();
    expect(search.searchResults.value).toEqual([]);
    wrapper.unmount();
  });

  it("indexes the Pi integration card", async () => {
    i18n.global.locale.value = "en";
    let search!: ReturnType<typeof useSettingsSearch>;
    const harness = defineComponent({
      setup() {
        search = useSettingsSearch({
          config: ref<AppConfig | null>(null),
          activeTab: ref<Tab>("general"),
        });
        return () => null;
      },
    });
    const wrapper = mount(harness, { global: { plugins: [i18n] } });

    search.searchQuery.value = "pi";
    await nextTick();

    expect(search.searchResults.value).toContainEqual({
      tab: "integration",
      title: "Pi",
      extra: ["Agent"],
    });

    search.searchQuery.value = "lifecycle tracking";
    await nextTick();
    expect(search.searchResults.value).toContainEqual({
      tab: "integration",
      title: "Lifecycle tracking",
      extra: expect.any(Array),
    });
    wrapper.unmount();
  });
  it("leaves out the Agents tab when this window has none", async () => {
    i18n.global.locale.value = "en";
    const readOnly = ref(true);
    let search!: ReturnType<typeof useSettingsSearch>;
    const wrapper = mount(
      defineComponent({
        setup() {
          search = useSettingsSearch({
            config: ref<AppConfig | null>(null),
            activeTab: ref<Tab>("general"),
            everydayIntegrationsReadOnly: readOnly,
          });
          return () => null;
        },
      }),
      { global: { plugins: [i18n] } },
    );

    for (const query of ["antigravity", "lifecycle tracking", "pi"]) {
      search.searchQuery.value = query;
      await nextTick();
      expect(search.searchResults.value.every((entry) => entry.tab !== "integration")).toBe(
        true,
      );
    }
    // Other tabs stay searchable.
    search.searchQuery.value = "sound";
    await nextTick();
    expect(search.searchResults.value.some((entry) => entry.tab === "general")).toBe(true);

    // The restriction is live: results come back when it lifts.
    search.searchQuery.value = "antigravity";
    readOnly.value = false;
    await nextTick();
    expect(search.searchResults.value.some((entry) => entry.tab === "integration")).toBe(true);
    wrapper.unmount();
  });
  it("indexes the Antigravity integration card", async () => {
    i18n.global.locale.value = "en";
    let search!: ReturnType<typeof useSettingsSearch>;
    const wrapper = mount(
      defineComponent({
        setup() {
          search = useSettingsSearch({
            config: ref<AppConfig | null>(null),
            activeTab: ref<Tab>("general"),
          });
          return () => null;
        },
      }),
      { global: { plugins: [i18n] } },
    );

    search.searchQuery.value = "antigravity";
    await nextTick();

    expect(search.searchResults.value).toContainEqual({
      tab: "integration",
      title: "Antigravity",
      extra: ["Agent"],
    });
    wrapper.unmount();
  });
  it.each([
    ["en", ["iphone", "broker host", "keep this mac", "multi-mac", "interconnect", "invite", "pause"], "Multi-Device Interconnect (iOS & Mac)"],
    ["zh", ["iPhone", "保持这台 Mac", "发一条测试问题", "多设备", "互联", "邀请", "暂停"], "多设备互联（iOS & Mac）"],
  ] as const)("finds the Multi-Device Interconnect card on the Channels tab in %s and anchors on the card itself", async (locale, queries, expectedTitle) => {
    i18n.global.locale.value = locale;
    let search!: ReturnType<typeof useSettingsSearch>;
    const activeTab = ref<Tab>("general");
    const wrapper = mount(
      defineComponent({
        setup() {
          search = useSettingsSearch({ config: ref<AppConfig | null>(null), activeTab });
          return () =>
            h("div", { class: "settings-body" }, h("div", { id: "channel-ios", class: "card" }));
        },
      }),
      { attachTo: document.body, global: { plugins: [i18n] } },
    );
    const scroll = vi.fn();
    const previous = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scroll;
    vi.useFakeTimers();
    try {
      for (const query of queries) {
        search.searchQuery.value = query;
        await nextTick();
        expect(search.searchResults.value).toContainEqual(
          expect.objectContaining({ tab: "channel", title: expectedTitle, target: "channel-ios" }),
        );
      }
      await search.gotoSearchResult(search.searchResults.value.find((entry) => entry.title === expectedTitle)!);
      expect(activeTab.value).toBe("channel");
      expect(wrapper.get("#channel-ios").classes()).toContain("search-hit-highlight");
      expect(scroll).toHaveBeenCalledWith({ behavior: "smooth", block: "center" });
      vi.runAllTimers();
    } finally {
      wrapper.unmount();
      HTMLElement.prototype.scrollIntoView = previous;
      vi.useRealTimers();
      i18n.global.locale.value = "en";
    }
  });
  it.each([
    ["en", "wizard", "Setup wizard"],
    ["zh", "向导", "设置向导"],
  ] as const)("indexes the setup wizard card on the General tab in %s", async (locale, query, title) => {
    i18n.global.locale.value = locale;
    let search!: ReturnType<typeof useSettingsSearch>;
    const wrapper = mount(
      defineComponent({
        setup() {
          search = useSettingsSearch({
            config: ref<AppConfig | null>(null),
            activeTab: ref<Tab>("integration"),
          });
          return () => null;
        },
      }),
      { global: { plugins: [i18n] } },
    );

    search.searchQuery.value = query;
    await nextTick();

    expect(search.searchResults.value).toContainEqual({
      tab: "general",
      title,
      extra: expect.any(Array),
    });
    wrapper.unmount();
    i18n.global.locale.value = "en";
  });
});
