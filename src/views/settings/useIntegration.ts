// 「Agent 集成」域：各 Agent 的 CLI/MCP/未集成三态、单项与批量更新、
// 停止确认与权限确认开关、参考提示词与 MCP 手动配置示例。
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import {
  agentModeStatus,
  agentModeSet,
  agentModeUpdate,
  agentModeUpdateArtifact,
  agentProfileAdd,
  agentProfileSetEnabled,
  agentProfileRemove,
  agentProfileSync,
  agentProfileDismissDiscovered,
  agentProfileReveal,
  agentPermissionSet,
  agentAskQuestionSet,
  agentStopSet,
  agentDelegatedSet,
  agentLifecycleInstall,
  agentLifecycleUninstall,
  agentRuleReveal,
  agentRuleOpen,
  mcpConfigReveal,
  mcpConfigOpen,
  mcpCommandPath,
  agentHookReveal,
  agentHookOpen,
  getPrompt,
  collaborationStyleDefaults,
  saveCollaborationStyle,
  saveSessionTitleSettings,
  clearSessionTitleHistory,
} from "../../lib/ipc";
import type {
  AgentId,
  AgentMode,
  AgentModeStatus,
  AgentTaskReadiness,
  CollaborationStyle,
  CollaborationStyleApplyResult,
  SessionTitleConfig,
} from "../../lib/types";
import { isMac, isWindows } from "../../lib/platform";
import type { createCore } from "./context";

const PI_MINIMUM_VERSION = "0.82.0";

export function emptyAgentMode(): AgentModeStatus {
  return {
    mode: "none",
    needsUpdate: false,
    ruleNeedsUpdate: false,
    hookNeedsUpdate: false,
    mcpNeedsUpdate: false,
    rulePath: "",
    ruleInstalled: false,
    timeoutHookSupported: false,
    timeoutHookInstalled: false,
    timeoutHookNeedsUpdate: false,
    recoveryHookInstalled: false,
    permission: {
      supported: false,
      unsupportedReason: "native_permission_request_unsupported",
      enabled: false,
      configured: false,
      outdated: false,
      needsUpdate: false,
      knownBlockedReason: null,
      otherHandlersDetected: false,
    },
    permissionNeedsUpdate: false,
    lifecycle: {
      enabled: false,
      preferenceConfigured: false,
      installed: false,
      outdated: false,
      supported: true,
      needsUpdate: false,
      cleanupRequired: false,
    },
    stop: {
      supported: false,
      enabled: false,
      installed: false,
      outdated: false,
      otherHandlersDetected: false,
    },
    delegated: { supported: false, enabled: false },
    askQuestion: {
      supported: false,
      enabled: false,
      installed: false,
      outdated: false,
    },
    mcpSupported: false,
    mcpConfigPath: "",
    mcpConfigInstalled: false,
    runtimeArtifactKind: "hook",
    agentVersion: null,
    minimumVersion: null,
    versionSupported: true,
    hostPluginDisabled: false,
    mcpGrant: null,
    profiles: [],
    discoveredProfiles: [],
    titleNative: "none",
  };
}

export function useIntegration(
  core: Pick<ReturnType<typeof createCore>, "config" | "rebaseDedicated">,
  tasks: {
    invalidateAgentReadiness: (agent: AgentId) => void;
    ensurePiReadiness: () => Promise<AgentTaskReadiness | undefined>;
    ensureCodexReadiness: () => Promise<AgentTaskReadiness | undefined>;
  },
) {
  const { t } = useI18n();
  const { config } = core;
  const {
    invalidateAgentReadiness,
    ensurePiReadiness,
    ensureCodexReadiness,
  } = tasks;

  // Platform-specific label for "Reveal in file manager" (Finder / File Explorer / File Manager).
  const revealLabel = computed(() => {
    if (isMac) return t("settings.integration.revealInFinder");
    if (isWindows) return t("settings.integration.revealInExplorer");
    return t("settings.integration.revealInFileManager");
  });

  const prompt = ref("");
  const promptCopied = ref(false);
  // Prompt variant for the manual integration card: CLI or MCP (switching reloads the text).
  const promptVariant = ref<"cli" | "mcp">("cli");
  const promptAgent = ref<AgentId | "">("");
  const promptSupportsCli = computed(() => !promptAgent.value || AGENTS.find((agent) => agent.id === promptAgent.value)?.hasCli);
  const promptSupportsMcp = computed(() => !promptAgent.value || AGENTS.find((agent) => agent.id === promptAgent.value)?.hasMcp);

  // Display metadata per Agent. Codex has no timeout hook (hasTimeoutHook=false) and cannot extend
  // CLI timeouts, so MCP is recommended; Cursor and Claude Code have reliable timeout hooks, so CLI
  // is recommended. `hasCli` indicates whether a CLI tier is offered. Grok's Composer CLI
  // auto-backgrounds with unreliable timeouts, so it only offers None|Mcp. `instructionKind` is the
  // instruction carrier (rules file vs skill).
  // Codex's carrier is the SessionStart hook ("hook"): the protocol is injected at session start
  // instead of living in a static AGENTS.md block.
  const AGENTS: {
    id: AgentId;
    title: string;
    hasTimeoutHook: boolean;
    hasCli: boolean;
    hasMcp: boolean;
    instructionKind: "rule" | "skill" | "hook";
    recommended: AgentMode;
  }[] = [
    { id: "cursor", title: "Cursor", hasTimeoutHook: true, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "cli" },
    { id: "claude", title: "Claude Code", hasTimeoutHook: true, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "cli" },
    { id: "codex", title: "Codex", hasTimeoutHook: false, hasCli: true, hasMcp: true, instructionKind: "hook", recommended: "mcp" },
    { id: "grok", title: "Grok", hasTimeoutHook: false, hasCli: false, hasMcp: true, instructionKind: "skill", recommended: "mcp" },
    { id: "antigravity", title: "Antigravity", hasTimeoutHook: false, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "mcp" },
    { id: "pi", title: "Pi", hasTimeoutHook: true, hasCli: true, hasMcp: false, instructionKind: "rule", recommended: "cli" },
    { id: "dsh", title: "DeepSeek Harness", hasTimeoutHook: true, hasCli: true, hasMcp: true, instructionKind: "rule", recommended: "cli" },
  ];

  const modes = ref<Record<AgentId, AgentModeStatus>>({
    cursor: emptyAgentMode(),
    claude: emptyAgentMode(),
    codex: emptyAgentMode(),
    grok: emptyAgentMode(),
    pi: emptyAgentMode(),
    antigravity: emptyAgentMode(),
    dsh: emptyAgentMode(),
  });
  const modeBusy = ref<Record<AgentId, boolean>>({
    cursor: false,
    claude: false,
    codex: false,
    grok: false,
    pi: false,
    antigravity: false,
    dsh: false,
  });
  const modeMessage = ref<Record<AgentId, string | null>>({
    cursor: null,
    claude: null,
    codex: null,
    grok: null,
    pi: null,
    antigravity: null,
    dsh: null,
  });
  const modeError = ref<Record<AgentId, boolean>>({
    cursor: false,
    claude: false,
    codex: false,
    grok: false,
    pi: false,
    antigravity: false,
    dsh: false,
  });

  const modeReadError = ref<Partial<Record<AgentId, boolean>>>({});

  function overlayPiVersion(item: AgentTaskReadiness) {
    modes.value.pi = {
      ...modes.value.pi,
      agentVersion: item.version,
      minimumVersion: PI_MINIMUM_VERSION,
      versionSupported: item.binaryReady,
    };
  }

  // Codex: the version floor is the one for SessionStart-hook protocol delivery. An unreadable
  // version (Codex not installed) counts as supported, so the card never shows a false alarm.
  function overlayCodexVersion(item: AgentTaskReadiness) {
    modes.value.codex = {
      ...modes.value.codex,
      agentVersion: item.version,
      minimumVersion: item.protocolMinimumVersion ?? null,
      versionSupported: item.protocolSupported !== false,
    };
  }

  async function refreshMode(agent: AgentId) {
    try {
      const status = await agentModeStatus(agent);
      // A mode change invalidates launch readiness but cannot change the installed CLI version.
      // Keep any version probe that finished before this independent mode read.
      if (agent === "pi" || agent === "codex") {
        const { agentVersion, minimumVersion, versionSupported } = modes.value[agent];
        Object.assign(status, { agentVersion, minimumVersion, versionSupported });
      }
      modes.value[agent] = status;
      modeReadError.value[agent] = false;
    } catch (error) {
      modeReadError.value[agent] = true;
      modeMessage.value[agent] = String(error);
      modeError.value[agent] = true;
    }
  }

  const modeLoading = ref(new Set(AGENTS.map(agent => agent.id)));
  const initialReads = new Map<AgentId, Promise<void>>();

  // The sidebar starts every read, but a deep link only joins the one it displays.
  async function ensureIntegration(agent?: AgentId) {
    for (const id of modeLoading.value) {
      if (initialReads.has(id)) continue;
      const read = refreshMode(id).finally(() => {
        modeLoading.value.delete(id);
        initialReads.delete(id);
      });
      initialReads.set(id, read);
    }
    if (agent) await initialReads.get(agent);
  }

  const piVersionLoading = ref(false);
  async function ensurePiVersion() {
    piVersionLoading.value = true;
    try {
      const item = await ensurePiReadiness();
      if (item) overlayPiVersion(item);
    } catch {
      // A failed probe is retried on the next visit.
    } finally {
      piVersionLoading.value = false;
    }
  }

  async function ensureCodexVersion() {
    try {
      const item = await ensureCodexReadiness();
      if (item) overlayCodexVersion(item);
    } catch {
      // Only show a warning after a probe confirms an old Codex.
    }
  }

  // 一键切换到目标模式（含「未集成」）：自动卸旧装新。
  async function setMode(agent: AgentId, mode: AgentMode) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentModeSet(agent, mode);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      // A failed switch can already have removed part of the old integration.
      invalidateAgentReadiness(agent);
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function toggleLifecycle(agent: AgentId, enabled: boolean) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      if (enabled) await agentLifecycleInstall(agent);
      else await agentLifecycleUninstall(agent);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      invalidateAgentReadiness(agent);
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function togglePermission(agent: AgentId, enabled: boolean) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentPermissionSet(agent, enabled);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  // 接管 Claude 内置提问工具（spec claude-ask-user-question D3）。
  async function toggleAskQuestion(agent: AgentId, enabled: boolean) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentAskQuestionSet(agent, enabled);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function toggleStop(agent: AgentId, enabled: boolean) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentStopSet(agent, enabled);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  // "Allow delegated runs to use AskHuman": a pure preference, no artifact is rewritten.
  async function toggleDelegated(agent: AgentId, enabled: boolean) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentDelegatedSet(agent, enabled);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  function permissionBlockedText(reason: string): string {
    return reason === "allow_managed_hooks_only"
      ? t("settings.integration.permissionManagedOnly")
      : t("settings.integration.permissionHooksDisabled");
  }

  // 单项更新：只把某个产物（rule / hook / mcp）刷新到最新。
  async function updateArtifact(agent: AgentId, artifact: "rule" | "hook" | "mcp") {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentModeUpdateArtifact(agent, artifact);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      invalidateAgentReadiness(agent);
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  // 跨所有 Agent 的「待更新」概览统计：分别数出有多少家 Rule / Hook / MCP 配置或额外目录过期或缺失。
  const updateSummary = computed(() => {
    let rule = 0;
    let hook = 0;
    let mcp = 0;
    let profiles = 0;
    for (const a of AGENTS) {
      const m = modes.value[a.id];
      if (m.ruleNeedsUpdate) rule++;
      if (m.hookNeedsUpdate) hook++;
      if (m.mcpNeedsUpdate) mcp++;
      if (m.profiles?.some((p) => p.enabled && p.needsUpdate)) profiles++;
    }
    return { rule, hook, mcp, profiles, total: rule + hook + mcp + profiles };
  });

  async function addProfile(
    agent: AgentId,
    root: string,
    label?: string,
    source?: "discovered" | "manual",
  ) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentProfileAdd(agent, root, label, source, true);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function toggleProfile(
    agent: AgentId,
    id: string,
    enabled: boolean,
    detach = false,
  ) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentProfileSetEnabled(agent, id, enabled, detach);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function removeProfile(agent: AgentId, id: string, detach = false) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentProfileRemove(agent, id, detach);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function syncProfile(agent: AgentId, id: string) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentProfileSync(agent, id);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  async function dismissDiscoveredProfile(agent: AgentId, root: string) {
    if (modeBusy.value[agent]) return;
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentProfileDismissDiscovered(agent, root);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      modeBusy.value[agent] = false;
      await refreshMode(agent);
    }
  }

  function revealProfile(agent: AgentId, id: string) {
    void agentProfileReveal(agent, id);
  }

  const updateAllBusy = ref(false);

  // Bring every stale artifact of one Agent up to date (the whole-mode update is idempotent).
  async function applyAgentUpdate(agent: AgentId) {
    modeBusy.value[agent] = true;
    modeMessage.value[agent] = null;
    try {
      await agentModeUpdate(agent);
      modeError.value[agent] = false;
    } catch (e) {
      modeMessage.value[agent] = String(e);
      modeError.value[agent] = true;
    } finally {
      invalidateAgentReadiness(agent);
      modeBusy.value[agent] = false;
    }
    await refreshMode(agent);
  }

  /** The overview's per-Agent "Update": one Agent, the same call as the all-Agents button makes. */
  async function updateAgent(agent: AgentId) {
    if (modeBusy.value[agent]) return;
    await applyAgentUpdate(agent);
  }

  // 一键更新所有 Agent 的过期产物（逐家调用整模式更新，幂等）。
  async function updateAll() {
    if (updateAllBusy.value) return;
    updateAllBusy.value = true;
    try {
      for (const a of AGENTS) {
        if (!modes.value[a.id].needsUpdate) continue;
        await applyAgentUpdate(a.id);
      }
    } finally {
      updateAllBusy.value = false;
    }
  }

  // 「打开」下拉菜单：当前展开菜单的 key（`${agent}:${kind}`，null = 全部收起）。
  type FileKind = "rule" | "hook" | "mcp";
  const openMenuKey = ref<string | null>(null);
  function toggleOpenMenu(key: string) {
    openMenuKey.value = openMenuKey.value === key ? null : key;
  }
  function closeOpenMenu() {
    openMenuKey.value = null;
  }
  function revealFile(agent: AgentId, kind: FileKind) {
    if (kind === "mcp") mcpConfigReveal(agent);
    else if (kind === "hook") agentHookReveal(agent);
    else agentRuleReveal(agent);
    closeOpenMenu();
  }
  function openFile(agent: AgentId, kind: FileKind) {
    if (kind === "mcp") mcpConfigOpen(agent);
    else if (kind === "hook") agentHookOpen(agent);
    else agentRuleOpen(agent);
    closeOpenMenu();
  }

  let promptRequest = 0;
  async function loadPrompt() {
    const request = ++promptRequest;
    prompt.value = "";
    if (promptVariant.value === "mcp") void ensureMcpPath();
    try {
      const text = await getPrompt(promptVariant.value, promptAgent.value || undefined);
      if (request === promptRequest) prompt.value = text;
    } catch (error) {
      if (request === promptRequest) collabError.value[promptAgent.value || "default"] = String(error);
    }
  }

  function setPromptVariant(v: "cli" | "mcp") {
    if (promptVariant.value === v) return;
    promptVariant.value = v;
    void loadPrompt();
  }

  function setPromptAgent(agent: AgentId | "") {
    ensureCollabDefaults();
    promptAgent.value = agent;
    if (!promptSupportsCli.value) promptVariant.value = "mcp";
    if (!promptSupportsMcp.value) promptVariant.value = "cli";
    void loadPrompt();
  }

  const collabBusy = ref<Record<string, boolean>>({});
  const collabError = ref<Record<string, string | null>>({});
  const collabMessage = ref<Record<string, string>>({});
  const collabResults = ref<Record<string, CollaborationStyleApplyResult[]>>({});
  const collabDefaults = ref({ aligned: "", autonomous: "" });

  let defaultsRequest: Promise<void> | undefined;
  function ensureCollabDefaults() {
    defaultsRequest ??= collaborationStyleDefaults().then(defaults => {
      collabDefaults.value = defaults;
    }).catch(error => {
      defaultsRequest = undefined;
      collabError.value.default = String(error);
    });
  }

  function collaborationSummary(agent: AgentId) {
    const general = config.value?.general;
    if (!general) return "";
    const chosen = general.agentCollaborationStyles?.[agent]?.style;
    const value = chosen ?? general.collaborationStyle;
    const label = t(`settings.integration.collab${value[0].toUpperCase()}${value.slice(1)}`);
    return chosen ? label : t("settings.integration.collabInheritSummary", { style: label });
  }

  async function saveAgentCollaborationStyle(
    agent: AgentId | null,
    style: CollaborationStyle | null,
    text: string | null,
    retry = false,
  ) {
    const key = agent ?? "default";
    if (!config.value || collabBusy.value[key]) return;
    collabBusy.value[key] = true;
    collabError.value[key] = null;
    collabMessage.value[key] = "";
    try {
      const saved = retry
        ? await saveCollaborationStyle(agent, style, text ?? undefined, true)
        : await saveCollaborationStyle(agent, style, text ?? undefined);
      if (agent) {
        core.rebaseDedicated(`general.agentCollaborationStyles.${agent}`, saved.general.agentCollaborationStyles?.[agent]);
      } else {
        core.rebaseDedicated("general.collaborationStyle", saved.general.collaborationStyle);
        core.rebaseDedicated("general.collaborationStyleCustomText", saved.general.collaborationStyleCustomText);
      }
      collabResults.value[key] = saved.results;
      // Clear a retry's earlier error wherever the default-scope save displayed it.
      for (const result of saved.results) {
        for (const [scope, results] of Object.entries(collabResults.value)) {
          if (scope === key) continue;
          collabResults.value[scope] = results.map((previous) =>
            previous.agent === result.agent ? result : previous,
          );
        }
      }
      const applied = saved.results.some((result) => result.applied);
      let messageKey = "collabSaved";
      if (agent && modes.value[agent].mode === "none") {
        messageKey = "collabSavedPending";
      } else if (applied) {
        messageKey = agent === "codex" ? "collabSavedCodex" : "collabSavedRestart";
      }
      collabMessage.value[key] = t(`settings.integration.${messageKey}`);
      await Promise.all([
        loadPrompt(),
        ...AGENTS.filter((candidate) => !agent || candidate.id === agent).map((candidate) => refreshMode(candidate.id)),
      ]);
    } catch (error) {
      collabError.value[key] = String(error);
    } finally {
      collabBusy.value[key] = false;
    }
  }

  async function retryCollaborationStyle(agent: AgentId) {
    const preference = config.value?.general.agentCollaborationStyles?.[agent];
    await saveAgentCollaborationStyle(agent, preference?.style ?? null, preference?.customText ?? null, true);
  }

  // Session titles: the switches the Agents' instructions follow. A save also rewrites the
  // instructions of the Agents whose rule changed, and says how each went.
  const sessionTitleBusy = ref(false);
  const sessionTitleError = ref<string | null>(null);
  const sessionTitleResults = ref<CollaborationStyleApplyResult[]>([]);
  const sessionTitleMessage = ref("");

  /** The backend resolves the master switch. Keep it off until the settings arrive. */
  const sessionTitle = computed<SessionTitleConfig>(() => {
    const saved = config.value?.sessionTitle;
    const on = Object.fromEntries(AGENTS.map((agent) => [agent.id, true])) as Record<AgentId, boolean>;
    return {
      enabled: saved?.enabled ?? false,
      perAgent: { ...on, ...saved?.perAgent },
      syncTerminal: saved?.syncTerminal ?? true,
      syncNative: saved?.syncNative ?? true,
      recordHistory: saved?.recordHistory ?? true,
    };
  });

  async function saveSessionTitle(change: (draft: SessionTitleConfig) => void, retry = false) {
    if (!config.value || sessionTitleBusy.value) return;
    sessionTitleBusy.value = true;
    sessionTitleError.value = null;
    sessionTitleMessage.value = "";
    try {
      // A copy: the computed value is what the switches show, and it must not change before the save did.
      const previous = sessionTitle.value;
      const draft = { ...previous, perAgent: { ...previous.perAgent } };
      change(draft);
      const saved = await saveSessionTitleSettings(draft, previous, retry);
      core.rebaseDedicated("sessionTitle", saved.sessionTitle);
      sessionTitleResults.value = saved.results;
      sessionTitleMessage.value = t("settings.sessionTitle.saved");
      await Promise.all([
        loadPrompt(),
        ...saved.results.filter((result) => result.applied || result.error).map((result) => refreshMode(result.agent)),
      ]);
    } catch (error) {
      sessionTitleError.value = String(error);
    } finally {
      sessionTitleBusy.value = false;
    }
  }

  async function retrySessionTitle() {
    await saveSessionTitle(() => undefined, true);
  }

  /** Forgets every recorded title change; resolves to how many that was (null when it failed). */
  async function clearSessionTitles(): Promise<number | null> {
    sessionTitleError.value = null;
    try {
      const removed = await clearSessionTitleHistory();
      sessionTitleMessage.value = t("settings.sessionTitle.cleared", { count: removed });
      return removed;
    } catch (error) {
      sessionTitleError.value = String(error);
      return null;
    }
  }

  // MCP 手动配置示例。直接填入当前可执行文件绝对路径（与自动集成写入一致），免用户手改；
  // 取不到时退回占位符。
  const MCP_EXE_PLACEHOLDER = "<absolute path to AskHuman>";
  const mcpExePath = ref(MCP_EXE_PLACEHOLDER);
  const mcpExampleJson = computed(
    () => `{
  "mcpServers": {
    "askhuman": {
      "command": "${mcpExePath.value}",
      "args": ["mcp"],
      "timeout": 86400000
    }
  }
}`,
  );
  const mcpExampleToml = computed(
    () => `[mcp_servers.askhuman]
command = "${mcpExePath.value}"
args = ["mcp"]
startup_timeout_sec = 30
tool_timeout_sec = 86400`,
  );
  const mcpJsonCopied = ref(false);
  const mcpTomlCopied = ref(false);

  async function copyMcpExample(kind: "json" | "toml") {
    await ensureMcpPath();
    const text = kind === "json" ? mcpExampleJson.value : mcpExampleToml.value;
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      /* 忽略：剪贴板不可用时静默 */
    }
    const flag = kind === "json" ? mcpJsonCopied : mcpTomlCopied;
    flag.value = true;
    setTimeout(() => (flag.value = false), 1500);
  }

  async function copyPrompt() {
    try {
      await navigator.clipboard.writeText(prompt.value);
    } catch {
      /* 忽略：剪贴板不可用时静默 */
    }
    promptCopied.value = true;
    setTimeout(() => (promptCopied.value = false), 1500);
  }

  let mcpPathRequest: Promise<void> | undefined;
  function ensureMcpPath() {
    mcpPathRequest ??= mcpCommandPath().then(path => {
      mcpExePath.value = path;
    }).catch(() => {
      // Keep the placeholder if the executable cannot be located.
      mcpPathRequest = undefined;
    });
    return mcpPathRequest;
  }

  return {
    revealLabel,
    prompt,
    promptCopied,
    promptVariant,
    promptAgent,
    promptSupportsCli,
    promptSupportsMcp,
    setPromptAgent,
    collabBusy,
    collabError,
    collabDefaults,
    collabMessage,
    collabResults,
    collaborationSummary,
    saveAgentCollaborationStyle,
    retryCollaborationStyle,
    sessionTitle,
    sessionTitleBusy,
    sessionTitleError,
    sessionTitleMessage,
    sessionTitleResults,
    saveSessionTitle,
    retrySessionTitle,
    clearSessionTitles,
    AGENTS,
    modes,
    modeLoading,
    piVersionLoading,
    ensureIntegration,
    ensurePiVersion,
    ensureCodexVersion,
    modeBusy,
    modeMessage,
    modeReadError,
    modeError,
    refreshMode,
    setMode,
    togglePermission,
    toggleLifecycle,
    toggleStop,
    toggleDelegated,
    toggleAskQuestion,
    permissionBlockedText,
    updateArtifact,
    updateSummary,
    updateAllBusy,
    updateAgent,
    updateAll,
    addProfile,
    toggleProfile,
    removeProfile,
    syncProfile,
    dismissDiscoveredProfile,
    revealProfile,
    openMenuKey,
    toggleOpenMenu,
    closeOpenMenu,
    revealFile,
    openFile,
    setPromptVariant,
    mcpExampleJson,
    mcpExampleToml,
    mcpJsonCopied,
    mcpTomlCopied,
    copyMcpExample,
    copyPrompt,
  };
}
