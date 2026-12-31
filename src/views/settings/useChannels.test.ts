// The state a channel's status pill shows on the remote-control pages and the overview, and the poll
// that feeds it (docs/specs/settings-agents-channels-cards.md).
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { defineComponent, h, ref, type Ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { AppConfig, ChannelIssue, SecretsPresent } from "../../lib/types";
import { config, secrets } from "../setup/setup.testkit";
import type { SettingsCore } from "./context";
import { useChannels } from "./useChannels";

const ipc = vi.hoisted(() => ({
  settingsChannelHealth: vi.fn(),
  setupChannelStatus: vi.fn(),
}));

vi.mock("../../lib/ipc", () => ipc);

describe("channelCardState", () => {
  let wrapper: VueWrapper | undefined;
  let api!: ReturnType<typeof useChannels>;
  let cfg: Ref<AppConfig | null>;
  let present: Ref<SecretsPresent>;
  let watching: Ref<boolean>;

  async function mountIt() {
    const core: SettingsCore = {
      config: cfg,
      everydayIntegrationsReadOnly: ref(false),
      secretsReady: ref(true),
      secretsPresent: present,
      persist: vi.fn(async () => {}),
      persistWith: vi.fn(async () => {}),
    };
    wrapper = mount(
      defineComponent({
        setup() {
          api = useChannels(core, watching, ipc.settingsChannelHealth);
          return () => h("div");
        },
      }),
      { global: { plugins: [i18n] } },
    );
    await flushPromises();
  }

  it("steps legacy dimensions up from the displayed minimums on the first click", async () => {
    Object.assign(cfg.value!.channels, { popup: { width: 360, height: 360 } });
    await mountIt();
    api.stepWidth(20);
    api.stepHeight(20);
    expect(cfg.value!.channels.popup).toMatchObject({ width: 440, height: 500 });
  });

  it("clamps the saved popup dimensions when one step crosses the minimum", async () => {
    Object.assign(cfg.value!.channels, { popup: { width: 430, height: 490 } });
    await mountIt();
    api.stepWidth(-20);
    api.stepHeight(-20);
    expect(cfg.value!.channels.popup).toMatchObject({ width: 420, height: 480 });
  });

  /** A Feishu card with every required field typed in. */
  function fillFeishu(enabled: boolean) {
    const feishu = cfg.value!.channels.feishu;
    feishu.enabled = enabled;
    feishu.appId = "cli_x";
    feishu.appSecret = "secret";
    feishu.openId = "ou_x";
  }

  function health(connected: string[] | null, issues: ChannelIssue[] = []) {
    ipc.settingsChannelHealth.mockResolvedValue({ connected, issues });
  }

  beforeEach(() => {
    vi.resetAllMocks();
    i18n.global.locale.value = "en";
    cfg = ref<AppConfig | null>(config());
    present = ref(secrets());
    watching = ref(true);
    health([]);
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
    vi.useRealTimers();
  });

  it("reads Not set up while the switch is off and nothing is filled in", async () => {
    await mountIt();
    for (const id of ["feishu", "telegram", "dingding", "slack"] as const) {
      expect(api.channelCardState(id), id).toBe("unconfigured");
    }
  });

  it("reads Off for a channel that is filled in but switched off", async () => {
    fillFeishu(false);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("configuredOff");
  });

  it("reads Incomplete for a switched-on channel with a required field missing", async () => {
    cfg.value!.channels.feishu.enabled = true;
    cfg.value!.channels.feishu.appId = "cli_x";
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("incomplete");
  });

  it("counts a stored secret as a filled field", async () => {
    cfg.value!.channels.telegram.enabled = true;
    cfg.value!.channels.telegram.chatId = "42";
    present.value = secrets({ telegramToken: true });
    await mountIt();
    expect(api.channelCardState("telegram")).toBe("ready");
  });

  it("reads Enabled while no daemon answers, not Connected", async () => {
    fillFeishu(true);
    health(null);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("ready");
  });

  it("reads Connected once the daemon holds the connection", async () => {
    fillFeishu(true);
    health(["feishu"]);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("connected");
    // The connection of one channel says nothing about another.
    expect(api.channelCardState("slack")).toBe("unconfigured");
  });

  it("drops back to Off the moment the switch goes off, without waiting for the next poll", async () => {
    fillFeishu(true);
    health(["feishu"]);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("connected");
    cfg.value!.channels.feishu.enabled = false;
    expect(api.channelCardState("feishu")).toBe("configuredOff");
  });

  it("reads Problem when the daemon reports an unrecovered error", async () => {
    fillFeishu(true);
    health(["feishu"], [{ channel: "feishu", message: "invalid app secret", atMs: Date.now() }]);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("issue");
    expect(api.channelIssueText("feishu")).toContain("invalid app secret");
  });

  it("does not show an old error on a channel that is switched off", async () => {
    fillFeishu(false);
    health([], [{ channel: "feishu", message: "invalid app secret", atMs: Date.now() }]);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("configuredOff");
  });

  it("still uses local completeness when the daemon cannot be reached", async () => {
    fillFeishu(true);
    ipc.settingsChannelHealth.mockRejectedValue(new Error("daemon unreachable"));
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("ready");
  });

  it("is Not set up before the settings have loaded", async () => {
    cfg.value = null;
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("unconfigured");
  });

  it("polls one daemon snapshot only while visible, without any Setup lookups", async () => {
    vi.useFakeTimers();
    watching.value = false;
    await mountIt();
    expect(ipc.settingsChannelHealth).not.toHaveBeenCalled();
    expect(ipc.setupChannelStatus).not.toHaveBeenCalled();

    watching.value = true;
    await flushPromises();
    expect(ipc.settingsChannelHealth).toHaveBeenCalledTimes(1);
    expect(ipc.setupChannelStatus).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(10_000);
    expect(ipc.settingsChannelHealth).toHaveBeenCalledTimes(2);
    expect(ipc.setupChannelStatus).not.toHaveBeenCalled();

    watching.value = false;
    await flushPromises();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(ipc.settingsChannelHealth).toHaveBeenCalledTimes(2);
    expect(ipc.setupChannelStatus).not.toHaveBeenCalled();
  });

  it("picks up a connection that comes up between two polls", async () => {
    vi.useFakeTimers();
    fillFeishu(true);
    health(null);
    await mountIt();
    expect(api.channelCardState("feishu")).toBe("ready");

    health(["feishu"]);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(api.channelCardState("feishu")).toBe("connected");
  });
});
