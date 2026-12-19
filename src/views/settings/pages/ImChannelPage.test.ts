// One IM channel's page (Feishu, Telegram, DingTalk, Slack): the head with its state, the switch that
// still writes through the shared config and saves, the credentials with the connection test and the
// ID auto-detect, the options only some channels have, and the way to the Agent tasks page.
import { mount, type VueWrapper } from "@vue/test-utils";
import { nextTick, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import type { AppConfig, SecretsPresent } from "../../../lib/types";
import type { ChannelState } from "../../setup/channelDefs";
import { config as baseConfig, secrets } from "../../setup/setup.testkit";
import type { ImChannelId } from "../nav";
import ImChannelPage from "./ImChannelPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));

interface Options {
  enabled?: boolean;
  state?: ChannelState;
  issue?: string | null;
  secrets?: Partial<SecretsPresent>;
  /** The platform can start Agent tasks from the phone or IM (the link row is shown only then). */
  agentTasks?: boolean;
  agentTasksOn?: boolean;
}

/** The state of one channel's connection test and ID detection. */
function testState() {
  return { testing: ref(false), message: ref(""), error: ref(false), run: vi.fn() };
}
function detectState() {
  return { detecting: ref(false), code: ref(""), run: vi.fn() };
}

function mountChannel(id: ImChannelId, options: Options = {}) {
  const config = ref<AppConfig | null>(baseConfig());
  // The optional fields a saved config may lack, as the backend always sends them.
  Object.assign(config.value!.channels.dingding, {
    cardTemplateId: "",
    permissionConfirmCardTemplateId: "",
    inlineSmallText: false,
    convertTextToDocx: false,
  });
  Object.assign(config.value!.channels.feishu, { baseUrl: "" });
  config.value!.channels[id].enabled = options.enabled ?? true;
  config.value!.agentTasks.enabled = options.agentTasksOn ?? false;
  const telegram = testState();
  const dingtalk = { ...testState(), ...detectState() };
  const feishu = { ...testState(), ...detectState() };
  const slack = { ...testState(), ...detectState() };
  const context = {
    config,
    route: ref({ page: "remote", child: id as string }),
    navigate: vi.fn(),
    persist: vi.fn(async () => {}),
    secretsReady: ref(true),
    secretsPresent: ref(secrets(options.secrets)),
    SECRET_PLACEHOLDER: "••••••••",
    clearSecret: vi.fn(),
    channelIssueText: vi.fn(() => options.issue ?? null),
    channelCardState: vi.fn((): ChannelState => options.state ?? "unconfigured"),
    openChannelGuide: vi.fn(),
    cancelDetect: vi.fn(),
    supportsAgentTasks: options.agentTasks ?? true,
    taskReadiness: ref([]),
    telegramTesting: telegram.testing,
    telegramMessage: telegram.message,
    telegramError: telegram.error,
    runTelegramTest: telegram.run,
    dingtalkTesting: dingtalk.testing,
    dingtalkDetecting: dingtalk.detecting,
    dingtalkDetectCode: dingtalk.code,
    dingtalkMessage: dingtalk.message,
    dingtalkError: dingtalk.error,
    runDingtalkTest: dingtalk.run,
    runDingtalkDetect: vi.fn(),
    feishuTesting: feishu.testing,
    feishuDetecting: feishu.detecting,
    feishuDetectCode: feishu.code,
    feishuMessage: feishu.message,
    feishuError: feishu.error,
    runFeishuTest: feishu.run,
    runFeishuDetect: vi.fn(),
    slackTesting: slack.testing,
    slackDetecting: slack.detecting,
    slackDetectCode: slack.code,
    slackMessage: slack.message,
    slackError: slack.error,
    runSlackTest: slack.run,
    runSlackDetect: vi.fn(),
    telegram,
    dingtalk,
    feishu,
    slack,
  };
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(ImChannelPage, { global: { plugins: [i18n] } });
  return { wrapper, context, config };
}

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});
const field = (wrapper: VueWrapper, labelKey: string) =>
  wrapper.get<HTMLInputElement>(`input[aria-label="${t(labelKey)}"]`);
const buttonNamed = (wrapper: VueWrapper, text: string) =>
  wrapper.findAll("button").find((button) => button.text() === text);

const NAMES: Record<ImChannelId, string> = {
  feishu: "Feishu",
  telegram: "Telegram",
  dingding: "DingTalk",
  slack: "Slack",
};
const IM_CHANNELS = Object.keys(NAMES) as ImChannelId[];

describe("ImChannelPage", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
  });

  describe("the head", () => {
    it.each(IM_CHANNELS)("shows %s's mark and name", (id) => {
      const { wrapper } = mountChannel(id);
      expect(wrapper.find(`.sx-head .brand-badge[data-badge="${id}"]`).exists()).toBe(true);
      expect(wrapper.get("h1").text()).toBe(NAMES[id]);
    });

    it.each<[ChannelState, string, string]>([
      ["unconfigured", "Not set up", "muted"],
      ["configuredOff", "Off", "muted"],
      ["incomplete", "Incomplete", "warn"],
      ["ready", "Enabled", "ok"],
      ["connected", "Connected", "ok"],
      ["issue", "Problem", "warn"],
    ])("tags the %s state as %s in the %s tone", (state, label, tone) => {
      const { wrapper, context } = mountChannel("feishu", { state });
      const tag = wrapper.get('[data-testid="channel-state-feishu"]');
      expect(tag.text()).toBe(label);
      expect(tag.classes()).toContain(tone);
      expect(context.channelCardState).toHaveBeenCalledWith("feishu");
    });

    it("speaks the interface language in its tag", () => {
      i18n.global.locale.value = "zh";
      const { wrapper } = mountChannel("feishu", { state: "connected" });
      expect(wrapper.get('[data-testid="channel-state-feishu"]').text()).toBe("已连接");
    });

    it("opens the guide of its own channel", async () => {
      const { wrapper, context } = mountChannel("telegram");
      await wrapper.get('[data-testid="channel-guide"]').trigger("click");
      expect(context.openChannelGuide).toHaveBeenCalledWith("telegram");
    });
  });

  describe("the channel's last fault", () => {
    it("is a banner above the switch while the daemon has not seen it recover", () => {
      const { wrapper } = mountChannel("slack", { issue: "⚠ Channel issue (just now): bad token" });
      const banner = wrapper.get('[data-testid="channel-issue"]');
      expect(banner.text()).toContain("bad token");
      expect(banner.classes()).toContain("warn");
      expect(banner.element.nextElementSibling?.id).toBe("channel-slack");
    });

    it("is not there when there is none", () => {
      expect(mountChannel("slack").wrapper.find('[data-testid="channel-issue"]').exists()).toBe(false);
    });
  });

  describe("the switch", () => {
    it("writes through the shared config and saves, opening the credentials and closing them again", async () => {
      const { wrapper, config, context } = mountChannel("telegram", { enabled: false });
      expect(wrapper.find(`input[aria-label="${t("settings.channels.botToken")}"]`).exists()).toBe(false);
      expect(wrapper.findAll(".sx-group")).toHaveLength(2); // the switch, and the way to Agent tasks

      await wrapper.get('[data-testid="channel-toggle-telegram"]').setValue(true);
      expect(config.value!.channels.telegram.enabled).toBe(true);
      expect(context.persist).toHaveBeenCalledTimes(1);
      expect(wrapper.find(`input[aria-label="${t("settings.channels.botToken")}"]`).exists()).toBe(true);

      await wrapper.get('[data-testid="channel-toggle-telegram"]').setValue(false);
      expect(config.value!.channels.telegram.enabled).toBe(false);
      expect(context.persist).toHaveBeenCalledTimes(2);
      expect(wrapper.find(`input[aria-label="${t("settings.channels.botToken")}"]`).exists()).toBe(false);
    });

    it("is named after the channel, and the row says what it switches on", () => {
      const { wrapper } = mountChannel("slack");
      expect(wrapper.get('[data-testid="channel-toggle-slack"]').attributes("aria-label")).toBe("Slack");
      expect(wrapper.get("#channel-slack .sx-row-label").text()).toBe(t("settings.ui.im.enable", { name: "Slack" }));
    });

    it("keeps the anchor of the channel's group for a jump", () => {
      for (const id of IM_CHANNELS) expect(mountChannel(id).wrapper.find(`#channel-${id}`).exists(), id).toBe(true);
    });
  });

  describe("Telegram", () => {
    it("takes the bot token and the chat, saving each when it is changed", async () => {
      const { wrapper, config, context } = mountChannel("telegram");
      const token = field(wrapper, "settings.channels.botToken");
      expect(token.element.type).toBe("password");
      // Typing writes the shared config; the save waits for the change to be committed.
      token.element.value = "123:abc";
      await token.trigger("input");
      expect(config.value!.channels.telegram.botToken).toBe("123:abc");
      expect(context.persist).not.toHaveBeenCalled();
      await token.trigger("change");
      expect(context.persist).toHaveBeenCalledTimes(1);

      await field(wrapper, "settings.channels.chatId").setValue("42");
      expect(config.value!.channels.telegram.chatId).toBe("42");
      expect(context.persist).toHaveBeenCalledTimes(2);
    });

    it("shows that a token is saved, and offers to clear it only then", async () => {
      const none = mountChannel("telegram");
      expect(buttonNamed(none.wrapper, t("settings.channels.clearSecret"))).toBeUndefined();
      expect(field(none.wrapper, "settings.channels.botToken").element.placeholder).toBe("");

      const saved = mountChannel("telegram", { secrets: { telegramToken: true } });
      expect(field(saved.wrapper, "settings.channels.botToken").element.placeholder).toBe("••••••••");
      await buttonNamed(saved.wrapper, t("settings.channels.clearSecret"))!.trigger("click");
      expect(saved.context.clearSecret).toHaveBeenCalledWith("telegram");
    });

    it("tests the connection, and shows the outcome in the colour of its verdict", async () => {
      const { wrapper, context } = mountChannel("telegram");
      await buttonNamed(wrapper, t("settings.channels.testConnection"))!.trigger("click");
      expect(context.telegram.run).toHaveBeenCalledTimes(1);

      context.telegram.message.value = "Connected as @bot";
      await nextTick();
      expect(wrapper.get(".sx-sub-ok").text()).toBe("Connected as @bot");
      context.telegram.error.value = true;
      context.telegram.message.value = "401 Unauthorized";
      await nextTick();
      expect(wrapper.get(".sx-sub-err").text()).toBe("401 Unauthorized");
    });

    it("locks the test while it runs", async () => {
      const { wrapper, context } = mountChannel("telegram");
      context.telegram.testing.value = true;
      await nextTick();
      const running = buttonNamed(wrapper, t("settings.channels.testing"))!;
      expect(running.attributes("disabled")).toBeDefined();
    });

    it("has the API base URL among the options", async () => {
      const { wrapper, config } = mountChannel("telegram");
      await field(wrapper, "settings.channels.apiBaseUrl").setValue("https://tg.example");
      expect(config.value!.channels.telegram.apiBaseUrl).toBe("https://tg.example");
    });
  });

  describe("Feishu", () => {
    it("takes the app and the person's ID, which it can detect", async () => {
      const { wrapper, config, context } = mountChannel("feishu");
      await field(wrapper, "settings.channels.appId").setValue("cli_a1");
      expect(config.value!.channels.feishu.appId).toBe("cli_a1");
      expect(field(wrapper, "settings.channels.appSecret").element.type).toBe("password");

      await buttonNamed(wrapper, t("settings.channels.autoDetect"))!.trigger("click");
      expect(context.runFeishuDetect).toHaveBeenCalledTimes(1);
    });

    it("says what to send to the bot while it detects, and lets the person cancel", async () => {
      const { wrapper, context } = mountChannel("feishu");
      expect(buttonNamed(wrapper, t("settings.channels.detectCancel"))).toBeUndefined();
      context.feishu.detecting.value = true;
      context.feishu.code.value = "483920";
      await nextTick();
      expect(wrapper.text()).toContain("483920");
      expect(buttonNamed(wrapper, t("settings.channels.detecting"))!.attributes("disabled")).toBeDefined();
      await buttonNamed(wrapper, t("settings.channels.detectCancel"))!.trigger("click");
      expect(context.cancelDetect).toHaveBeenCalledTimes(1);
    });

    it("tests the connection", async () => {
      const { wrapper, context } = mountChannel("feishu");
      await buttonNamed(wrapper, t("settings.channels.testConnection"))!.trigger("click");
      expect(context.feishu.run).toHaveBeenCalledTimes(1);
    });

    it("clears a saved app secret", async () => {
      const { wrapper, context } = mountChannel("feishu", { secrets: { feishuSecret: true } });
      await buttonNamed(wrapper, t("settings.channels.clearSecret"))!.trigger("click");
      expect(context.clearSecret).toHaveBeenCalledWith("feishu");
    });
  });

  describe("DingTalk", () => {
    it("takes the app, its secret and the person's ID, which it can detect", async () => {
      const { wrapper, config, context } = mountChannel("dingding", { secrets: { dingdingSecret: true } });
      await field(wrapper, "settings.channels.clientId").setValue("ding_1");
      expect(config.value!.channels.dingding.clientId).toBe("ding_1");
      expect(field(wrapper, "settings.channels.clientSecret").element.placeholder).toBe("••••••••");
      await buttonNamed(wrapper, t("settings.channels.clearSecret"))!.trigger("click");
      expect(context.clearSecret).toHaveBeenCalledWith("dingding");
      await buttonNamed(wrapper, t("settings.channels.autoDetect"))!.trigger("click");
      expect(context.runDingtalkDetect).toHaveBeenCalledTimes(1);
      await buttonNamed(wrapper, t("settings.channels.testConnection"))!.trigger("click");
      expect(context.dingtalk.run).toHaveBeenCalledTimes(1);
    });

    it("has its card templates and two switches among the options, each saved when changed", async () => {
      const { wrapper, config, context } = mountChannel("dingding");
      await field(wrapper, "settings.channels.cardTemplateId").setValue("tpl.schema");
      expect(config.value!.channels.dingding.cardTemplateId).toBe("tpl.schema");
      field(wrapper, "settings.channels.permissionCardTemplateId");

      const rows = wrapper.findAll(".sx-row");
      const switchOf = (key: string) =>
        rows.find((row) => row.find(".sx-row-label").exists() && row.get(".sx-row-label").text() === t(key))!.get("input");
      await switchOf("settings.channels.inlineSmallText").setValue(true);
      expect(config.value!.channels.dingding.inlineSmallText).toBe(true);
      await switchOf("settings.channels.convertTextToDocx").setValue(true);
      expect(config.value!.channels.dingding.convertTextToDocx).toBe(true);
      // The template field above, and both switches.
      expect(context.persist).toHaveBeenCalledTimes(3);
    });
  });

  describe("Slack", () => {
    it("takes the two tokens and the person's ID, and clears each saved token on its own", async () => {
      const { wrapper, config, context } = mountChannel("slack", {
        secrets: { slackBotToken: true, slackAppToken: true },
      });
      expect(field(wrapper, "settings.channels.slackBotToken").element.placeholder).toBe("••••••••");
      expect(field(wrapper, "settings.channels.slackAppToken").element.placeholder).toBe("••••••••");
      const clears = wrapper.findAll("button").filter((button) => button.text() === t("settings.channels.clearSecret"));
      expect(clears).toHaveLength(2);
      await clears[0].trigger("click");
      await clears[1].trigger("click");
      expect(context.clearSecret.mock.calls).toEqual([["slackBot"], ["slackApp"]]);

      await field(wrapper, "settings.channels.slackUserId").setValue("U123");
      expect(config.value!.channels.slack.userId).toBe("U123");
      await buttonNamed(wrapper, t("settings.channels.autoDetect"))!.trigger("click");
      expect(context.runSlackDetect).toHaveBeenCalledTimes(1);
    });

    it("shows a hint for an unsaved token, in the shape of the platform's token", () => {
      const { wrapper } = mountChannel("slack");
      expect(field(wrapper, "settings.channels.slackBotToken").element.placeholder).toBe("xoxb-…");
      expect(field(wrapper, "settings.channels.slackAppToken").element.placeholder).toBe("xapp-…");
    });
  });

  describe("the way to Agent tasks", () => {
    it("ends the page, says whether tasks are allowed, and opens their page", async () => {
      const { wrapper, context } = mountChannel("slack", { agentTasksOn: true });
      const row = wrapper.get('[data-testid="agent-tasks-row"]');
      expect(row.get(".sx-pill").text()).toBe(t("settings.ui.remote.on"));
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      const groups = wrapper.findAll(".sx-group");
      expect(groups[groups.length - 1].element.contains(row.element)).toBe(true);
      await row.trigger("click");
      expect(context.navigate).toHaveBeenCalledWith({ page: "remote", child: "tasks" });
    });

    it("says tasks are not allowed yet when they are not, with the state alone", () => {
      const { wrapper } = mountChannel("slack", { agentTasksOn: false });
      const row = wrapper.get('[data-testid="agent-tasks-row"]');
      expect(row.get(".sx-pill").text()).toBe(t("settings.ui.remote.off"));
      expect(row.find(".sx-row-sub").exists()).toBe(false);
    });

    it("is there while the channel is off too, and not where the platform cannot start Agent tasks", () => {
      expect(mountChannel("slack", { enabled: false }).wrapper.find('[data-testid="agent-tasks-row"]').exists()).toBe(true);
      expect(mountChannel("slack", { agentTasks: false }).wrapper.find('[data-testid="agent-tasks-row"]').exists()).toBe(false);
    });
  });
});
