// The overview page, as data: what needs the user ("pending") and the state of the four things the
// app does ("status"). Pure rules over the window's state, so what the overview claims can be tested
// without rendering it, and it never disagrees with the sidebar (both read the same verdicts).
import type { AgentId, AgentModeStatus, AppConfig, SetupStatus } from "../../lib/types";
import { channelTone, type ChannelState } from "../setup/channelDefs";
import {
  AGENT_IDS,
  IM_CHANNEL_IDS,
  type ImChannelId,
  type NavLimits,
  type Page,
  type SettingsRoute,
} from "./nav";
import { AGENT_TITLES, routeLabel, type Translate } from "./navLabels";
import { agentsToUpdate } from "./navStatus";

export type PendingAction =
  | { kind: "update-agent"; agent: AgentId }
  | { kind: "go"; route: SettingsRoute; element?: string }
  | { kind: "enable-login-item" };

export interface PendingItem {
  /** Stable across refreshes, so a list that changes under the cursor keeps the rows it still has. */
  key: string;
  /** What stands at the left of the row: a brand badge, or the tile of a settings page. */
  visual: { type: "badge"; id: string } | { type: "tile"; page: Page };
  title: string;
  /** Only what the title cannot say: the error to fix, the version at hand. */
  sub?: string;
  actionLabel: string;
  action: PendingAction;
  /** The fix is one click (update, configure) rather than a look (view). */
  primary: boolean;
}

export interface StatusTile {
  key: "daemon" | "agents" | "remote" | "popup";
  route: SettingsRoute;
  label: string;
  value: string;
  tone: "ok" | "warn" | "muted" | null;
  sub: string;
}

export interface OverviewInput {
  t: Translate;
  config: AppConfig;
  limits: NavLimits;
  modes: Record<AgentId, AgentModeStatus>;
  modeReadError: Partial<Record<AgentId, boolean>>;
  piVersionLoading: boolean;
  modeLoading: ReadonlySet<AgentId>;
  channelState: (id: ImChannelId) => ChannelState | null;
  /** The channel's last unrecovered error, worded for the row (null when it has none). */
  channelIssue: (id: ImChannelId) => string | null;
  setup: SetupStatus | null;
  update: { available: boolean; latestVersion: string } | null;
  appVersion: string;
  /** The label of the submit shortcut as the popup uses it (`⌘↵`, `Ctrl+Enter`, `Enter`). */
  submitShortcut: string;
}

export interface Overview {
  pending: PendingItem[];
  tiles: StatusTile[];
}

const CHANNEL_ORDER: readonly ImChannelId[] = IM_CHANNEL_IDS;

export function buildOverview(input: OverviewInput): Overview {
  const { t, config } = input;
  const agentsShown = !input.limits.everydayIntegrationsReadOnly;
  const toUpdate = agentsShown ? agentsToUpdate(input) : [];
  const pending: PendingItem[] = [];

  for (const agent of toUpdate) {
    pending.push({
      key: `agent:${agent}`,
      visual: { type: "badge", id: agent },
      title: t("settings.ui.overview.agentUpdate", { agent: AGENT_TITLES[agent] }),
      actionLabel: t("settings.ui.overview.update"),
      action: { kind: "update-agent", agent },
      primary: true,
    });
  }

  const states = CHANNEL_ORDER.map(id => ({ id, state: input.channelState(id) }));
  for (const { id, state } of states) {
    const name = routeLabel({ page: "remote", child: id }, t);
    const route: SettingsRoute = { page: "remote", child: id };
    if (state === "issue") {
      pending.push({
        key: `channel:${id}`,
        visual: { type: "badge", id },
        title: t("settings.ui.overview.channelIssue", { channel: name }),
        sub: input.channelIssue(id) ?? "",
        actionLabel: t("settings.ui.overview.configure"),
        action: { kind: "go", route },
        primary: true,
      });
    } else if (state === "incomplete") {
      pending.push({
        key: `channel:${id}`,
        visual: { type: "badge", id },
        title: t("settings.ui.overview.channelIncomplete", { channel: name }),
        actionLabel: t("settings.ui.overview.configure"),
        action: { kind: "go", route },
        primary: true,
      });
    }
  }

  if (
    config.general.menuBarIcon === "always" &&
    input.setup?.loginItemAvailable === true &&
    input.setup.loginItemInstalled === false
  ) {
    pending.push({
      key: "login-item",
      visual: { type: "tile", page: "general" },
      title: t("settings.menuBar.loginItemMissing"),
      actionLabel: t("settings.menuBar.loginItemEnable"),
      action: { kind: "enable-login-item" },
      primary: true,
    });
  }

  if (input.update?.available) {
    pending.push({
      key: "app-update",
      visual: { type: "tile", page: "about" },
      title: t("settings.ui.overview.appUpdate", { version: input.update.latestVersion }),
      sub: t("settings.ui.overview.appUpdateSub", { current: input.appVersion || "—" }),
      actionLabel: t("settings.ui.overview.view"),
      action: { kind: "go", route: { page: "about", child: "" }, element: "manual-update" },
      primary: false,
    });
  }

  const tiles: StatusTile[] = [];

  tiles.push({
    key: "daemon",
    route: { page: "general", child: "" },
    label: t("settings.ui.overview.tileDaemon"),
    value:
      config.general.daemonLifecycle === "keepalive"
        ? t("settings.experimental.daemonLifecycleKeepalive")
        : t("settings.experimental.daemonLifecycleActivity"),
    tone: "ok",
    sub: t("settings.ui.overview.daemonSub", {
      icon: t(`settings.menuBar.${config.general.menuBarIcon}`),
    }),
  });

  if (agentsShown && input.modeLoading.size === 0) {
    const integrated = AGENT_IDS.filter((id) => input.modes[id].mode !== "none").length;
    tiles.push({
      key: "agents",
      route: { page: "agents", child: "" },
      label: t("settings.ui.overview.tileAgents"),
      value: t("settings.ui.overview.agentsValue", { n: integrated, total: AGENT_IDS.length }),
      tone: toUpdate.length > 0 ? "warn" : integrated > 0 ? "ok" : "muted",
      sub:
        toUpdate.length > 0
          ? t("settings.ui.overview.agentsUpdates", { n: toUpdate.length })
          : t("settings.ui.overview.agentsCurrent"),
    });
  }

  const imPending = states.some(({ state }) => state === null);
  const imReady = states.filter(({ state }) => state !== null && channelTone(state) === "ok").length;
  const phoneOn = config.channels.ios.enabled;
  const remoteParts = [
    imPending ? "…" :
      imReady > 0 ? t("settings.ui.overview.imCount", { n: imReady }) : t("settings.ui.overview.imNone"),
  ];
  if (input.limits.supportsAgentTasks) {
    remoteParts.push(
      config.agentTasks.enabled ? t("settings.ui.overview.tasksOn") : t("settings.ui.overview.tasksOff"),
    );
  }
  tiles.push({
    key: "remote",
    route: { page: "remote", child: "" },
    label: t("settings.ui.overview.tileRemote"),
    value: phoneOn ? t("settings.ui.overview.remoteOn") : t("settings.ui.overview.remoteOff"),
    tone: phoneOn || imReady > 0 ? "ok" : imPending ? null : "muted",
    sub: remoteParts.join(" · "),
  });

  const popup = config.channels.popup;
  const replies = config.general.quickReplies;
  tiles.push({
    key: "popup",
    route: { page: "popup", child: "" },
    label: t("settings.ui.overview.tilePopup"),
    value: !popup.enabled
      ? t("settings.ui.overview.popupOff")
      : config.general.newWindowDesign
        ? t("settings.ui.overview.popupNew")
        : config.general.alwaysOnTop
          ? t("settings.ui.overview.popupTop")
          : t("settings.ui.overview.popupNormal"),
    tone: popup.enabled ? "ok" : "muted",
    sub: !popup.enabled
      ? t("settings.ui.overview.popupOffSub")
      : [
          t("settings.ui.overview.submitWith", { shortcut: input.submitShortcut }),
          ...(replies && replies.length > 0
            ? [t("settings.ui.overview.repliesCount", { n: replies.length })]
            : []),
        ].join(" · "),
  });

  return { pending, tiles };
}
