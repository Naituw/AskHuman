import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick, ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { settings } from "./setup/setup.testkit";
import { useSettingsContext, type SettingsContext } from "./settings/context";
import SettingsView from "./SettingsView.vue";

const data = vi.hoisted(() => ({
  config: vi.fn(),
  general: vi.fn(async () => {}),
  scroll: vi.fn(),
  overview: vi.fn(),
}));
vi.mock("../lib/ipc", () => ({ getSettingsFast: data.config, getSettingsSecretPresence: async () => ({}), settingsChannelHealth: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("./settings/useIntegration", async () => {
  const { AGENT_IDS } = await import("./settings/nav");
  return { useIntegration: () => ({
    ensureIntegration: async () => {}, modes: ref({}), modeReadError: ref({}),
    piVersionLoading: ref(false), modeLoading: ref(new Set(AGENT_IDS)),
  }) };
});
vi.mock("./settings/useAboutUpdates", () => ({ useAboutUpdates: () => ({ ensureAbout: async () => {}, updateInfo: ref(null) }) }));
vi.mock("./settings/useGeneralSettings", () => ({ useGeneralSettings: () => ({ ensureGeneral: data.general }) }));
vi.mock("./settings/useChannels", () => ({ useChannels: () => ({ channelCardState: () => "unconfigured" }) }));
vi.mock("./settings/useSetupStatus", () => ({ useSetupStatus: () => ({}) }));
vi.mock("./settings/useAgentTasks", () => ({ useAgentTasks: () => ({}) }));
vi.mock("./settings/pages/OverviewPage.vue", () => ({
  default: { template: '<div id="overview" />', mounted: data.overview },
}));
vi.mock("./settings/pages/GeneralPage.vue", () => ({ default: { template: '<div id="general" />' } }));
vi.mock("./settings/pages/AboutPage.vue", () => ({
  default: {
    template: '<div id="about-version" />',
    mounted(this: { $el: HTMLElement }) { this.$el.scrollIntoView = data.scroll; },
  },
}));

function gate() {
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  return { pending, finish };
}

let ctx: SettingsContext;
function start() {
  return mount(SettingsView, {
    attachTo: document.body,
    global: {
      plugins: [i18n],
      stubs: {
        SetupBanner: { setup() { ctx = useSettingsContext(); }, template: "<div />" },
        SettingsSearchResults: { template: '<div id="results" />' },
        SettingsOverlays: true, SettingsBar: true,
      },
    },
  });
}

enableAutoUnmount(afterEach);
beforeEach(() => {
  vi.clearAllMocks();
  data.config.mockResolvedValue(settings());
});
afterEach(() => {
  history.replaceState(null, "", "/");
  vi.restoreAllMocks();
  vi.doUnmock("./settings/pages/AwayPage.vue");
});

describe("Settings navigation across async boundaries", () => {
  it("loads the first page alongside config and reveals the shell with that page", async () => {
    history.replaceState(null, "", "/?tab=away");
    const chunk = gate();
    const loading = gate();
    vi.doMock("./settings/pages/AwayPage.vue", async () => {
      loading.finish();
      await chunk.pending;
      return { default: { template: '<div id="away" />' } };
    });
    const config = gate();
    data.config.mockImplementationOnce(async () => { await config.pending; return settings(); });
    const w = start();
    await loading.pending;
    expect(data.config).toHaveBeenCalledOnce();
    config.finish();
    await flushPromises();
    expect(w.find(".sx").exists()).toBe(false);
    chunk.finish();
    await import("./settings/pages/AwayPage.vue");
    await flushPromises();
    expect(w.find(".sx #away").exists()).toBe(true);
    expect(data.overview).not.toHaveBeenCalled();
  });

  it.each(["search result", "sidebar"])("keeps results visible until a %s destination is ready", async via => {
    const chunk = gate();
    vi.doMock("./settings/pages/AwayPage.vue", async () => {
      await chunk.pending;
      return { default: { template: '<div id="away" />' } };
    });
    const w = start();
    await vi.dynamicImportSettled();
    await flushPromises();
    (w.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn();
    ctx.openSearch();
    ctx.searchQuery.value = "away";
    await nextTick();
    const results = w.get("#results").element;
    const jump = via === "sidebar"
      ? w.get('[data-testid="nav-away"]').trigger("click")
      : ctx.gotoSearchResult({ title: "Away", crumb: "", extra: [], route: { page: "away", child: "" }, element: "", action: "" });
    await flushPromises();
    expect(w.get("#results").element).toBe(results);
    chunk.finish();
    await jump;
    await import("./settings/pages/AwayPage.vue");
    await flushPromises();
    expect(w.find("#away").exists()).toBe(true);
    expect(data.overview).toHaveBeenCalledOnce();
  });

  it.each(["open window", "initial URL"])("retries the full deep link, including its section and action (%s)", async origin => {
    const address = "away#away-push-after#open";
    if (origin === "initial URL") history.replaceState(null, "", "/?tab=" + encodeURIComponent(address));
    vi.doMock("./settings/pages/AwayPage.vue", () => { throw new Error("missing chunk"); });
    const w = start();
    await vi.dynamicImportSettled();
    await flushPromises();
    if (origin === "open window") {
      (w.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn();
      await ctx.goTo(address);
      expect(w.find("#overview").exists()).toBe(true);
      expect(ctx.settingsTargetHighlight.value).toBe("");
    }
    const action = vi.fn();
    vi.doMock("./settings/pages/AwayPage.vue", () => ({ default: {
      template: '<div id="away"><span id="away-push-after" /></div>',
      mounted(this: { $el: HTMLElement }) {
        const section = this.$el.querySelector<HTMLElement>("#away-push-after")!;
        section.scrollIntoView = data.scroll;
        section.addEventListener("settings-action", action);
      },
    } }));
    await w.get('[role="alert"] button').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(w.find("#away").exists()).toBe(true);
    expect(w.find('[role="alert"]').exists()).toBe(false);
    expect(ctx.settingsTargetHighlight.value).toBe("away-push-after");
    expect(data.scroll).toHaveBeenCalledOnce();
    expect(action).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ detail: { action: "open" } }));
  });

  it.each(["open window", "initial URL"])("drops a stale deep link after a tab click (%s)", async origin => {
    const wait = gate();
    data.general.mockImplementation(() => wait.pending);
    if (origin === "initial URL") history.replaceState(null, "", "/?tab=general%23about-version%23open");
    const w = start();
    await vi.dynamicImportSettled();
    await flushPromises();
    (w.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn();
    const jump = origin === "open window" ? ctx.goTo("general#about-version#open") : undefined;
    await flushPromises();
    expect(data.general).toHaveBeenCalled();
    ctx.navigate({ page: "about", child: "" });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(w.find("#about-version").exists()).toBe(true);
    wait.finish();
    await jump;
    await flushPromises();
    expect(ctx.route.value.page).toBe("about");
    expect(ctx.settingsTargetHighlight.value).toBe("");
    expect(data.scroll).not.toHaveBeenCalled();
  });
});
