// The settings window itself, with its context's data and its pages replaced by stand-ins: what
// belongs to the window rather than to a page. The bar over the page (it takes over naming the page
// once the page has scrolled, and says "saved" after a change) and the one floating tip of the "i".
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { settings } from "./setup/setup.testkit";
import SettingsView from "./SettingsView.vue";

const state = vi.hoisted(() => ({
  ctx: null as any,
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));
const platform = vi.hoisted(() => ({ isMac: true }));
const ipc = vi.hoisted(() => ({ getSettingsFast: vi.fn(), saveSettings: vi.fn() }));
const lazy = vi.hoisted(() => {
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  return { pending, finish, scroll: vi.fn() };
});

vi.mock("../lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/platform")>()),
  get isMac() {
    return platform.isMac;
  },
}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/ipc")>()),
  getSettingsFast: ipc.getSettingsFast,
  getSettingsSecretPresence: async () => ({}),
  saveSettings: ipc.saveSettings,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name, handler) => {
    state.listeners.set(name, handler);
    return () => state.listeners.delete(name);
  }),
}));
vi.mock("tauri-plugin-liquid-glass-api", () => ({ isGlassSupported: vi.fn(async () => false) }));
// Use the real route and save baseline, with the rest of the context as plain refs.
vi.mock("./settings/context", async (importOriginal) => {
  const { createCore } = await importOriginal<typeof import("./settings/context")>();
  const { ref } = await import("vue");
  const { useSettingsRoute } = await import("./settings/useSettingsRoute");
  return {
    createSettingsContext: () => {
      const everydayIntegrationsReadOnly = ref(false);
      state.ctx = {
        ...useSettingsRoute(everydayIntegrationsReadOnly, { page: "overview", child: "" }),
        ...createCore(),
        everydayIntegrationsReadOnly,
        secretsPresent: ref({}),
        secretsReady: ref(false),
        searchActive: ref(false),
        searchQuery: ref(""),
        runLoads: vi.fn(async () => {}),
        ensureIntegration: vi.fn(async () => {}),
        goTo: vi.fn(async () => {}),
      };
      return state.ctx;
    },
    useSettingsContext: () => state.ctx,
  };
});
vi.mock("./settings/pages/OverviewPage.vue", () => ({
  default: {
    template:
      '<div class="overview-stub"><span class="sx-info" data-tip="The long print of a row">i</span><span class="plain">no tip</span></div>',
  },
}));
vi.mock("./settings/pages/GeneralPage.vue", () => ({ default: { template: '<div class="general-stub" />' } }));
vi.mock("./settings/pages/AwayPage.vue", async () => {
  await lazy.pending;
  return { default: { template: '<div class="away-stub" />' } };
});
vi.mock("./settings/pages/AboutPage.vue", () => ({
  default: {
    template: '<div id="about-version" />',
    mounted(this: { $el: HTMLElement }) { this.$el.scrollIntoView = lazy.scroll; },
  },
}));
vi.mock("./settings/pages/TodoSyncPage.vue", () => ({ default: { template: '<div class="todo-sync-stub" />' } }));
vi.mock("./settings/pages/AgentBehaviorPage.vue", () => ({ default: { template: '<div class="behavior-stub" />' } }));
vi.mock("./settings/pages/AgentsHubPage.vue", () => ({ default: { template: '<div class="agents-stub" />' } }));
vi.mock("./settings/SettingsSidebar.vue", () => ({ default: { template: "<nav />" } }));
vi.mock("./settings/SettingsOverlays.vue", () => ({ default: { template: "<div />" } }));
vi.mock("./settings/SettingsSearchResults.vue", () => ({ default: { template: '<div class="results-stub" />' } }));
vi.mock("./settings/SetupBanner.vue", () => ({ default: { template: "<div />" } }));

let wrapper: VueWrapper | undefined;

async function mountWindow(embedded?: { address: string }) {
  const payload = settings();
  payload.config.general.language = "en";
  ipc.getSettingsFast.mockResolvedValue(payload);
  wrapper = mount(SettingsView, { props: { embedded }, attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  return wrapper;
}

const bar = () => wrapper!.get('[data-testid="settings-bar"]');
const savedNote = () => wrapper!.get('[data-testid="saved-note"]');
const tipBubble = () => wrapper!.get(".sx-tip");

/** Scroll the page to `top`, as the person's hand would. */
async function scrollTo(top: number) {
  const page = wrapper!.get(".sx-scroll");
  (page.element as HTMLElement).scrollTop = top;
  await page.trigger("scroll");
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  platform.isMac = true;
  ipc.saveSettings.mockReset().mockResolvedValue(undefined);
});

afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  vi.useRealTimers();
  document.body.innerHTML = "";
});

it("shows a failed standalone save and clears the alert after retrying the same change", async () => {
  const view = await mountWindow();
  ipc.saveSettings.mockRejectedValueOnce(new Error("Invalid config.json"));
  state.ctx.config.value.general.theme = "dark";
  await expect(state.ctx.persist()).rejects.toThrow("Invalid config.json");
  await flushPromises();
  const alert = view.get('[data-testid="settings-save-error"]');
  expect(alert.attributes("role")).toBe("alert");
  expect(alert.text()).toContain("Invalid config.json");
  await alert.get("button").trigger("click");
  await flushPromises();
  const ops = [{ op: "set", path: "general.theme", value: "dark" }];
  expect(ipc.saveSettings.mock.calls.map(([submitted]) => submitted)).toEqual([ops, ops]);
  expect(view.find('[data-testid="settings-save-error"]').exists()).toBe(false);
});

it("accepts a CLI opt-out without writing newWindowDesign back on the next unrelated save", async () => {
  await mountWindow({ address: "overview" });
  state.listeners.get("settings-updated")!({ payload: { newWindowDesign: false } });
  expect(state.ctx.config.value.general.newWindowDesign).toBe(false);
  state.ctx.config.value.general.alwaysOnTop = false;
  await state.ctx.persist();
  expect(ipc.saveSettings.mock.calls[0][0]).toEqual([{ op: "set", path: "general.alwaysOnTop", value: false }]);
});

it.each([false, true])("keeps the final toggle when the first save echoes, starting at %s", async initial => {
  await mountWindow({ address: "overview" });
  const update = (newWindowDesign: boolean) => state.listeners.get("settings-updated")!({ payload: { newWindowDesign } });
  update(initial);
  const general = state.ctx.config.value.general;
  let finish!: () => void;
  ipc.saveSettings.mockImplementation(() => {
    return new Promise<void>(resolve => { finish = resolve; });
  });

  general.newWindowDesign = !initial;
  const first = state.ctx.persist();
  general.newWindowDesign = initial;
  const second = state.ctx.persist();
  update(!initial);
  expect(general.newWindowDesign).toBe(initial);
  finish();
  await first;
  await nextTick();
  expect(ipc.saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
    [{ op: "set", path: "general.newWindowDesign", value: !initial }],
    [{ op: "set", path: "general.newWindowDesign", value: initial }],
  ]);
  update(!initial);
  expect(general.newWindowDesign).toBe(initial);
  finish();
  await second;
  expect(general.newWindowDesign).toBe(initial);
  update(!initial);
  expect(general.newWindowDesign).toBe(!initial);
});

it("ignores a preferences echo on a pending path while accepting clean updates", async () => {
  await mountWindow();
  const general = state.ctx.config.value.general;
  general.theme = "dark";
  const first = state.ctx.persist();
  general.theme = "light";
  const second = state.ctx.persist();
  state.listeners.get("preferences-updated")!({ payload: { "general.theme": "dark", "general.language": "zh" } });
  expect(general).toMatchObject({ theme: "light", language: "zh" });
  await Promise.all([first, second]);
  expect(ipc.saveSettings.mock.calls.map(([ops]) => ops)).toEqual([
    [{ op: "set", path: "general.theme", value: "dark" }],
    [{ op: "set", path: "general.theme", value: "light" }],
  ]);
});

it("keeps embedded Settings open after saving a switch to Classic", async () => {
  const view = await mountWindow({ address: "popup" });
  state.ctx.config.value.general.newWindowDesign = false;
  await state.ctx.persist();
  expect(ipc.saveSettings.mock.calls[0][0]).toEqual([{ op: "set", path: "general.newWindowDesign", value: false }]);
  expect(view.emitted("leave")).toBeUndefined();
  expect(view.find(".sx-embedded").exists()).toBe(true);
  // Toggling back on before leaving Settings writes the updated preference cleanly.
  state.ctx.config.value.general.newWindowDesign = true;
  await state.ctx.persist();
  expect(ipc.saveSettings.mock.calls[1][0]).toEqual([{ op: "set", path: "general.newWindowDesign", value: true }]);
  expect(view.emitted("leave")).toBeUndefined();
});

describe("the bar over the page", () => {
  it("keeps the old page until the requested module arrives and ignores superseded loads", async () => {
    const w = await mountWindow();
    const scroll = w.get(".sx-scroll").element as HTMLElement;
    scroll.scrollTo = vi.fn() as never;
    const overview = w.get(".overview-stub").element;
    state.ctx.navigate({ page: "away", child: "" });
    await nextTick();
    expect(w.get(".overview-stub").element).toBe(overview);
    expect(scroll.scrollTo).not.toHaveBeenCalled();

    state.ctx.navigate({ page: "general", child: "" });
    await flushPromises();
    expect(w.find(".general-stub").exists()).toBe(true);
    lazy.finish();
    await vi.dynamicImportSettled();
    expect(w.find(".away-stub").exists()).toBe(false);
    expect(w.get(".sx-scroll").element).toBe(scroll);
    expect(w.get('[data-testid="bar-title"]').text()).toBe("General");
  });

  it("scrolls a deep link after the actual lazy page mounts", async () => {
    const w = await mountWindow();
    (w.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn() as never;
    state.ctx.navigate({ page: "about", child: "" });
    await state.ctx.gotoSettingsTarget("about-version");
    expect(lazy.scroll).toHaveBeenCalledTimes(1);
    expect(state.ctx.settingsTargetHighlight.value).toBe("about-version");
  });

  it("is plain while the page's own head is in view, and marked once the page has moved under it", async () => {
    await mountWindow();
    expect(bar().classes()).not.toContain("scrolled");

    await scrollTo(40);
    expect(bar().classes()).toContain("scrolled");

    await scrollTo(0);
    expect(bar().classes()).not.toContain("scrolled");
  });

  it("does not mind the page being nudged a few pixels", async () => {
    await mountWindow();
    await scrollTo(6);
    expect(bar().classes()).not.toContain("scrolled");
    await scrollTo(7);
    expect(bar().classes()).toContain("scrolled");
  });

  it("names the page where the window is", async () => {
    await mountWindow();
    expect(wrapper!.get('[data-testid="bar-title"]').text()).toBe("Overview");
  });

  it("opens Behavior as a sub-page with a way back to the Agents hub", async () => {
    const view = await mountWindow();
    (view.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn() as never;
    state.ctx.navigate({ page: "agents", child: "behavior" });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(view.find(".behavior-stub").exists()).toBe(true);
    expect(bar().get(".sx-crumb-current").text()).toBe("Behavior");
    expect(state.ctx.ensureIntegration).not.toHaveBeenCalledWith("behavior");
    await bar().get('[data-testid="crumb-parent"]').trigger("click");
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(view.find(".agents-stub").exists()).toBe(true);
  });

  it("opens Todo Sync as a sibling sub-page under General and falls back when unsupported", async () => {
    platform.isMac = true;
    const view = await mountWindow();
    (view.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn() as never;
    state.ctx.navigate({ page: "general", child: "todo-sync" });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(view.find(".todo-sync-stub").exists()).toBe(true);
    expect(view.find(".general-stub").exists()).toBe(false);

    state.ctx.everydayIntegrationsReadOnly.value = true;
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(view.find(".todo-sync-stub").exists()).toBe(false);
    expect(view.find(".general-stub").exists()).toBe(true);

    // Navigating directly to general/todo-sync while unsupported also resolves to General.
    state.ctx.navigate({ page: "overview", child: "" });
    await vi.dynamicImportSettled();
    await flushPromises();
    state.ctx.navigate({ page: "general", child: "todo-sync" });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(view.find(".todo-sync-stub").exists()).toBe(false);
    expect(view.find(".general-stub").exists()).toBe(true);
  });

  it("returns the page to its top, and the bar to rest, when the window goes to another place", async () => {
    await mountWindow();
    const page = wrapper!.get(".sx-scroll").element as HTMLElement;
    const scrollToTop = vi.fn();
    page.scrollTo = scrollToTop as unknown as typeof page.scrollTo;
    await scrollTo(120);
    expect(bar().classes()).toContain("scrolled");

    state.ctx.navigate({ page: "general", child: "" });
    await vi.dynamicImportSettled();
    await flushPromises();

    expect(scrollToTop).toHaveBeenCalledWith({ top: 0 });
    expect(bar().classes()).not.toContain("scrolled");
    expect(wrapper!.find(".general-stub").exists()).toBe(true);
    expect(wrapper!.get('[data-testid="bar-title"]').text()).toBe("General");
  });

  it("names search results instead of a page while a search is showing", async () => {
    await mountWindow();
    state.ctx.searchActive.value = true;
    state.ctx.searchQuery.value = "theme";
    await nextTick();
    expect(wrapper!.find(".results-stub").exists()).toBe(true);
    expect(wrapper!.get('[data-testid="bar-title"]').text()).toBe("Search results");
  });
});

describe("saving", () => {
  it("says nothing until something is saved", async () => {
    await mountWindow();
    expect(savedNote().classes()).not.toContain("on");
  });

  it("says saved for a moment after each change that is saved", async () => {
    await mountWindow();
    vi.useFakeTimers();

    state.ctx.savedTick.value += 1;
    await nextTick();
    expect(savedNote().classes()).toContain("on");
    expect(savedNote().text()).toBe("Saved");

    vi.advanceTimersByTime(1499);
    await nextTick();
    expect(savedNote().classes()).toContain("on");

    vi.advanceTimersByTime(1);
    await nextTick();
    expect(savedNote().classes()).not.toContain("on");
  });

  it("stays a full moment after the last of several quick changes", async () => {
    await mountWindow();
    vi.useFakeTimers();

    state.ctx.savedTick.value += 1;
    await nextTick();
    vi.advanceTimersByTime(1000);
    state.ctx.savedTick.value += 1;
    await nextTick();

    vi.advanceTimersByTime(1400);
    await nextTick();
    expect(savedNote().classes()).toContain("on");

    vi.advanceTimersByTime(100);
    await nextTick();
    expect(savedNote().classes()).not.toContain("on");
  });
});

describe("the floating tip of an \"i\"", () => {
  it("shows what the control carries on hover, and goes when the pointer leaves", async () => {
    await mountWindow();
    expect(tipBubble().classes()).not.toContain("on");

    const info = wrapper!.get(".sx-info");
    await info.trigger("mouseover");
    await flushPromises();
    expect(tipBubble().classes()).toContain("on");
    expect(tipBubble().text()).toBe("The long print of a row");

    await info.trigger("mouseout");
    expect(tipBubble().classes()).not.toContain("on");
  });

  it("shows on keyboard focus as well", async () => {
    await mountWindow();
    const info = wrapper!.get(".sx-info");
    await info.trigger("focusin");
    await flushPromises();
    expect(tipBubble().classes()).toContain("on");
    await info.trigger("focusout");
    expect(tipBubble().classes()).not.toContain("on");
  });

  it("is not for what carries no text", async () => {
    await mountWindow();
    await wrapper!.get(".plain").trigger("mouseover");
    await flushPromises();
    expect(tipBubble().classes()).not.toContain("on");
  });

  it("goes away when the page scrolls under it", async () => {
    await mountWindow();
    await wrapper!.get(".sx-info").trigger("mouseover");
    await flushPromises();
    expect(tipBubble().classes()).toContain("on");

    await scrollTo(30);
    expect(tipBubble().classes()).not.toContain("on");
  });

  it("goes away when the window moves to another place", async () => {
    await mountWindow();
    (wrapper!.get(".sx-scroll").element as HTMLElement).scrollTo = vi.fn() as never;
    await wrapper!.get(".sx-info").trigger("mouseover");
    await flushPromises();
    expect(tipBubble().classes()).toContain("on");

    state.ctx.navigate({ page: "general", child: "" });
    await vi.dynamicImportSettled();
    await flushPromises();
    expect(tipBubble().classes()).not.toContain("on");
  });

  it("is a bubble for the eye alone: the control itself carries the text for a screen reader", async () => {
    await mountWindow();
    expect(tipBubble().attributes("role")).toBe("tooltip");
    expect(tipBubble().attributes("aria-hidden")).toBe("true");
  });
});

it("syncs auto-repaired daemonLifecycle from settings-updated without dirtying the draft", async () => {
  await mountWindow();
  expect(state.ctx.config.value.general.daemonLifecycle).toBe("activity");
  state.listeners.get("settings-updated")?.({ payload: { daemonLifecycle: "keepalive" } });
  await nextTick();
  expect(state.ctx.config.value.general.daemonLifecycle).toBe("keepalive");
  await state.ctx.persist();
  expect(ipc.saveSettings).not.toHaveBeenCalled();
});
