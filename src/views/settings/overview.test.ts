// @vitest-environment node
// What the overview page claims: what needs the person, and the state of the four things the app does.
// The rules are pure, so they are checked here without a window; the page only draws them.
import { beforeEach, describe, expect, it } from "vitest";
import { i18n } from "../../i18n";
import type { AgentId, AgentModeStatus, AppConfig, SetupStatus } from "../../lib/types";
import type { ChannelState } from "../setup/channelDefs";
import { config as baseConfig, status as setupStatus } from "../setup/setup.testkit";
import { modeStatus } from "./integration.testkit";
import { AGENT_IDS, DEFAULT_LIMITS, IM_CHANNEL_IDS, type ImChannelId } from "./nav";
import { buildOverview, type OverviewInput, type StatusTile } from "./overview";

const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {});

function config(over: { menuBarIcon?: string; popup?: boolean; newWindowDesign?: boolean; alwaysOnTop?: boolean; replies?: string[]; ios?: boolean; tasks?: boolean; daemon?: string } = {}): AppConfig {
  const cfg = baseConfig({
    menuBarIcon: over.menuBarIcon,
    daemonLifecycle: over.daemon,
    ios: over.ios,
    agentTasks: over.tasks,
  });
  Object.assign(cfg.channels, { popup: { enabled: over.popup ?? true, rememberSize: true, width: 600, height: 700 } });
  Object.assign(cfg.general, {
    newWindowDesign: over.newWindowDesign ?? true,
    alwaysOnTop: over.alwaysOnTop ?? true,
    quickReplies: over.replies ?? [],
  });
  return cfg;
}

const allNone = () =>
  Object.fromEntries(AGENT_IDS.map((id) => [id, modeStatus({ mode: "none" })])) as Record<AgentId, AgentModeStatus>;

function input(over: Partial<OverviewInput> = {}): OverviewInput {
  return {
    t,
    config: config(),
    limits: DEFAULT_LIMITS,
    modes: allNone(),
    modeReadError: {},
    piVersionLoading: false,
    modeLoading: new Set(),
    channelState: () => "unconfigured",
    channelIssue: () => null,
    setup: null,
    update: null,
    appVersion: "1.2.3",
    submitShortcut: "⌘↵",
    ...over,
  };
}

const withStates = (states: Partial<Record<ImChannelId, ChannelState>>) => (id: ImChannelId) =>
  states[id] ?? "unconfigured";
const tile = (tiles: StatusTile[], key: StatusTile["key"]) => tiles.find((candidate) => candidate.key === key)!;
const stale = (over: Partial<AgentModeStatus> = {}) => modeStatus({ needsUpdate: true, hookNeedsUpdate: true, ...over });

describe("buildOverview", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
  });

  describe("what needs the person", () => {
    it("is nothing when everything is in order, with the four tiles in a fixed order", () => {
      const { pending, tiles } = buildOverview(input());
      expect(pending).toEqual([]);
      expect(tiles.map((candidate) => candidate.key)).toEqual(["daemon", "agents", "remote", "popup"]);
    });

    it("asks for an update of every Agent whose integration is out of date, in the sidebar's order", () => {
      const modes = allNone();
      modes.pi = stale({ mode: "cli", mcpSupported: false, runtimeArtifactKind: "extension" });
      modes.claude = stale();
      const { pending } = buildOverview(input({ modes }));
      expect(pending.map((item) => item.key)).toEqual(["agent:claude", "agent:pi"]);
      const [claude] = pending;
      expect(claude).toMatchObject({
        visual: { type: "badge", id: "claude" },
        title: t("settings.ui.overview.agentUpdate", { agent: "Claude Code" }),
        actionLabel: t("settings.ui.overview.update"),
        action: { kind: "update-agent", agent: "claude" },
        primary: true,
      });
      // The title and the button say it all; there is no line to add.
      expect(claude.sub).toBeUndefined();
    });

    it("does not guess before the Agent status is read, or in a window that must not touch the Agents", () => {
      const modes = allNone();
      modes.claude = stale();
      const loading = buildOverview(input({ modes, modeLoading: new Set(AGENT_IDS) }));
      expect(loading.pending).toEqual([]);
      expect(loading.tiles.map((candidate) => candidate.key)).toEqual(["daemon", "remote", "popup"]);

      const readOnly = buildOverview(input({ modes, limits: { ...DEFAULT_LIMITS, everydayIntegrationsReadOnly: true } }));
      expect(readOnly.pending).toEqual([]);
      expect(readOnly.tiles.map((candidate) => candidate.key)).toEqual(["daemon", "remote", "popup"]);
    });

    it("leaves an Agent whose status could not be read out of the updates", () => {
      const modes = allNone();
      modes.claude = stale();
      const { pending } = buildOverview(input({ modes, modeReadError: { claude: true } }));
      expect(pending).toEqual([]);
    });

    it("asks for a look at a channel with a problem, with the problem as the line under it", () => {
      const { pending } = buildOverview(
        input({
          channelState: withStates({ slack: "issue" }),
          channelIssue: (id) => (id === "slack" ? "⚠ Channel issue (just now): bad token" : null),
        }),
      );
      expect(pending).toHaveLength(1);
      expect(pending[0]).toMatchObject({
        key: "channel:slack",
        visual: { type: "badge", id: "slack" },
        title: t("settings.ui.overview.channelIssue", { channel: "Slack" }),
        sub: "⚠ Channel issue (just now): bad token",
        actionLabel: t("settings.ui.overview.configure"),
        action: { kind: "go", route: { page: "remote", child: "slack" } },
        primary: true,
      });
    });

    it("asks for the missing fields of a channel that is half set up", () => {
      const { pending } = buildOverview(input({ channelState: withStates({ dingding: "incomplete" }) }));
      expect(pending).toHaveLength(1);
      expect(pending[0]).toMatchObject({
        key: "channel:dingding",
        title: t("settings.ui.overview.channelIncomplete", { channel: "DingTalk" }),
        action: { kind: "go", route: { page: "remote", child: "dingding" } },
      });
      expect(pending[0].sub).toBeUndefined();
    });

    it.each<ChannelState>(["unconfigured", "configuredOff", "ready", "connected"])(
      "says nothing of a channel that is %s",
      (state) => {
        const { pending } = buildOverview(input({ channelState: () => state }));
        expect(pending).toEqual([]);
      },
    );

    it("lists the channels in the sidebar's order", () => {
      const { pending } = buildOverview(
        input({ channelState: withStates({ slack: "issue", feishu: "incomplete", telegram: "issue" }) }),
      );
      expect(pending.map((item) => item.key)).toEqual(["channel:feishu", "channel:telegram", "channel:slack"]);
      expect(IM_CHANNEL_IDS.slice(0, 2)).toEqual(["feishu", "telegram"]);
    });

    describe("the login item", () => {
      const missing: SetupStatus = setupStatus({ loginItemAvailable: true, loginItemInstalled: false });

      it("is asked for when the menu-bar icon must always be there and nothing restarts it", () => {
        const { pending } = buildOverview(input({ config: config({ menuBarIcon: "always" }), setup: missing }));
        expect(pending).toHaveLength(1);
        expect(pending[0]).toMatchObject({
          key: "login-item",
          visual: { type: "tile", page: "general" },
          title: t("settings.menuBar.loginItemMissing"),
          actionLabel: t("settings.menuBar.loginItemEnable"),
          action: { kind: "enable-login-item" },
          primary: true,
        });
      });

      it.each([
        ["the icon is not always shown", config({ menuBarIcon: "active" }), missing],
        ["the item is installed", config({ menuBarIcon: "always" }), setupStatus({ loginItemAvailable: true, loginItemInstalled: true })],
        ["the platform has no login item", config({ menuBarIcon: "always" }), setupStatus({ loginItemAvailable: false, loginItemInstalled: false })],
        ["the setup state is not known yet", config({ menuBarIcon: "always" }), null],
      ])("is not asked for when %s", (_why, cfg, setup) => {
        expect(buildOverview(input({ config: cfg, setup })).pending).toEqual([]);
      });
    });

    describe("the app update", () => {
      it("is offered as a look, not as a fix, and opens the manual update row of About", () => {
        const { pending } = buildOverview(input({ update: { available: true, latestVersion: "2.0.0" } }));
        expect(pending).toHaveLength(1);
        expect(pending[0]).toMatchObject({
          key: "app-update",
          visual: { type: "tile", page: "about" },
          title: t("settings.ui.overview.appUpdate", { version: "2.0.0" }),
          sub: t("settings.ui.overview.appUpdateSub", { current: "1.2.3" }),
          actionLabel: t("settings.ui.overview.view"),
          action: { kind: "go", route: { page: "about", child: "" }, element: "manual-update" },
          primary: false,
        });
      });

      it("shows a dash while the current version is not known", () => {
        const { pending } = buildOverview(input({ update: { available: true, latestVersion: "2.0.0" }, appVersion: "" }));
        expect(pending[0].sub).toBe(t("settings.ui.overview.appUpdateSub", { current: "—" }));
      });

      it("says nothing when there is no newer version", () => {
        expect(buildOverview(input({ update: { available: false, latestVersion: "1.2.3" } })).pending).toEqual([]);
      });
    });

    it("lists Agents first, then channels, the login item and the app update last", () => {
      const modes = allNone();
      modes.cursor = stale();
      const { pending } = buildOverview(
        input({
          modes,
          config: config({ menuBarIcon: "always" }),
          channelState: withStates({ telegram: "issue" }),
          setup: setupStatus({ loginItemAvailable: true, loginItemInstalled: false }),
          update: { available: true, latestVersion: "2.0.0" },
        }),
      );
      expect(pending.map((item) => item.key)).toEqual(["agent:cursor", "channel:telegram", "login-item", "app-update"]);
    });

    it("words the items in Chinese when the interface is Chinese", () => {
      i18n.global.locale.value = "zh";
      const { pending } = buildOverview(input({ channelState: withStates({ slack: "incomplete" }) }));
      expect(pending[0].title).toBe(t("settings.ui.overview.channelIncomplete", { channel: t("settings.channels.slackTitle") }));
      expect(pending[0].title).not.toContain("is not fully set up");
    });
  });

  describe("the tiles", () => {
    it("tells the daemon's lifecycle and the menu-bar icon", () => {
      const activity = tile(buildOverview(input({ config: config({ daemon: "activity", menuBarIcon: "active" }) })).tiles, "daemon");
      expect(activity).toMatchObject({
        route: { page: "general", child: "" },
        label: t("settings.ui.overview.tileDaemon"),
        value: t("settings.experimental.daemonLifecycleActivity"),
        tone: "ok",
        sub: t("settings.ui.overview.daemonSub", { icon: t("settings.menuBar.active") }),
      });
      const keepalive = tile(buildOverview(input({ config: config({ daemon: "keepalive", menuBarIcon: "always" }) })).tiles, "daemon");
      expect(keepalive.value).toBe(t("settings.experimental.daemonLifecycleKeepalive"));
      expect(keepalive.sub).toBe(t("settings.ui.overview.daemonSub", { icon: t("settings.menuBar.always") }));
    });

    describe("Agents", () => {
      it("is muted with nothing integrated", () => {
        const agents = tile(buildOverview(input()).tiles, "agents");
        expect(agents).toMatchObject({
          route: { page: "agents", child: "" },
          value: t("settings.ui.overview.agentsValue", { n: 0, total: AGENT_IDS.length }),
          tone: "muted",
          sub: t("settings.ui.overview.agentsCurrent"),
        });
      });

      it("counts the integrated Agents, and is fine while they are current", () => {
        const modes = allNone();
        modes.cursor = modeStatus({ mode: "cli" });
        modes.codex = modeStatus({ mode: "mcp" });
        const agents = tile(buildOverview(input({ modes })).tiles, "agents");
        expect(agents.value).toBe(t("settings.ui.overview.agentsValue", { n: 2, total: AGENT_IDS.length }));
        expect(agents.tone).toBe("ok");
        expect(agents.sub).toBe(t("settings.ui.overview.agentsCurrent"));
      });

      it("warns, and counts them, when some need an update", () => {
        const modes = allNone();
        modes.cursor = stale();
        modes.claude = stale();
        const agents = tile(buildOverview(input({ modes })).tiles, "agents");
        expect(agents.tone).toBe("warn");
        expect(agents.sub).toBe(t("settings.ui.overview.agentsUpdates", { n: 2 }));
      });
    });

    describe("Remote control", () => {
      it("is muted when nothing remote is on", () => {
        const remote = tile(buildOverview(input()).tiles, "remote");
        expect(remote).toMatchObject({
          route: { page: "remote", child: "" },
          value: t("settings.ui.overview.remoteOff"),
          tone: "muted",
        });
        expect(remote.sub).toBe(`${t("settings.ui.overview.imNone")} · ${t("settings.ui.overview.tasksOff")}`);
      });

      it("is on with the phone app, whatever the IM channels do", () => {
        const remote = tile(buildOverview(input({ config: config({ ios: true }) })).tiles, "remote");
        expect(remote.value).toBe(t("settings.ui.overview.remoteOn"));
        expect(remote.tone).toBe("ok");
      });

      it("counts the IM channels that are ready or connected, and turns fine with one", () => {
        const remote = tile(
          buildOverview(input({ channelState: withStates({ feishu: "connected", slack: "ready", telegram: "issue", dingding: "incomplete" }) })).tiles,
          "remote",
        );
        expect(remote.tone).toBe("ok");
        expect(remote.value).toBe(t("settings.ui.overview.remoteOff"));
        expect(remote.sub.startsWith(t("settings.ui.overview.imCount", { n: 2 }))).toBe(true);
      });

      it("tells whether Agent tasks are allowed, and leaves it out where the platform cannot start any", () => {
        const on = tile(buildOverview(input({ config: config({ tasks: true }) })).tiles, "remote");
        expect(on.sub.endsWith(t("settings.ui.overview.tasksOn"))).toBe(true);
        const none = tile(
          buildOverview(input({ limits: { ...DEFAULT_LIMITS, supportsAgentTasks: false } })).tiles,
          "remote",
        );
        expect(none.sub).toBe(t("settings.ui.overview.imNone"));
      });
    });

    describe("Question window", () => {
      it("is off, with questions going to the remote channels only", () => {
        const popup = tile(buildOverview(input({ config: config({ popup: false }) })).tiles, "popup");
        expect(popup).toMatchObject({
          route: { page: "popup", child: "" },
          value: t("settings.ui.overview.popupOff"),
          tone: "muted",
          sub: t("settings.ui.overview.popupOffSub"),
        });
      });

      it.each([
        ["en", "New window design", "Classic popup · Always on top", "Classic popup"],
        ["zh", "新窗口设计", "经典弹窗 · 置顶", "经典弹窗"],
      ] as const)("only reports the Classic pin in Classic mode (%s)", (locale, current, pinned, unpinned) => {
        i18n.global.locale.value = locale;
        const design = tile(buildOverview(input({ config: config({ alwaysOnTop: true }) })).tiles, "popup");
        expect(design.value).toBe(current);
        const top = tile(buildOverview(input({ config: config({ newWindowDesign: false, alwaysOnTop: true }) })).tiles, "popup");
        expect(top.value).toBe(pinned);
        expect(top.tone).toBe("ok");
        expect(top.sub).toBe(t("settings.ui.overview.submitWith", { shortcut: "⌘↵" }));
        const normal = tile(buildOverview(input({ config: config({ newWindowDesign: false, alwaysOnTop: false }), submitShortcut: "Enter" })).tiles, "popup");
        expect(normal.value).toBe(unpinned);
        expect(normal.sub).toBe(t("settings.ui.overview.submitWith", { shortcut: "Enter" }));
      });

      it("counts the quick replies, when there are any", () => {
        const some = tile(buildOverview(input({ config: config({ replies: ["Yes", "No", "Later"] }) })).tiles, "popup");
        expect(some.sub).toBe(
          `${t("settings.ui.overview.submitWith", { shortcut: "⌘↵" })} · ${t("settings.ui.overview.repliesCount", { n: 3 })}`,
        );
        const none = tile(buildOverview(input()).tiles, "popup");
        expect(none.sub).not.toContain(t("settings.ui.overview.repliesCount", { n: 0 }));
      });
    });
  });
});
