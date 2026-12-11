// Agent task settings: enable confirmation, readiness, and working-directory management.
import { ref } from "vue";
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
  AgentTaskWorkspace,
  RexSessionMode,
} from "../../lib/types";
import { supportsAgentTasks } from "../../lib/platform";
import type { SettingsCore } from "./context";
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

export function useAgentTasks(core: SettingsCore, nav: Pick<SettingsNav, "navigate" | "gotoSettingsTarget">) {
  const { t } = useI18n();
  const { config, persist } = core;

  const taskWorkspaces = ref<AgentTaskWorkspace[]>([]);
  const taskReadiness = ref<AgentTaskReadiness[]>([]);
  const rexAvailable = ref<boolean | null>(null);
  const taskSettingsBusy = ref(false);
  const taskSettingsMessage = ref("");
  const workspacePanelOpen = ref(false);
  const workspaceMenuPath = ref<string | null>(null);
  let taskSettingsInflight: Promise<void> | null = null;
  const readinessInflight = new Map<
    AgentKind,
    Promise<AgentTaskReadiness | undefined>
  >();

  async function refreshTerminalStatus() {
    try {
      const status = await agentTaskTerminalStatus();
      rexAvailable.value = status.rexAvailable;
    } catch {
      rexAvailable.value = null;
    }
  }

  async function refreshAgentTaskSettings(scan = false) {
    taskSettingsBusy.value = true;
    taskSettingsMessage.value = "";
    try {
      [taskWorkspaces.value, taskReadiness.value] = await Promise.all([
        agentTaskWorkspaces(scan),
        agentTaskReadiness({ force: scan }),
      ]);
      await refreshTerminalStatus();
    } catch (e) {
      taskSettingsMessage.value = String(e);
    } finally {
      taskSettingsBusy.value = false;
    }
  }

  async function ensureAgentTaskSettings(force = false) {
    if (!supportsAgentTasks) return;
    if (taskSettingsInflight) {
      await taskSettingsInflight;
      if (!force) return;
    }
    const run = refreshAgentTaskSettings(force);
    taskSettingsInflight = run.finally(() => {
      if (taskSettingsInflight === run) taskSettingsInflight = null;
    });
    await taskSettingsInflight;
  }

  // Probe a single agent (login-shell lookup + `--version`) instead of all five. Used by the
  // integration tab for the agents whose card reports a version requirement.
  async function ensureAgentReadiness(
    kind: AgentKind,
  ): Promise<AgentTaskReadiness | undefined> {
    const existing = taskReadiness.value.find((item) => item.kind === kind);
    if (existing) return existing;
    const inflight = readinessInflight.get(kind);
    if (inflight) return inflight;
    const run = (async () => {
      const items = await agentTaskReadiness({ kind });
      const item = items.find((entry) => entry.kind === kind) ?? items[0];
      if (item) {
        const rest = taskReadiness.value.filter((entry) => entry.kind !== kind);
        taskReadiness.value = [...rest, item];
      }
      return item;
    })();
    const tracked = run.finally(() => {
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
    if (issue === "binary") {
      await openPath(AGENT_INSTALL_DOCS[kind]);
      return;
    }
    nav.navigate({ page: "agents", child: kind });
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

  return {
    taskWorkspaces,
    taskReadiness,
    rexAvailable,
    taskSettingsBusy,
    taskSettingsMessage,
    workspacePanelOpen,
    workspaceMenuPath,
    refreshAgentTaskSettings,
    ensureAgentTaskSettings,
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
