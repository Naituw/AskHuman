// General: the look of the app, how it lives in the menu bar and the background, and how much history
// it keeps. The page draws the state and hands each change to the context's handler.
import { mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import GeneralPage from "./GeneralPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("../../../lib/ipc", () => ({ preferenceSync: async () => ({connected:false}) }));

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});

describe("GeneralPage", () => {
  const actions = {
    navigate: vi.fn(),
    changeTheme: vi.fn(),
    changeLanguage: vi.fn(),
    changeMenuBarIcon: vi.fn(),
    changeDaemonLifecycle: vi.fn(),
    changeHistoryLimit: vi.fn(),
    changeTodoHistoryLimit: vi.fn(),
    cleanHistoryNow: vi.fn(),
  };

  function setup(
    opts: {
      agentTasks?: boolean;
      overLimit?: boolean;
      lifecycle?: "activity" | "keepalive";
      supportsTodoSync?: boolean;
    } = {},
  ) {
    const config = ref(
      reactive({
        general: {
          theme: "system",
          language: "en",
          menuBarIcon: "always",
          daemonLifecycle: opts.lifecycle ?? "activity",
          historyLimit: 200,
          todoHistoryLimit: 100,
        },
        agentTasks: { enabled: opts.agentTasks ?? false },
      }),
    );
    useSettingsContext.mockReturnValue({
      ...actions,
      config,
      limits: ref({
        everydayIntegrationsReadOnly: false,
        supportsAgentTasks: true,
        supportsTodoSync: opts.supportsTodoSync ?? false,
      }),
      overLimit: ref(opts.overLimit ?? false),
      setupState: ref(null),
      enableLoginItem: vi.fn(),
      loginItemBusy: ref(false),
      loginItemError: ref(""),
    });
    return { config, wrapper: mount(GeneralPage, { global: { plugins: [i18n] } }) };
  }

  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
    for (const action of Object.values(actions)) action.mockReset();
  });

  it("is named after the page, with no line under the title", () => {
    const { wrapper } = setup();
    expect(wrapper.get("h1").text()).toBe("General");
    expect(wrapper.find(".sx-head-sub").exists()).toBe(false);
  });

  it("keeps the three groups in place with just a link to sync at the end", async () => {
    const { wrapper } = setup();
    expect(wrapper.findAll(".sx-group").map((group) => group.attributes("id"))).toEqual([
      "appearance",
      "background",
      "history",
      "preference-sync",
    ]);
    expect(wrapper.findAll("#preference-sync .sx-row")).toHaveLength(1);
    expect(wrapper.find("#preference-sync .sx-row.is-link").exists()).toBe(true);
    expect(wrapper.find("#preference-sync .sx-group-title, #preference-sync button, #preference-sync p").exists()).toBe(false);
    await wrapper.get("#preference-sync .sx-row").trigger("click");
    expect(actions.navigate).toHaveBeenCalledWith({page:"general",child:"preference-sync"});
  });

  it("shows the Todo Sync row next to Preference Sync only when supported", async () => {
    const unsupported = setup({ supportsTodoSync: false }).wrapper;
    expect(unsupported.find("#todo-sync").exists()).toBe(false);

    const supported = setup({ supportsTodoSync: true }).wrapper;
    expect(supported.findAll("#preference-sync .sx-row")).toHaveLength(2);
    await supported.get("#todo-sync").trigger("click");
    expect(actions.navigate).toHaveBeenCalledWith({ page: "general", child: "todo-sync" });
  });

  describe("the look", () => {
    it("hands a chosen theme to its handler", async () => {
      const { wrapper } = setup();
      await wrapper.findAll("#theme .seg")[2].trigger("click");
      expect(actions.changeTheme).toHaveBeenCalledWith("dark");
    });

    it("hands a chosen language to its handler", async () => {
      const { wrapper } = setup();
      await wrapper.get("#language select").setValue("zh");
      expect(actions.changeLanguage).toHaveBeenCalledWith("zh");
    });
  });

  describe("the menu bar and the background", () => {
    it("keeps what each icon mode does behind an \"i\", with no line under the name", () => {
      const { wrapper } = setup();
      const row = wrapper.get("#menu-bar-icon");
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(t("settings.menuBar.hint"));
    });

    it("hands a chosen icon mode to its handler", async () => {
      const { wrapper } = setup();
      await wrapper.findAll("#menu-bar-icon .seg")[0].trigger("click");
      expect(actions.changeMenuBarIcon).toHaveBeenCalledWith("off");
    });

    it("has nothing under the lifecycle choice while it can be changed, and explains it behind an \"i\"", async () => {
      const { wrapper } = setup({ agentTasks: false });
      const row = wrapper.get("#daemon-lifecycle");
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(t("settings.experimental.daemonLifecycleHint"));
      for (const seg of row.findAll(".seg")) expect(seg.attributes("disabled")).toBeUndefined();
      await row.findAll(".seg")[1].trigger("click");
      expect(actions.changeDaemonLifecycle).toHaveBeenCalledWith("keepalive");
    });

    it("says why the lifecycle choice is locked while Agent tasks are on, and lets nothing through", async () => {
      const { wrapper } = setup({ agentTasks: true, lifecycle: "keepalive" });
      const row = wrapper.get("#daemon-lifecycle");
      expect(row.get(".sx-row-sub").text()).toBe(t("settings.ui.brief.daemonLocked"));
      for (const seg of row.findAll(".seg")) expect(seg.attributes("disabled")).toBeDefined();
      await row.findAll(".seg")[0].trigger("click");
      expect(actions.changeDaemonLifecycle).not.toHaveBeenCalled();
    });
  });

  describe("the history", () => {
    it("keeps what the reply limit counts, and what zero does, behind an \"i\"", () => {
      const { wrapper } = setup();
      const row = wrapper.get("#history-limit");
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(t("settings.history.limitHint"));
    });

    it("hands a changed reply limit to its handler as a number", async () => {
      const { wrapper } = setup();
      const input = wrapper.get("#history-limit input");
      expect((input.element as HTMLInputElement).value).toBe("200");
      await input.setValue("50");
      expect(actions.changeHistoryLimit).toHaveBeenCalledWith(50);
    });

    it("offers a clean-up only while the history is over its limit", async () => {
      expect(setup({ overLimit: false }).wrapper.find("#history .btn").exists()).toBe(false);
      const { wrapper } = setup({ overLimit: true });
      await wrapper.get("#history .btn").trigger("click");
      expect(actions.cleanHistoryNow).toHaveBeenCalledTimes(1);
    });

    it("keeps what the to-do limit counts, and what is dropped, behind an \"i\"", async () => {
      const { wrapper } = setup();
      const row = wrapper.get("#todo-history-limit");
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(t("settings.history.todoLimitHint"));
      await row.get("input").setValue("20");
      expect(actions.changeTodoHistoryLimit).toHaveBeenCalledWith(20);
    });
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = setup();
    expect(wrapper.get("h1").text()).toBe("通用");
    expect(wrapper.get("#menu-bar-icon .sx-row-label").text()).toBe(t("settings.menuBar.icon"));
    expect(wrapper.get("#menu-bar-icon .sx-row-label").text()).not.toBe("Show icon");
  });
});
