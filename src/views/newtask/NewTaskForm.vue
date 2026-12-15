<script setup lang="ts">
// Shared by the standalone window and embedded console. The host handles post-launch navigation.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  agentTaskReadiness,
  antigravityLaunchStatus,
  type AntigravityLaunchStatus,
  codexLaunchStatus,
  type CodexLaunchStatus,
  cursorLaunchStatus,
  type CursorLaunchStatus,
  dshLaunchStatus,
  type DshLaunchStatus,
  newTaskInit,
  newTaskLaunch,
  newTaskProjects,
  newTaskProjectsRefreshed,
  openPath,
  openSettings,
  projectKeyOf,
  todosList,
} from "../../lib/ipc";
import type {
  AgentKind,
  AgentTaskReadiness,
  NewTaskOptions,
  NewTaskProject,
  PopupSubmitKey,
  TaskSkillsResult,
  TodoEntry,
} from "../../lib/types";
import {
  connectDesktopV7,
  type ConsoleHost,
  type DesktopV7Client,
  type RemoteTaskOptions,
  type RemoteTaskSkills,
  type RemoteTaskStatus,
  type RemoteTaskTodos,
} from "../../lib/desktopV7";
import { AGENT_INSTALL_DOCS } from "../settings/useAgentTasks";
import { todoLink } from "../../lib/todoRefs";
import { displayProjectPath } from "../../lib/projectPath";
import { basename } from "../console/model";
import { primaryModifierPressed, primaryShortcutLabel } from "../../lib/platform";
import { antigravityLaunchDescription } from "../../lib/antigravityLaunch";
import { codexLaunchDescription } from "../../lib/codexLaunch";
import { cursorLaunchDescription } from "../../lib/cursorLaunch";
import { dshLaunchDescription } from "../../lib/dshLaunch";
import LaunchPermission from "./LaunchPermission.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import NewTaskMark from "./NewTaskMark.vue";
import SkillPickerPopover from "./SkillPickerPopover.vue";
import { extractSlashQuery, removeSlashQuery, type SlashQuery } from "./slashQuery";
import { draftOf, markOfDraft, normalizeLabel, MAX_LABEL_CHARS } from "../../lib/sessionMarks";
import { useTaskSettings } from "./useTaskSettings";
import { useTaskSkills } from "./useTaskSkills";

const { t, te } = useI18n();

const props = defineProps<{
  /** 锁定项目（控制台内嵌版）：项目区只读展示、不加载候选下拉。 */
  lockProject?: string | null;
  /** 初始预选（窗口版 URL 参数）；挂载时应用。 */
  initialProject?: string | null;
  initialTodo?: string | null;
  /** Initial target Mac host ID (`"local"` or paired remote Mac host ID). */
  initialHost?: string | null;
  /** Optional host list supplied by AgentsView; standalone window loads via desktopV7. */
  hosts?: readonly ConsoleHost[];
}>();

const emit = defineEmits<{
  launched: [targetHost?: string, agentKey?: string | null, launchOpId?: string | null];
}>();

// ===== Multi-Mac target host =====
const targetHost = ref<string>(props.initialHost || "local");
const isRemoteHost = computed(() => targetHost.value !== "local");
const discoveredHosts = ref<ConsoleHost[]>([]);
const availableHosts = computed<ConsoleHost[]>(() => {
  const list = props.hosts?.length ? [...props.hosts] : discoveredHosts.value;
  return list.length > 1 ? list : [];
});
const currentRemoteHost = computed<ConsoleHost | null>(() =>
  isRemoteHost.value
    ? availableHosts.value.find((h) => h.hostId === targetHost.value) ??
      discoveredHosts.value.find((h) => h.hostId === targetHost.value) ??
      null
    : null,
);
const remoteHostOnline = computed(() => !isRemoteHost.value || (currentRemoteHost.value?.online ?? true));
const remoteOptions = ref<RemoteTaskOptions | null>(null);
const remoteOptionsLoading = ref(false);
const remoteOptionsError = ref("");
const remoteLockedUnmatched = ref(false);
let localPermissionPrompt = "ask";
let hostGeneration = 0;
let v7Client: DesktopV7Client | null = null;
let v7Off: (() => void) | null = null;
const taskWaiters = new Map<string, (res: { ok: boolean; body?: Record<string, unknown>; error?: string }) => void>();

/**
 * No answer came back, from the other Mac or from the daemon waiting for it. The request may well
 * have reached that Mac, so what became of it is not known; a refusal is a different error.
 */
class RemoteOutcomeUnknown extends Error {}

function sendRemoteTaskOp(
  operation: Record<string, unknown>,
  gen: number,
  timeoutMs = 20_000,
): Promise<Record<string, unknown>> {
  const host = targetHost.value;
  if (!v7Client || host === "local") {
    return Promise.reject(new Error("Remote host connection unavailable"));
  }
  const opId = crypto.randomUUID();
  return new Promise((resolve, reject) => {
    const timer = window.setTimeout(() => {
      taskWaiters.delete(opId);
      reject(new RemoteOutcomeUnknown("Remote task request timed out"));
    }, timeoutMs);
    taskWaiters.set(opId, (res) => {
      window.clearTimeout(timer);
      if (res.ok && res.body) resolve(res.body);
      else if (res.error === "timeout") reject(new RemoteOutcomeUnknown(res.error));
      else reject(new Error(res.error || "Remote task operation failed"));
    });
    v7Client!
      .send({ op: "targetTask", targetHost: host, opId, generation: gen, operation })
      .catch((err) => {
        window.clearTimeout(timer);
        taskWaiters.delete(opId);
        reject(err);
      });
  });
}

// ===== init =====
const popupSubmitKey = ref<PopupSubmitKey>("cmdEnter");
const submitWithBareEnter = computed(() => popupSubmitKey.value === "enter");
const submitKeyLabel = computed(() =>
  submitWithBareEnter.value ? "↵" : primaryShortcutLabel("enter")
);
/** `agentTasks.permissionPrompt`（G6）：ask 显示单选，另两态为固定模式。 */
const permissionPrompt = ref<string>("ask");
const loaded = ref(false);

const locked = computed(() => !!props.lockProject);

// ===== 项目 =====
const projects = ref<NewTaskProject[]>([]);
const selectedProject = ref("");
/** The selected workspace’s project key, used to look up todos. */
const projectKey = ref("");

const projectsWorkspace = computed(() =>
  projects.value.filter((p) => p.source === "workspace")
);
const projectsTodos = computed(() =>
  projects.value.filter((p) => p.source !== "workspace")
);

const lockedPath = computed(() => displayProjectPath(props.lockProject ?? ""));

/** 预选项目不在候选中（如待办项目未入 workspace 索引）→ 兜底追加，保持选中稳定。 */
function applyProjects(list: NewTaskProject[]): void {
  if (
    selectedProject.value &&
    !list.some((p) => p.path === selectedProject.value)
  ) {
    list = list.concat({
      path: selectedProject.value,
      label: basename(selectedProject.value),
      pinned: false,
      source: "todos",
    });
  }
  projects.value = list;
  if (!selectedProject.value) {
    selectedProject.value = list[0]?.path ?? "";
  }
}

// ===== 任务来源（G3/G7/G8）=====
const todos = ref<TodoEntry[]>([]);
/** 选中的待办**快照**（IM D31 语义：并发删除仍按快照启动）；null = 直接输入。 */
const selectedTodo = ref<{
  id: string;
  text: string;
  project: string;
  attachments: NonNullable<TodoEntry["attachments"]>;
} | null>(null);
/** 选中的待办已被别处删除（仍可按快照启动，仅提示）。 */
const todoMissing = ref(false);
const inputText = ref("");
let todoSequence = 0;
let todoToPreselect: string | null = null;

async function loadTodosFor(path: string): Promise<void> {
  const current = ++todoSequence;
  const gen = hostGeneration;
  if (!path) return;

  if (isRemoteHost.value) {
    try {
      const res = (await sendRemoteTaskOp(
        { kind: "todos", body: { workspaceId: path } },
        gen,
      )) as unknown as RemoteTaskTodos;
      if (current !== todoSequence || gen !== hostGeneration) return;
      projectKey.value = path;
      const entries: TodoEntry[] = (res.todos ?? []).map((item) => ({
        id: item.id,
        text: item.text,
        createdAtMs: 0,
        attachments: item.attachments
          ? Array.from({ length: item.attachments }, (_, idx) => ({
              id: `${item.id}-${idx}`,
              name: "",
              path: "",
              sourcePath: "",
              storage: "managed" as const,
              size: 0,
              isImage: false,
              available: false,
            }))
          : undefined,
      }));
      todos.value = entries;
      if (todoToPreselect) {
        const entry = entries.find((item) => item.id === todoToPreselect);
        todoToPreselect = null;
        if (entry) selectTodo(entry);
      } else {
        todoMissing.value = !!selectedTodo.value && !entries.some((item) => item.id === selectedTodo.value?.id);
      }
    } catch (err) {
      if (current !== todoSequence || gen !== hostGeneration) return;
      console.warn("remote new-task todos load failed", err);
      todos.value = [];
    }
    return;
  }

  try {
    const key = await projectKeyOf(path);
    if (current !== todoSequence || gen !== hostGeneration) return;
    const entries = key ? await todosList(key) : [];
    if (current !== todoSequence || gen !== hostGeneration) return;
    projectKey.value = key;
    todos.value = entries;
    if (todoToPreselect) {
      const entry = entries.find((item) => item.id === todoToPreselect);
      todoToPreselect = null;
      if (entry) selectTodo(entry);
    } else {
      todoMissing.value = !!selectedTodo.value && !entries.some((item) => item.id === selectedTodo.value?.id);
    }
  } catch (err) {
    if (current !== todoSequence || gen !== hostGeneration) return;
    console.warn("new-task todos load failed", err);
    todos.value = [];
  }
}

async function onProjectChange(): Promise<void> {
  selectManual();
  projectKey.value = "";
  todos.value = [];
  launchError.value = "";
  launchUnknown.value = false;
  await loadTodosFor(selectedProject.value);
}

function selectManual(): void {
  todoToPreselect = null;
  selectedTodo.value = null;
  todoMissing.value = false;
}

function selectTodo(entry: TodoEntry): void {
  todoToPreselect = null;
  selectedTodo.value = {
    id: entry.id,
    text: entry.text,
    project: projectKey.value,
    attachments: (entry.attachments ?? []).map((attachment) => ({ ...attachment })),
  };
  todoMissing.value = false;
}

// ===== Agent（G4/G5）=====
const readiness = ref<AgentTaskReadiness[] | null>(null);
const selectedKind = ref<AgentKind | null>(null);
const LAST_AGENT_KEY = "askhuman.task.last-agent";
const lastAgentStorageKey = () =>
  isRemoteHost.value ? `${LAST_AGENT_KEY}.${targetHost.value}` : LAST_AGENT_KEY;
const desktop = ref<CodexLaunchStatus | null>(null);
/** Where a new Cursor task would run; `null` while unknown, which leaves Cursor judged by its own readiness. */
const cursorLaunch = ref<CursorLaunchStatus | null>(null);
/** Where a new Antigravity task would run; `null` while unknown, which leaves it judged by its own readiness. */
const antigravityLaunch = ref<AntigravityLaunchStatus | null>(null);
/** Where a new DeepSeek Harness task would run; `null` while unknown, which leaves it judged by its own readiness. */
const dshLaunch = ref<DshLaunchStatus | null>(null);
const operationId = ref<string>(crypto.randomUUID());

// The mark the task's session will wear (docs/specs/session-marks.md §7). It is put on the session when the Agent first
// reports, which needs a launch id: only a terminal task has one. A desktop task starts without. Another Mac says whether
// its task would run in a terminal (`markPreset` of its options) and arms the mark itself; one that does not say is older.
const markDraft = ref(draftOf(null, "red"));
// A new epoch closes the section and forgets what was opened in it.
const markEpoch = ref(0);
const desktopRoute = computed(() => {
  switch (selectedKind.value) {
    case "codex":
      return desktop.value?.target === "desktop";
    case "cursor":
      return cursorLaunch.value?.target === "desktop";
    case "antigravity":
      return antigravityLaunch.value?.target === "desktop";
    case "dsh":
      return true;
    default:
      return false;
  }
});
const markAllowed = computed(() => {
  if (!selectedKind.value) return false;
  if (!isRemoteHost.value) return !desktopRoute.value;
  return remoteOptions.value?.agents.find((agent) => agent.kind === selectedKind.value)?.markPreset === true;
});
const markError = computed(() =>
  markAllowed.value && normalizeLabel(markDraft.value.label) === null ? t("sessionMarks.editor.labelInvalid", { n: MAX_LABEL_CHARS }) : "",
);
function resetMark(): void {
  markDraft.value = draftOf(null, "red");
  markEpoch.value += 1;
}

function agentAvailable(item: AgentTaskReadiness): boolean {
  if (isRemoteHost.value) return item.ready;
  if (item.kind === "codex") return !!desktop.value?.target;
  if (item.kind === "cursor" && cursorLaunch.value) return !!cursorLaunch.value.target;
  if (item.kind === "antigravity" && antigravityLaunch.value) return !!antigravityLaunch.value.target;
  if (item.kind === "dsh" && dshLaunch.value) return !!dshLaunch.value.target;
  return item.ready;
}
/** Said under Antigravity always: its App route is the usual one and the reasons it cannot run are not the CLI's. */
const antigravityRouteNote = computed(() =>
  antigravityLaunch.value ? antigravityLaunchDescription(antigravityLaunch.value, t) : null,
);
/** Said under DeepSeek Harness always: a running host is the usual route and why it cannot run is not the CLI's. */
const dshRouteNote = computed(() => (dshLaunch.value ? dshLaunchDescription(dshLaunch.value, t) : null));
/** Said under Cursor only when its Agents window is involved; the terminal route reads as it always did. */
const cursorRouteNote = computed(() => {
  const status = cursorLaunch.value;
  if (!status || (status.target !== "desktop" && status.preference !== "desktop")) return null;
  return cursorLaunchDescription(status, t);
});
const footerNote = computed(() => {
  if (selectedKind.value === "codex" && desktop.value?.target === "desktop") return "desktop.launchNote";
  if (selectedKind.value === "cursor" && cursorLaunch.value?.target === "desktop") return "newTask.cursorWindowNote";
  if (selectedKind.value === "antigravity" && antigravityLaunch.value?.target === "desktop") return "newTask.antigravityAppNote";
  if (selectedKind.value === "dsh" && dshLaunch.value) {
    return dshLaunch.value.target === "desktop" ? "newTask.dshHostNote" : "newTask.dshWebNote";
  }
  return "newTask.launchNote";
});
/** Readiness still lists launch-unsupported families for Settings/doctor, never for this picker. */
const launchableReadiness = computed(
  () => readiness.value?.filter((item) => item.launchSupported) ?? null,
);
const targetReady = computed(() => !!launchableReadiness.value?.find(r => r.kind === selectedKind.value && agentAvailable(r)));

async function loadRemoteHostOptions(): Promise<void> {
  const gen = hostGeneration;
  remoteOptionsLoading.value = true;
  remoteOptionsError.value = "";
  remoteLockedUnmatched.value = false;
  try {
    const opts = (await sendRemoteTaskOp({ kind: "options" }, gen)) as unknown as RemoteTaskOptions;
    if (gen !== hostGeneration) return;
    remoteOptions.value = opts;
    permissionPrompt.value =
      opts.permissionMode === "yolo"
        ? "yolo"
        : opts.permissionMode === "agentDefault"
        ? "agent-default"
        : "ask";
    const mapped: NewTaskProject[] = (opts.workspaces ?? []).map((w) => ({
      path: w.id,
      label: w.label,
      pinned: !!w.pinned,
      source: "workspace",
    }));
    if (!locked.value) {
      applyProjects(mapped);
    } else if (props.lockProject) {
      const matched = (opts.workspaces ?? []).find(
        (w) => w.id === props.lockProject || w.path === props.lockProject,
      );
      if (matched) {
        selectedProject.value = matched.id;
      } else {
        // Locked remote path is not in Origin's active workspace list: let the user pick a valid workspace instead of sending a raw path.
        remoteLockedUnmatched.value = true;
        selectedProject.value = "";
        applyProjects(mapped);
      }
    }
    const list: AgentTaskReadiness[] = (opts.agents ?? []).map((a) => ({
      kind: a.kind,
      label: a.label,
      command: a.kind,
      executable: null,
      version: null,
      binaryReady: a.ready,
      lifecycleReady: a.ready,
      integrationReady: a.ready,
      integrationMode: "remote",
      launchSupported: true,
      ready: a.ready,
      missing: a.ready ? [] : ["binary"],
      diagnostics: a.reason ? [a.reason] : [],
    }));
    readiness.value = list;
    const available = list.filter((item) => item.ready);
    let lastAgent: string | null = null;
    try { lastAgent = localStorage.getItem(lastAgentStorageKey()); } catch { /* optional */ }
    selectedKind.value = (available.find((item) => item.kind === lastAgent) ?? available[0])?.kind ?? null;
    permissionChoice.value = readSavedPermission(selectedKind.value);
    if (selectedProject.value) {
      await loadTodosFor(selectedProject.value);
    }
  } catch (err) {
    if (gen !== hostGeneration) return;
    remoteOptionsError.value = String(err);
    readiness.value = [];
  } finally {
    if (gen === hostGeneration) remoteOptionsLoading.value = false;
  }
}

async function onTargetHostChange(): Promise<void> {
  hostGeneration += 1;
  // Preserve inputText across target Mac switches; reset target-specific catalogs & receipts.
  selectManual();
  projects.value = [];
  selectedProject.value = props.lockProject ?? "";
  projectKey.value = "";
  todos.value = [];
  readiness.value = null;
  selectedKind.value = null;
  remoteOptions.value = null;
  remoteOptionsError.value = "";
  remoteLockedUnmatched.value = false;
  permissionPrompt.value = localPermissionPrompt;
  launchError.value = "";
  launchUnknown.value = false;
  clearSkills();
  dismissSkillPicker();
  operationId.value = crypto.randomUUID();
  unansweredCreate = null;
  if (isRemoteHost.value) {
    await loadRemoteHostOptions();
  } else {
    try {
      if (!locked.value) applyProjects(await newTaskProjects());
      await loadTodosFor(selectedProject.value);
    } catch { /* ignore */ }
    void loadReadiness();
  }
}

async function loadReadiness(): Promise<void> {
  if (isRemoteHost.value) return;
  try {
    const [list, status, cursor, antigravity, dsh] = await Promise.all([
      agentTaskReadiness(),
      codexLaunchStatus(true).catch(() => null),
      cursorLaunchStatus(true).catch(() => null),
      antigravityLaunchStatus(true).catch(() => null),
      dshLaunchStatus(true).catch(() => null),
    ]);
    if (isRemoteHost.value) return;
    desktop.value = status;
    cursorLaunch.value = cursor;
    antigravityLaunch.value = antigravity;
    dshLaunch.value = dsh;
    readiness.value = list;
    const available = list.filter((item) => item.launchSupported && agentAvailable(item));
    if (selectedKind.value) {
      if (!available.some((item) => item.kind === selectedKind.value)) selectedKind.value = null;
      return;
    }
    let lastAgent: string | null = null;
    try { lastAgent = localStorage.getItem(lastAgentStorageKey()); } catch { /* Preferences are optional. */ }
    selectedKind.value = (available.find((item) => item.kind === lastAgent) ?? available[0])?.kind ?? null;
  } catch (err) {
    console.warn("new-task readiness failed", err);
    readiness.value = [];
  }
}

function selectAgent(item: AgentTaskReadiness): void {
  if (!item.launchSupported || !agentAvailable(item)) return;
  selectedKind.value = item.kind;
}

/** Missing readiness links: binary opens vendor docs; integration capabilities open the Agent's settings page. */
async function openIssue(
  kind: AgentKind,
  issue: "binary" | "lifecycle" | "integration"
): Promise<void> {
  try {
    if (issue === "binary") {
      await openPath(AGENT_INSTALL_DOCS[kind]);
    } else if (issue === "lifecycle") {
      await openSettings(`agents/${kind}#lifecycle-${kind}`);
    } else {
      await openSettings(`agents/${kind}#integration-${kind}`);
    }
  } catch (err) {
    console.warn("new-task open issue failed", err);
  }
}

// ===== 权限（G6）=====
/** Per-Agent permission choice under `permissionPrompt === "ask"`; isolated per target Mac host. */
const permissionPreferenceKey = (kind: AgentKind) =>
  isRemoteHost.value
    ? `askhuman.task.permission.${targetHost.value}.${kind}`
    : `askhuman.task.permission.${kind}`;
const permissionChoice = ref<"agent-default" | "yolo" | null>(null);
/** The Agents AskHuman has no permission choice for: Pi has no permission mode (the backend's `permission_choice`). */
const NO_PERMISSION_CHOICE: readonly AgentKind[] = ["pi"];
const noPermissionChoice = computed(() => !!selectedKind.value && NO_PERMISSION_CHOICE.includes(selectedKind.value));
function readSavedPermission(kind: AgentKind | null): "agent-default" | "yolo" | null {
  if (!kind || NO_PERMISSION_CHOICE.includes(kind)) return null;
  try {
    const saved = localStorage.getItem(permissionPreferenceKey(kind));
    return saved === "agent-default" || saved === "yolo" ? saved : null;
  } catch {
    return null;
  }
}
function rememberPermission(kind: AgentKind, choice: "agent-default" | "yolo" | null): void {
  if (permissionPrompt.value !== "ask" || NO_PERMISSION_CHOICE.includes(kind)) return;
  if (choice !== "agent-default" && choice !== "yolo") return;
  try {
    localStorage.setItem(permissionPreferenceKey(kind), choice);
  } catch { /* Preferences are optional. */ }
}
const effectivePermission = computed<"agent-default" | "yolo" | null>(() => {
  if (noPermissionChoice.value) return "agent-default";
  if (permissionPrompt.value === "agent-default") return "agent-default";
  if (permissionPrompt.value === "yolo") return "yolo";
  return permissionChoice.value;
});

const remoteAgentTaskOptions = computed<NewTaskOptions | null>(() => {
  if (!isRemoteHost.value || !selectedKind.value || !remoteOptions.value) return null;
  const agent = remoteOptions.value.agents.find((a) => a.kind === selectedKind.value);
  if (!agent) return null;
  const def = agent.defaultModel && typeof agent.defaultModel === "object" ? agent.defaultModel : null;
  return {
    listed: (agent.models?.length ?? 0) > 0,
    default: {
      label: def?.label ?? (typeof agent.defaultModel === "string" ? agent.defaultModel : undefined),
      efforts: def?.efforts ?? [],
      defaultEffort: def?.defaultEffort ?? agent.defaultEffort ?? undefined,
      fastSupported: def?.fastSupported,
      maxRequired: def?.maxRequired ?? undefined,
    },
    models: (agent.models ?? []).map((m) => ({
      id: m.id,
      label: m.label,
      note: m.note ?? undefined,
      efforts: m.efforts ?? [],
      defaultEffort: m.defaultEffort ?? undefined,
      fastSupported: m.fastSupported ?? m.supportsFast,
      maxRequired: m.maxRequired ?? undefined,
    })),
    speedControl: agent.speedControl ?? agent.supportsFast ?? false,
    maxControl: agent.maxControl ?? false,
  };
});

// Model preferences and per-task Fast / Max settings follow the iOS composer rules.
const {
  options: taskOptions, loading: optionsLoading, failed: optionsFailed,
  modelId, effortId, model: pickedModel, effortChoices, defaultEffort, offersModels,
  speedControl, supportsFast, fast, fastWasReset, speed, maxControl,
  maxRequired, maxBlocked, allowMax, reload: loadTaskOptions,
  selectModel, selectEffort, setFast, remember: rememberChoices, resetTask: resetTaskChoices,
} = useTaskSettings(selectedKind, {
  isRemote: isRemoteHost,
  hostId: targetHost,
  options: remoteAgentTaskOptions,
});
const modelSearch = ref("");
watch(selectedKind, (next) => {
  modelSearch.value = "";
  permissionChoice.value = readSavedPermission(next);
});
const filteredModels = computed(() => {
  const all = taskOptions.value?.models ?? [];
  const needle = modelSearch.value.trim().toLowerCase();
  const matches = all.filter(m => !needle || m.label.toLowerCase().includes(needle) || m.id.toLowerCase().includes(needle));
  // Keep the current selection visible even while the user searches for its replacement.
  if (pickedModel.value && !matches.some(m => m.id === pickedModel.value?.id)) return [pickedModel.value, ...matches];
  return matches;
});
function chooseModel(event: Event): void {
  selectModel((event.target as HTMLSelectElement).value || null);
  modelSearch.value = "";
}
const willUse = computed(() => {
  if (!maxControl.value) return null;
  return { label: pickedModel.value?.label ?? taskOptions.value?.default.label ?? t("newTask.cursorDefaultModel"), maxRequired: maxRequired.value };
});
function maxMark(required: boolean | null | undefined): string {
  if (required === true) return t("newTask.cursorMaxRequiredMark");
  if (required === false) return t("newTask.cursorMaxNotRequiredMark");
  return t("newTask.cursorMaxUnknownMark");
}
const maxUnknown = computed(() => maxControl.value && !allowMax.value && maxRequired.value == null);
function effortLabel(id: string): string {
  const key = `newTask.efforts.${id}`;
  return te(key) ? t(key) : id;
}

async function fetchRemoteSkills(
  workspaceId: string,
  agentKind: AgentKind,
  forceReload?: boolean,
): Promise<TaskSkillsResult> {
  const gen = hostGeneration;
  const reqId = crypto.randomUUID();
  const res = (await sendRemoteTaskOp(
    {
      kind: "skills",
      body: { reqId, workspaceId, agentKind, ...(forceReload ? { forceReload: true } : {}) },
    },
    gen,
  )) as unknown as RemoteTaskSkills;
  if (res.status !== "ok") {
    throw new Error(res.reason || res.status);
  }
  return {
    deliveryMode: res.deliveryMode,
    skills: res.skills ?? [],
    truncated: !!res.truncated,
  };
}

const {
  catalog, loading: skillsLoading, failed: skillsFailed, deliveryMode, truncated,
  selectedSkills, chipItems, hasUnavailable, addSkill, removeSkill, clearSkills, reload: reloadSkills,
} = useTaskSkills(selectedProject, selectedKind, {
  hostId: targetHost,
  fetchRemote: fetchRemoteSkills,
});
const skillListId = useId();
const taskInput = ref<HTMLTextAreaElement>();
const skillButton = ref<HTMLButtonElement>();
const skillPicker = ref<InstanceType<typeof SkillPickerPopover>>();
const browseSkills = ref(false);
const slashQuery = ref<SlashQuery | null>(null);
const pickerAnchor = computed(() => browseSkills.value ? skillButton.value : slashQuery.value ? taskInput.value : undefined);
const deliveryHint = computed(() => {
  if (deliveryMode.value === "firstNativeRestGuided" && selectedSkills.value.length >= 2) {
    const agent = launchableReadiness.value?.find((item) => item.kind === selectedKind.value)?.label;
    return t("newTask.skills.firstNative", { agent });
  }
  if (deliveryMode.value === "guidedAll" && selectedSkills.value.length) return t("newTask.skills.guided");
  return "";
});

let dismissedSlashQuery: SlashQuery | null = null;
let composing = false;
let imeKeydown = false;

function dismissSkillPicker(restoreFocus = false) {
  const anchor = pickerAnchor.value;
  if (slashQuery.value) dismissedSlashQuery = slashQuery.value;
  browseSkills.value = false;
  slashQuery.value = null;
  if (restoreFocus) anchor?.focus({ preventScroll: true });
}

watch([selectedProject, selectedKind], () => dismissSkillPicker());

function syncSlashQuery(event?: Event) {
  const input = taskInput.value;
  if (!input || !selectedKind.value || browseSkills.value || composing || imeKeydown || (event as InputEvent | undefined)?.isComposing) return;
  const match = extractSlashQuery(input.value, input.selectionStart, input.selectionEnd);
  if (match && dismissedSlashQuery?.start === match.start && dismissedSlashQuery.end === match.end && dismissedSlashQuery.query === match.query) return;
  dismissedSlashQuery = null;
  slashQuery.value = match;
}

function onCompositionStart() {
  composing = true;
  slashQuery.value = null;
}

function onCompositionEnd() {
  composing = false;
  imeKeydown = false;
  syncSlashQuery();
}

function onInputKeyup(event: KeyboardEvent) {
  imeKeydown = false;
  if (event.isComposing || event.keyCode === 229) return;
  if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"].includes(event.key)) syncSlashQuery();
}

function toggleSkillPicker() {
  const open = !browseSkills.value;
  dismissSkillPicker();
  browseSkills.value = open;
}

async function pickSkill(name: string) {
  if (!addSkill(name) && !selectedSkills.value.includes(name)) return;
  const match = slashQuery.value;
  const input = taskInput.value;
  if (!match || !input) return;

  const next = removeSlashQuery(input.value, match);
  dismissSkillPicker();
  inputText.value = next.text;
  await nextTick();
  input.focus({ preventScroll: true });
  input.setSelectionRange(next.caret, next.caret);
}

// ===== 任务拼装与校验（spec §3.3）=====
const MAX_TASK_CHARS = 3000;

// The new session can look up a pending todo only in its own project.
const linkTodo = computed(() =>
  !todoMissing.value && selectedTodo.value?.project === projectKey.value
);
const finalTask = computed(() => {
  const input = inputText.value.trim();
  if (selectedTodo.value) {
    const { text, id } = selectedTodo.value;
    const base = linkTodo.value ? t("popup.todos.mergeLine", { text: todoLink(text, id) }) : text.trim();
    return input ? `${base}\n\n${input}` : base;
  }
  return input;
});
const taskChars = computed(() => [...finalTask.value].length);
const tooLong = computed(() => taskChars.value > MAX_TASK_CHARS);

// A pre-upgrade pending create must keep its original receipt and inherited speed. Assigning
// a new id merely because this form now defaults to explicit standard could duplicate the task.
const pendingVersion = ref(0);
function readPendingCreate(): { storageKey: string; key: string; submittedSpeed: "standard" | "fast" | undefined; inheritedSpeed: boolean; id: string | null } | null {
  const kind = selectedKind.value;
  if (kind !== "codex" && kind !== "cursor" && kind !== "antigravity" && kind !== "dsh") return null;
  const base = [selectedProject.value, finalTask.value, effectivePermission.value, selectedTodo.value?.project, selectedTodo.value?.id, selectedTodo.value?.attachments];
  const skills = selectedSkills.value.length ? [selectedSkills.value] : [];
  const storageKey = `${kind}-desktop-pending-create`;
  let saved: { key: string; id: string } | null = null;
  try { saved = JSON.parse(localStorage.getItem(storageKey) || "null"); } catch { /* Ignore malformed local state. */ }
  // Antigravity's and DeepSeek Harness's create receipts only exist from this version, so they have no earlier key to honour.
  const oldKeys = kind === "codex"
    ? [JSON.stringify(base), JSON.stringify([selectedProject.value, finalTask.value, effectivePermission.value, selectedTodo.value?.id])]
    : kind === "cursor"
      ? [JSON.stringify([...base, modelId.value ?? "", maxControl.value ? allowMax.value : false])]
      : [];
  const legacy = !skills.length && !!saved && typeof saved.id === "string" && !effortId.value && !fast.value
    && (kind === "cursor" || !modelId.value) && oldKeys.includes(saved.key);
  const submittedSpeed = legacy ? undefined : speed.value;
  const key = legacy ? saved!.key : JSON.stringify([...base, modelId.value, effortId.value, submittedSpeed, maxControl.value ? allowMax.value : false, ...skills]);
  return { storageKey, key, submittedSpeed, inheritedSpeed: legacy && kind === "codex", id: saved && typeof saved.id === "string" && saved.key === key ? saved.id : null };
}
const pendingCreate = computed(() => { pendingVersion.value; return readPendingCreate(); });

const canLaunch = computed(() => {
  if (isRemoteHost.value) {
    return (
      !launching.value &&
      remoteHostOnline.value &&
      !remoteOptionsLoading.value &&
      !remoteOptionsError.value &&
      targetReady.value &&
      !!selectedProject.value &&
      !!selectedKind.value &&
      !!effectivePermission.value &&
      (finalTask.value.length > 0 || selectedSkills.value.length > 0) &&
      !tooLong.value &&
      !hasUnavailable.value &&
      !maxBlocked.value &&
      !markError.value
    );
  }
  return (
    !launching.value && !optionsLoading.value && !optionsFailed.value && targetReady.value &&
    !!selectedProject.value &&
    !!selectedKind.value &&
    !!effectivePermission.value &&
    (finalTask.value.length > 0 || selectedSkills.value.length > 0) &&
    !tooLong.value &&
    !hasUnavailable.value &&
    !maxBlocked.value &&
    !markError.value
  );
});

// ===== 启动 =====
const launching = ref(false);
const launchError = ref("");
/**
 * The other Mac did not answer a create, so it may or may not have started the task. That is not a
 * failure: the request is durable there, and asking again with the same id gets the answer.
 */
const launchUnknown = ref(false);
/**
 * What the last remote create without an answer asked for. Asking for the same again keeps its
 * request id, which the other Mac answers from its journal instead of starting a second task;
 * asking for something else is another task and takes a new id.
 */
let unansweredCreate: string | null = null;

async function launch(): Promise<void> {
  if (!canLaunch.value || !selectedKind.value || !effectivePermission.value) {
    return;
  }
  launching.value = true;
  launchError.value = "";
  launchUnknown.value = false;
  let launchedAgentKey: string | null = null;
  let launchedOpId: string | null = null;
  const launchedHost = targetHost.value;
  try {
    if (isRemoteHost.value) {
      rememberChoices();
      rememberPermission(selectedKind.value, permissionChoice.value);
      try { localStorage.setItem(lastAgentStorageKey(), selectedKind.value); } catch { /* optional */ }
      const gen = hostGeneration;
      const remoteMark = markAllowed.value ? markOfDraft(markDraft.value) : null;
      const created = {
        workspaceId: selectedProject.value,
        agentKind: selectedKind.value,
        permission: effectivePermission.value === "yolo" ? "yolo" : "default",
        ...(selectedTodo.value ? { todoId: selectedTodo.value.id } : {}),
        text: selectedTodo.value ? inputText.value.trim() : finalTask.value,
        ...(selectedSkills.value.length ? { skills: selectedSkills.value } : {}),
        ...(pickedModel.value?.id ? { model: pickedModel.value.id } : {}),
        ...(effortId.value ? { effort: effortId.value } : {}),
        ...(speed.value ? { speed: speed.value } : {}),
        ...(maxControl.value && allowMax.value ? { allowMax: true } : {}),
        ...(remoteMark ? { mark: remoteMark } : {}),
      };
      const asked = JSON.stringify(created);
      if (unansweredCreate !== null && unansweredCreate !== asked) operationId.value = crypto.randomUUID();
      unansweredCreate = asked;
      const submittedOpId = operationId.value;
      const status = (await sendRemoteTaskOp(
        { kind: "create", body: { clientMsgId: submittedOpId, ...created } },
        gen,
        30_000,
      )) as unknown as RemoteTaskStatus;
      unansweredCreate = null;
      if (status.stage === "failed") {
        operationId.value = crypto.randomUUID();
        throw new Error(status.reason || status.stage);
      }
      launchedAgentKey = status.agentKey ?? null;
      launchedOpId = submittedOpId;
      operationId.value = crypto.randomUUID();
      resetTaskChoices();
      resetMark();
    } else {
      rememberChoices();
      rememberPermission(selectedKind.value, permissionChoice.value);
      try { localStorage.setItem(lastAgentStorageKey(), selectedKind.value); } catch { /* Preferences are optional. */ }
      const pending = readPendingCreate();
      if (pending) {
        operationId.value = pending.id ?? crypto.randomUUID();
        localStorage.setItem(pending.storageKey, JSON.stringify({ key: pending.key, id: operationId.value }));
        pendingVersion.value++;
      }
      // Only snapshot launches need attachment delivery and consume the source todo.
      const snapshot = linkTodo.value ? null : selectedTodo.value;
      const mark = markAllowed.value ? markOfDraft(markDraft.value) : null;
      await newTaskLaunch({
        operationId: operationId.value,
        workspace: selectedProject.value,
        kind: selectedKind.value,
        permission: effectivePermission.value,
        task: finalTask.value,
        ...(selectedSkills.value.length ? { skills: selectedSkills.value } : {}),
        todoProject: snapshot?.project ?? null,
        todoId: snapshot?.id ?? null,
        todoAttachments:
          snapshot?.attachments.map((attachment) => ({
            id: attachment.id,
            name: attachment.name,
            path: attachment.path,
            sourcePath: attachment.sourcePath,
            storage: attachment.storage,
          })) ?? [],
        model: pickedModel.value?.id ?? null,
        effort: effortId.value,
        speed: pending ? pending.submittedSpeed : speed.value,
        allowMax: maxControl.value ? allowMax.value : undefined,
        ...(mark ? { mark } : {}),
      });
      if (pending) localStorage.removeItem(pending.storageKey);
      pendingVersion.value++;
      operationId.value=crypto.randomUUID();
      resetTaskChoices();
      resetMark();
    }
  } catch (err) {
    if (err instanceof RemoteOutcomeUnknown) {
      launchUnknown.value = true;
      return;
    }
    const reason = String(err).replace(/^Error: /, "");
    const key = `newTask.optionErrors.${reason}`;
    launchError.value = t("newTask.launchFailed", { e: te(key) ? t(key) : String(err) });
    return;
  } finally {
    launching.value = false;
  }
  // 成功收尾由宿主决定（窗口版关窗 / 控制台版选中新会话）。
  emit("launched", launchedHost, launchedAgentKey, launchedOpId);
}

function onInputKeydown(e: KeyboardEvent): void {
  imeKeydown = e.isComposing || e.keyCode === 229;
  if (composing || imeKeydown) return;
  if (slashQuery.value && skillPicker.value?.handleKeydown(e)) return;
  if (e.key !== "Enter") return;
  const mod = primaryModifierPressed(e);
  const anyMod = e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
  const isPrimarySendMod = mod && !e.shiftKey && !e.altKey;
  const shouldSubmit = submitWithBareEnter.value ? !anyMod : isPrimarySendMod;
  if (!shouldSubmit) return;
  e.preventDefault();
  void launch();
}

// ===== 预选与重置（窗口版 goto 事件经 defineExpose 调用）=====
async function applyPreselect(
  project: string | null,
  todoId: string | null,
  hostId?: string | null,
): Promise<void> {
  const nextHost = hostId || "local";
  if (nextHost !== targetHost.value) {
    targetHost.value = nextHost;
    await onTargetHostChange();
  }
  if (project) {
    selectedProject.value = project;
    applyProjects(projects.value.slice());
  }
  selectManual();
  todoToPreselect = todoId;
  projectKey.value = "";
  todos.value = [];
  launchError.value = "";
  launchUnknown.value = false;
  inputText.value = "";
  clearSkills();
  dismissSkillPicker();
  dismissedSlashQuery = null;
  resetTaskChoices();
  resetMark();
  permissionChoice.value = readSavedPermission(selectedKind.value);
  await loadTodosFor(selectedProject.value);
}

defineExpose({ applyPreselect });

function applyPopupSubmitKey(value: unknown): void {
  if (value === "enter" || value === "cmdEnter") {
    popupSubmitKey.value = value;
  }
}

let unlistenSettings: UnlistenFn | null = null;
let unlistenTodos: UnlistenFn | null = null;

function onWindowFocus(): void {
  void loadReadiness();
  void loadTaskOptions();
}

onMounted(async () => {
  window.addEventListener("focus", onWindowFocus);
  try {
    const init = await newTaskInit();
    applyPopupSubmitKey(init.popupSubmitKey);
    localPermissionPrompt = init.permissionPrompt;
    permissionPrompt.value = init.permissionPrompt;
  } catch {
    /* 读取失败：保持兜底默认 */
  }
  if (props.lockProject) {
    selectedProject.value = props.lockProject;
  } else if (props.initialProject) {
    selectedProject.value = props.initialProject;
  }

  unlistenSettings = await listen<{ popupSubmitKey?: PopupSubmitKey }>(
    "settings-updated",
    (e) => {
      applyPopupSubmitKey(e.payload.popupSubmitKey);
      void loadReadiness();
      void loadTaskOptions();
    }
  );
  // todos.json 被任意进程改写 → 重载所选项目待办；选中待办被删时保留快照并提示（IM D31）。
  unlistenTodos = await listen("todos-updated", () => {
    if (!isRemoteHost.value) void loadTodosFor(selectedProject.value);
  });

  const client = await connectDesktopV7();
  if (client) {
    v7Client = client;
    v7Off = client.onEvent((ev) => {
      if (ev.event === "consoleState") {
        discoveredHosts.value = ev.hosts;
      } else if (ev.event === "targetTaskResult") {
        if (ev.generation !== hostGeneration) return;
        const waiter = taskWaiters.get(ev.opId);
        if (!waiter) return;
        // Wait for terminal task.status stage (or brief match window after launched without agentKey).
        const stage = typeof ev.body.stage === "string" ? ev.body.stage : null;
        if (stage === "accepted" || stage === "launching") return;
        if (stage === "launched" && !ev.body.agentKey) {
          // Launched on Origin; wait briefly for matching watching/unmatched event carrying agentKey.
          window.setTimeout(() => {
            const still = taskWaiters.get(ev.opId);
            if (still) {
              taskWaiters.delete(ev.opId);
              still({ ok: true, body: ev.body });
            }
          }, 2500);
          return;
        }
        taskWaiters.delete(ev.opId);
        waiter({ ok: true, body: ev.body });
      } else if (ev.event === "operationError") {
        const waiter = taskWaiters.get(ev.opId);
        if (waiter) {
          taskWaiters.delete(ev.opId);
          waiter({ ok: false, error: ev.error });
        }
      }
    });
    client.send({ op: "consoleSubscribeV7" }).catch(() => {});
  }

  // 首屏：本地或远端项目列表 + 所选项目待办。
  try {
    if (isRemoteHost.value) {
      await loadRemoteHostOptions();
    } else {
      if (!locked.value) {
        applyProjects(await newTaskProjects());
      }
      await applyPreselect(null, props.initialTodo ?? null);
    }
  } catch (err) {
    console.warn("new-task init load failed", err);
  } finally {
    loaded.value = true;
  }
  if (!isRemoteHost.value) {
    void loadReadiness();
    if (!locked.value) {
      void (async () => {
        try {
          const refreshed = await newTaskProjectsRefreshed();
          if (!isRemoteHost.value) applyProjects(refreshed);
        } catch (err) {
          console.warn("new-task projects refresh failed", err);
        }
      })();
    }
  }
});

onBeforeUnmount(() => {
  window.removeEventListener("focus", onWindowFocus);
  unlistenSettings?.();
  unlistenTodos?.();
  v7Off?.();
  v7Client?.close();
  v7Client = null;
});
</script>

<template>
  <div class="nt-form">
    <div class="nt-body">
      <div v-if="!loaded" class="nt-empty">
        <span class="nt-spinner" />
      </div>

      <template v-else>
        <!-- Multi-Mac target selector (shown only when paired remote Macs exist and host isn't locked) -->
        <section v-if="availableHosts.length > 1 && !locked" class="nt-section">
          <label class="nt-label" for="nt-target-host">{{ t("newTask.targetMac") }}</label>
          <select
            id="nt-target-host"
            v-model="targetHost"
            class="nt-select"
            data-testid="nt-target-host"
            :disabled="launching"
            @change="onTargetHostChange"
          >
            <option v-for="h in availableHosts" :key="h.hostId" :value="h.hostId">
              {{ h.hostId === "local" ? t("console.macs.thisMac") : (h.hostName || h.hostId) }}{{ h.online ? "" : ` (${t("console.macs.offline")})` }}
            </option>
          </select>
          <p v-if="isRemoteHost && !remoteHostOnline" class="nt-error" role="alert">
            {{ t("newTask.targetMacOffline", { mac: currentRemoteHost?.hostName || targetHost }) }}
          </p>
          <p v-else-if="remoteOptionsLoading" class="nt-hint" role="status">
            {{ t("newTask.loadingTarget", { mac: currentRemoteHost?.hostName || targetHost }) }}
          </p>
          <p v-else-if="remoteOptionsError" class="nt-error" role="alert">
            {{ t("newTask.targetLoadFailed", { mac: currentRemoteHost?.hostName || targetHost, error: remoteOptionsError }) }}
          </p>
        </section>

        <section v-if="isRemoteHost && locked && (!remoteHostOnline || remoteOptionsLoading || remoteOptionsError)" class="nt-section">
          <p v-if="!remoteHostOnline" class="nt-error" role="alert">
            {{ t("newTask.targetMacOffline", { mac: currentRemoteHost?.hostName || targetHost }) }}
          </p>
          <p v-else-if="remoteOptionsLoading" class="nt-hint" role="status">
            {{ t("newTask.loadingTarget", { mac: currentRemoteHost?.hostName || targetHost }) }}
          </p>
          <p v-else-if="remoteOptionsError" class="nt-error" role="alert">
            {{ t("newTask.targetLoadFailed", { mac: currentRemoteHost?.hostName || targetHost, error: remoteOptionsError }) }}
          </p>
        </section>

        <div v-if="!locked && !projects.length && !remoteOptionsLoading" class="nt-empty">
          <p class="nt-empty-title">{{ t("newTask.noProjects") }}</p>
          <p class="nt-empty-hint">{{ t("newTask.noProjectsHint") }}</p>
        </div>

        <template v-else-if="locked || projects.length">
        <!-- 项目 -->
        <section class="nt-section">
          <label class="nt-label" for="nt-project">{{ t("newTask.projectLabel") }}</label>
          <p v-if="locked && !remoteLockedUnmatched" class="nt-locked-project" :title="lockedPath">
            {{ basename(lockedPath) }}
            <span class="nt-locked-path">{{ lockedPath }}</span>
          </p>
          <select
            v-else
            id="nt-project"
            v-model="selectedProject"
            class="nt-select"
            @change="onProjectChange"
          >
            <optgroup
              v-if="projectsWorkspace.length"
              :label="t('newTask.projectSectionWorkspace')"
            >
              <option
                v-for="p in projectsWorkspace"
                :key="p.path"
                :value="p.path"
                :title="displayProjectPath(p.path)"
              >
                {{ p.pinned ? "★ " : "" }}{{ p.label }}
              </option>
            </optgroup>
            <optgroup
              v-if="projectsTodos.length"
              :label="t('newTask.projectSectionTodos')"
            >
              <option
                v-for="p in projectsTodos"
                :key="p.path"
                :value="p.path"
                :title="displayProjectPath(p.path)"
              >
                {{ p.label }}
              </option>
            </optgroup>
          </select>
        </section>

        <!-- Agent：仅列出可启动的 family（readiness 仍为设置/doctor 提供全量） -->
        <section class="nt-section">
          <span class="nt-label">{{ t("newTask.agentLabel") }}</span>
          <div v-if="readiness === null" class="nt-agent-loading">
            <span class="nt-spinner small" />
            <span>{{ t("newTask.agentLoading") }}</span>
          </div>
          <div v-else class="nt-agents">
            <button
              v-for="item in (launchableReadiness ?? [])"
              :key="item.kind"
              type="button"
              class="nt-agent"
              :class="{
                active: selectedKind === item.kind,
                disabled: !agentAvailable(item),
              }"
              @click="selectAgent(item)"
            >
              <span class="nt-radio" :class="{ on: selectedKind === item.kind }" />
              <BrandBadge :id="resolveAgentBadgeId(item.kind)" size="detail" class="nt-agent-badge" />
              <span class="nt-agent-main">
                <span class="nt-agent-name">{{ item.label }}</span>
                <span v-if="item.kind === 'codex' && desktop" class="nt-agent-sub">
                  {{ codexLaunchDescription(desktop, t) }}
                </span>
                <span v-else-if="item.kind === 'cursor' && cursorRouteNote" class="nt-agent-sub">
                  {{ cursorRouteNote }}
                </span>
                <span v-else-if="item.kind === 'antigravity' && antigravityRouteNote" class="nt-agent-sub">
                  {{ antigravityRouteNote }}
                </span>
                <span v-else-if="item.kind === 'dsh' && dshRouteNote" class="nt-agent-sub">
                  {{ dshRouteNote }}
                </span>
                <span v-else-if="item.ready" class="nt-agent-sub" :title="item.executable ?? ''">
                  {{ item.integrationMode.toUpperCase() }} · {{ item.executable }}
                </span>
                <span v-else class="nt-agent-issues">
                  <template
                    v-for="issue in (['binary', 'lifecycle', 'integration'] as const)"
                    :key="issue"
                  >
                    <span
                      v-if="
                        issue === 'binary'
                          ? item.binaryReady
                          : issue === 'lifecycle'
                            ? item.lifecycleReady
                            : item.integrationReady
                      "
                      class="nt-issue ok"
                    >
                      {{ t(`newTask.ready${issue.charAt(0).toUpperCase() + issue.slice(1)}`) }} ✓
                    </span>
                    <a
                      v-else
                      class="nt-issue bad"
                      href="#"
                      @click.prevent.stop="openIssue(item.kind, issue)"
                    >
                      {{ t(`newTask.ready${issue.charAt(0).toUpperCase() + issue.slice(1)}`) }} ✗
                    </a>
                  </template>
                </span>
              </span>
            </button>
          </div>
        </section>

        <NewTaskMark v-if="markAllowed" :key="markEpoch" v-model="markDraft" :error="markError" :disabled="launching" />

        <section v-if="selectedKind" class="nt-section" data-testid="nt-task-settings" :inert="launching">
          <p v-if="optionsLoading" class="nt-note">{{ t("newTask.optionsLoading") }}</p>
          <template v-else-if="optionsFailed">
            <p class="nt-error">{{ t("newTask.optionsFailed") }}</p>
            <button type="button" class="nt-btn" @click="loadTaskOptions">{{ t("newTask.retryOptions") }}</button>
          </template>
          <template v-else>
            <div class="nt-options-header">
              <label class="nt-label" for="nt-task-model">{{ t("newTask.modelLabel") }}</label>
              <button type="button" class="nt-refresh-options" @click="loadTaskOptions">{{ t("newTask.refreshOptions") }}</button>
            </div>
            <input
              v-if="(taskOptions?.models.length ?? 0) > 12"
              v-model="modelSearch" type="search" class="nt-select" data-testid="nt-model-search"
              :placeholder="t('newTask.searchModels')" :aria-label="t('newTask.searchModels')"
            />
            <select id="nt-task-model" :value="modelId ?? ''" class="nt-select" :disabled="!offersModels" @change="chooseModel">
              <option value="">{{ t("newTask.modelDefault") }}</option>
              <option v-for="m in filteredModels" :key="m.id" :value="m.id" :title="m.note ?? ''">
                {{ m.label }}{{ maxControl && m.maxRequired != null ? ` · ${maxMark(m.maxRequired)}` : "" }}
              </option>
            </select>
            <p v-if="!offersModels" class="nt-note">{{ t("newTask.modelsUnavailable") }}</p>
            <p v-else-if="!modelId" class="nt-note">{{ t("newTask.defaultMeans", { model: taskOptions?.default.label ?? t('newTask.agentOwnSetting') }) }}</p>
            <p v-else-if="pickedModel?.note" class="nt-note">{{ pickedModel.note }}</p>
            <template v-if="offersModels && effortChoices.length">
              <label class="nt-label" for="nt-task-effort">{{ t("newTask.effortLabel") }}</label>
              <select id="nt-task-effort" :value="effortId ?? ''" class="nt-select" @change="selectEffort(($event.target as HTMLSelectElement).value || null)">
                <option value="">{{ defaultEffort ? t('newTask.effortDefault', { effort: effortLabel(defaultEffort) }) : t('newTask.modelDefault') }}</option>
                <option v-for="level in effortChoices" :key="level" :value="level">{{ effortLabel(level) }}</option>
              </select>
            </template>
            <p v-if="pendingCreate?.inheritedSpeed" class="nt-note" data-testid="nt-legacy-retry">{{ t("newTask.legacyRetry") }}</p>
            <template v-if="selectedKind === 'codex'">
              <template v-if="speedControl">
                <button type="button" class="nt-choice nt-fast" :class="{ active: fast }" role="switch" :aria-checked="fast" :disabled="!supportsFast" @click="setFast(!fast)">
                  <span class="nt-check" :class="{ on: fast }" />
                  <span class="nt-choice-text">{{ t("newTask.fastMode") }}<span class="nt-choice-sub">{{ t("newTask.fastDesc") }}</span></span>
                </button>
                <p v-if="!supportsFast" class="nt-note">{{ t(modelId ? 'newTask.fastUnsupported' : 'newTask.fastChooseModel') }}</p>
                <p v-if="fastWasReset" class="nt-note" data-testid="nt-fast-reset">{{ t("newTask.fastReset") }}</p>
              </template>
              <p v-else class="nt-note">{{ t("newTask.fastUnavailable") }}</p>
            </template>
          </template>
        </section>

        <section v-if="maxControl && !optionsLoading" class="nt-section" data-testid="nt-cursor-max" :inert="launching">
          <p v-if="willUse" class="nt-note nt-will-use" :class="{ bad: maxBlocked }">
            {{ t("newTask.cursorWillUse", { model: willUse.label, max: maxMark(willUse.maxRequired) }) }}
          </p>
          <button type="button" class="nt-choice nt-allow-max" :class="{ active: allowMax, danger: allowMax }" role="switch" :aria-checked="allowMax" @click="allowMax = !allowMax">
            <span class="nt-check" :class="{ on: allowMax }" />
            <span class="nt-choice-text">{{ t("newTask.allowMax") }}<span class="nt-choice-sub">{{ t("newTask.allowMaxDesc") }}</span></span>
          </button>
          <p v-if="maxBlocked" class="nt-error" data-testid="nt-max-blocked">{{ t("newTask.maxBlocked", { model: willUse?.label ?? '' }) }}</p>
          <p v-else-if="maxUnknown" class="nt-note" data-testid="nt-max-unknown">{{ t("newTask.maxUnknownNote") }}</p>
        </section>

        <LaunchPermission
          v-if="!noPermissionChoice"
          v-model="permissionChoice"
          :permission-prompt="permissionPrompt"
        />
        <p v-else class="nt-sublabel">{{ t("newTask.piPermissionHint") }}</p>
        <p v-if="selectedKind === 'antigravity' && antigravityLaunch?.target === 'desktop'" class="nt-sublabel" data-testid="nt-antigravity-permission-hint">{{ t("newTask.antigravityPermissionHint") }}</p>
        <p v-if="selectedKind === 'dsh'" class="nt-sublabel" data-testid="nt-dsh-permission-hint">{{ t("newTask.dshPermissionHint") }}</p>
        <!-- Task: manual entry or a todo snapshot, with optional skills. -->
        <section class="nt-section">
          <span class="nt-label">{{ t("newTask.taskLabel") }}</span>
          <div v-if="todos.length || selectedTodo" class="nt-choices">
            <button
              type="button"
              class="nt-choice"
              :class="{ active: !selectedTodo }"
              @click="selectManual"
            >
              <span class="nt-radio" :class="{ on: !selectedTodo }" />
              <span class="nt-choice-text">{{ t("newTask.manualEntry") }}</span>
            </button>
            <button
              v-for="e in todos"
              :key="e.id"
              type="button"
              class="nt-choice"
              :class="{ active: selectedTodo?.id === e.id }"
              @click="selectTodo(e)"
            >
              <span class="nt-radio" :class="{ on: selectedTodo?.id === e.id }" />
              <span
                class="nt-choice-text"
                :class="{ clamp: selectedTodo?.id !== e.id }"
              >
                <!-- Matches the amber TODO marker on Feishu and DingTalk task cards (IM D29). -->
                <span class="nt-todo-tag">{{ t("newTask.todoTag") }}</span
                >{{ e.text }}
                <span v-if="e.attachments?.length" class="nt-file-count">
                  {{ t("common.attachmentBadge", { n: e.attachments.length }) }}
                </span>
              </span>
            </button>
            <!-- Keep the selected snapshot visible after the todo is deleted. -->
            <button
              v-if="selectedTodo && !todos.some((e) => e.id === selectedTodo?.id)"
              type="button"
              class="nt-choice active"
            >
              <span class="nt-radio on" />
              <span class="nt-choice-text">
                <span class="nt-todo-tag">{{ t("newTask.todoTag") }}</span
                >{{ selectedTodo.text }}
                <span
                  v-if="selectedTodo.attachments?.length"
                  class="nt-file-count"
                >
                  {{ t("common.attachmentBadge", { n: selectedTodo.attachments.length }) }}
                </span>
              </span>
            </button>
          </div>
          <div
            v-if="selectedTodo?.attachments.length"
            class="nt-selected-files"
          >
            <span
              v-for="attachment in selectedTodo.attachments"
              :key="attachment.id"
              class="nt-selected-file"
              :title="attachment.sourcePath"
            >
              📎 {{ attachment.name }}
            </span>
          </div>
          <p v-if="todoMissing" class="nt-note">{{ t("newTask.todoMissing") }}</p>
          <label class="nt-sublabel" for="nt-input">
            {{ selectedTodo ? t("newTask.supplementLabel") : todos.length ? t("newTask.taskLabel") : "" }}
          </label>
          <div v-if="selectedKind || chipItems.length" class="nt-skills">
            <button
              v-for="chip in chipItems"
              :key="chip.name"
              type="button"
              class="nt-skill-chip"
              :class="chip.status"
              :title="chip.status === 'available' ? chip.skill?.description ?? '' : t(`newTask.skills.${chip.status}`)"
              :aria-label="t('newTask.skills.remove', { name: chip.name })"
              :aria-description="t(`newTask.skills.${chip.status}`)"
              @click="removeSkill(chip.name)"
            >
              <span>/{{ chip.name }}</span><span aria-hidden="true">×</span>
            </button>
            <button
              v-if="selectedKind"
              ref="skillButton"
              type="button"
              class="nt-add-skill"
              aria-haspopup="listbox"
              :aria-expanded="browseSkills"
              :aria-controls="browseSkills ? skillListId : undefined"
              @click="toggleSkillPicker"
            >{{ t("newTask.skills.add") }}</button>
          </div>
          <textarea
            id="nt-input"
            ref="taskInput"
            v-model="inputText"
            class="nt-input"
            rows="3"
            :aria-label="t(selectedTodo ? 'newTask.supplementLabel' : 'newTask.taskLabel')"
            :aria-controls="slashQuery ? skillListId : undefined"
            :aria-activedescendant="slashQuery ? skillPicker?.activeOptionId : undefined"
            :placeholder="
              selectedTodo
                ? t('newTask.supplementPlaceholder')
                : t('newTask.taskPlaceholder')
            "
            @input="syncSlashQuery"
            @click="syncSlashQuery"
            @select="syncSlashQuery"
            @keydown="onInputKeydown"
            @keyup="onInputKeyup"
            @compositionstart="onCompositionStart"
            @compositionend="onCompositionEnd"
          />
          <SkillPickerPopover
            v-if="pickerAnchor"
            :key="browseSkills ? 'browse' : 'inline'"
            ref="skillPicker"
            :anchor="pickerAnchor"
            :list-id="skillListId"
            :inline-query="slashQuery?.query"
            :catalog="catalog"
            :selected-skills="selectedSkills"
            :loading="skillsLoading"
            :failed="skillsFailed"
            :truncated="truncated"
            @select="pickSkill"
            @refresh="reloadSkills(true)"
            @dismiss="dismissSkillPicker"
          />
          <p v-if="deliveryHint" class="nt-note">{{ deliveryHint }}</p>
          <p v-if="hasUnavailable" class="nt-error" role="status">{{ t("newTask.skills.removeUnavailable") }}</p>
          <p v-if="tooLong" class="nt-error">
            {{ t("newTask.tooLong", { n: taskChars }) }}
          </p>
        </section>

        </template>
      </template>
    </div>

    <footer v-if="loaded && (locked || projects.length)" class="nt-footer">
      <p v-if="launchError" class="nt-error">{{ launchError }}</p>
      <p v-if="launchUnknown" class="nt-unknown" role="status" data-testid="nt-launch-unknown">
        {{ t("newTask.launchUnknown") }}
      </p>
      <div class="nt-footer-row">
        <span class="nt-note">{{ t(footerNote) }}</span>
        <button
          type="button"
          class="nt-btn nt-btn-launch"
          :disabled="!canLaunch"
          @click="launch"
        >
          {{ launching ? t("newTask.launching") : t("newTask.launch") }}
          <kbd v-if="!launching" class="sc">{{ submitKeyLabel }}</kbd>
        </button>
      </div>
    </footer>
  </div>
</template>

<style scoped>
.nt-options-header { display: flex; align-items: center; justify-content: space-between; }
.nt-refresh-options { color: var(--text-secondary); background: none; border: 0; font: inherit; font-size: 12px; cursor: pointer; }

.nt-form {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
  color: var(--text-primary);
}
.nt-body {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.nt-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 100%;
  text-align: center;
}
.nt-empty-title {
  font-size: 14px;
  font-weight: 600;
  margin: 0;
}
.nt-empty-hint {
  font-size: 12px;
  color: var(--text-secondary);
  margin: 0;
  max-width: 320px;
}
.nt-spinner {
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 2px solid color-mix(in srgb, var(--text-primary) 18%, transparent);
  border-top-color: var(--text-secondary);
  animation: nt-spin 0.7s linear infinite;
}
.nt-spinner.small {
  width: 14px;
  height: 14px;
}
@keyframes nt-spin {
  to {
    transform: rotate(360deg);
  }
}
.nt-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.nt-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
}
.nt-sublabel {
  font-size: 11px;
  color: var(--text-secondary);
}
.nt-sublabel:empty {
  display: none;
}
.nt-locked-project {
  margin: 0;
  font-size: 12.5px;
  font-weight: 600;
}
.nt-locked-path {
  display: block;
  font-size: 11px;
  font-weight: 400;
  color: var(--text-tertiary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.nt-select {
  width: 100%;
  min-width: 0;
  appearance: auto;
  border: var(--hairline) solid var(--border);
  border-radius: 7px;
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  padding: 5px 8px;
  box-shadow: var(--clickable-shadow);
}
/* 任务来源 / 权限：radio 卡片列表（待办全部列出、区域内滚动，G9）。 */
.nt-choices {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 180px;
  overflow-y: auto;
}
.nt-choice {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  text-align: left;
  padding: 7px 10px;
  border: var(--hairline) solid var(--border);
  border-radius: 8px;
  background: var(--bg-elevated);
  color: var(--text-primary);
  font: inherit;
  font-size: 12.5px;
  line-height: 1.4;
  cursor: pointer;
}
.nt-choice:hover {
  background: var(--control-hover-bg);
}
.nt-choice.active {
  border-color: color-mix(in srgb, #0a84ff 55%, var(--border));
  background: color-mix(in srgb, #0a84ff 8%, var(--bg-elevated));
}
.nt-choice.danger.active {
  border-color: color-mix(in srgb, #ff453a 55%, var(--border));
  background: color-mix(in srgb, #ff453a 8%, var(--bg-elevated));
}
.nt-radio {
  flex: 0 0 auto;
  width: 12px;
  height: 12px;
  margin-top: 2px;
  border-radius: 50%;
  border: 1.4px solid var(--text-secondary);
  box-sizing: border-box;
}
.nt-radio.on {
  border-color: #0a84ff;
  background: radial-gradient(circle, #0a84ff 0 3.5px, transparent 4px);
}
/* Switch-like control (Allow Max): a checkbox, since it is on/off rather than one of several. */
.nt-check {
  flex: 0 0 auto;
  width: 12px;
  height: 12px;
  margin-top: 2px;
  border-radius: 3px;
  border: 1.4px solid var(--text-secondary);
  box-sizing: border-box;
}
.nt-check.on {
  border-color: #ff453a;
  background: #ff453a;
}
.nt-will-use.bad {
  color: #ff453a;
}
.nt-choice.danger .nt-radio.on {
  border-color: #ff453a;
  background: radial-gradient(circle, #ff453a 0 3.5px, transparent 4px);
}
.nt-choice-text {
  min-width: 0;
  white-space: pre-wrap;
  word-break: break-word;
}
.nt-choice-text.clamp {
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.nt-choice-sub {
  display: block;
  font-size: 11px;
  color: var(--text-secondary);
  margin-top: 1px;
}
/* Todo prefix tag: same semantics as the amber 【TODO】 marker on Feishu/DingTalk task cards (IM D29). */
.nt-todo-tag {
  color: #ff9f0a;
  font-weight: 600;
  margin-right: 2px;
}
.nt-file-count {
  margin-left: 6px;
  color: var(--text-secondary);
  font-size: inherit;
  white-space: nowrap;
}
.nt-selected-files {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
  margin-top: 7px;
}
.nt-selected-file {
  max-width: 220px;
  overflow: hidden;
  padding: 3px 7px;
  border: var(--hairline) solid var(--border);
  border-radius: 6px;
  color: var(--text-secondary);
  font-size: 10px;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.nt-skills {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-1);
}
.nt-skill-chip,
.nt-add-skill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: 100%;
  padding: 3px 7px;
  border: var(--hairline) solid var(--control-border);
  border-radius: var(--radius-sm);
  color: var(--text-primary);
  background: var(--control-bg);
  font: inherit;
  font-size: 11px;
  cursor: pointer;
}
.nt-skill-chip > span:first-child {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.nt-skill-chip:hover,
.nt-add-skill:hover { background: var(--control-hover-bg); }
.nt-skill-chip.checking { color: var(--text-secondary); border-style: dashed; }
.nt-skill-chip.available { border-color: color-mix(in srgb, var(--accent) 28%, var(--border)); }
.nt-skill-chip.unavailable { color: var(--away-ink); border-color: var(--accent-orange); }
.nt-add-skill { color: var(--text-secondary); }
.nt-input {
  display: block;
  width: 100%;
  min-width: 0;
  min-height: 60px;
  max-height: 150px;
  resize: vertical;
  overflow-y: auto;
  border: var(--hairline) solid var(--control-border);
  border-radius: 7px;
  background: var(--control-bg);
  color: var(--text-primary);
  font: inherit;
  font-size: 12px;
  line-height: 1.45;
  padding: 7px 9px;
  box-shadow: var(--clickable-shadow);
  box-sizing: border-box;
}
.nt-input:focus,
.nt-input:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring), var(--clickable-shadow);
}
/* Agent 区（G5）：五家全列；未就绪灰显 + 原因链接。 */
.nt-agent-loading {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
  color: var(--text-secondary);
  padding: 6px 2px;
}
.nt-agents {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.nt-agent {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  text-align: left;
  padding: 7px 10px;
  border: var(--hairline) solid var(--border);
  border-radius: 8px;
  background: var(--bg-elevated);
  color: var(--text-primary);
  font: inherit;
  cursor: pointer;
}
.nt-agent:hover:not(.disabled) {
  background: var(--control-hover-bg);
}
.nt-agent.active {
  border-color: color-mix(in srgb, #0a84ff 55%, var(--border));
  background: color-mix(in srgb, #0a84ff 8%, var(--bg-elevated));
}
.nt-agent.disabled {
  cursor: default;
}
.nt-agent.disabled .nt-agent-name,
.nt-agent.disabled .nt-radio,
.nt-agent.disabled .nt-agent-badge {
  opacity: 0.45;
}
.nt-agent.disabled .nt-agent-badge {
  filter: grayscale(0.45);
}
.nt-agent-badge {
  margin-top: 1px;
}
.nt-agent-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.nt-agent-name {
  font-size: 12.5px;
  font-weight: 600;
}
.nt-agent-sub {
  font-size: 11px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.nt-agent-issues {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 10px;
  font-size: 11px;
}
.nt-issue.ok {
  color: var(--text-secondary);
  opacity: 0.6;
}
.nt-issue.bad {
  color: #ff453a;
  text-decoration: none;
}
.nt-issue.bad:hover {
  text-decoration: underline;
}
.nt-badge-danger {
  display: inline-block;
  margin-left: 6px;
  padding: 0 5px;
  border-radius: 5px;
  background: color-mix(in srgb, #ff453a 16%, transparent);
  color: #ff453a;
  font-size: 10px;
  font-weight: 700;
  line-height: 1.6;
  vertical-align: 1px;
}
.nt-permission-fixed {
  margin: 0;
  font-size: 12.5px;
}
.nt-note {
  margin: 0;
  font-size: 11px;
  color: var(--text-secondary);
}
.nt-error {
  margin: 0;
  font-size: 11.5px;
  color: #ff453a;
  white-space: pre-wrap;
  word-break: break-word;
}
/* An outcome that is not known is no failure: said in the app's warning orange, not in error red. */
.nt-unknown {
  margin: 0;
  padding-left: 8px;
  border-left: 2px solid var(--accent-orange, #ff9500);
  font-size: 11.5px;
  color: var(--text-primary);
  word-break: break-word;
}
.nt-footer {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px 14px 12px;
  border-top: var(--hairline) solid var(--border);
}
.nt-footer-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.nt-btn {
  appearance: none;
  flex: 0 0 auto;
  border: var(--hairline) solid var(--control-border);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
  font-weight: 600;
  padding: 5px 12px;
  border-radius: 7px;
  cursor: pointer;
  box-shadow: var(--clickable-shadow);
}
.nt-btn:disabled {
  opacity: 0.45;
  cursor: default;
}
.nt-btn-launch {
  border-color: transparent;
  background: #0a84ff;
  color: #fff;
}
.nt-btn-launch:hover:not(:disabled) {
  background: #0071e3;
}
.nt-btn .sc {
  margin-left: 6px;
  font-size: 11px;
  line-height: 1;
  opacity: 0.85;
  font-family: inherit;
  border: none;
  background: transparent;
  padding: 0;
  color: inherit;
}
</style>
