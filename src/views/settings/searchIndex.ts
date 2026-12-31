// What settings search can find, as a static index: one entry per setting (or group of settings)
// with the place it lives on, the id of its element there, the text shown, and the extra wording
// that also matches (descriptions, option names, the English or Chinese name people may type).
// A hit opens the place and lights up the element, so every `element` below is the `id` of a group or
// row in that page (searchIndex.test.ts keeps the two in step).
import type { AgentId } from "../../lib/types";
import { AGENT_IDS, IM_CHANNEL_IDS, isValidRoute, type NavLimits, type ResolvedTarget, type SettingsRoute } from "./nav";
import { AGENT_TITLES, routeCrumb, routeLabel, type Translate } from "./navLabels";

export interface SearchEntry extends ResolvedTarget {
  /** What the result is called. */
  title: string;
  /** Where it is, for the line under the title (`Agents › Claude Code`). */
  crumb: string;
  /** Wording that also matches but is not shown. */
  extra: string[];
}

/** What an integrated Agent supports, so search lists only the rows its page has. */
export interface AgentSearchFacts {
  stop: boolean;
  askQuestion: boolean;
  permission: boolean;
  delegated: boolean;
}

export interface SearchIndexDeps {
  t: Translate;
  limits: NavLimits;
  isMac: boolean;
  newWindowDesign: boolean;
  /** Null for an Agent that is not integrated (its page has only the mode switch). */
  agentFacts: (agent: AgentId) => AgentSearchFacts | null;
}

export function buildSearchIndex(deps: SearchIndexDeps): SearchEntry[] {
  const { t, limits, isMac, newWindowDesign } = deps;
  const entries: SearchEntry[] = [];

  const at = (page: SettingsRoute["page"], child = "") => ({ page, child }) as SettingsRoute;
  const add = (route: SettingsRoute, element: string, title: string, extra: string[] = []) => {
    if (!isValidRoute(route, limits)) return;
    entries.push({ route, element, action: "", title, crumb: routeCrumb(route, t), extra });
  };
  /** The place itself: found by its name, opened at the top. */
  const addPlace = (route: SettingsRoute, extra: string[] = []) =>
    add(route, "", routeLabel(route, t), extra);

  // ——— Overview ———
  addPlace(at("overview"));
  add(at("overview"), "setup-wizard", t("settings.setup.cardTitle"), [t("settings.setup.cardDesc")]);
  add(at("overview"), "test-popup", t("settings.popupBehavior.testPopup"), [
    "popup",
    "test popup",
    "弹窗",
  ]);

  // ——— General ———
  const general = at("general");
  addPlace(general);
  add(general, "appearance", t("settings.appearance.title"), [
    t("settings.appearance.theme"),
    t("settings.appearance.language"),
  ]);
  add(general, "theme", t("settings.appearance.theme"), [
    t("settings.appearance.themeSystem"),
    t("settings.appearance.themeLight"),
    t("settings.appearance.themeDark"),
  ]);
  add(general, "language", t("settings.appearance.language"), [t("settings.appearance.languageSystem")]);
  add(general, "preference-sync", t("settings.preferenceSync"), ["iCloud Drive", "Dropbox", "Syncthing", "偏好同步", "Preference sync"]);
  if (isMac && !limits.everydayIntegrationsReadOnly && limits.supportsTodoSync !== false) {
    const todoSync = at("general", "todo-sync");
    addPlace(todoSync, [t("settings.experimental.todoSync.desc"), "iCloud"]);
    add(todoSync, "todo-sync-card", t("settings.experimental.todoSync.title"), [
      t("settings.experimental.todoSync.desc"),
    ]);
  }
  add(general, "background", t("settings.ui.general.background"), [
    t("settings.menuBar.title"),
    t("settings.menuBar.hint"),
  ]);
  add(general, "menu-bar-icon", t("settings.menuBar.icon"), [
    t("settings.menuBar.title"),
    t("settings.menuBar.off"),
    t("settings.menuBar.active"),
    t("settings.menuBar.always"),
    t("settings.menuBar.loginItemMissing"),
  ]);
  // The row is called "Background service"; the older names for it ("daemon", "keep alive") still
  // find it, as people who know the process by those names will type them.
  add(general, "daemon-lifecycle", t("settings.experimental.daemonLifecycleTitle"), [
    t("settings.experimental.daemonLifecycleLabel"),
    t("settings.experimental.daemonLifecycleActivity"),
    t("settings.experimental.daemonLifecycleKeepalive"),
    t("settings.experimental.daemonLifecycleHint"),
    "daemon",
    "守护进程",
    "keepalive",
    "保活",
  ]);
  add(general, "history", t("settings.history.title"), [t("settings.history.limitHint")]);
  add(general, "history-limit", t("settings.history.limit"), [t("settings.history.limitHint")]);
  add(general, "todo-history-limit", t("settings.history.todoLimit"), [t("settings.history.todoLimitHint")]);

  // ——— Question window ———
  const popup = at("popup");
  addPlace(popup, [t("settings.channels.popupTitle")]);
  add(popup, "popup-enable", t("settings.ui.popup.enable"), [
    t("settings.channels.popupTitle"),
    t("settings.ui.popup.offFooter"),
  ]);
  add(popup, "popup-behavior", t("settings.popupBehavior.title"), ["popup", "弹窗"]);
  add(popup, "persistent-inbox", t("settings.popupBehavior.newWindowDesign"), [
    t("settings.ui.popup.design"),
    t("settings.popupBehavior.newWindowDesignTip"),
    t("settings.popupBehavior.openInbox"),
    t("settings.popupBehavior.miniStyle"),
    t("settings.popupBehavior.miniList"),
    t("settings.popupBehavior.miniCard"),
    t("settings.popupBehavior.miniLine"),
    t("settings.popupBehavior.raiseOnAsk"),
    t("settings.popupBehavior.raiseOnAskTip"),
    t("settings.popupBehavior.systemNotifications"),
    "使用新窗口设计", "常驻", "经典弹窗", "提醒小窗", "自动展开", "系统通知",
    "use new window design", "persistent inbox", "classic popup", "reminder", "notifications",
    // A search for a hidden Classic control should land on the switch that reveals it.
    ...(newWindowDesign ? [t("settings.popupBehavior.alwaysOnTop")] : []),
    ...(newWindowDesign && isMac ? [t("settings.popupBehavior.appearAnimation")] : []),
  ]);
  if (!newWindowDesign) add(popup, "always-on-top", t("settings.popupBehavior.alwaysOnTop"));
  add(popup, "submit-key", t("settings.popupBehavior.submitKey"), [
    t("settings.popupBehavior.submitKeyEnter"),
  ]);
  add(popup, "prewarm", t("settings.popupBehavior.prewarm"), [
    t("settings.popupBehavior.prewarmHint"),
    "popup",
    "弹窗",
  ]);
  add(popup, "vertical-questions", t("settings.experimental.verticalQuestionsTitle"), [
    t("settings.experimental.verticalQuestionsDesc"),
  ]);
  add(popup, "", t("settings.popupBehavior.testPopup"), [
    t("settings.ui.popup.testAction"),
    "popup",
    "test popup",
    "弹窗",
  ]);
  add(popup, "popup-look", t("settings.ui.popup.look"));
  if (isMac) {
    add(popup, "window-effect", t("settings.popupBehavior.windowEffect"), [
      t("settings.popupBehavior.effectSolid"),
      t("settings.popupBehavior.effectBlur"),
      t("settings.popupBehavior.effectGlass"),
    ]);
    if (!newWindowDesign) add(popup, "appear-animation", t("settings.popupBehavior.appearAnimation"));
  }
  add(popup, "sound", t("settings.popupBehavior.sound"));
  add(popup, "popup-size", t("settings.ui.popup.size"), [
    t("settings.channels.rememberSize"),
    t("settings.channels.defaultWidth"),
    t("settings.channels.defaultHeight"),
  ]);
  if (isMac) {
    add(popup, "speech", t("settings.speech.title"), [
      t("settings.speech.language"),
      t("settings.speech.shortcut"),
    ]);
  }
  add(popup, "quick-replies", t("settings.quickReplies.title"), [t("settings.quickReplies.hint")]);

  // ——— Away mode ———
  const away = at("away");
  addPlace(away, [t("settings.away.title")]);
  add(away, "away-capsule", t("settings.away.capsule"), [t("settings.away.capsuleHint")]);
  if (isMac) {
    add(away, "away-welcome-back", t("settings.away.welcomeBack"), [t("settings.away.welcomeBackHint")]);
  }
  add(away, "away-push-after", t("settings.away.pushAfter"), [t("settings.away.pushHint")]);

  // ——— Agents ———
  const agents = at("agents");
  addPlace(agents, ["Agent"]);
  const behavior = at("agents", "behavior");
  addPlace(behavior, ["Agent"]);
  add(behavior, "collaboration-default", t("settings.integration.collabDefaultTitle"), [
    t("settings.integration.collabDefaultHint"),
  ]);
  add(behavior, "agent-notes", t("settings.experimental.agentNotesTitle"), [
    t("settings.experimental.agentNotesDesc"),
    t("settings.experimental.noteAlert"),
    t("settings.experimental.noteAlertTip"),
  ]);
  add(behavior, "session-title", t("settings.sessionTitle.title"), [
    t("settings.sessionTitle.enabledTitle"),
    t("settings.sessionTitle.enabledTip"),
    "session title",
    "rename conversation",
    "标题",
  ]);
  add(behavior, "session-title-enabled", t("settings.sessionTitle.enabledTitle"), [
    t("settings.sessionTitle.enabledTip"),
    "session title",
  ]);
  add(behavior, "session-title-terminal", t("settings.sessionTitle.terminalTitle"), [
    t("settings.sessionTitle.terminalTip"),
    "Rex",
    "tmux",
    "Zellij",
  ]);
  add(behavior, "session-title-native", t("settings.sessionTitle.nativeTitle"), [
    t("settings.sessionTitle.nativeTip"),
  ]);
  add(behavior, "session-title-history", t("settings.sessionTitle.historyTitle"), [
    t("settings.sessionTitle.historyTip"),
    t("settings.sessionTitle.clearTitle"),
  ]);
  add(behavior, "agent-collaboration", t("settings.agentCollaboration.title"), [
    t("settings.agentCollaboration.desc"),
    t("settings.agentCollaboration.enabledDesc"),
    t("settings.agentCollaboration.defaultPolicy"),
    t("settings.agentCollaboration.adoptPolicy"),
    t("settings.agentCollaboration.pairs"),
    t("settings.agentCollaboration.allowYoloSpawn"),
    t("settings.agentCollaboration.defaultSpawnPermission"),
    t("settings.agentCollaboration.inheritYolo"),
    t("settings.agentCollaboration.agentDefault"),
    t("settings.agentCollaboration.inheritWorktreeTrust"),
    t("settings.agentCollaboration.inheritWorktreeTrustTip"),
    "worktree",
    ...(isMac ? [t("settings.agentCollaboration.rexOptimizeTitle"), "Rex"] : []),
    "Agent Collaboration",
    "Agent 协作",
  ]);
  add(behavior, "agent-collaboration-autoclose", t("settings.agentCollaboration.autoCloseTitle"), [
    t("settings.agentCollaboration.autoCloseTip"),
    "auto-close",
    "auto close",
    "autoclose",
    "自动关闭",
  ]);
  add(agents, "manual-integration", t("settings.integration.manualTitle"), [
    t("settings.integration.promptTitle"),
    t("settings.integration.mcpExampleJson"),
    t("settings.integration.mcpExampleToml"),
  ]);
  for (const id of AGENT_IDS) {
    const route = at("agents", id);
    const name = AGENT_TITLES[id];
    addPlace(route, ["Agent"]);
    add(route, `integration-${id}`, `${name} · ${t("settings.ui.agent.mode")}`, [
      t("settings.integration.modeCli"),
      t("settings.integration.modeMcp"),
      t("settings.integration.modeNone"),
    ]);
    if (limits.supportsAgentTasks) {
      add(route, `cli-command-${id}`, `${name} · ${t("settings.agentTasks.launchCommand.title")}`, [
        t("settings.agentTasks.launchCommand.tip"),
        "launch command",
        "custom command",
        "启动命令",
        "自定义命令",
      ]);
    }
    const facts = deps.agentFacts(id);
    if (!facts) continue;
    add(route, `collaboration-${id}`, t("settings.integration.collabAgentTitle", { agent: name }), [
      "collaboration style",
    ]);
    add(route, `session-title-${id}`, `${name} · ${t("settings.sessionTitle.agentTitle")}`, [
      t("settings.sessionTitle.agentTip"),
      "session title",
    ]);
    add(route, `lifecycle-${id}`, `${name} · ${t("settings.integration.lifecycleTitle")}`, [
      t("settings.integration.lifecycleHint"),
    ]);
    add(route, `agent-collab-${id}`, `${name} · ${t("settings.agentCollaboration.agentCallTitle")}`, [
      t("settings.agentCollaboration.title"),
      "Agent Collaboration",
      "Agent 协作",
    ]);
    if (facts.stop) {
      add(route, `stop-${id}`, `${name} · ${t("settings.integration.stopTitle")}`, [
        t("settings.integration.stopHint"),
      ]);
    }
    if (facts.askQuestion) {
      add(route, `ask-question-${id}`, `${name} · ${t("settings.integration.askQuestionTitle")}`, [
        t("settings.integration.askQuestionHint"),
      ]);
    }
    if (facts.permission) {
      add(route, `permission-${id}`, `${name} · ${t("settings.integration.permissionTitle")}`, [
        t("settings.integration.permissionClaudeHint"),
      ]);
    }
    if (facts.delegated) {
      add(route, `delegated-${id}`, `${name} · ${t("settings.integration.delegatedTitle")}`, [
        t("settings.integration.delegatedHint"),
      ]);
    }
  }
  add(at("agents", "cursor"), "cursor-desktop", t("cursorDesktop.title"), [t("cursorDesktop.hint")]);
  add(at("agents", "cursor"), "cursor-max", t("settings.cursorMax.title"), [
    t("settings.cursorMax.description"),
    t("settings.cursorMax.policy"),
    t("settings.cursorMax.plan"),
  ]);
  add(at("agents", "codex"), "permission-rules", t("settings.permissionRules.title"), [
    t("settings.permissionRules.desc"),
  ]);
  add(at("agents", "antigravity"), "antigravity-desktop", t("antigravityDesktop.manage.title"), [
    t("antigravityDesktop.manage.hint"),
    t("antigravityDesktop.launch.preference"),
    t("antigravityDesktop.sidecars.hint"),
  ]);
  add(at("agents", "dsh"), "dsh-launch", t("dshHost.launch.preference"), [
    t("dshHost.launch.hint"),
    t("dshHost.hosts.hint"),
  ]);

  // ——— Remote control ———
  const remote = at("remote");
  addPlace(remote);
  add(remote, "remote-delivery", t("settings.ui.remote.delivery"));
  add(remote, "auto-activation", t("settings.channels.autoActivationTitle"), [
    t("settings.channels.autoActivationDesc"),
  ]);
  add(remote, "auto-end-watch", t("settings.channels.autoEndWatchTitle"), [
    t("settings.channels.autoEndWatchDesc"),
  ]);

  const ios = at("remote", "ios");
  add(ios, "channel-ios", t("settings.channels.ios.title"), [
    t("settings.channels.ios.step.broker"),
    t("settings.channels.ios.tile.direct.name"),
    t("settings.channels.ios.step.app"),
    t("settings.channels.ios.step.pair"),
    "iOS App",
    "iPhone",
    "Android",
    "Mac",
    "Multi-Mac",
    "Interconnect",
    "多设备",
    "互联",
    "手机",
  ]);
  add(ios, "ios-connection", t("settings.channels.ios.connectionTitle"), [
    t("settings.channels.ios.host"),
    t("settings.channels.ios.username"),
    t("settings.channels.ios.password"),
    t("settings.channels.ios.relayTitle"),
  ]);
  add(ios, "ios-devices", t("settings.channels.ios.devicesTitle"), [t("settings.channels.ios.testQuestion.send")]);
  add(ios, "ios-macs", t("settings.channels.ios.mac.title"), [
    t("settings.channels.ios.mac.inviteButton"),
    t("settings.channels.ios.mac.joinTitle"),
    t("settings.channels.ios.mac.pause"),
  ]);
  add(ios, "ios-timing", t("settings.channels.ios.alertTimingTitle"), [
    t("settings.channels.ios.alertAfterLabel"),
    t("settings.ui.ios.awayPushLabel"),
  ]);
  add(ios, "ios-keepalive", t("settings.channels.ios.keep.title"));

  // A channel's page is found by its name, or by what its form asks for (a token, an App ID).
  for (const id of IM_CHANNEL_IDS) {
    const route = at("remote", id);
    add(route, `channel-${id}`, routeLabel(route, t), [
      "IM",
      t("settings.channels.setupGuide"),
      ...IM_FIELD_LABELS[id].map((key) => t(key)),
    ]);
  }

  const tasks = at("remote", "tasks");
  addPlace(tasks);
  add(tasks, "agent-tasks", t("settings.agentTasks.title"), [t("settings.agentTasks.description")]);
  add(tasks, "task-terminal", t("settings.agentTasks.terminalLabel"), [
    t("settings.agentTasks.testTerminal"),
    ...(isMac ? [
      t("settings.agentTasks.terminalSystemMac"),
      t("settings.agentTasks.terminalRex"),
      t("settings.agentTasks.terminalHint"),
    ] : []),
  ]);
  add(tasks, "task-worktree-trust", t("settings.agentCollaboration.inheritWorktreeTrust"), [
    t("settings.agentCollaboration.inheritWorktreeTrustTip"),
    "worktree",
    "trust",
  ]);
  add(tasks, "task-permission", t("settings.agentTasks.permission"), [
    t("settings.agentTasks.permissionAsk"),
    t("settings.agentTasks.permissionDefault"),
    t("settings.agentTasks.permissionYolo"),
  ]);
  add(tasks, "task-readiness", t("settings.agentTasks.readiness"));
  add(tasks, "task-workspaces", t("settings.agentTasks.workspaces"), [
    t("settings.agentTasks.manageWorkspaces"),
  ]);

  // ——— About ———
  const about = at("about");
  addPlace(about);
  add(about, "about-version", t("settings.about.title"), [
    t("settings.about.currentVersion"),
    t("settings.about.latestVersion"),
    t("settings.about.check"),
  ]);
  add(about, "release-notes", t("settings.about.currentNotesTitle"), [t("settings.about.releaseNotes")]);

  return entries;
}

/** The i18n keys of each IM channel's form labels (what the credentials are called), for matching. */
const IM_FIELD_LABELS: Record<(typeof IM_CHANNEL_IDS)[number], readonly string[]> = {
  feishu: ["settings.channels.appId", "settings.channels.appSecret", "settings.channels.openId", "settings.channels.feishuBaseUrl"],
  telegram: ["settings.channels.botToken", "settings.channels.chatId", "settings.channels.apiBaseUrl"],
  dingding: [
    "settings.channels.clientId",
    "settings.channels.clientSecret",
    "settings.channels.userId",
    "settings.channels.cardTemplateId",
    "settings.channels.inlineSmallText",
    "settings.channels.convertTextToDocx",
  ],
  slack: ["settings.channels.slackBotToken", "settings.channels.slackAppToken", "settings.channels.slackUserId"],
};

/** Case-insensitive substring match of a query against an entry's title and extra wording. */
export function matchesQuery(entry: SearchEntry, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return false;
  return entry.title.toLowerCase().includes(q) || entry.extra.some((x) => x.toLowerCase().includes(q));
}
