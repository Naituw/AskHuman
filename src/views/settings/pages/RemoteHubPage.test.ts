// Remote control: the channels (the phone app and the IM bots) with their states and pages, the Agent
// tasks switch's page, and how a question is delivered across the IM channels.
import { mount } from "@vue/test-utils";
import { nextTick, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import type { AppConfig } from "../../../lib/types";
import type { ChannelState } from "../../setup/channelDefs";
import { config as baseConfig } from "../../setup/setup.testkit";
import RemoteHubPage from "./RemoteHubPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));

interface Options {
  states?: Partial<Record<string, ChannelState>>;
  ios?: boolean;
  agentTasks?: boolean;
  agentTasksOn?: boolean;
  autoActivation?: boolean;
  autoEndWatch?: boolean;
}

function mountHub(options: Options = {}) {
  const config = ref<AppConfig | null>(baseConfig({ ios: options.ios ?? false, agentTasks: options.agentTasksOn ?? false }));
  Object.assign(config.value!.channels, {
    autoActivation: options.autoActivation ?? true,
    autoEndWatch: options.autoEndWatch ?? false,
  });
  const context = {
    config,
    navigate: vi.fn(),
    persist: vi.fn(async () => {}),
    supportsAgentTasks: options.agentTasks ?? true,
    channelCardState: vi.fn((id: string): ChannelState => options.states?.[id] ?? "unconfigured"),
  };
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(RemoteHubPage, { global: { plugins: [i18n] } });
  return { wrapper, context, config };
}

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});
const rowOf = (wrapper: ReturnType<typeof mountHub>["wrapper"], id: string) =>
  wrapper.get(`[data-testid="remote-row-${id}"]`);
const pills = (row: ReturnType<typeof rowOf>) => row.findAll(".sx-pill").map((pill) => pill.text());

describe("RemoteHubPage", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  it("titles the page and says what it is for", () => {
    const { wrapper } = mountHub();
    expect(wrapper.get("h1").text()).toBe(t("settings.ui.nav.remote"));
    expect(wrapper.get(".sx-head-sub").text()).toBe(t("settings.ui.remote.sub"));
  });

  describe("the channels", () => {
    it("lists the phone app first and then each IM channel, with its mark and name", () => {
      const { wrapper } = mountHub();
      const rows = wrapper.findAll('#remote-channels [data-testid^="remote-row-"]');
      expect(rows.map((row) => row.attributes("data-testid"))).toEqual([
        "remote-row-ios",
        "remote-row-feishu",
        "remote-row-telegram",
        "remote-row-dingding",
        "remote-row-slack",
      ]);
      expect(rows.map((row) => row.get(".sx-row-label").text())).toEqual([
        t("settings.channels.ios.title"),
        "Feishu",
        "Telegram",
        "DingTalk",
        "Slack",
      ]);
      expect(rows.map((row) => row.get(".brand-badge").attributes("data-badge"))).toEqual([
        "ios",
        "feishu",
        "telegram",
        "dingding",
        "slack",
      ]);
    });

    it.each(["ios", "feishu", "telegram", "dingding", "slack"])("opens the page of %s from its row", async (id) => {
      const { wrapper, context } = mountHub();
      await rowOf(wrapper, id).trigger("click");
      expect(context.navigate).toHaveBeenCalledWith({ page: "remote", child: id });
    });

    it("says in a line what each channel is for", () => {
      const { wrapper } = mountHub();
      expect(rowOf(wrapper, "ios").get(".sx-row-sub").text()).toBe(t("settings.ui.remote.rowSub.ios"));
      for (const id of ["feishu", "telegram", "dingding", "slack"]) {
        expect(rowOf(wrapper, id).get(".sx-row-sub").text(), id).toBe(t(`settings.ui.remote.rowSub.${id}`));
      }
    });

    it("shows the phone app as on or off by its switch", () => {
      expect(pills(rowOf(mountHub({ ios: true }).wrapper, "ios"))).toEqual([t("settings.ui.remote.on")]);
      expect(pills(rowOf(mountHub({ ios: false }).wrapper, "ios"))).toEqual([t("settings.ui.remote.off")]);
    });

    it("tags each IM channel with the state the settings context derives for it", () => {
      const { wrapper, context } = mountHub({
        states: { feishu: "connected", telegram: "configuredOff", slack: "issue", dingding: "incomplete" },
      });
      const state = (id: string) => wrapper.get(`[data-testid="channel-state-${id}"]`);
      expect(state("feishu").text()).toBe("Connected");
      expect(state("telegram").text()).toBe("Off");
      expect(state("dingding").text()).toBe("Incomplete");
      expect(state("slack").text()).toBe("Problem");
      expect(state("feishu").classes()).toContain("ok");
      expect(state("slack").classes()).toContain("warn");
      expect(state("telegram").classes()).toContain("muted");
      for (const id of ["feishu", "telegram", "dingding", "slack"]) {
        expect(context.channelCardState).toHaveBeenCalledWith(id);
      }
    });

    it("marks only Feishu as the recommended channel", () => {
      const { wrapper } = mountHub();
      expect(wrapper.findAll(".sx-pill.info")).toHaveLength(1);
      expect(pills(rowOf(wrapper, "feishu"))[0]).toBe(t("settings.channels.recommendedBadge"));
      for (const id of ["ios", "telegram", "dingding", "slack"]) {
        expect(pills(rowOf(wrapper, id)), id).not.toContain(t("settings.channels.recommendedBadge"));
      }
    });
  });

  describe("Agent tasks", () => {
    it("is a row to its page that says whether tasks are allowed", async () => {
      const on = mountHub({ agentTasksOn: true });
      expect(pills(rowOf(on.wrapper, "tasks"))).toEqual([t("settings.ui.remote.on")]);
      await rowOf(on.wrapper, "tasks").trigger("click");
      expect(on.context.navigate).toHaveBeenCalledWith({ page: "remote", child: "tasks" });
      expect(pills(rowOf(mountHub({ agentTasksOn: false }).wrapper, "tasks"))).toEqual([t("settings.ui.remote.off")]);
    });

    it("is not offered where the platform cannot start Agent tasks", () => {
      const { wrapper } = mountHub({ agentTasks: false });
      expect(wrapper.find("#remote-tasks").exists()).toBe(false);
      expect(wrapper.find('[data-testid="remote-row-tasks"]').exists()).toBe(false);
    });
  });

  describe("how a question is delivered", () => {
    it("writes the on-demand switch through the shared config and saves", async () => {
      const { wrapper, config, context } = mountHub({ autoActivation: true });
      const input = wrapper.get<HTMLInputElement>('[data-testid="auto-activation"]');
      expect(input.element.checked).toBe(true);
      await input.setValue(false);
      expect(config.value!.channels.autoActivation).toBe(false);
      expect(context.persist).toHaveBeenCalledTimes(1);
    });

    it("keeps the end-of-watch switch off its feet while the on-demand switch is off", async () => {
      const { wrapper, config } = mountHub({ autoActivation: false });
      const input = wrapper.get<HTMLInputElement>('[data-testid="auto-end-watch"]');
      expect(input.element.disabled).toBe(true);
      expect(wrapper.get("#auto-end-watch").classes()).toContain("disabled");

      config.value!.channels.autoActivation = true;
      await nextTick();
      expect(input.element.disabled).toBe(false);
      expect(wrapper.get("#auto-end-watch").classes()).not.toContain("disabled");
    });

    it("writes the end-of-watch switch through the shared config and saves", async () => {
      const { wrapper, config, context } = mountHub({ autoActivation: true, autoEndWatch: false });
      await wrapper.get('[data-testid="auto-end-watch"]').setValue(true);
      expect(config.value!.channels.autoEndWatch).toBe(true);
      expect(context.persist).toHaveBeenCalledTimes(1);
    });

    it("says what each delivery switch does in one line, with the long print behind an \"i\"", () => {
      const { wrapper } = mountHub();
      const onDemand = wrapper.get("#auto-activation");
      expect(onDemand.get(".sx-row-sub").text()).toBe(t("settings.ui.brief.autoActivation"));
      expect(onDemand.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(t("settings.channels.autoActivationDesc"));
      const endWatch = wrapper.get("#auto-end-watch");
      expect(endWatch.get(".sx-row-sub").text()).toBe(t("settings.ui.brief.autoEndWatch"));
      expect(endWatch.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(t("settings.channels.autoEndWatchDesc"));
    });

    it("explains how the delivery interacts with the daemon's lifecycle", () => {
      const { wrapper } = mountHub();
      expect(wrapper.get("#remote-delivery .sx-group-footer").text()).toBe(
        t("settings.channels.autoActivationLifecycleHint"),
      );
    });
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = mountHub({ states: { feishu: "connected" } });
    expect(wrapper.get('[data-testid="channel-state-feishu"]').text()).toBe("已连接");
    expect(wrapper.get(".sx-head-sub").text()).toBe(t("settings.ui.remote.sub"));
  });
});
