// The overview: what needs the person (each with the one action that fixes it), the four status tiles
// that open their pages, and the two quick actions. What it claims is worked out in overview.ts
// (overview.test.ts); here the page draws it and hands the actions over.
import { mount } from "@vue/test-utils";
import { nextTick, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import type { AgentId, AgentModeStatus, AppConfig, SetupStatus } from "../../../lib/types";
import type { ChannelState } from "../../setup/channelDefs";
import { config as baseConfig, status as setupStatus } from "../../setup/setup.testkit";
import { modeStatus } from "../integration.testkit";
import { AGENT_IDS, DEFAULT_LIMITS, type ImChannelId, type NavLimits } from "../nav";
import OverviewPage from "./OverviewPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
const openSetup = vi.hoisted(() => vi.fn());
const openTestPopup = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));
vi.mock("../../../lib/ipc", () => ({ openSetup, openTestPopup }));
vi.mock("../../../lib/platform", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../lib/platform")>();
  return { ...actual, primaryShortcutLabel: () => "⌘↵" };
});

interface Options {
  modes?: Partial<Record<AgentId, AgentModeStatus>>;
  states?: Partial<Record<ImChannelId, ChannelState>>;
  issues?: Partial<Record<ImChannelId, string>>;
  setup?: SetupStatus | null;
  update?: { available: boolean; latestVersion: string } | null;
  menuBarIcon?: string;
  submitKey?: "enter" | "cmdEnter";
  limits?: NavLimits;
  modeBusy?: Partial<Record<AgentId, boolean>>;
  loginItemBusy?: boolean;
}

function mountOverview(options: Options = {}) {
  const config = baseConfig({ menuBarIcon: options.menuBarIcon });
  Object.assign(config.channels, { popup: { enabled: true, rememberSize: true, width: 600, height: 700 } });
  Object.assign(config.general, {
    alwaysOnTop: true,
    quickReplies: [],
    popupSubmitKey: options.submitKey ?? "cmdEnter",
  });
  const modes = Object.fromEntries(
    AGENT_IDS.map((id) => [id, options.modes?.[id] ?? modeStatus({ mode: "none" })]),
  ) as Record<AgentId, AgentModeStatus>;
  const context = {
    config: ref<AppConfig | null>(config),
    flushSettings: vi.fn(async () => true),
    limits: ref(options.limits ?? DEFAULT_LIMITS),
    modes: ref(modes),
    modeReadError: ref<Partial<Record<AgentId, boolean>>>({}),
    modeBusy: ref<Record<string, boolean>>(options.modeBusy ?? {}),
    piVersionLoading: ref(false),
    secretsReady: ref(true),
    modeLoading: ref(new Set()),
    channelCardState: vi.fn((id: string): ChannelState => options.states?.[id as ImChannelId] ?? "unconfigured"),
    channelIssueText: vi.fn((id: string) => options.issues?.[id as ImChannelId] ?? null),
    setupState: ref<SetupStatus | null>(options.setup ?? null),
    updateInfo: ref(options.update ?? null),
    appVersion: ref("1.2.3"),
    navigate: vi.fn(),
    openTarget: vi.fn(async () => {}),
    updateAgent: vi.fn(async () => {}),
    enableLoginItem: vi.fn(async () => {}),
    loginItemBusy: ref(options.loginItemBusy ?? false),
  };
  useSettingsContext.mockReturnValue(context);
  const wrapper = mount(OverviewPage, { global: { plugins: [i18n] } });
  return { wrapper, context };
}

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});
const stale = () => modeStatus({ needsUpdate: true, hookNeedsUpdate: true });

describe("OverviewPage", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    useSettingsContext.mockReset();
    openSetup.mockReset();
    openTestPopup.mockReset();
  });

  it("is titled by its name, with no line under the title", () => {
    const { wrapper } = mountOverview();
    expect(wrapper.get("h1").text()).toBe(t("settings.ui.nav.overview"));
    expect(wrapper.find(".sx-head-sub").exists()).toBe(false);
  });

  describe("when nothing needs the person", () => {
    it("says all is good, and only that, instead of an empty list", () => {
      const { wrapper } = mountOverview();
      expect(wrapper.get('[data-testid="overview-all-good"]').text()).toBe(t("settings.ui.overview.allGood"));
      expect(wrapper.find('[data-testid="overview-pending"]').exists()).toBe(false);
    });
  });

  describe("what needs the person", () => {
    it("lists each item with its count in the title, and no all-good message", () => {
      const { wrapper } = mountOverview({
        modes: { claude: stale() },
        states: { slack: "issue" },
        issues: { slack: "bad token" },
      });
      expect(wrapper.find('[data-testid="overview-all-good"]').exists()).toBe(false);
      const group = wrapper.get('[data-testid="overview-pending"]');
      expect(group.get(".sx-group-title h2").text()).toBe(`${t("settings.ui.overview.pending")} · 2`);
      expect(group.findAll('[data-testid^="pending-"]:not([data-testid^="pending-action"])')).toHaveLength(2);
    });

    it("updates an Agent from its row, and locks the button while that Agent is being changed", async () => {
      const { wrapper, context } = mountOverview({ modes: { claude: stale() } });
      const row = wrapper.get('[data-testid="pending-agent:claude"]');
      expect(row.find('.brand-badge[data-badge="claude"]').exists()).toBe(true);
      expect(row.get(".sx-row-label").text()).toBe(t("settings.ui.overview.agentUpdate", { agent: "Claude Code" }));
      const button = wrapper.get('[data-testid="pending-action-agent:claude"]');
      expect(button.text()).toBe(t("settings.ui.overview.update"));
      expect(button.classes()).toContain("btn-primary");
      await button.trigger("click");
      expect(context.updateAgent).toHaveBeenCalledWith("claude");

      const busy = mountOverview({ modes: { claude: stale() }, modeBusy: { claude: true } });
      expect(busy.wrapper.get('[data-testid="pending-action-agent:claude"]').attributes("disabled")).toBeDefined();
    });

    it("takes the person to a channel that has a problem, with the problem under the title", async () => {
      const { wrapper, context } = mountOverview({ states: { telegram: "issue" }, issues: { telegram: "401 Unauthorized" } });
      const row = wrapper.get('[data-testid="pending-channel:telegram"]');
      expect(row.get(".sx-row-sub").text()).toBe("401 Unauthorized");
      await wrapper.get('[data-testid="pending-action-channel:telegram"]').trigger("click");
      expect(context.openTarget).toHaveBeenCalledWith({
        route: { page: "remote", child: "telegram" },
        element: "",
        action: "",
      });
    });

    it("enables the login item from its row, and locks the button meanwhile", async () => {
      const setup = setupStatus({ loginItemAvailable: true, loginItemInstalled: false });
      const { wrapper, context } = mountOverview({ menuBarIcon: "always", setup });
      const row = wrapper.get('[data-testid="pending-login-item"]');
      expect(row.find(".sx-tile").exists()).toBe(true);
      await wrapper.get('[data-testid="pending-action-login-item"]').trigger("click");
      expect(context.enableLoginItem).toHaveBeenCalledTimes(1);

      const busy = mountOverview({ menuBarIcon: "always", setup, loginItemBusy: true });
      expect(busy.wrapper.get('[data-testid="pending-action-login-item"]').attributes("disabled")).toBeDefined();
    });

    it("shows a newer app version as a look at its row in About, not as a fix", async () => {
      const { wrapper, context } = mountOverview({ update: { available: true, latestVersion: "2.0.0" } });
      const button = wrapper.get('[data-testid="pending-action-app-update"]');
      expect(button.classes()).not.toContain("btn-primary");
      expect(wrapper.get('[data-testid="pending-app-update"] .sx-row-sub').text()).toBe(
        t("settings.ui.overview.appUpdateSub", { current: "1.2.3" }),
      );
      await button.trigger("click");
      expect(context.openTarget).toHaveBeenCalledWith({
        route: { page: "about", child: "" },
        element: "manual-update",
        action: "",
      });
    });

    it("keeps its list in step with the window's state", async () => {
      const { wrapper, context } = mountOverview({ modes: { claude: stale() } });
      expect(wrapper.find('[data-testid="pending-agent:claude"]').exists()).toBe(true);
      context.modes.value.claude = modeStatus({ mode: "cli" });
      await nextTick();
      expect(wrapper.find('[data-testid="pending-agent:claude"]').exists()).toBe(false);
      expect(wrapper.find('[data-testid="overview-all-good"]').exists()).toBe(true);
    });
  });

  describe("the status tiles", () => {
    it("has one for each of the four things the app does", () => {
      const { wrapper } = mountOverview();
      const tiles = wrapper.findAll('#overview-status [data-testid^="status-"]');
      expect(tiles.map((tile) => tile.attributes("data-testid"))).toEqual([
        "status-daemon",
        "status-agents",
        "status-remote",
        "status-popup",
      ]);
    });

    it.each([
      ["daemon", { page: "general", child: "" }],
      ["agents", { page: "agents", child: "" }],
      ["remote", { page: "remote", child: "" }],
      ["popup", { page: "popup", child: "" }],
    ])("opens the %s page from its tile", async (key, route) => {
      const { wrapper, context } = mountOverview();
      await wrapper.get(`[data-testid="status-${key}"]`).trigger("click");
      expect(context.navigate).toHaveBeenCalledWith(route);
    });

    it("says what the tile is: its name, its value and a line under it", () => {
      const { wrapper } = mountOverview({ modes: { cursor: modeStatus({ mode: "cli" }) } });
      const agents = wrapper.get('[data-testid="status-agents"]');
      expect(agents.get(".sx-stat-label").text()).toBe(t("settings.ui.overview.tileAgents"));
      expect(agents.get(".sx-stat-value").text()).toBe(t("settings.ui.overview.agentsValue", { n: 1, total: 7 }));
      expect(agents.get(".sx-stat-dot").classes()).toContain("ok");
      expect(agents.get(".sx-stat-sub").text()).toBe(t("settings.ui.overview.agentsCurrent"));
    });

    it("words the submit shortcut as the popup uses it", () => {
      const cmd = mountOverview({ submitKey: "cmdEnter" });
      expect(cmd.wrapper.get('[data-testid="status-popup"] .sx-stat-sub').text()).toBe(
        t("settings.ui.overview.submitWith", { shortcut: "⌘↵" }),
      );
      const plain = mountOverview({ submitKey: "enter" });
      expect(plain.wrapper.get('[data-testid="status-popup"] .sx-stat-sub').text()).toBe(
        t("settings.ui.overview.submitWith", { shortcut: "Enter" }),
      );
    });

    it("draws each tile as a card of its own, side by side, rather than rows of one card", () => {
      const { wrapper } = mountOverview();
      const group = wrapper.get("#overview-status");
      expect(group.find(".sx-card").exists()).toBe(false);
      const stats = group.get(".sx-bare .sx-stats");
      expect(stats.findAll(".sx-stat")).toHaveLength(4);
    });

    it("leaves the Agents tile out in a window that must not touch the Agents", () => {
      const { wrapper } = mountOverview({ limits: { ...DEFAULT_LIMITS, everydayIntegrationsReadOnly: true } });
      expect(wrapper.find('[data-testid="status-agents"]').exists()).toBe(false);
      expect(wrapper.findAll('#overview-status [data-testid^="status-"]')).toHaveLength(3);
    });
  });

  describe("the quick actions", () => {
    it("keeps what the setup wizard is behind an \"i\", with no line under its name", () => {
      const { wrapper } = mountOverview();
      const row = wrapper.get('[data-testid="setup-card"]');
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-info").attributes("data-tip")).toBe(t("settings.setup.cardDesc"));
    });

    it("has the test popup as a name and a button, with no line under the name", () => {
      const { wrapper } = mountOverview();
      const row = wrapper.get('[data-testid="overview-test-popup"]').element.closest(".sx-row") as HTMLElement;
      expect(row.querySelector(".sx-row-sub")).toBeNull();
    });

    it("disables the test while local delivery is off", async () => {
      const { wrapper, context } = mountOverview();
      context.config.value!.channels.popup.enabled = false;
      await wrapper.vm.$nextTick();
      const button = wrapper.get('[data-testid="overview-test-popup"]');
      expect(button.attributes("disabled")).toBeDefined();
      expect(button.attributes("title")).toBe(t("settings.popupBehavior.testPopupDisabled"));
      await button.trigger("click");
      expect(openTestPopup).not.toHaveBeenCalled();
    });

    it("shows a test popup", async () => {
      const { wrapper } = mountOverview();
      await wrapper.get('[data-testid="overview-test-popup"]').trigger("click");
      expect(openTestPopup).toHaveBeenCalledTimes(1);
    });

    it("opens the setup wizard, with no arguments", async () => {
      const { wrapper } = mountOverview();
      const row = wrapper.get('[data-testid="setup-card"]');
      expect(row.get(".sx-row-label").text()).toBe(t("settings.setup.cardTitle"));
      await wrapper.get('[data-testid="setup-card-open"]').trigger("click");
      expect(openSetup).toHaveBeenCalledTimes(1);
      expect(openSetup).toHaveBeenCalledWith();
    });
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = mountOverview();
    expect(wrapper.get("h1").text()).toBe(t("settings.ui.nav.overview"));
    expect(wrapper.get('[data-testid="overview-all-good"]').text()).toBe(t("settings.ui.overview.allGood"));
  });
});
