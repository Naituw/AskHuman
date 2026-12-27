// Agent task settings: enable confirmation, readiness, and working-directory management.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  agentTaskReadiness,
  agentTaskTerminalStatus,
  agentTaskTestTerminal,
  agentTaskWorkspaceAdd,
  agentTaskWorkspaceForget,
  agentTaskWorkspaceHide,
  agentTaskWorkspacePin,
  agentTaskWorkspaces,
  openPath,
} from "../../lib/ipc";
import type {
  AgentKind,
  AgentTaskReadiness,
  AgentTaskTerminal,
  AgentTaskTerminalStatus,
  AgentTaskWorkspace,
  RexSessionMode,
} from "../../lib/types";
import { supportsAgentTasks } from "../../lib/platform";
import type { SettingsCore } from "./context";
import { AGENT_IDS } from "./nav";
import type { ReadinessIssue } from "./readiness";
import type { SettingsNav } from "./useSettingsRoute";

/** Each Agent's official install guide: the readiness "CLI unavailable" link opens it, and the New Task window reuses it. */
export const AGENT_INSTALL_DOCS: Record<AgentKind, string> = {
  claude: "https://docs.anthropic.com/en/docs/claude-code/getting-started",
  codex: "https://developers.openai.com/codex/cli/",
  cursor: "https://cursor.com/docs/cli/installation",
  grok: "https://docs.x.ai/build/overview",
  pi: "https://github.com/earendil-works/pi",
  antigravity: "https://www.agy.dev/docs/",
  dsh: "https://www.npmjs.com/package/@deepseek-ai/dsh",
};

export function useAgentTasks(
  core: SettingsCore,
  nav: Pick<SettingsNav, "navigate" | "gotoSettingsTarget">,
  tasksVisible: () => boolean,
) {
  const { t } = useI18n();
  const { config, persist } = core;

  const taskWorkspaces = ref<AgentTaskWorkspace[]>([]);
  const readiness = ref<AgentTaskReadiness[]>([]);
  // Individual version probes must never make a channel claim that no Agent can start.
  const taskReadiness = computed(() => readiness.value.length === AGENT_IDS.length ? readiness.value : []);
  const terminalStatus = ref<AgentTaskTerminalStatus>();
  const rexAvailable = computed(() => terminalStatus.value?.rexAvailable ?? null);
  const daemonService = computed(() => terminalStatus.value?.daemonService);
  const taskSettingsBusy = ref(false);
  const taskSettingsMessage = ref("");
  const workspacePanelOpen = ref(false);
  const workspaceMenuPath = ref<string | null>(null);
  let taskSettingsInflight: Promise<void> | null = null;
  let readinessGeneration = 0;
  const readinessInflight = new Map<
    AgentKind,
    Promise<AgentTaskReadiness | undefined>
  >();

  async function refreshTerminalStatus(generation = readinessGeneration) {
    const status = await agentTaskTerminalStatus().catch(() => undefined);
    if (generation === readinessGeneration) terminalStatus.value = status;
  }

  async function refreshAgentTaskSettings(scan = false) {
    const generation = readinessGeneration;
    taskSettingsBusy.value = true;
    taskSettingsMessage.value = "";
    try {
      const [workspaces, items] = await Promise.all([
        agentTaskWorkspaces(scan),
        agentTaskReadiness({ force: scan }),
      ]);
      if (generation !== readinessGeneration) return;
      taskWorkspaces.value = workspaces;
      readiness.value = items;
      await refreshTerminalStatus(generation);
    } catch (e) {
      if (generation === readinessGeneration) taskSettingsMessage.value = String(e);
    } finally {
      if (generation === readinessGeneration) taskSettingsBusy.value = false;
    }
  }

  async function ensureAgentTaskSettings(force = false) {
    if (!supportsAgentTasks) return;
    if (taskSettingsInflight) {
      await taskSettingsInflight;
      if (!force) return;
    }
    const run = refreshAgentTaskSettings(force).finally(() => {
      if (taskSettingsInflight === run) taskSettingsInflight = null;
    });
    taskSettingsInflight = run;
    await run;
  }

  function invalidateAgentReadiness(kind: AgentKind) {
    // A new visit must start its own read even if the previous batch is still running.
    readinessGeneration++;
    taskSettingsInflight = null;
    readinessInflight.delete(kind);
    readiness.value = readiness.value.filter(item => item.kind !== kind);
    if (tasksVisible() && config.value?.agentTasks.enabled) void ensureAgentTaskSettings();
    else taskSettingsBusy.value = false;
  }

  // Probe a single agent (login-shell lookup + `--version`) instead of all agents. Used by the
  // integration tab for the agents whose card reports a version requirement.
  async function ensureAgentReadiness(
    kind: AgentKind,
  ): Promise<AgentTaskReadiness | undefined> {
    const existing = readiness.value.find((item) => item.kind === kind);
    if (existing) return existing;
    const inflight = readinessInflight.get(kind);
    if (inflight) return inflight;
    const tracked = agentTaskReadiness({ kind }).then(items => {
      if (readinessInflight.get(kind) !== tracked) return undefined;
      const item = items.find((entry) => entry.kind === kind) ?? items[0];
      if (item) {
        const rest = readiness.value.filter((entry) => entry.kind !== kind);
        readiness.value = [...rest, item];
      }
      return item;
    }).finally(() => {
      if (readinessInflight.get(kind) === tracked) readinessInflight.delete(kind);
    });
    readinessInflight.set(kind, tracked);
    return tracked;
  }

  const ensurePiReadiness = () => ensureAgentReadiness("pi");
  const ensureCodexReadiness = () => ensureAgentReadiness("codex");

  // 开启走确认弹层（列出保活/登录项等副作用，用户点「继续开启」才生效）；关闭直接持久化。
  const agentTasksConfirmOpen = ref(false);

  async function toggleAgentTasks() {
    if (!config.value) return;
    if (config.value.agentTasks.enabled) {
      // 先回退开关，待弹层确认后再真正开启。
      config.value.agentTasks.enabled = false;
      agentTasksConfirmOpen.value = true;
      return;
    }
    await persist();
    await refreshAgentTaskSettings(false);
  }

  async function confirmEnableAgentTasks() {
    agentTasksConfirmOpen.value = false;
    if (!config.value) return;
    config.value.agentTasks.enabled = true;
    config.value.general.daemonLifecycle = "keepalive";
    await persist();
    await refreshAgentTaskSettings(false);
  }

  async function pickTaskWorkspace() {
    if (taskSettingsBusy.value) return;
    taskSettingsBusy.value = true;
    taskSettingsMessage.value = "";
    try {
      const selection = await openDialog({
        directory: true,
        multiple: false,
        title: t("settings.agentTasks.chooseWorkspace"),
      });
      const path = Array.isArray(selection) ? selection[0] : selection;
      if (!path) return;
      await agentTaskWorkspaceAdd(path);
      await refreshAgentTaskSettings(false);
    } catch (e) {
      taskSettingsMessage.value = String(e);
    } finally {
      taskSettingsBusy.value = false;
    }
  }

  async function mutateTaskWorkspace(
    action: "pin" | "hide" | "forget",
    workspace: AgentTaskWorkspace,
  ) {
    workspaceMenuPath.value = null;
    taskSettingsMessage.value = "";
    try {
      if (action === "pin") await agentTaskWorkspacePin(workspace.path, !workspace.pinned);
      if (action === "hide") await agentTaskWorkspaceHide(workspace.path, !workspace.hidden);
      if (action === "forget") await agentTaskWorkspaceForget(workspace.path);
      await refreshAgentTaskSettings(false);
    } catch (e) {
      taskSettingsMessage.value = String(e);
    }
  }

  function openWorkspacePanel() {
    workspaceMenuPath.value = null;
    taskSettingsMessage.value = "";
    workspacePanelOpen.value = true;
    // 冷扫描只在真正管理工作目录时做（onMounted 不扫）：扫描要读五家 Agent 的会话元数据，
    // 打开设置页就扫既浪费也曾连环触发 macOS 文件权限弹窗。
    void refreshAgentTaskSettings(true);
  }

  function closeWorkspacePanel() {
    workspaceMenuPath.value = null;
    workspacePanelOpen.value = false;
  }

  function toggleWorkspaceMenu(path: string) {
    workspaceMenuPath.value = workspaceMenuPath.value === path ? null : path;
  }

  function workspaceAgents(workspace: AgentTaskWorkspace): string {
    if (workspace.agents.length === 0) return t("settings.agentTasks.manuallyAdded");
    const labels: Record<AgentKind, string> = {
      claude: "Claude Code",
      codex: "Codex",
      cursor: "Cursor",
      grok: "Grok",
      pi: "Pi",
      antigravity: "Antigravity",
      dsh: "DeepSeek Harness",
    };
    return workspace.agents.map((kind) => labels[kind]).join(" · ");
  }

  function workspaceLastUsed(workspace: AgentTaskWorkspace): string {
    if (!workspace.lastUsedAt) return "";
    return t("settings.agentTasks.lastUsed", {
      time: new Date(workspace.lastUsedAt * 1000).toLocaleString(),
    });
  }

  async function openReadinessIssue(kind: AgentKind, issue: ReadinessIssue) {
    if (issue === "binary" && core.everydayIntegrationsReadOnly.value) {
      await openPath(AGENT_INSTALL_DOCS[kind]);
      return;
    }
    nav.navigate({ page: "agents", child: kind });
    if (issue === "binary") {
      await nav.gotoSettingsTarget(`cli-command-${kind}`, `${kind}-launch`);
      return;
    }
    // The lifecycle row exists only in an integrated Agent's page; for any other Agent the person
    // lands on its integration group, where the integration mode is switched on first.
    await nav.gotoSettingsTarget(
      issue === "lifecycle" ? `lifecycle-${kind}` : `integration-${kind}`,
      `integration-${kind}`,
    );
  }

  async function changeAgentTaskTerminal(terminal: AgentTaskTerminal) {
    if (!config.value) return;
    if ((config.value.agentTasks.terminal ?? "system") === terminal) return;
    config.value.agentTasks.terminal = terminal;
    taskSettingsMessage.value = "";
    await persist();
    await refreshTerminalStatus();
  }

  async function changeRexSessionMode(mode: RexSessionMode) {
    if (!config.value) return;
    config.value.agentTasks.rexSessionMode = mode;
    await persist();
  }

  async function testAgentTaskTerminal() {
    taskSettingsMessage.value = "";
    try {
      await agentTaskTestTerminal();
      taskSettingsMessage.value = t("settings.agentTasks.terminalTestDone");
    } catch (e) {
      taskSettingsMessage.value = String(e);
    }
  }

  function agentReadiness(kind: AgentKind): AgentTaskReadiness | null {
    return readiness.value.find((item) => item.kind === kind) ?? null;
  }

  return {
    taskWorkspaces,
    taskReadiness,
    agentReadiness,
    rexAvailable,
    daemonService,
    taskSettingsBusy,
    taskSettingsMessage,
    workspacePanelOpen,
    workspaceMenuPath,
    refreshAgentTaskSettings,
    ensureAgentTaskSettings,
    invalidateAgentReadiness,
    ensureAgentReadiness,
    ensurePiReadiness,
    ensureCodexReadiness,
    agentTasksConfirmOpen,
    toggleAgentTasks,
    confirmEnableAgentTasks,
    pickTaskWorkspace,
    mutateTaskWorkspace,
    openWorkspacePanel,
    closeWorkspacePanel,
    toggleWorkspaceMenu,
    workspaceAgents,
    workspaceLastUsed,
    openReadinessIssue,
    changeAgentTaskTerminal,
    changeRexSessionMode,
    testAgentTaskTerminal,
  };
}
