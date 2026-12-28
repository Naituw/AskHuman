<script setup lang="ts">
// Embedded New Task composer inside the Agents Console (Scheme C).
// Neutral openings float ProjectPalette over the blurred, inert composer; explicit targets open
// directly in Compose mode. The host handles post-launch navigation and cancel.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useWindowListeners } from "../console/useWindowListeners";
import {
  agentTaskReadiness,
  agentTaskWorkspaceAdd,
  agentTaskWorkspacePin,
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
  NewTaskInit,
  NewTaskOptions,
  NewTaskProject,
  PopupSubmitKey,
  TaskSkillsResult,
  TodoEntry,
} from "../../lib/types";
import {
  canStartRemoteTask,
  connectDesktopV7,
  type ConsoleHost,
  type DesktopV7Client,
  type RemoteTaskOptions,
  type RemoteTaskSkills,
  type RemoteTaskStatus,
  type RemoteTaskTodos,
} from "../../lib/desktopV7";
import { AGENT_INSTALL_DOCS } from "../settings/useAgentTasks";
import { isStartable } from "../settings/readiness";
import { todoLink } from "../../lib/todoRefs";
import { displayProjectPath } from "../../lib/projectPath";
import { basename } from "../console/model";
import { primaryModifierPressed, primaryShortcutLabel } from "../../lib/platform";
import { antigravityLaunchDescription } from "../../lib/antigravityLaunch";
import { codexLaunchDescription } from "../../lib/codexLaunch";
import { cursorLaunchDescription } from "../../lib/cursorLaunch";
import { dshLaunchDescription } from "../../lib/dshLaunch";
import DeviceIcon from "../../components/DeviceIcon.vue";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import MarkGlyph from "../../components/MarkGlyph.vue";
import SessionMarkFields from "../../components/SessionMarkFields.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import ProjectPalette from "./ProjectPalette.vue";
import SkillPickerPopover from "./SkillPickerPopover.vue";
import TaskLaunchProgress, {
  type LaunchProgressOutcome,
  type LaunchProgressStep,
} from "./TaskLaunchProgress.vue";
import { extractSlashQuery, removeSlashQuery, type SlashQuery } from "./slashQuery";
import { useInterjectAttachments, type AttachmentDraft } from "../interject/useInterjectAttachments";
import { useFileDropZone } from "../../lib/useFileDropZone";
import {
  draftOf,
  MARK_COLOR_HEX,
  markOfDraft,
  MAX_LABEL_CHARS,
  normalizeLabel,
  type MarkColor,
  type MarkDraft,
} from "../../lib/sessionMarks";
import { commonSessionMarks, freeMarkColor, sessionMarks } from "../../lib/sessionMarkStore";
import { useSessionMarks } from "../../lib/useSessionMarks";
import "../../styles/workspace-shared.css";
import "./newtask.css";
import { useTaskSettings } from "./useTaskSettings";
import { useTaskSkills } from "./useTaskSkills";

const { t, te } = useI18n();
useSessionMarks();

const props = defineProps<{
  /** Optional shared in-flight settings read. */
  init?: Promise<NewTaskInit>;
  /** Locked project (opened from a project's plus icon): read-only target, no picker. */
  lockProject?: string | null;
  /** Initial preselected project (e.g. opened from a todo row). */
  initialProject?: string | null;
  initialTodo?: string | null;
  /** Initial target Mac host ID (`"local"` or paired remote Mac host ID). */
  initialHost?: string | null;
  /** Optional host list supplied by AgentsView; falls back to desktopV7 discovery. */
  hosts?: readonly ConsoleHost[];
  /** Open the floating ProjectPalette immediately without silently selecting the first workspace. */
  requireProjectPick?: boolean;
  /** Pending todo counts per local project path, shown as badges in ProjectPalette. */
  todoCounts?: Readonly<Record<string, number>>;
  /** Render inside the centered full-window Sheet (unified sheet header, flat embedded picker, zero dimmed backdrop). */
  sheetMode?: boolean;
  /** Host console watches `agents-updated` / `consoleState` and supplies `launchMatchedKey` for Step 3 progress. */
  trackSessionMatch?: boolean;
  /** Selection key reported by AgentsView once the newly launched session appears. */
  launchMatchedKey?: string | null;
}>();

const emit = defineEmits<{
  launched: [targetHost?: string, agentKey?: string | null, launchOpId?: string | null, projectPath?: string];
  launchStart: [preserveBaseline?: boolean];
  launchTracking: [
    info: {
      hostId: string;
      projectPath: string;
      agentKind: AgentKind;
      agentKey: string | null;
      opId: string | null;
      sinceSecs: number;
    },
  ];
  targetMeta: [meta: { label: string; path: string }];
  initialPaletteChange: [active: boolean];
  draftGuardChange: [guarded: boolean];
  cancel: [];
}>();

// ===== Multi-Mac target host =====
const targetHost = ref<string>(props.initialHost || "local");
const isRemoteHost = computed(() => targetHost.value !== "local");
const discoveredHosts = ref<ConsoleHost[]>([]);
const availableHosts = computed<ConsoleHost[]>(() => {
  const list = props.hosts?.length ? [...props.hosts] : discoveredHosts.value;
  return list.length > 1 ? list : [];
});
function findHost(hostId: string): ConsoleHost | null {
  return (
    availableHosts.value.find((h) => h.hostId === hostId) ??
    discoveredHosts.value.find((h) => h.hostId === hostId) ??
    null
  );
}
const currentRemoteHost = computed<ConsoleHost | null>(() =>
  isRemoteHost.value ? findHost(targetHost.value) : null,
);
const currentHostEntry = computed<ConsoleHost | null>(() => findHost(targetHost.value));
const currentHostLabel = computed(() =>
  targetHost.value === "local"
    ? t("console.macs.thisMac")
    : currentHostEntry.value?.hostName || targetHost.value,
);
function remoteHostBlock(host: ConsoleHost | null): string {
  if (!host || canStartRemoteTask(host)) return "";
  const key = host.online && host.brokerConnected ? "newTask.remoteBlocked.notReady" : "newTask.targetMacOffline";
  return t(key, { mac: host.hostName || host.hostId });
}
const remoteHostError = computed(() => remoteHostBlock(currentRemoteHost.value));
const remoteOptions = ref<RemoteTaskOptions | null>(null);
const remoteOptionsLoading = ref(false);
const remoteOptionsError = ref("");
const remoteRefreshError = ref("");
const remoteLockedUnmatched = ref(false);
let localPermissionPrompt = "ask";
let hostGeneration = 0;
let paletteBrowseGen = 0;
let localCatalogVersion = 0;
let rpcWireGeneration = 0;
let preselectionGeneration = 0;
let defaults: Promise<void>;
let targetCatalog: Promise<void>;
let disposed = false;
let connection: Promise<void>;
let v7Client: DesktopV7Client | null = null;
let v7Off: (() => void) | null = null;

interface TaskWaiter {
  wireGen: number;
  isCurrent: () => boolean;
  onStage?: (body: Record<string, unknown>) => void;
  waitForSessionMatch?: boolean;
  extendTimeout?: (ms: number) => void;
  cancel: () => void;
  settle: (res: { ok: boolean; body?: Record<string, unknown>; error?: string }) => void;
}
const taskWaiters = new Map<string, TaskWaiter>();
let activeCreateWaiterOpId: string | null = null;

function cancelAllTaskWaiters(): void {
  for (const waiter of [...taskWaiters.values()]) {
    waiter.cancel();
  }
  taskWaiters.clear();
  activeCreateWaiterOpId = null;
}

function cancelTaskWaiter(opId: string | null): void {
  if (!opId) return;
  const waiter = taskWaiters.get(opId);
  if (waiter) waiter.cancel();
  if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
}
/** Coalesces concurrent remote `options` requests per host so rapid Mac tab toggles cannot race waiters. */
const inflightRemoteOptions = new Map<string, Promise<RemoteTaskOptions>>();
let pendingComposerFocus = false;

/**
 * No answer came back, from the other Mac or from the daemon waiting for it. The request may well
 * have reached that Mac, so what became of it is not known; a refusal is a different error.
 */
class RemoteOutcomeUnknown extends Error {}

function sendRemoteTaskOpForHost(
  host: string,
  operation: Record<string, unknown>,
  isCurrent: () => boolean,
  timeoutMs = 20_000,
  options?: {
    onStage?: (body: Record<string, unknown>) => void;
    waitForSessionMatch?: boolean;
    onOpId?: (opId: string) => void;
  },
): Promise<Record<string, unknown>> {
  if (!v7Client || host === "local") {
    return Promise.reject(new Error("Remote host connection unavailable"));
  }
  const opId = crypto.randomUUID();
  options?.onOpId?.(opId);
  const wireGen = ++rpcWireGeneration;
  return new Promise((resolve, reject) => {
    let settled = false;
    let timer = window.setTimeout(() => {
      if (settled) return;
      settled = true;
      taskWaiters.delete(opId);
      if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
      reject(new RemoteOutcomeUnknown("Remote task request timed out"));
    }, timeoutMs);
    const extendTimeout = (nextMs: number) => {
      if (settled) return;
      window.clearTimeout(timer);
      timer = window.setTimeout(() => {
        if (settled) return;
        settled = true;
        taskWaiters.delete(opId);
        if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
        reject(new RemoteOutcomeUnknown("Remote task request timed out"));
      }, nextMs);
    };
    const cancel = () => {
      if (settled) return;
      settled = true;
      window.clearTimeout(timer);
      taskWaiters.delete(opId);
      if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
      resolve({ stage: "cancelled" });
    };
    taskWaiters.set(opId, {
      wireGen,
      isCurrent,
      onStage: options?.onStage,
      waitForSessionMatch: options?.waitForSessionMatch,
      extendTimeout,
      cancel,
      settle: (res) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
        if (res.ok && res.body) resolve(res.body);
        else if (res.error === "timeout") reject(new RemoteOutcomeUnknown(res.error));
        else reject(new Error(res.error || "Remote task operation failed"));
      },
    });
    v7Client!
      .send({ op: "targetTask", targetHost: host, opId, generation: wireGen, operation })
      .catch((err) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        taskWaiters.delete(opId);
        if (activeCreateWaiterOpId === opId) activeCreateWaiterOpId = null;
        reject(err);
      });
  });
}

function sendRemoteTaskOp(
  operation: Record<string, unknown>,
  gen: number,
  timeoutMs = 20_000,
  options?: {
    onStage?: (body: Record<string, unknown>) => void;
    waitForSessionMatch?: boolean;
    onOpId?: (opId: string) => void;
  },
): Promise<Record<string, unknown>> {
  return sendRemoteTaskOpForHost(
    targetHost.value,
    operation,
    () => gen === hostGeneration,
    timeoutMs,
    options,
  );
}

type RemoteOptionsRequest = { forceReload?: boolean; agentKind?: AgentKind };

function fetchRemoteOptions(
  hostId: string,
  opts?: RemoteOptionsRequest,
): Promise<RemoteTaskOptions> {
  if (opts?.forceReload) {
    const operation = {
      kind: "options",
      reqId: crypto.randomUUID(),
      forceReload: true,
      ...(opts.agentKind ? { agentKind: opts.agentKind } : {}),
    };
    return connection.then(() =>
      sendRemoteTaskOpForHost(hostId, operation, () => !disposed, 25_000),
    ) as unknown as Promise<RemoteTaskOptions>;
  }
  const existing = inflightRemoteOptions.get(hostId);
  if (existing) return existing;
  const promise = (async () => {
    await connection;
    return (await sendRemoteTaskOpForHost(
      hostId,
      { kind: "options", reqId: crypto.randomUUID() },
      () => !disposed,
    )) as unknown as RemoteTaskOptions;
  })().finally(() => {
    if (inflightRemoteOptions.get(hostId) === promise) {
      inflightRemoteOptions.delete(hostId);
    }
  });
  inflightRemoteOptions.set(hostId, promise);
  return promise;
}

function formatRemoteBlocked(hostId: string, opts: RemoteTaskOptions): string {
  if (opts.enabled !== false) return "";
  const mac = findHost(hostId)?.hostName || hostId;
  const reason = opts.blocked || "notReady";
  const key = `newTask.remoteBlocked.${reason}`;
  return te(key) ? t(key, { mac }) : t("newTask.remoteBlocked.generic", { mac, reason });
}

function formatRemoteLoadError(hostId: string, err: unknown): string {
  const mac = findHost(hostId)?.hostName || hostId;
  return t("newTask.targetLoadFailed", { mac, error: String(err) });
}

function focusComposerWhenReady(): void {
  pendingComposerFocus = true;
  if (!paletteOpen.value && loaded.value && !localProjectsLoading.value) {
    pendingComposerFocus = false;
    void nextTick(() => taskInput.value?.focus({ preventScroll: true }));
  }
}

// ===== Init =====
const popupSubmitKey = ref<PopupSubmitKey>("cmdEnter");
const submitWithBareEnter = computed(() => popupSubmitKey.value === "enter");
const submitKeyLabel = computed(() =>
  submitWithBareEnter.value ? "↵" : primaryShortcutLabel("enter"),
);
/** `agentTasks.permissionPrompt`: `ask` prompts per task; the other two values are fixed modes. */
const permissionPrompt = ref<string>("ask");
const loaded = ref(false);

const locked = computed(() => !!props.lockProject);

// ===== Project & non-destructive ProjectPalette browsing (Scheme C) =====
const projects = ref<NewTaskProject[]>([]);
const selectedProject = ref(props.lockProject || props.initialProject || "");
const localProjectsLoading = ref(false);
/** The selected workspace's project key, used to look up todos. */
const projectKey = ref("");

const paletteOpen = ref(Boolean(props.requireProjectPick && !props.lockProject && !props.initialProject));
/** True only during the initial neutral project pick before any workspace or draft exists. */
const paletteIsInitialNeutral = ref(Boolean(props.requireProjectPick && !props.lockProject && !props.initialProject));
// Palette browsing state is completely separate from committed composer state so browsing
// another Mac and pressing Esc/Cancel never touches the draft, todo snapshot, skills, or receipt.
const paletteBrowseHost = ref<string>(targetHost.value);
const paletteBrowseProjects = ref<NewTaskProject[]>([]);
const paletteBrowseLoading = ref(false);
const paletteBrowseError = ref("");
const paletteBrowseOptions = ref<{ hostId: string; options: RemoteTaskOptions } | null>(null);
const pinningPaths = ref<string[]>([]);

const lockedPath = computed(() => displayProjectPath(props.lockProject ?? ""));
const selectedProjectEntry = computed(() =>
  projects.value.find((p) => p.path === selectedProject.value) ?? null,
);
const displaySelectedPath = computed(() => {
  if (locked.value && !remoteLockedUnmatched.value) return lockedPath.value;
  if (!selectedProject.value) return "";
  return displayProjectPath(selectedProjectEntry.value?.displayPath || selectedProject.value);
});
const displayProjectLabel = computed(() => {
  if (locked.value && !remoteLockedUnmatched.value) return basename(lockedPath.value);
  if (!selectedProject.value) return t("newTask.noProjectSelected");
  return selectedProjectEntry.value?.label || basename(displaySelectedPath.value);
});
const canChangeProject = computed(() => !locked.value || remoteLockedUnmatched.value);

const browsingCommittedHost = computed(() => paletteBrowseHost.value === targetHost.value);
const paletteHosts = computed<ConsoleHost[]>(() =>
  remoteLockedUnmatched.value ? [] : availableHosts.value,
);
const paletteDisplayedProjects = computed<readonly NewTaskProject[]>(() =>
  browsingCommittedHost.value ? projects.value : paletteBrowseProjects.value,
);
const paletteLoading = computed(() =>
  browsingCommittedHost.value
    ? !loaded.value || localProjectsLoading.value || remoteOptionsLoading.value
    : paletteBrowseLoading.value,
);
const paletteError = computed(() => {
  const hostId = paletteBrowseHost.value;
  if (hostId === "local") return "";
  return remoteHostBlock(findHost(hostId)) || (browsingCommittedHost.value ? remoteOptionsError.value : paletteBrowseError.value);
});

function mapRemoteWorkspaces(opts: RemoteTaskOptions): NewTaskProject[] {
  return (opts.workspaces ?? []).map((w) => ({
    path: w.id,
    displayPath: w.path || w.id,
    label: w.label,
    pinned: !!w.pinned,
    source: "workspace",
  }));
}

function resolveRemoteWorkspaceId(opts: RemoteTaskOptions, candidate: string): string | null {
  if (!candidate) return null;
  const normalized = displayProjectPath(candidate);
  const matched = (opts.workspaces ?? []).find(
    (w) => w.id === candidate || w.path === candidate || (w.path && displayProjectPath(w.path) === normalized),
  );
  return matched?.id ?? null;
}

/** Keep an explicit local preselected project present even when it is not in the workspace index. */
function applyProjects(list: NewTaskProject[]): void {
  if (
    !isRemoteHost.value &&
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
  if (
    !selectedProject.value &&
    !props.requireProjectPick &&
    !paletteOpen.value &&
    !remoteLockedUnmatched.value
  ) {
    selectedProject.value = list[0]?.path ?? "";
  }
}

function openPalette(): void {
  if (!canChangeProject.value || launching.value) return;
  openMenu.value = null;
  dismissSkillPicker();
  stepDir.value = "back";
  paletteBrowseGen += 1;
  paletteBrowseHost.value = targetHost.value;
  paletteBrowseProjects.value = [];
  paletteBrowseLoading.value = false;
  paletteBrowseError.value = "";
  paletteBrowseOptions.value = null;
  paletteOpen.value = true;
}

async function browseHostCatalog(hostId: string): Promise<void> {
  const gen = ++paletteBrowseGen;
  paletteBrowseHost.value = hostId;
  paletteBrowseProjects.value = [];
  paletteBrowseError.value = "";
  paletteBrowseOptions.value = null;

  if (hostId === targetHost.value) {
    paletteBrowseLoading.value = false;
    return;
  }

  paletteBrowseLoading.value = true;
  try {
    if (hostId === "local") {
      const cachedVer = ++localCatalogVersion;
      const cached = await newTaskProjects();
      if (gen !== paletteBrowseGen) return;
      if (cachedVer === localCatalogVersion) paletteBrowseProjects.value = cached;
      if (!cached.length) {
        const scanVer = ++localCatalogVersion;
        const refreshed = await newTaskProjectsRefreshed();
        if (gen !== paletteBrowseGen) return;
        if (scanVer === localCatalogVersion) paletteBrowseProjects.value = refreshed;
      } else {
        const scanVer = ++localCatalogVersion;
        void newTaskProjectsRefreshed()
          .then((list) => {
            if (gen === paletteBrowseGen && scanVer === localCatalogVersion) {
              paletteBrowseProjects.value = list;
            }
          })
          .catch(() => {});
      }
    } else {
      const opts = await fetchRemoteOptions(hostId);
      if (gen !== paletteBrowseGen) return;
      const blocked = formatRemoteBlocked(hostId, opts);
      if (blocked) {
        paletteBrowseError.value = blocked;
        return;
      }
      paletteBrowseOptions.value = { hostId, options: opts };
      paletteBrowseProjects.value = mapRemoteWorkspaces(opts);
    }
  } catch (err) {
    if (gen !== paletteBrowseGen) return;
    paletteBrowseError.value = formatRemoteLoadError(hostId, err);
  } finally {
    if (gen === paletteBrowseGen) paletteBrowseLoading.value = false;
  }
}

function onPaletteSelectHost(hostId: string): void {
  if (hostId === paletteBrowseHost.value) return;
  void browseHostCatalog(hostId);
}

async function onPaletteTogglePin(project: NewTaskProject): Promise<void> {
  if (paletteBrowseHost.value !== "local" || !project.path) return;
  if (pinningPaths.value.includes(project.path)) return;
  pinningPaths.value = [...pinningPaths.value, project.path];
  try {
    const nextPinned = !project.pinned;
    let canonicalPath = project.path;
    if (nextPinned) {
      if (project.source !== "workspace") {
        // Todo-only or synthetic entries may be unindexed, hidden, or symlink aliases:
        // add/unhide first and pin the returned canonical path.
        const added = await agentTaskWorkspaceAdd(project.path);
        if (added?.path) canonicalPath = added.path;
        await agentTaskWorkspacePin(canonicalPath, true);
      } else {
        try {
          await agentTaskWorkspacePin(project.path, true);
        } catch (err) {
          if (!String(err).includes("workspace not found")) throw err;
          const added = await agentTaskWorkspaceAdd(project.path);
          if (added?.path) canonicalPath = added.path;
          await agentTaskWorkspacePin(canonicalPath, true);
        }
      }
    } else {
      await agentTaskWorkspacePin(project.path, false);
    }
    if (!isRemoteHost.value && selectedProject.value === project.path && canonicalPath !== project.path) {
      selectedProject.value = canonicalPath;
    }
    // Bump the shared local-catalog revision after the mutation so stale refreshes and
    // out-of-order reloads from concurrent pins can never overwrite newer disk state.
    const reloadVer = ++localCatalogVersion;
    const updated = await newTaskProjects();
    if (disposed || reloadVer !== localCatalogVersion) return;
    if (targetHost.value === "local") {
      applyProjects(updated);
    } else if (paletteOpen.value && paletteBrowseHost.value === "local") {
      paletteBrowseProjects.value = updated;
    }
  } catch (err) {
    console.warn("new-task workspace pin toggle failed", err);
  } finally {
    pinningPaths.value = pinningPaths.value.filter((path) => path !== project.path);
  }
}

function onPaletteSelectProject(projectPath: string): void {
  const nextHost = paletteBrowseHost.value;
  const cachedRemoteOpts =
    paletteBrowseOptions.value?.hostId === nextHost ? paletteBrowseOptions.value.options : null;
  stepDir.value = "fwd";
  paletteBrowseGen += 1;
  paletteOpen.value = false;
  paletteIsInitialNeutral.value = false;

  if (nextHost === targetHost.value) {
    const changed = selectedProject.value !== projectPath;
    selectedProject.value = projectPath;
    if (remoteLockedUnmatched.value) {
      const entry = projects.value.find((p) => p.path === projectPath);
      const path = entry?.displayPath || projectPath;
      emit("targetMeta", {
        label: entry?.label || basename(displayProjectPath(path)),
        path,
      });
    }
    if (changed || !projectKey.value) {
      void onProjectChange();
    }
    focusComposerWhenReady();
    return;
  }

  // Commit host + project atomically: clear kind & project BEFORE changing targetHost so
  // useTaskSkills's synchronous watcher never sends the previous Mac's workspace path to the new Mac.
  commitTargetHostSwitch(nextHost, projectPath, cachedRemoteOpts);
  focusComposerWhenReady();
}

function onPaletteCancel(): void {
  paletteBrowseGen += 1;
  paletteOpen.value = false;
  paletteBrowseHost.value = targetHost.value;
  paletteBrowseProjects.value = [];
  paletteBrowseLoading.value = false;
  paletteBrowseError.value = "";
  paletteBrowseOptions.value = null;
  const hasDraft = Boolean(
    inputText.value.trim() || selectedTodo.value || selectedSkills.value.length || attachments.hasAttachments.value,
  );
  if (!selectedProject.value && paletteIsInitialNeutral.value && !hasDraft) {
    emit("cancel");
    return;
  }
  stepDir.value = "fwd";
  focusComposerWhenReady();
}

// ===== Task attachments =====
const MAX_LOCAL_TASK_ATTACHMENTS = 20;
const MAX_REMOTE_TASK_ATTACHMENTS = 5;
const MAX_PASTED_IMAGE_BYTES = 10 * 1024 * 1024;
const attachmentDraft = ref<AttachmentDraft>({ paths: [], pasted: [], pastedSequence: 0 });
const remoteAttachmentsSupported = computed(
  () => !isRemoteHost.value || remoteOptions.value?.attachmentsSupported === true,
);
const attachmentLimit = computed(() =>
  isRemoteHost.value ? MAX_REMOTE_TASK_ATTACHMENTS : MAX_LOCAL_TASK_ATTACHMENTS,
);
const attachments = useInterjectAttachments(attachmentDraft, {
  maxCount: () => attachmentLimit.value,
  maxPastedImageBytes: () => MAX_PASTED_IMAGE_BYTES,
  limitMessage: (n) => t("newTask.attachmentsLimit", { n }),
  imageTooLargeMessage: () => t("newTask.pastedImageTooLarge"),
});
const attachmentBlockingError = computed(() => {
  if (!attachments.hasAttachments.value) return "";
  if (isRemoteHost.value && remoteOptions.value && remoteOptions.value.attachmentsSupported !== true) {
    return t("newTask.remoteAttachmentsUnsupported", { mac: currentHostLabel.value });
  }
  if (isRemoteHost.value && attachments.attachmentCount.value > MAX_REMOTE_TASK_ATTACHMENTS) {
    return t("newTask.remoteAttachmentsTooMany", {
      mac: currentHostLabel.value,
      n: MAX_REMOTE_TASK_ATTACHMENTS,
      count: attachments.attachmentCount.value,
    });
  }
  return "";
});
const canAttach = computed(
  () => !launching.value && !paletteOpen.value && !progressState.value && remoteAttachmentsSupported.value,
);
function onComposerPaste(event: ClipboardEvent): void {
  if (!canAttach.value || attachments.busy.value) return;
  void attachments.onPaste(event);
}
const { isDragOver } = useFileDropZone({
  selector: "[data-newtask-drop]",
  enabled: () => canAttach.value && !attachments.busy.value,
  onDrop: (paths) => attachments.appendPaths(paths),
});

// ===== Task source & todos =====
const DEFAULT_VISIBLE_TODOS = 3;
const todos = ref<TodoEntry[]>([]);
const todosExpanded = ref(false);
const visibleTodos = computed(() =>
  todosExpanded.value ? todos.value : todos.value.slice(0, DEFAULT_VISIBLE_TODOS),
);
const hiddenTodoCount = computed(() => Math.max(0, todos.value.length - visibleTodos.value.length));
function formatTodoAttachmentCount(count: number): string {
  return t("common.attachmentBadge", { n: count }).replace(/^【|】$/g, "");
}
/** Snapshot of the selected todo so concurrent deletion still launches cleanly; null means direct input. */
const selectedTodo = ref<{
  id: string;
  text: string;
  project: string;
  attachments: NonNullable<TodoEntry["attachments"]>;
} | null>(null);
/** Set when the selected todo was deleted elsewhere (still launchable via snapshot). */
const todoMissing = ref(false);
const inputText = ref("");
const initialPaletteActive = computed(() => {
  const hasDraft = Boolean(inputText.value.trim() || selectedTodo.value || attachments.hasAttachments.value);
  return paletteOpen.value && paletteIsInitialNeutral.value && !selectedProject.value && !hasDraft;
});
watch(initialPaletteActive, (active) => emit("initialPaletteChange", active), { immediate: true });
let todoSequence = 0;
let todoToPreselect = props.initialTodo ?? null;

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
        const idx = entries.findIndex((item) => item.id === todoToPreselect);
        const entry = idx >= 0 ? entries[idx] : undefined;
        todoToPreselect = null;
        if (entry) {
          if (idx >= DEFAULT_VISIBLE_TODOS) todosExpanded.value = true;
          selectTodo(entry);
        }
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
      const idx = entries.findIndex((item) => item.id === todoToPreselect);
      const entry = idx >= 0 ? entries[idx] : undefined;
      todoToPreselect = null;
      if (entry) {
        if (idx >= DEFAULT_VISIBLE_TODOS) todosExpanded.value = true;
        selectTodo(entry);
      }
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
  todosExpanded.value = false;
  launchError.value = "";
  launchUnknown.value = false;
  await loadSelection(false);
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

function toggleTodo(entry: TodoEntry): void {
  if (selectedTodo.value?.id === entry.id) {
    selectManual();
  } else {
    selectTodo(entry);
    void nextTick(() => taskInput.value?.focus({ preventScroll: true }));
  }
}

// ===== Agent selection & readiness =====
const readiness = ref<AgentTaskReadiness[] | null>(null);
const selectedKind = ref<AgentKind | null>(null);
const inspectedUnreadyKind = ref<AgentKind | null>(null);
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

// ===== Session mark (docs/specs/session-marks.md §7) =====
// Applied when the Agent first reports, which needs a launch id: only terminal tasks carry one.
// Remote Macs declare `markPreset` on each offered Agent when they support arming marks.
const markDraft = ref<MarkDraft>(draftOf(null, "red"));
/** Locks the automatic freeMarkColor suggestion once a non-empty mark is authored, without marking colorTouched. */
const frozenAutoMarkColor = ref<MarkColor | null>(null);
const markProblem = ref("");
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
// An untouched colour follows the frozen suggestion while a mark is authored, or the first unused colour otherwise.
const effectiveMarkDraft = computed<MarkDraft>(() =>
  markDraft.value.colorTouched
    ? markDraft.value
    : { ...markDraft.value, color: frozenAutoMarkColor.value ?? freeMarkColor() },
);
const activeMark = computed(() => (markAllowed.value ? markOfDraft(effectiveMarkDraft.value) : null));
const usedMarkColors = computed(
  () => new Set<MarkColor>(Object.values(sessionMarks.value).map((entry) => entry.color)) as ReadonlySet<MarkColor>,
);
const commonMarks = computed(() => commonSessionMarks(null, 6));
const markError = computed(() =>
  markAllowed.value && normalizeLabel(effectiveMarkDraft.value.label) === null
    ? t("sessionMarks.editor.labelInvalid", { n: MAX_LABEL_CHARS })
    : "",
);
function updateMarkDraft(draft: MarkDraft): void {
  // Freeze the automatic colour separately from colorTouched so erasing the label returns to no mark,
  // while concurrent session mark syncs cannot mutate an active mark or alter retry clientMsgId.
  const resolvedColor = draft.colorTouched ? draft.color : (frozenAutoMarkColor.value ?? freeMarkColor());
  if (draft.colorTouched || markOfDraft({ ...draft, color: resolvedColor }) === null) {
    frozenAutoMarkColor.value = null;
  } else {
    frozenAutoMarkColor.value = resolvedColor;
  }
  markDraft.value = draft;
}
function clearMark(): void {
  markProblem.value = "";
  frozenAutoMarkColor.value = null;
  markDraft.value = draftOf(null, freeMarkColor());
}
function resetMark(): void {
  markProblem.value = "";
  frozenAutoMarkColor.value = null;
  markDraft.value = draftOf(null, "red");
  markEpoch.value += 1;
  if (openMenu.value === "mark") openMenu.value = null;
}

function agentAvailable(item: AgentTaskReadiness): boolean {
  if (isRemoteHost.value) return item.ready;
  if (item.startable !== undefined) return isStartable(item);
  if (item.kind === "codex") return !!desktop.value?.target;
  if (item.kind === "cursor" && cursorLaunch.value) return !!cursorLaunch.value.target;
  if (item.kind === "antigravity" && antigravityLaunch.value) return !!antigravityLaunch.value.target;
  if (item.kind === "dsh" && dshLaunch.value) return !!dshLaunch.value.target;
  return item.ready;
}
/** Said for Antigravity always: its App route is the usual one and why it cannot run is not the CLI's. */
const antigravityRouteNote = computed(() =>
  antigravityLaunch.value ? antigravityLaunchDescription(antigravityLaunch.value, t) : null,
);
/** Said for DeepSeek Harness always: a running host is the usual route and why it cannot run is not the CLI's. */
const dshRouteNote = computed(() => (dshLaunch.value ? dshLaunchDescription(dshLaunch.value, t) : null));
/** Said for Cursor only when its Agents window is involved; the terminal route stays silent. */
const cursorRouteNote = computed(() => {
  const status = cursorLaunch.value;
  if (!status || (status.target !== "desktop" && status.preference !== "desktop")) return null;
  return cursorLaunchDescription(status, t);
});
function agentRouteNote(item: AgentTaskReadiness): string | null {
  if (isRemoteHost.value) return item.diagnostics?.[0] || null;
  if (item.kind === "codex" && desktop.value) return codexLaunchDescription(desktop.value, t);
  if (item.kind === "cursor" && cursorRouteNote.value) return cursorRouteNote.value;
  if (item.kind === "antigravity" && antigravityRouteNote.value) return antigravityRouteNote.value;
  if (item.kind === "dsh" && dshRouteNote.value) return dshRouteNote.value;
  if (item.ready && item.executable) return `${item.integrationMode.toUpperCase()} · ${item.executable}`;
  return null;
}
/** Readiness still lists launch-unsupported families for Settings/doctor, never for this picker. */
const launchableReadiness = computed(
  () => readiness.value?.filter((item) => item.launchSupported) ?? null,
);
/** Stable-sort ready Agents ahead of unready ones so active choices form balanced leading rows. */
const orderedLaunchableReadiness = computed(() => {
  const list = launchableReadiness.value;
  if (!list) return null;
  const ready: AgentTaskReadiness[] = [];
  const unready: AgentTaskReadiness[] = [];
  for (const item of list) {
    if (agentAvailable(item)) ready.push(item);
    else unready.push(item);
  }
  return [...ready, ...unready];
});
const targetReady = computed(
  () => !!launchableReadiness.value?.find((r) => r.kind === selectedKind.value && agentAvailable(r)),
);
const shownUnreadyAgent = computed<AgentTaskReadiness | null>(() => {
  const list = launchableReadiness.value;
  if (!list?.length) return null;
  if (inspectedUnreadyKind.value) {
    const inspected = list.find((item) => item.kind === inspectedUnreadyKind.value && !agentAvailable(item));
    if (inspected) return inspected;
  }
  if (!selectedKind.value) {
    return list.find((item) => !agentAvailable(item)) ?? null;
  }
  return null;
});
const shownUnreadyReason = computed(() =>
  shownUnreadyAgent.value ? agentRouteNote(shownUnreadyAgent.value) : null,
);

function applyRemoteHostOptions(
  opts: RemoteTaskOptions,
  explicitProject?: string,
  preserveState = false,
): void {
  const blocked = formatRemoteBlocked(targetHost.value, opts);
  if (blocked) {
    remoteOptions.value = opts;
    remoteOptionsError.value = blocked;
    if (!preserveState) {
      projects.value = [];
      selectedProject.value = "";
    }
    readiness.value = [];
    selectedKind.value = null;
    return;
  }
  remoteOptions.value = opts;
  remoteOptionsError.value = "";
  permissionPrompt.value =
    opts.permissionMode === "yolo"
      ? "yolo"
      : opts.permissionMode === "agentDefault"
        ? "agent-default"
        : "ask";
  const mapped = mapRemoteWorkspaces(opts);
  if (!locked.value) {
    const candidate = explicitProject ?? selectedProject.value;
    if (candidate) {
      const resolved = resolveRemoteWorkspaceId(opts, candidate);
      if (resolved) {
        selectedProject.value = resolved;
      } else {
        // Explicit path is not in Origin's workspace catalog: require a valid workspace pick.
        selectedProject.value = "";
        paletteBrowseHost.value = targetHost.value;
        paletteOpen.value = true;
      }
    }
    applyProjects(mapped);
  } else if (props.lockProject) {
    // Once a locked remote path fell back to a manual replacement, never silently jump back to
    // the original locked path on refresh; require explicit reselection if the replacement vanishes.
    const resolved = remoteLockedUnmatched.value
      ? (explicitProject ? resolveRemoteWorkspaceId(opts, explicitProject) : null)
      : ((explicitProject ? resolveRemoteWorkspaceId(opts, explicitProject) : null) ??
          resolveRemoteWorkspaceId(opts, props.lockProject));
    if (resolved) {
      selectedProject.value = resolved;
      projects.value = mapped;
    } else {
      remoteLockedUnmatched.value = true;
      selectedProject.value = "";
      paletteBrowseHost.value = targetHost.value;
      paletteOpen.value = true;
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
  if (preserveState && selectedKind.value && available.some((item) => item.kind === selectedKind.value)) {
    return;
  }
  let lastAgent: string | null = null;
  try { lastAgent = localStorage.getItem(lastAgentStorageKey()); } catch { /* optional */ }
  selectedKind.value = (available.find((item) => item.kind === lastAgent) ?? available[0])?.kind ?? null;
  permissionChoice.value = readSavedPermission(selectedKind.value);
}

async function loadRemoteHostOptions(): Promise<void> {
  const host = targetHost.value;
  const gen = hostGeneration;
  remoteOptionsLoading.value = true;
  remoteOptionsError.value = "";
  remoteRefreshError.value = "";
  remoteLockedUnmatched.value = false;
  try {
    const opts = await fetchRemoteOptions(host);
    if (gen !== hostGeneration) return;
    applyRemoteHostOptions(opts);
  } catch (err) {
    if (gen !== hostGeneration) return;
    remoteOptionsError.value = formatRemoteLoadError(host, err);
    readiness.value = [];
  }
}

async function refreshRemoteCatalogPreservingDraft(opts?: RemoteOptionsRequest): Promise<void> {
  if (!isRemoteHost.value) return;
  const host = targetHost.value;
  const gen = hostGeneration;
  const prevPath = selectedProjectEntry.value?.displayPath || selectedProject.value;
  remoteOptionsLoading.value = true;
  remoteOptionsError.value = "";
  remoteRefreshError.value = "";
  try {
    const catalog = await fetchRemoteOptions(host, opts);
    if (gen !== hostGeneration) return;
    applyRemoteHostOptions(catalog, prevPath || undefined, true);
  } catch (err) {
    if (gen !== hostGeneration) return;
    const error = formatRemoteLoadError(host, err);
    if (remoteOptions.value) remoteRefreshError.value = error;
    else remoteOptionsError.value = error;
  } finally {
    if (gen === hostGeneration) remoteOptionsLoading.value = false;
  }
}

function onRefreshOptions(): void {
  if (isRemoteHost.value) {
    void refreshRemoteCatalogPreservingDraft({
      forceReload: true,
      agentKind: selectedKind.value ?? undefined,
    });
  } else {
    void loadTaskOptions(true);
  }
}

function resetTarget(clearSelectedProject = false): void {
  hostGeneration += 1;
  // Clear kind and project BEFORE any targetHost change so useTaskSkills's sync watcher never
  // queries the new Mac with the old Mac's workspace path.
  selectedKind.value = null;
  selectedProject.value = clearSelectedProject ? "" : (props.lockProject ?? "");
  // Preserve inputText across target Mac switches; reset target-specific catalogs & receipts.
  selectManual();
  projects.value = [];
  projectKey.value = "";
  todos.value = [];
  todosExpanded.value = false;
  readiness.value = null;
  inspectedUnreadyKind.value = null;
  desktop.value = null;
  cursorLaunch.value = null;
  antigravityLaunch.value = null;
  dshLaunch.value = null;
  remoteOptions.value = null;
  remoteOptionsLoading.value = false;
  localProjectsLoading.value = false;
  remoteOptionsError.value = "";
  remoteRefreshError.value = "";
  remoteLockedUnmatched.value = false;
  permissionPrompt.value = localPermissionPrompt;
  launchError.value = "";
  launchUnknown.value = false;
  openMenu.value = null;
  clearSkills();
  dismissSkillPicker();
  operationId.value = crypto.randomUUID();
  unansweredCreate = null;
  unansweredCreateSinceSecs = null;
  unansweredUploadedFiles = null;
}

function commitTargetHostSwitch(
  nextHost: string,
  projectPath: string,
  cachedRemoteOpts: RemoteTaskOptions | null,
): void {
  // Clear kind & project first so useTaskSkills (flush: "sync") stays idle during targetHost mutation.
  resetTarget(true);
  targetHost.value = nextHost;
  paletteBrowseHost.value = nextHost;
  if (nextHost !== "local" && cachedRemoteOpts) {
    applyRemoteHostOptions(cachedRemoteOpts, projectPath);
    targetCatalog = Promise.resolve();
    void loadSelection(false);
    return;
  }
  selectedProject.value = projectPath;
  void loadSelection(true);
}

// A goto and a manual choice can supersede each other even on the same host. Share the
// host's catalog, but only the current selection can load its todos and finish startup.
async function loadSelection(reloadHost: boolean): Promise<void> {
  const generation = ++preselectionGeneration;
  todoSequence++;
  if (reloadHost) targetCatalog = isRemoteHost.value ? loadRemoteHostOptions() : loadLocal();
  await targetCatalog;
  if (generation !== preselectionGeneration) return;
  if (!remoteOptionsError.value) await loadTodosFor(selectedProject.value);
  await defaults;
  if (generation !== preselectionGeneration) return;
  remoteOptionsLoading.value = false;
  loaded.value = true;
  if (pendingComposerFocus && !paletteOpen.value && !localProjectsLoading.value) {
    pendingComposerFocus = false;
    void nextTick(() => taskInput.value?.focus({ preventScroll: true }));
  }
}

async function loadLocal(): Promise<void> {
  const gen = hostGeneration;
  void loadReadiness();
  localProjectsLoading.value = true;
  try {
    if (!locked.value) {
      const cachedVer = ++localCatalogVersion;
      const cached = await newTaskProjects();
      if (gen !== hostGeneration) return;
      if (cachedVer === localCatalogVersion) applyProjects(cached);
      // A cold workspace index can be empty until the scan finishes. Keep a usable selection
      // visible during a background scan, and wait for it only when there is nothing to show.
      if (!loaded.value || !projects.value.length) {
        const scanVer = ++localCatalogVersion;
        const scan = newTaskProjectsRefreshed().then((list) => {
          if (gen === hostGeneration && scanVer === localCatalogVersion) applyProjects(list);
        }).catch((err) => console.warn("new-task projects refresh failed", err));
        if (!projects.value.length) await scan;
      }
    }
  } catch (err) {
    console.warn("new-task init load failed", err);
  } finally {
    if (gen === hostGeneration) localProjectsLoading.value = false;
  }
}

async function loadReadiness(): Promise<void> {
  if (isRemoteHost.value) return;
  const gen = hostGeneration;
  try {
    const [list, status, cursor, antigravity, dsh] = await Promise.all([
      agentTaskReadiness(),
      codexLaunchStatus(true).catch(() => null),
      cursorLaunchStatus(true).catch(() => null),
      antigravityLaunchStatus(true).catch(() => null),
      dshLaunchStatus(true).catch(() => null),
    ]);
    if (gen !== hostGeneration) return;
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
    if (gen !== hostGeneration) return;
    console.warn("new-task readiness failed", err);
    readiness.value = [];
  }
}

function selectAgent(item: AgentTaskReadiness): void {
  if (!item.launchSupported || !agentAvailable(item)) {
    inspectedUnreadyKind.value = inspectedUnreadyKind.value === item.kind ? null : item.kind;
    return;
  }
  inspectedUnreadyKind.value = null;
  selectedKind.value = item.kind;
}

/** Missing readiness links: binary opens vendor docs; integration capabilities open the Agent's settings page. */
async function openIssue(
  kind: AgentKind,
  issue: "binary" | "lifecycle" | "integration",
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

// ===== Permission =====
/** Per-Agent permission choice under `permissionPrompt === "ask"`; isolated per target Mac host. */
const permissionPreferenceKey = (kind: AgentKind) =>
  isRemoteHost.value
    ? `askhuman.task.permission.${targetHost.value}.${kind}`
    : `askhuman.task.permission.${kind}`;
const permissionChoice = ref<"agent-default" | "yolo" | null>(null);
/** Agents without a permission mode choice (matches backend `permission_choice`). */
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
const needsPermissionChoice = computed(
  () => !!selectedKind.value && permissionPrompt.value === "ask" && !noPermissionChoice.value && !effectivePermission.value,
);
const permissionPillLabel = computed(() => {
  if (noPermissionChoice.value) return t("newTask.permissionDefaultShort");
  if (effectivePermission.value === "yolo") return t("newTask.permissionYoloShort");
  if (effectivePermission.value === "agent-default") return t("newTask.permissionDefaultShort");
  return t("newTask.permissionLabel");
});
function choosePermission(choice: "agent-default" | "yolo"): void {
  permissionChoice.value = choice;
  openMenu.value = null;
  void nextTick(() => permPillBtn.value?.focus({ preventScroll: true }));
}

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
const showsModelSearch = computed(() => (taskOptions.value?.models.length ?? 0) > 12);
watch(showsModelSearch, (shown) => {
  if (!shown) modelSearch.value = "";
});
watch(selectedKind, (next) => {
  modelSearch.value = "";
  openMenu.value = null;
  permissionChoice.value = readSavedPermission(next);
});
const filteredModels = computed(() => {
  const all = taskOptions.value?.models ?? [];
  if (!showsModelSearch.value) return all;
  const needle = modelSearch.value.trim().toLowerCase();
  const matches = all.filter((m) => !needle || m.label.toLowerCase().includes(needle) || m.id.toLowerCase().includes(needle));
  // Keep the current selection visible even while the user searches for its replacement.
  if (pickedModel.value && !matches.some((m) => m.id === pickedModel.value?.id)) return [pickedModel.value, ...matches];
  return matches;
});
function pickModelOption(id: string | null): void {
  selectModel(id);
  modelSearch.value = "";
}
const willUse = computed(() => {
  if (!maxControl.value) return null;
  return {
    label: pickedModel.value?.label ?? taskOptions.value?.default.label ?? t("newTask.cursorDefaultModel"),
    maxRequired: maxRequired.value,
  };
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
const modelOptionsLoading = computed(() =>
  optionsLoading.value || (isRemoteHost.value && remoteOptionsLoading.value),
);
const modelPillSummary = computed(() => {
  if (modelOptionsLoading.value) return `${t("newTask.modelLabel")}…`;
  const parts: string[] = [
    pickedModel.value?.label ?? taskOptions.value?.default.label ?? t("newTask.modelDefault"),
  ];
  const shownEffort = effortId.value || defaultEffort.value;
  if (offersModels.value && effortChoices.value.length && shownEffort) {
    parts.push(effortLabel(shownEffort));
  }
  if (fast.value) parts.push("Fast");
  if (maxControl.value && allowMax.value) parts.push("Max");
  return parts.join(" · ");
});

// ===== Composer bar popovers =====
const openMenu = ref<"model" | "perm" | "mark" | null>(null);
const composerBar = ref<HTMLElement | null>(null);
const modelPillBtn = ref<HTMLButtonElement | null>(null);
const permPillBtn = ref<HTMLButtonElement | null>(null);
const markPillBtn = ref<HTMLButtonElement | null>(null);

function toggleMenu(menu: "model" | "perm" | "mark"): void {
  const next = openMenu.value === menu ? null : menu;
  openMenu.value = next;
  if (next) dismissSkillPicker();
}

function onDocumentPointerDown(event: Event): void {
  if (!openMenu.value) return;
  const target = event.target as Node | null;
  if (target && composerBar.value?.contains(target)) {
    if ((target as Element).closest?.(".ntc-pill-trigger")) return;
  }
  openMenu.value = null;
}

function onDocumentKeydown(event: KeyboardEvent): void {
  if (event.key !== "Escape" || event.isComposing || event.keyCode === 229) return;
  if (openMenu.value) {
    const closing = openMenu.value;
    event.preventDefault();
    event.stopPropagation();
    openMenu.value = null;
    const trigger =
      closing === "model" ? modelPillBtn.value : closing === "perm" ? permPillBtn.value : markPillBtn.value;
    void nextTick(() => trigger?.focus({ preventScroll: true }));
    return;
  }
  if (props.sheetMode && sheetStep.value !== "pick" && !browseSkills.value && !slashQuery.value) {
    event.preventDefault();
    event.stopPropagation();
    emit("cancel");
  }
}

// ===== Skills =====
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
const hasContextChips = computed(
  () => !!selectedTodo.value || chipItems.value.length > 0 || !!activeMark.value,
);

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
  if (match) openMenu.value = null;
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
  openMenu.value = null;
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

// ===== Task assembly & validation =====
const MAX_TASK_CHARS = 3000;

// The new session can look up a pending todo only in its own project.
const linkTodo = computed(() =>
  !todoMissing.value && selectedTodo.value?.project === projectKey.value,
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
  // Persist only deterministic attachment payloads (never transient UI sequence keys) so closing
  // and reopening the form after a lost response recovers the exact same Desktop receipt.
  const attached = attachments.hasAttachments.value
    ? [
        [
          attachments.filePaths.value,
          attachments.pastedEntries.value.map((item) => [
            item.image.filename ?? "",
            item.image.mediaType,
            item.image.data.length,
            item.sha256,
          ]),
        ],
      ]
    : [];
  const storageKey = `${kind}-desktop-pending-create`;
  let saved: { key: string; id: string } | null = null;
  try { saved = JSON.parse(localStorage.getItem(storageKey) || "null"); } catch { /* Ignore malformed local state. */ }
  // Antigravity's and DeepSeek Harness's create receipts only exist from this version, so they have no earlier key to honour.
  const oldKeys = kind === "codex"
    ? [JSON.stringify(base), JSON.stringify([selectedProject.value, finalTask.value, effectivePermission.value, selectedTodo.value?.id])]
    : kind === "cursor"
      ? [JSON.stringify([...base, modelId.value ?? "", maxControl.value ? allowMax.value : false])]
      : [];
  const legacy = !skills.length && !attached.length && !!saved && typeof saved.id === "string" && !effortId.value && !fast.value
    && (kind === "cursor" || !modelId.value) && oldKeys.includes(saved.key);
  const submittedSpeed = legacy ? undefined : speed.value;
  const key = legacy ? saved!.key : JSON.stringify([...base, modelId.value, effortId.value, submittedSpeed, maxControl.value ? allowMax.value : false, ...skills, ...attached]);
  return { storageKey, key, submittedSpeed, inheritedSpeed: legacy && kind === "codex", id: saved && typeof saved.id === "string" && saved.key === key ? saved.id : null };
}
const pendingCreate = computed(() => { pendingVersion.value; return readPendingCreate(); });

const canLaunch = computed(() => {
  if (attachments.busy.value || attachmentBlockingError.value) return false;
  if (isRemoteHost.value) {
    return (
      !launching.value &&
      !remoteHostError.value &&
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

// ===== Sheet step & multi-stage launch progress =====
interface LaunchProgressModel {
  agentKind: AgentKind;
  agentLabel: string;
  projectName: string;
  hostLabel: string;
  modelSummary: string;
  prompt: string;
  steps: LaunchProgressStep[];
  outcome: LaunchProgressOutcome;
  errorMessage: string;
  canRetry: boolean;
  canEdit: boolean;
  handoff: {
    hostId: string;
    agentKey: string | null;
    opId: string | null;
    projectPath: string;
  };
}

const LAUNCH_HANDOFF_BEAT_MS = 500;
const LOCAL_MATCH_TIMEOUT_MS = 60_000;

const stepDir = ref<"fwd" | "back" | "">("");
const progressState = ref<LaunchProgressModel | null>(null);
const sheetStep = computed<"pick" | "compose" | "progress">(() =>
  progressState.value ? "progress" : paletteOpen.value ? "pick" : "compose",
);

const hasUnsavedDraft = computed(() =>
  Boolean(
    inputText.value.trim() ||
    selectedTodo.value ||
    selectedSkills.value.length ||
    activeMark.value ||
    attachments.hasAttachments.value,
  ),
);
const draftGuarded = computed(
  () =>
    (sheetStep.value === "compose" && hasUnsavedDraft.value) ||
    (sheetStep.value === "progress" &&
      (progressState.value?.outcome === "err" || progressState.value?.outcome === "unknown") &&
      hasUnsavedDraft.value),
);
watch(draftGuarded, (guarded) => emit("draftGuardChange", guarded), { immediate: true });

let launchAttemptGen = 0;
let stepStartedAtMs = 0;
let handoffTimer: number | null = null;
let localUnmatchedTimer: number | null = null;

function clearProgressTimers(): void {
  if (handoffTimer !== null) {
    window.clearTimeout(handoffTimer);
    handoffTimer = null;
  }
  if (localUnmatchedTimer !== null) {
    window.clearTimeout(localUnmatchedTimer);
    localUnmatchedTimer = null;
  }
}

function formatElapsed(ms: number): string {
  const secs = Math.max(0.1, ms / 1000);
  return `${secs.toFixed(1)}s`;
}

function resolveLaunchRouteTitle(kind: AgentKind, launchTarget?: string | null): string {
  if (launchTarget === "terminal") return t("newTask.progress.routeTerminal");
  if (launchTarget === "desktop") {
    if (kind === "codex") return t("newTask.progress.routeCodexDesktop");
    if (kind === "cursor") return t("newTask.progress.routeCursorAgents");
    if (kind === "antigravity") return t("newTask.progress.routeAntigravityApp");
    if (kind === "dsh") return t("newTask.progress.routeConnectedHarness");
  }
  if (!isRemoteHost.value) {
    if (desktopRoute.value) {
      if (kind === "codex") return t("newTask.progress.routeCodexDesktop");
      if (kind === "cursor") return t("newTask.progress.routeCursorAgents");
      if (kind === "antigravity") return t("newTask.progress.routeAntigravityApp");
      if (kind === "dsh") return t("newTask.progress.routeConnectedHarness");
    }
    return t("newTask.progress.routeTerminal");
  }
  return t("newTask.progress.routeGeneric");
}

function markStepDone(stepId: string, recordElapsed = true): void {
  const model = progressState.value;
  if (!model) return;
  const step = model.steps.find((item) => item.id === stepId);
  if (!step || step.state === "done") return;
  step.state = "done";
  if (recordElapsed) {
    step.elapsedText = formatElapsed(Date.now() - stepStartedAtMs);
  }
  stepStartedAtMs = Date.now();
}

function setStepRunning(stepId: string, label?: string): void {
  const model = progressState.value;
  if (!model) return;
  const step = model.steps.find((item) => item.id === stepId);
  if (!step) return;
  if (label) step.label = label;
  if (step.state !== "done" && step.state !== "failed") {
    if (step.state !== "running") stepStartedAtMs = Date.now();
    step.state = "running";
  }
}

function failActiveProgressStep(
  message: string,
  canRetry = true,
  canEdit = true,
  outcome: "err" | "unknown" = "err",
): void {
  const model = progressState.value;
  if (!model) return;
  const runningStep =
    model.steps.find((item) => item.state === "running") ??
    model.steps.find((item) => item.state === "waiting") ??
    model.steps[model.steps.length - 1];
  if (runningStep) runningStep.state = "failed";
  model.outcome = outcome;
  model.errorMessage = message;
  model.canRetry = canRetry;
  model.canEdit = canEdit;
}

function completeProgressAndHandoff(
  gen: number,
  override?: Partial<LaunchProgressModel["handoff"]>,
): void {
  if (disposed || gen !== launchAttemptGen) return;
  const model = progressState.value;
  if (!model || model.outcome !== "running") return;
  clearProgressTimers();
  for (const step of model.steps) {
    if (step.state !== "done") {
      step.state = "done";
      step.elapsedText = formatElapsed(Date.now() - stepStartedAtMs);
    }
  }
  if (override?.agentKey !== undefined) model.handoff.agentKey = override.agentKey;
  if (override?.opId !== undefined) model.handoff.opId = override.opId;
  model.outcome = "ok";
  const payload = { ...model.handoff };
  handoffTimer = window.setTimeout(() => {
    handoffTimer = null;
    if (disposed || gen !== launchAttemptGen) return;
    emit("launched", payload.hostId, payload.agentKey, payload.opId, payload.projectPath);
  }, LAUNCH_HANDOFF_BEAT_MS);
}

watch(
  () => props.launchMatchedKey,
  (matchedKey) => {
    if (!matchedKey || !progressState.value || progressState.value.outcome !== "running") return;
    const waitStep = progressState.value.steps.find((item) => item.id === "wait");
    if (waitStep && waitStep.state === "running") {
      // Cancel only the active create waiter cleanly so its 65s timer is cleared without touching unrelated RPCs.
      cancelTaskWaiter(activeCreateWaiterOpId);
      completeProgressAndHandoff(launchAttemptGen);
    }
  },
);

function backToEditFromProgress(): void {
  clearProgressTimers();
  launchAttemptGen += 1;
  stepDir.value = "back";
  progressState.value = null;
  focusComposerWhenReady();
}

function retryFromProgress(): void {
  clearProgressTimers();
  progressState.value = null;
  void launch();
}

// ===== Launch =====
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
/** Preserves the original submission timestamp across idempotent retries of an unanswered remote create. */
let unansweredCreateSinceSecs: number | null = null;
/** Freezes uploaded attachment IDs across idempotent retries so a retry never re-uploads or conflicts. */
let unansweredUploadedFiles: string[] | null = null;

async function launch(): Promise<void> {
  if (!canLaunch.value || !selectedKind.value || !effectivePermission.value) {
    return;
  }
  openMenu.value = null;
  if (markAllowed.value && activeMark.value && !markDraft.value.colorTouched && !frozenAutoMarkColor.value) {
    frozenAutoMarkColor.value = effectiveMarkDraft.value.color;
  }
  const kind = selectedKind.value;
  const permission = effectivePermission.value;
  const launchedHost = targetHost.value;
  const launchedProject = selectedProjectEntry.value?.displayPath || selectedProject.value;
  const useProgressView = Boolean(props.sheetMode && props.trackSessionMatch);
  if (useProgressView) dismissSkillPicker();
  const attemptGen = ++launchAttemptGen;
  clearProgressTimers();
  if (!isRemoteHost.value) {
    emit("launchStart", false);
  }

  launching.value = true;
  launchError.value = "";
  launchUnknown.value = false;

  if (useProgressView) {
    const agentLabel =
      launchableReadiness.value?.find((item) => item.kind === kind)?.label ?? kind;
    const summaryPrompt =
      selectedTodo.value?.text || inputText.value.trim() || selectedSkills.value.map((s) => `/${s}`).join(" ");
    stepStartedAtMs = Date.now();
    stepDir.value = "fwd";
    progressState.value = {
      agentKind: kind,
      agentLabel,
      projectName: displayProjectLabel.value,
      hostLabel: currentHostLabel.value,
      modelSummary: offersModels.value ? modelPillSummary.value : "",
      prompt: summaryPrompt,
      steps: isRemoteHost.value
        ? [
            {
              id: "send",
              label: t("newTask.progress.sendingTo", { mac: currentHostLabel.value }),
              state: "running",
            },
            {
              id: "create",
              label: resolveLaunchRouteTitle(kind, null),
              state: "waiting",
            },
            {
              id: "wait",
              label: t("newTask.progress.waitingSession"),
              state: "waiting",
            },
          ]
        : [
            {
              id: "create",
              label: resolveLaunchRouteTitle(kind, null),
              state: "running",
            },
            {
              id: "wait",
              label: t("newTask.progress.waitingSession"),
              state: "waiting",
            },
          ],
      outcome: "running",
      errorMessage: "",
      canRetry: true,
      canEdit: true,
      handoff: {
        hostId: launchedHost,
        agentKey: null,
        opId: null,
        projectPath: launchedProject,
      },
    };
  }

  let launchedAgentKey: string | null = null;
  let launchedOpId: string | null = null;
  let remoteAlreadyLaunched = false;

  try {
    if (isRemoteHost.value) {
      rememberChoices();
      rememberPermission(kind, permissionChoice.value);
      try { localStorage.setItem(lastAgentStorageKey(), kind); } catch { /* optional */ }
      const gen = hostGeneration;
      const remoteMark = markAllowed.value ? markOfDraft(effectiveMarkDraft.value) : null;
      const uploadPathEntries = [...attachments.pathEntries.value];
      const uploadPastedEntries = [...attachments.pastedEntries.value];
      const uploadPaths = uploadPathEntries.map((item) => item.path);
      const uploadImages = uploadPastedEntries.map((item) => item.image);
      const hasTaskFiles = uploadPaths.length > 0 || uploadImages.length > 0;
      const created = {
        workspaceId: selectedProject.value,
        agentKind: kind,
        permission: permission === "yolo" ? "yolo" : "default",
        ...(selectedTodo.value ? { todoId: selectedTodo.value.id } : {}),
        text: selectedTodo.value ? inputText.value.trim() : finalTask.value,
        ...(selectedSkills.value.length ? { skills: selectedSkills.value } : {}),
        ...(pickedModel.value?.id ? { model: pickedModel.value.id } : {}),
        ...(effortId.value ? { effort: effortId.value } : {}),
        ...(speed.value ? { speed: speed.value } : {}),
        ...(maxControl.value && allowMax.value ? { allowMax: true } : {}),
        ...(remoteMark ? { mark: remoteMark } : {}),
      };
      // Include per-addition keys and full image content so removing and re-adding a modified file
      // at the same path or pasting a different image always gets a fresh upload and operation ID.
      const attachmentSignature = hasTaskFiles
        ? [
            uploadPathEntries.map((item) => [item.key, item.path]),
            uploadPastedEntries.map((item) => [
              item.key,
              item.image.filename ?? "",
              item.image.mediaType,
              item.image.data,
            ]),
          ]
        : null;
      const asked = JSON.stringify(attachmentSignature ? [created, attachmentSignature] : created);
      const retryingSameCreate = unansweredCreate !== null && unansweredCreate === asked;
      if (unansweredCreate !== null && !retryingSameCreate) {
        operationId.value = crypto.randomUUID();
        unansweredCreateSinceSecs = null;
        unansweredUploadedFiles = null;
      }
      emit("launchStart", retryingSameCreate);
      unansweredCreate = asked;
      if (unansweredCreateSinceSecs === null) {
        unansweredCreateSinceSecs = Math.floor(Date.now() / 1000);
      }
      const submittedOpId = operationId.value;
      const launchSinceSecs = unansweredCreateSinceSecs;
      if (progressState.value) progressState.value.handoff.opId = submittedOpId;

      let uploadedFileIds: string[] = unansweredUploadedFiles ?? [];
      if (hasTaskFiles && !unansweredUploadedFiles) {
        if (!v7Client) {
          unansweredCreate = null;
          unansweredCreateSinceSecs = null;
          throw new Error("Remote host connection unavailable");
        }
        if (progressState.value) {
          setStepRunning("send", t("newTask.uploadingAttachments", { mac: currentHostLabel.value }));
        }
        try {
          uploadedFileIds = await v7Client.uploadFiles(
            targetHost.value,
            { taskId: submittedOpId },
            uploadPaths,
            uploadImages,
          );
          unansweredUploadedFiles = uploadedFileIds;
        } catch (uploadErr) {
          unansweredCreate = null;
          unansweredCreateSinceSecs = null;
          unansweredUploadedFiles = null;
          operationId.value = crypto.randomUUID();
          const detail = String(uploadErr).replace(/^Error: /, "").trim();
          if (detail === "workspaceExpired") {
            throw new Error("workspaceExpired");
          }
          throw new Error(t("newTask.uploadFailed", { e: detail }));
        }
        if (progressState.value) {
          setStepRunning("send", t("newTask.progress.sendingTo", { mac: currentHostLabel.value }));
        }
      }

      const status = (await sendRemoteTaskOp(
        {
          kind: "create",
          body: {
            clientMsgId: submittedOpId,
            ...created,
            ...(uploadedFileIds.length ? { files: uploadedFileIds } : {}),
          },
        },
        gen,
        20_000,
        {
          waitForSessionMatch: useProgressView,
          onOpId: (opId) => {
            activeCreateWaiterOpId = opId;
          },
          onStage: useProgressView
            ? (raw) => {
                if (disposed || attemptGen !== launchAttemptGen || !progressState.value) return;
                const s = raw as unknown as RemoteTaskStatus;
                const routeLabel = s.launchTarget
                  ? resolveLaunchRouteTitle(kind, s.launchTarget)
                  : undefined;
                if (s.stage === "accepted") {
                  markStepDone("send");
                  setStepRunning("create", routeLabel);
                } else if (s.stage === "launching") {
                  markStepDone("send");
                  setStepRunning("create", routeLabel);
                } else if (s.stage === "launched") {
                  markStepDone("send", false);
                  if (routeLabel) {
                    const createStep = progressState.value.steps.find((item) => item.id === "create");
                    if (createStep) createStep.label = routeLabel;
                  }
                  markStepDone("create");
                  setStepRunning("wait");
                  if (!remoteAlreadyLaunched) {
                    remoteAlreadyLaunched = true;
                    unansweredCreate = null;
                    unansweredCreateSinceSecs = null;
                    unansweredUploadedFiles = null;
                    operationId.value = crypto.randomUUID();
                    resetTaskChoices();
                    resetMark();
                    attachments.reset();
                    emit("launchTracking", {
                      hostId: launchedHost,
                      projectPath: launchedProject,
                      agentKind: kind,
                      agentKey: s.agentKey ?? null,
                      opId: submittedOpId,
                      sinceSecs: launchSinceSecs,
                    });
                  }
                }
              }
            : undefined,
        },
      )) as unknown as RemoteTaskStatus;
      if (status.stage === "cancelled") {
        return;
      }
      unansweredCreate = null;
      unansweredCreateSinceSecs = null;
      unansweredUploadedFiles = null;
      if (status.stage === "failed") {
        operationId.value = crypto.randomUUID();
        throw new Error(status.reason || status.stage);
      }
      if (useProgressView && status.stage === "unmatched") {
        if (attemptGen === launchAttemptGen && progressState.value) {
          markStepDone("send", false);
          markStepDone("create", false);
          const waitStep = progressState.value.steps.find((item) => item.id === "wait");
          if (waitStep) waitStep.state = "failed";
          progressState.value.outcome = "unmatched";
          progressState.value.errorMessage = t("newTask.progress.unmatchedBody");
        }
        return;
      }
      launchedAgentKey = status.agentKey ?? null;
      launchedOpId = submittedOpId;
      if (!remoteAlreadyLaunched) {
        operationId.value = crypto.randomUUID();
        resetTaskChoices();
        resetMark();
        attachments.reset();
      }
      if (useProgressView) {
        markStepDone("send", false);
        markStepDone("create", false);
        completeProgressAndHandoff(attemptGen, {
          agentKey: launchedAgentKey,
          opId: launchedOpId,
        });
        return;
      }
    } else {
      rememberChoices();
      rememberPermission(kind, permissionChoice.value);
      try { localStorage.setItem(lastAgentStorageKey(), kind); } catch { /* Preferences are optional. */ }
      const pending = readPendingCreate();
      if (pending) {
        operationId.value = pending.id ?? crypto.randomUUID();
        localStorage.setItem(pending.storageKey, JSON.stringify({ key: pending.key, id: operationId.value }));
        pendingVersion.value++;
      }
      const submittedOpId = operationId.value;
      const launchSinceSecs = Math.floor(Date.now() / 1000);
      // Only snapshot launches need attachment delivery and consume the source todo.
      const snapshot = linkTodo.value ? null : selectedTodo.value;
      const mark = markAllowed.value ? markOfDraft(effectiveMarkDraft.value) : null;
      const localFilePaths = [...attachments.filePaths.value];
      const localPastedImages = [...attachments.pastedImages.value];
      await newTaskLaunch({
        operationId: submittedOpId,
        workspace: selectedProject.value,
        kind,
        permission,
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
        ...(localFilePaths.length ? { filePaths: localFilePaths } : {}),
        ...(localPastedImages.length ? { pastedImages: localPastedImages } : {}),
        model: pickedModel.value?.id ?? null,
        effort: effortId.value,
        speed: pending ? pending.submittedSpeed : speed.value,
        allowMax: maxControl.value ? allowMax.value : undefined,
        ...(mark ? { mark } : {}),
      });
      if (pending) localStorage.removeItem(pending.storageKey);
      pendingVersion.value++;
      operationId.value = crypto.randomUUID();
      resetTaskChoices();
      resetMark();
      attachments.reset();

      if (useProgressView) {
        if (disposed || attemptGen !== launchAttemptGen || !progressState.value) return;
        markStepDone("create");
        setStepRunning("wait");
        progressState.value.handoff.opId = submittedOpId;
        emit("launchTracking", {
          hostId: "local",
          projectPath: launchedProject,
          agentKind: kind,
          agentKey: null,
          opId: submittedOpId,
          sinceSecs: launchSinceSecs,
        });
        if (props.launchMatchedKey) {
          completeProgressAndHandoff(attemptGen);
          return;
        }
        localUnmatchedTimer = window.setTimeout(() => {
          localUnmatchedTimer = null;
          if (disposed || attemptGen !== launchAttemptGen || !progressState.value) return;
          if (progressState.value.outcome !== "running") return;
          const waitStep = progressState.value.steps.find((item) => item.id === "wait");
          if (waitStep) waitStep.state = "failed";
          progressState.value.outcome = "unmatched";
          progressState.value.errorMessage = t("newTask.progress.unmatchedBody");
        }, LOCAL_MATCH_TIMEOUT_MS);
        return;
      }
    }
  } catch (err) {
    if (err instanceof RemoteOutcomeUnknown) {
      if (useProgressView && remoteAlreadyLaunched && attemptGen === launchAttemptGen && progressState.value) {
        // The remote Mac already confirmed `launched`; timing out on `watching` means the session has not reported in.
        const waitStep = progressState.value.steps.find((item) => item.id === "wait");
        if (waitStep) waitStep.state = "failed";
        progressState.value.outcome = "unmatched";
        progressState.value.errorMessage = t("newTask.progress.unmatchedBody");
        return;
      }
      launchUnknown.value = true;
      if (useProgressView && attemptGen === launchAttemptGen) {
        failActiveProgressStep(
          t("newTask.progress.remoteConnectionLost", { mac: currentHostLabel.value }),
          !remoteAlreadyLaunched,
          !remoteAlreadyLaunched,
          "unknown",
        );
      }
      return;
    }
    const reason = String(err).replace(/^Error: /, "");
    const key = `newTask.optionErrors.${reason}`;
    const cleanDetail = te(key) ? t(key) : reason;
    launchError.value = t("newTask.launchFailed", { e: cleanDetail });
    if (useProgressView && attemptGen === launchAttemptGen) {
      // `workspaceExpired` triggers an in-place catalog refresh that may change the selected Agent or permission;
      // require returning to Step 2 so the user sees the refreshed state before submitting again.
      const allowDirectRetry = !(isRemoteHost.value && reason === "workspaceExpired");
      failActiveProgressStep(cleanDetail, allowDirectRetry, true);
    }
    if (isRemoteHost.value && reason === "workspaceExpired") {
      // Gateway workspace IDs expire after 30m: refresh the remote catalog in place while preserving the draft.
      void refreshRemoteCatalogPreservingDraft();
    }
    return;
  } finally {
    launching.value = false;
  }
  emit("launched", launchedHost, launchedAgentKey, launchedOpId, launchedProject);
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

// ===== Programmatic preselect =====
async function applyPreselect(
  project: string | null,
  todoId: string | null,
  hostId?: string | null,
): Promise<void> {
  const nextHost = hostId || "local";
  const changedHost = nextHost !== targetHost.value;
  if (changedHost) {
    resetTarget(true);
    targetHost.value = nextHost;
    paletteBrowseHost.value = nextHost;
  }
  if (project) {
    paletteBrowseGen += 1;
    paletteOpen.value = false;
    paletteIsInitialNeutral.value = false;
    selectedProject.value = project;
    if (!changedHost && !localProjectsLoading.value && (!remoteOptionsLoading.value || remoteOptions.value)) {
      applyProjects(projects.value);
    }
  }
  clearProgressTimers();
  launchAttemptGen += 1;
  progressState.value = null;
  stepDir.value = "";
  selectManual();
  todoToPreselect = todoId;
  projectKey.value = "";
  todos.value = [];
  todosExpanded.value = false;
  launchError.value = "";
  launchUnknown.value = false;
  inputText.value = "";
  openMenu.value = null;
  inspectedUnreadyKind.value = null;
  clearSkills();
  dismissSkillPicker();
  dismissedSlashQuery = null;
  resetTaskChoices();
  resetMark();
  attachments.reset();
  unansweredCreate = null;
  unansweredCreateSinceSecs = null;
  unansweredUploadedFiles = null;
  permissionChoice.value = readSavedPermission(selectedKind.value);
  await loadSelection(changedHost);
}

defineExpose({ applyPreselect });

function applyPopupSubmitKey(value: unknown): void {
  if (value === "enter" || value === "cmdEnter") {
    popupSubmitKey.value = value;
  }
}

const { subscribe } = useWindowListeners();

function onWindowFocus(): void {
  void loadReadiness();
  void loadTaskOptions();
}

async function connectV7(): Promise<void> {
  const client = await connectDesktopV7();
  if (disposed) {
    client?.close();
    return;
  }
  if (client) {
    v7Client = client;
    v7Off = client.onEvent((ev) => {
      if (ev.event === "consoleState") {
        discoveredHosts.value = ev.hosts;
      } else if (ev.event === "targetTaskResult") {
        const waiter = taskWaiters.get(ev.opId);
        if (!waiter || ev.generation !== waiter.wireGen || !waiter.isCurrent()) return;
        const stage = typeof ev.body.stage === "string" ? ev.body.stage : null;
        if (stage && waiter.onStage) {
          waiter.onStage(ev.body);
        }
        if (stage === "accepted" || stage === "launching") {
          waiter.extendTimeout?.(45_000);
          return;
        }
        if (stage === "launched" && !ev.body.agentKey) {
          if (waiter.waitForSessionMatch) {
            waiter.extendTimeout?.(65_000);
            return;
          }
          // Launched on Origin; wait briefly for matching watching/unmatched event carrying agentKey.
          window.setTimeout(() => {
            const still = taskWaiters.get(ev.opId);
            if (still && still.isCurrent()) {
              taskWaiters.delete(ev.opId);
              still.settle({ ok: true, body: ev.body });
            }
          }, 2500);
          return;
        }
        taskWaiters.delete(ev.opId);
        waiter.settle({ ok: true, body: ev.body });
      } else if (ev.event === "operationError") {
        const waiter = taskWaiters.get(ev.opId);
        if (waiter) {
          taskWaiters.delete(ev.opId);
          waiter.settle({ ok: false, error: ev.error });
        }
      }
    });
    client.send({ op: "consoleSubscribeV7" }).catch(() => {});
  }
}

onMounted(async () => {
  window.addEventListener("focus", onWindowFocus);
  document.addEventListener("pointerdown", onDocumentPointerDown);
  document.addEventListener("keydown", onDocumentKeydown);
  let submitKeyChanged = false;
  void Promise.all([
    subscribe<{ popupSubmitKey?: PopupSubmitKey }>("settings-updated", ({ payload }) => {
      if (payload.popupSubmitKey) {
        submitKeyChanged = true;
        applyPopupSubmitKey(payload.popupSubmitKey);
      }
      onWindowFocus();
    }),
    subscribe("todos-updated", () => {
      if (!isRemoteHost.value) void loadTodosFor(selectedProject.value);
    }),
  ]).catch((err) => console.warn("new-task listener failed", err));

  defaults = (props.init ?? newTaskInit()).then((init) => {
    if (!submitKeyChanged) applyPopupSubmitKey(init.popupSubmitKey);
    localPermissionPrompt = init.permissionPrompt;
    if (!isRemoteHost.value) permissionPrompt.value = init.permissionPrompt;
  }).catch(() => {});
  // Only remote operations depend on this form's own control stream.
  connection = connectV7();
  await loadSelection(true);
});

onBeforeUnmount(() => {
  disposed = true;
  clearProgressTimers();
  cancelAllTaskWaiters();
  launchAttemptGen += 1;
  hostGeneration++;
  paletteBrowseGen++;
  preselectionGeneration++;
  window.removeEventListener("focus", onWindowFocus);
  document.removeEventListener("pointerdown", onDocumentPointerDown);
  document.removeEventListener("keydown", onDocumentKeydown);
  v7Off?.();
  v7Client?.close();
  v7Client = null;
  inflightRemoteOptions.clear();
});
</script>

<template>
  <div class="nt-form ntc-root" :class="{ 'ntc-root--sheet': sheetMode }">
    <!-- Unified Sheet Header (zero explanatory copy or redundant step pills) -->
    <header v-if="sheetMode" class="ntc-sheet-head">
      <div class="ntc-sheet-head-left">
        <button
          v-if="sheetStep === 'compose' && canChangeProject"
          type="button"
          class="ntc-sheet-back"
          data-testid="nt-change-project"
          :disabled="launching"
          @click="openPalette"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m15 18-6-6 6-6" /></svg>
          <span>{{ t("newTask.chooseProject") }}</span>
        </button>
        <span v-else class="ntc-sheet-title" data-testid="nt-sheet-title">
          {{
            sheetStep === "pick"
              ? t("newTask.chooseProject")
              : sheetStep === "progress"
                ? t("newTask.progress.title")
                : t("newTask.sheetTitle")
          }}
        </span>
      </div>
      <button
        type="button"
        class="ws-icon-btn ntc-sheet-close"
        :title="t('agents.confirmCancel')"
        :aria-label="t('agents.confirmCancel')"
        data-testid="new-task-close"
        @click="emit('cancel')"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
      </button>
    </header>

    <!-- Step 3: Real Multi-Stage Launch Progress -->
    <div
      v-if="sheetStep === 'progress' && progressState"
      key="progress"
      class="ntc-step-body"
      :class="stepDir ? `ntc-step-${stepDir}` : ''"
    >
      <TaskLaunchProgress
        :agent-kind="progressState.agentKind"
        :agent-label="progressState.agentLabel"
        :project-name="progressState.projectName"
        :host-label="progressState.hostLabel"
        :model-summary="progressState.modelSummary"
        :prompt="progressState.prompt"
        :steps="progressState.steps"
        :outcome="progressState.outcome"
        :error-message="progressState.errorMessage"
        :can-retry="progressState.canRetry"
        :can-edit="progressState.canEdit"
        @retry="retryFromProgress"
        @edit="backToEditFromProgress"
      />
    </div>

    <!-- Step 1 (Sheet Mode): Embedded Project Picker directly inside Sheet, zero dimmed composer behind -->
    <div
      v-else-if="sheetMode && sheetStep === 'pick'"
      key="pick"
      class="ntc-step-body"
      :class="stepDir ? `ntc-step-${stepDir}` : ''"
    >
      <ProjectPalette
        :open="true"
        :embedded="true"
        :hosts="paletteHosts"
        :browse-host="paletteBrowseHost"
        :selected-host="targetHost"
        :selected-project="selectedProject"
        :projects="paletteDisplayedProjects"
        :todo-counts="todoCounts"
        :pinning-paths="pinningPaths"
        :loading="paletteLoading"
        :error="paletteError"
        @select-host="onPaletteSelectHost"
        @select-project="onPaletteSelectProject"
        @toggle-pin="onPaletteTogglePin"
        @cancel="onPaletteCancel"
      />
    </div>

    <!-- Cold-start loading state when not floating the project palette -->
    <div v-else-if="!paletteOpen && (!loaded || localProjectsLoading)" class="nt-empty">
      <span class="nt-spinner" />
    </div>

    <!-- Step 2: Compose Layer -->
    <div
      v-else
      key="compose"
      class="ntc-compose-layer"
      :class="[
        { dimmed: !sheetMode && paletteOpen, 'is-drop-target': isDragOver },
        sheetMode && stepDir ? `ntc-step-${stepDir}` : '',
      ]"
      :data-newtask-drop="!paletteOpen ? '1' : undefined"
      :inert="!sheetMode && paletteOpen"
    >
      <div class="ntc-stage">
        <div
          v-if="!paletteOpen && isRemoteHost && remoteOptionsError && !projects.length && !selectedProject"
          class="nt-empty"
          data-testid="nt-remote-error-empty"
        >
          <p class="nt-error" role="alert">{{ remoteOptionsError }}</p>
          <button
            v-if="availableHosts.length > 1 && !locked && !sheetMode"
            type="button"
            class="ntc-target-change"
            data-testid="nt-change-project"
            @click="openPalette"
          >
            {{ t("newTask.changeProject") }}
          </button>
        </div>
        <div
          v-else-if="!paletteOpen && !locked && !projects.length && !remoteOptionsLoading && !selectedProject"
          class="nt-empty"
        >
          <p class="nt-empty-title">{{ t("newTask.noProjects") }}</p>
          <p class="nt-empty-hint">{{ t("newTask.noProjectsHint") }}</p>
          <button
            v-if="availableHosts.length > 1 && !sheetMode"
            type="button"
            class="ntc-target-change"
            data-testid="nt-change-project"
            @click="openPalette"
          >
            {{ t("newTask.changeProject") }}
          </button>
        </div>

        <template v-else>
          <div class="ntc-top">
            <!-- Target Summary Row -->
            <div class="ntc-target-summary" data-testid="nt-target-summary">
              <div class="ntc-target-left">
                <div class="ntc-target-folder" aria-hidden="true">
                  <svg viewBox="0 0 24 24">
                    <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />
                  </svg>
                </div>
                <div class="ntc-target-names">
                  <div class="ntc-target-title-line">
                    <span
                      v-if="availableHosts.length > 1"
                      class="ntc-target-device-tag"
                      data-testid="nt-target-device-tag"
                    >
                      <DeviceIcon :icon="currentHostEntry?.hostIcon" />
                      <span>{{ currentHostLabel }}</span>
                    </span>
                    <span
                      class="ntc-target-proj-name"
                      :class="{
                        placeholder: !selectedProject,
                        'nt-locked-project': locked && !remoteLockedUnmatched,
                      }"
                      :title="displaySelectedPath || undefined"
                      data-testid="nt-project-name"
                    >{{ displayProjectLabel }}</span>
                  </div>
                  <div
                    v-if="displaySelectedPath"
                    class="ntc-target-proj-path"
                    :class="{ 'nt-locked-path': locked && !remoteLockedUnmatched }"
                    :title="displaySelectedPath"
                    data-testid="nt-project-path"
                  >{{ displaySelectedPath }}</div>
                </div>
              </div>
              <button
                v-if="canChangeProject && !sheetMode"
                type="button"
                class="ntc-target-change"
                data-testid="nt-change-project"
                :disabled="launching"
                @click="openPalette"
              >
                {{ t("newTask.changeProject") }}
              </button>
            </div>

            <!-- Agent Horizontal Segmented Strip -->
            <div v-if="readiness === null" class="nt-agent-loading">
              <span class="nt-spinner small" />
              <span>{{ t("newTask.agentLoading") }}</span>
            </div>
            <div v-else class="ntc-agent-strip" role="radiogroup" :aria-label="t('newTask.agentLabel')">
              <button
                v-for="item in (orderedLaunchableReadiness ?? [])"
                :key="item.kind"
                type="button"
                class="nt-agent ntc-agent-chip"
                :class="{
                  active: selectedKind === item.kind,
                  disabled: !agentAvailable(item),
                  inspected: !agentAvailable(item) && shownUnreadyAgent?.kind === item.kind,
                }"
                :title="agentRouteNote(item) || undefined"
                :data-agent-kind="item.kind"
                @click="selectAgent(item)"
              >
                <BrandBadge :id="resolveAgentBadgeId(item.kind)" size="nav" class="nt-agent-badge" />
                <span class="nt-agent-name">{{ item.label }}</span>
              </button>
            </div>
          </div>

          <!-- Project Todos -->
          <div v-if="selectedProject && (todos.length || selectedTodo)" class="ntc-todos" data-testid="nt-todos">
            <div class="ntc-sec-label">
              <span>{{ t("newTask.todosHeading") }}</span>
              <span class="ntc-sec-right">
                <button
                  v-if="todosExpanded && todos.length > DEFAULT_VISIBLE_TODOS"
                  type="button"
                  class="ntc-todos-toggle-inline"
                  data-testid="nt-todos-collapse"
                  @click="todosExpanded = false"
                >
                  <span>{{ t("newTask.todosCollapse") }}</span>
                  <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 10 4-4 4 4" /></svg>
                </button>
                <span>{{ todos.length }}</span>
              </span>
            </div>
            <div class="ntc-todo-list">
              <button
                v-for="entry in visibleTodos"
                :key="entry.id"
                type="button"
                class="ntc-todo-item"
                :class="{ selected: selectedTodo?.id === entry.id }"
                :data-todo-id="entry.id"
                @click="toggleTodo(entry)"
              >
                <span class="nt-todo-tag ntc-todo-badge">{{ t("newTask.todoTag") }}</span>
                <span class="ntc-todo-text">{{ entry.text }}</span>
                <span v-if="entry.attachments?.length" class="ntc-todo-att">
                  {{ formatTodoAttachmentCount(entry.attachments.length) }}
                </span>
              </button>
              <button
                v-if="selectedTodo && !todos.some((e) => e.id === selectedTodo?.id)"
                type="button"
                class="ntc-todo-item selected"
                @click="selectManual"
              >
                <span class="nt-todo-tag ntc-todo-badge">{{ t("newTask.todoTag") }}</span>
                <span class="ntc-todo-text">{{ selectedTodo.text }}</span>
                <span v-if="selectedTodo.attachments?.length" class="ntc-todo-att">
                  {{ formatTodoAttachmentCount(selectedTodo.attachments.length) }}
                </span>
              </button>
            </div>
            <button
              v-if="hiddenTodoCount > 0"
              type="button"
              class="ntc-todos-more"
              data-testid="nt-todos-expand"
              @click="todosExpanded = true"
            >
              <span>{{ t("newTask.todosExpand", { n: hiddenTodoCount }) }}</span>
              <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
            </button>
            <p v-if="todoMissing" class="nt-note">{{ t("newTask.todoMissing") }}</p>
          </div>
        </template>
      </div>

      <!-- Bottom Composer Dock (no footer hint beneath the card) -->
      <div
        v-if="paletteOpen || locked || projects.length || selectedProject || inputText.trim().length > 0 || !!selectedTodo || attachments.hasAttachments.value"
        class="ntc-composer-dock"
      >
        <div class="ntc-composer-wrap">
          <!-- Inline Alert Stack (only rendered when active) -->
          <div v-if="remoteHostError" class="ntc-alert" role="alert">
            <span class="nt-error">{{ remoteHostError }}</span>
          </div>
          <div v-else-if="remoteOptionsLoading" class="ntc-alert info" role="status">
            <span class="nt-note">{{ t("newTask.loadingTarget", { mac: currentRemoteHost?.hostName || targetHost }) }}</span>
          </div>
          <div v-else-if="remoteOptionsError" class="ntc-alert" role="alert">
            <span class="nt-error">{{ remoteOptionsError }}</span>
          </div>

          <div
            v-if="shownUnreadyAgent"
            class="ntc-alert warn"
            data-testid="nt-unready-alert"
            role="status"
          >
            <div class="ntc-alert-copy">
              <strong>{{ t("newTask.unavailableAgentHint", { agent: shownUnreadyAgent.label }) }}</strong>
              <span v-if="shownUnreadyReason">{{ shownUnreadyReason }}</span>
              <span v-else class="nt-agent-issues">
                <template
                  v-for="issue in (['binary', 'lifecycle', 'integration'] as const)"
                  :key="issue"
                >
                  <span
                    v-if="
                      issue === 'binary'
                        ? shownUnreadyAgent.binaryReady
                        : issue === 'lifecycle'
                          ? shownUnreadyAgent.lifecycleReady
                          : shownUnreadyAgent.integrationReady
                    "
                    class="nt-issue ok"
                  >
                    {{ t(`newTask.ready${issue.charAt(0).toUpperCase() + issue.slice(1)}`) }} ✓
                  </span>
                  <a
                    v-else
                    class="nt-issue bad"
                    href="#"
                    @click.prevent.stop="openIssue(shownUnreadyAgent.kind, issue)"
                  >
                    {{ t(`newTask.ready${issue.charAt(0).toUpperCase() + issue.slice(1)}`) }} ✗
                  </a>
                </template>
              </span>
            </div>
            <button
              v-if="inspectedUnreadyKind"
              type="button"
              class="ntc-alert-dismiss"
              :aria-label="t('newTask.cancel')"
              @click="inspectedUnreadyKind = null"
            >
              ×
            </button>
          </div>

          <div v-if="selectedKind && optionsFailed" class="ntc-alert" role="alert">
            <span class="nt-error">{{ t("newTask.optionsFailed") }}</span>
            <button type="button" class="ntc-alert-action" @click="loadTaskOptions(true)">{{ t("newTask.retryOptions") }}</button>
          </div>

          <div v-if="maxControl && !optionsLoading && maxBlocked" class="ntc-alert" role="alert">
            <span class="nt-error" data-testid="nt-max-blocked">{{ t("newTask.maxBlocked", { model: willUse?.label ?? "" }) }}</span>
            <button type="button" class="ntc-alert-action" data-testid="nt-allow-max-once" @click="allowMax = true">
              {{ t("newTask.allowMaxOnce") }}
            </button>
          </div>
          <div v-else-if="maxControl && !optionsLoading && maxUnknown" class="ntc-alert warn" role="status">
            <span class="nt-note" data-testid="nt-max-unknown">{{ t("newTask.maxUnknownNote") }}</span>
          </div>

          <div v-if="pendingCreate?.inheritedSpeed" class="ntc-alert info" role="status">
            <span class="nt-note" data-testid="nt-legacy-retry">{{ t("newTask.legacyRetry") }}</span>
          </div>
          <div v-if="fastWasReset && openMenu !== 'model'" class="ntc-alert info" role="status">
            <span class="nt-note" data-testid="nt-fast-reset">{{ t("newTask.fastReset") }}</span>
          </div>
          <div v-if="hasUnavailable" class="ntc-alert" role="status">
            <span class="nt-error">{{ t("newTask.skills.removeUnavailable") }}</span>
          </div>
          <div v-if="tooLong" class="ntc-alert" role="alert">
            <span class="nt-error">{{ t("newTask.tooLong", { n: taskChars }) }}</span>
          </div>
          <div v-if="markError && openMenu !== 'mark'" class="ntc-alert" role="alert">
            <span class="nt-error">{{ markError }}</span>
          </div>
          <div v-if="attachmentBlockingError || attachments.error.value" class="ntc-alert" role="alert" data-testid="nt-attachment-error">
            <span class="nt-error">{{ attachmentBlockingError || attachments.error.value }}</span>
          </div>
          <div v-if="deliveryHint" class="ntc-alert info" role="status">
            <span class="nt-note">{{ deliveryHint }}</span>
          </div>
          <div v-if="launchError" class="ntc-alert" role="alert">
            <span class="nt-error">{{ launchError }}</span>
          </div>
          <p v-if="launchUnknown" class="nt-unknown" role="status" data-testid="nt-launch-unknown">
            {{ t("newTask.launchUnknown") }}
          </p>

          <!-- Unified Composer Card -->
          <div class="ntc-composer" :class="{ 'is-drop-target': isDragOver }" @paste="onComposerPaste">
            <!-- Dynamic Context Strip (Todo + Skills + Mark) -->
            <div v-if="hasContextChips" class="ntc-context">
              <div v-if="selectedTodo" class="ntc-ctx-todo" data-testid="nt-ctx-todo">
                <span class="nt-todo-tag ntc-todo-badge">{{ t("newTask.todoTag") }}</span>
                <span class="ntc-ctx-todo-text">{{ selectedTodo.text }}</span>
                <span v-if="selectedTodo.attachments.length" class="ntc-todo-att">
                  {{ formatTodoAttachmentCount(selectedTodo.attachments.length) }}
                </span>
                <button
                  type="button"
                  class="ntc-ctx-close"
                  :aria-label="t('newTask.cancel')"
                  @click="selectManual"
                >
                  <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
                </button>
              </div>
              <div
                v-if="selectedTodo?.attachments.some((a) => a.name)"
                class="nt-selected-files ntc-ctx-files"
              >
                <span
                  v-for="attachment in selectedTodo.attachments.filter((a) => a.name)"
                  :key="attachment.id"
                  class="nt-selected-file"
                  :title="attachment.sourcePath"
                >
                  📎 {{ attachment.name }}
                </span>
              </div>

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
                v-if="activeMark"
                type="button"
                class="ntc-mark-chip"
                data-testid="nt-ctx-mark"
                :aria-label="t('sessionMarks.newTask.clear')"
                @click="clearMark"
              >
                <span class="ntc-mark-dot" :style="{ background: MARK_COLOR_HEX[activeMark.color] }" aria-hidden="true">
                  <MarkGlyph :glyph="activeMark.glyph" />
                </span>
                <span>{{ activeMark.label || t(`sessionMarks.color.${activeMark.color}`) }}</span>
                <span aria-hidden="true">×</span>
              </button>
            </div>

            <!-- Task Textarea -->
            <textarea
              id="nt-input"
              ref="taskInput"
              v-model="inputText"
              class="ntc-textarea"
              rows="2"
              :aria-label="t(selectedTodo ? 'newTask.supplementLabel' : 'newTask.taskLabel')"
              :aria-controls="slashQuery ? skillListId : undefined"
              :aria-activedescendant="slashQuery ? skillPicker?.activeOptionId : undefined"
              :placeholder="
                selectedTodo
                  ? t('newTask.composerSupplementPlaceholder')
                  : t('newTask.composerPlaceholder')
              "
              @input="syncSlashQuery"
              @click="syncSlashQuery"
              @select="syncSlashQuery"
              @keydown="onInputKeydown"
              @keyup="onInputKeyup"
              @compositionstart="onCompositionStart"
              @compositionend="onCompositionEnd"
            />

            <ComposerAttachments
              class="ntc-attachments"
              :images="attachments.composerImages.value"
              :files="attachments.composerFiles.value"
              @image-error="attachments.onComposerImageError"
              @remove-image="(index) => !launching && attachments.removeComposerImage(index)"
              @remove-file="(index) => !launching && attachments.removeComposerFile(index)"
            />

            <div v-if="isDragOver" class="ntc-drop-hint" aria-hidden="true">
              {{ t("newTask.dropAttachments") }}
            </div>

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

            <!-- Bottom Control Bar -->
            <div ref="composerBar" class="ntc-bar">
              <div class="ntc-bar-left">
                <!-- 0. Attachment Button -->
                <button
                  type="button"
                  class="ntc-pill-btn ntc-pill-btn--icon"
                  :class="{ active: attachments.hasAttachments.value }"
                  data-testid="nt-attach-btn"
                  :title="
                    remoteAttachmentsSupported
                      ? t('newTask.addAttachment')
                      : t('newTask.remoteAttachmentsUnsupported', { mac: currentHostLabel })
                  "
                  :aria-label="t('newTask.addAttachment')"
                  :disabled="!canAttach || attachments.busy.value"
                  @mousedown.prevent
                  @click="attachments.chooseFiles"
                >
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="m21 11.5-8.6 8.6a5.5 5.5 0 0 1-7.8-7.8l8.6-8.6a3.7 3.7 0 0 1 5.2 5.2l-8.7 8.6a1.8 1.8 0 0 1-2.6-2.6l8-8" />
                  </svg>
                </button>

                <!-- 1. Model / Effort / Fast / Max Pill -->
                <div v-if="selectedKind" class="ntc-pill-trigger ntc-pill-trigger--model">
                  <button
                    ref="modelPillBtn"
                    type="button"
                    class="ntc-pill-btn"
                    :class="{
                      open: openMenu === 'model',
                      active: Boolean(modelId || effortId || fast || (maxControl && allowMax)),
                      danger: maxBlocked,
                    }"
                    :title="modelPillSummary"
                    data-testid="nt-model-pill"
                    :aria-expanded="openMenu === 'model'"
                    :disabled="launching"
                    @click="toggleMenu('model')"
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M12 2 2 7l10 5 10-5-10-5ZM2 17l10 5 10-5M2 12l10 5 10-5" />
                    </svg>
                    <span class="ntc-pill-label">{{ modelPillSummary }}</span>
                    <svg class="ntc-chev" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
                  </button>

                  <div
                    v-if="openMenu === 'model'"
                    class="ntc-pop up"
                    data-testid="nt-task-settings"
                    :inert="launching"
                  >
                    <div v-if="!optionsFailed" class="ntc-pop-title">
                      <span>{{ t("newTask.modelLabel") }}</span>
                      <button type="button" class="nt-refresh-options" :disabled="modelOptionsLoading" @click="onRefreshOptions">
                        {{ t("newTask.refreshOptions") }}
                      </button>
                    </div>
                    <p v-if="modelOptionsLoading" class="ntc-pop-note">{{ t("newTask.optionsLoading") }}</p>
                    <p v-else-if="isRemoteHost && remoteOptionsError" class="nt-error ntc-pop-pad">{{ remoteOptionsError }}</p>
                    <template v-else-if="optionsFailed">
                      <p class="nt-error ntc-pop-pad">{{ t("newTask.optionsFailed") }}</p>
                      <button type="button" class="ntc-pop-item" @click="loadTaskOptions(true)">{{ t("newTask.retryOptions") }}</button>
                    </template>
                    <template v-else>
                      <p v-if="isRemoteHost && remoteRefreshError" class="nt-error ntc-pop-pad">{{ remoteRefreshError }}</p>
                      <input
                        v-if="showsModelSearch"
                        v-model="modelSearch"
                        type="search"
                        class="ntc-pop-search"
                        data-testid="nt-model-search"
                        :placeholder="t('newTask.searchModels')"
                        :aria-label="t('newTask.searchModels')"
                      />
                      <div class="ntc-pop-list" data-testid="nt-model-list">
                        <button
                          type="button"
                          class="ntc-pop-item"
                          :class="{ selected: !modelId }"
                          data-model-id=""
                          :disabled="!offersModels"
                          @click="pickModelOption(null)"
                        >
                          <span class="ntc-pop-item-copy">
                            <span>{{ t("newTask.modelDefault") }}</span>
                            <small v-if="offersModels">{{ taskOptions?.default.label ?? t("newTask.agentOwnSetting") }}</small>
                          </span>
                          <span v-if="!modelId" class="ntc-pop-check" aria-hidden="true">✓</span>
                        </button>
                        <button
                          v-for="m in filteredModels"
                          :key="m.id"
                          type="button"
                          class="ntc-pop-item"
                          :class="{ selected: modelId === m.id }"
                          :data-model-id="m.id"
                          :title="m.note ?? ''"
                          :disabled="!offersModels"
                          @click="pickModelOption(m.id)"
                        >
                          <span class="ntc-pop-item-copy">
                            <span>{{ m.label }}</span>
                            <small v-if="maxControl && m.maxRequired != null">{{ maxMark(m.maxRequired) }}</small>
                          </span>
                          <span v-if="modelId === m.id" class="ntc-pop-check" aria-hidden="true">✓</span>
                        </button>
                      </div>
                      <p v-if="!offersModels" class="ntc-pop-note">{{ t("newTask.modelsUnavailable") }}</p>
                      <p v-else-if="pickedModel?.note" class="ntc-pop-note">{{ pickedModel.note }}</p>

                      <template v-if="offersModels && effortChoices.length">
                        <div class="ntc-pop-sep" />
                        <div class="ntc-pop-title"><span>{{ t("newTask.effortLabel") }}</span></div>
                        <div class="ntc-effort-seg" data-testid="nt-effort-group">
                          <button
                            type="button"
                            :class="{ selected: !effortId }"
                            data-effort-id=""
                            @click="selectEffort(null)"
                          >
                            {{ defaultEffort ? t("newTask.effortDefault", { effort: effortLabel(defaultEffort) }) : t("newTask.modelDefault") }}
                          </button>
                          <button
                            v-for="level in effortChoices"
                            :key="level"
                            type="button"
                            :class="{ selected: effortId === level }"
                            :data-effort-id="level"
                            @click="selectEffort(level)"
                          >
                            {{ effortLabel(level) }}
                          </button>
                        </div>
                      </template>

                      <template v-if="selectedKind === 'codex'">
                        <div class="ntc-pop-sep" />
                        <template v-if="speedControl">
                          <button
                            type="button"
                            class="ntc-pop-switch nt-fast"
                            :class="{ active: fast }"
                            role="switch"
                            :aria-checked="fast"
                            :disabled="!supportsFast"
                            @click="setFast(!fast)"
                          >
                            <span class="ntc-pop-item-copy">
                              <span>{{ t("newTask.fastMode") }}</span>
                              <small>{{ t("newTask.fastDesc") }}</small>
                            </span>
                            <span class="ntc-toggle-track" :class="{ on: fast }" />
                          </button>
                          <p v-if="!supportsFast" class="ntc-pop-note">
                            {{ t(modelId ? "newTask.fastUnsupported" : "newTask.fastChooseModel") }}
                          </p>
                          <p v-if="fastWasReset" class="ntc-pop-note" data-testid="nt-fast-reset">
                            {{ t("newTask.fastReset") }}
                          </p>
                        </template>
                        <p v-else class="ntc-pop-note">{{ t("newTask.fastUnavailable") }}</p>
                      </template>

                      <div v-if="maxControl" data-testid="nt-cursor-max">
                        <div class="ntc-pop-sep" />
                        <p v-if="willUse" class="ntc-pop-note nt-will-use" :class="{ bad: maxBlocked }">
                          {{ t("newTask.cursorWillUse", { model: willUse.label, max: maxMark(willUse.maxRequired) }) }}
                        </p>
                        <button
                          type="button"
                          class="ntc-pop-switch nt-allow-max"
                          :class="{ active: allowMax, danger: allowMax }"
                          role="switch"
                          :aria-checked="allowMax"
                          @click="allowMax = !allowMax"
                        >
                          <span class="ntc-pop-item-copy">
                            <span>{{ t("newTask.allowMax") }}</span>
                            <small>{{ t("newTask.allowMaxDesc") }}</small>
                          </span>
                          <span class="ntc-toggle-track danger" :class="{ on: allowMax }" />
                        </button>
                      </div>
                    </template>
                  </div>
                </div>

                <!-- 2. Permission Pill -->
                <div v-if="selectedKind" class="ntc-pill-trigger ntc-pill-trigger--perm">
                  <button
                    ref="permPillBtn"
                    type="button"
                    class="ntc-pill-btn"
                    :class="{
                      open: openMenu === 'perm',
                      danger: effectivePermission === 'yolo',
                      'needs-choice': needsPermissionChoice,
                    }"
                    :title="permissionPillLabel"
                    data-testid="nt-perm-pill"
                    :aria-expanded="openMenu === 'perm'"
                    :disabled="launching"
                    @click="toggleMenu('perm')"
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M12 3 4 7v5c0 5 3.5 8.5 8 10 4.5-1.5 8-5 8-10V7l-8-4Z" />
                    </svg>
                    <span class="ntc-pill-label">{{ permissionPillLabel }}</span>
                    <span v-if="needsPermissionChoice" class="ntc-need-dot" aria-hidden="true" />
                    <svg class="ntc-chev" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
                  </button>

                  <div
                    v-if="openMenu === 'perm'"
                    class="ntc-pop up"
                    data-testid="nt-perm-pop"
                    :inert="launching"
                  >
                    <div class="ntc-pop-title"><span>{{ t("newTask.permissionLabel") }}</span></div>
                    <p v-if="noPermissionChoice" class="ntc-pop-note">{{ t("newTask.piPermissionHint") }}</p>
                    <template v-else-if="permissionPrompt === 'ask'">
                      <button
                        type="button"
                        class="ntc-pop-item nt-choice"
                        :class="{ selected: permissionChoice === 'agent-default', active: permissionChoice === 'agent-default' }"
                        data-permission="agent-default"
                        @click="choosePermission('agent-default')"
                      >
                        <span class="ntc-pop-item-copy">
                          <span>{{ t("newTask.permissionAgentDefault") }}</span>
                          <small>{{ t("newTask.permissionAgentDefaultDesc") }}</small>
                        </span>
                        <span v-if="permissionChoice === 'agent-default'" class="ntc-pop-check" aria-hidden="true">✓</span>
                      </button>
                      <button
                        type="button"
                        class="ntc-pop-item nt-choice danger"
                        :class="{ selected: permissionChoice === 'yolo', active: permissionChoice === 'yolo' }"
                        data-permission="yolo"
                        @click="choosePermission('yolo')"
                      >
                        <span class="ntc-pop-item-copy">
                          <span>
                            {{ t("newTask.permissionYolo") }}
                            <span class="nt-badge-danger">{{ t("newTask.permissionYoloBadge") }}</span>
                          </span>
                          <small>{{ t("newTask.permissionYoloDesc") }}</small>
                        </span>
                        <span v-if="permissionChoice === 'yolo'" class="ntc-pop-check" aria-hidden="true">✓</span>
                      </button>
                    </template>
                    <p v-else class="ntc-pop-note nt-permission-fixed">
                      {{
                        permissionPrompt === "yolo"
                          ? t("newTask.permissionYolo")
                          : t("newTask.permissionAgentDefault")
                      }}
                      <span v-if="permissionPrompt === 'yolo'" class="nt-badge-danger">
                        {{ t("newTask.permissionYoloBadge") }}
                      </span>
                    </p>
                    <p
                      v-if="!isRemoteHost && selectedKind === 'antigravity' && antigravityLaunch?.target === 'desktop'"
                      class="ntc-pop-note"
                      data-testid="nt-antigravity-permission-hint"
                    >
                      {{ t("newTask.antigravityPermissionHint") }}
                    </p>
                    <p
                      v-if="selectedKind === 'dsh'"
                      class="ntc-pop-note"
                      data-testid="nt-dsh-permission-hint"
                    >
                      {{ t("newTask.dshPermissionHint") }}
                    </p>
                  </div>
                </div>

                <!-- 3. Skill Button -->
                <button
                  v-if="selectedKind"
                  ref="skillButton"
                  type="button"
                  class="ntc-pill-btn ntc-pill-btn--compact nt-add-skill"
                  :class="{ open: browseSkills, active: selectedSkills.length > 0 }"
                  aria-haspopup="listbox"
                  :aria-expanded="browseSkills"
                  :aria-controls="browseSkills ? skillListId : undefined"
                  :disabled="launching"
                  @click="toggleSkillPicker"
                >
                  <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 20 17 4" /></svg>
                  <span>{{ t("newTask.skillButton") }}</span>
                </button>

                <!-- 4. Session Mark Pill -->
                <div v-if="markAllowed" class="ntc-pill-trigger ntc-pill-trigger--mark">
                  <button
                    ref="markPillBtn"
                    type="button"
                    class="ntc-pill-btn"
                    :class="{ open: openMenu === 'mark', active: !!activeMark, danger: !!markError }"
                    :title="activeMark ? (activeMark.label || t(`sessionMarks.color.${activeMark.color}`)) : t('newTask.markButton')"
                    data-testid="nt-mark-pill"
                    :aria-expanded="openMenu === 'mark'"
                    :disabled="launching"
                    @click="toggleMenu('mark')"
                  >
                    <span
                      v-if="activeMark"
                      class="ntc-mark-pill-dot"
                      :style="{ background: MARK_COLOR_HEX[activeMark.color] }"
                      aria-hidden="true"
                    />
                    <svg v-else viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L3 13V3h10l7.6 7.6a2 2 0 0 1 0 2.8ZM7.5 7.5h.01" />
                    </svg>
                    <span class="ntc-pill-label">
                      {{ activeMark ? (activeMark.label || t(`sessionMarks.color.${activeMark.color}`)) : t("newTask.markButton") }}
                    </span>
                  </button>

                  <div
                    v-if="openMenu === 'mark'"
                    :key="markEpoch"
                    class="ntc-pop up ntc-mark-pop"
                    data-testid="nt-mark"
                    :inert="launching"
                  >
                    <div class="ntc-pop-title">
                      <span>{{ t("sessionMarks.newTask.label") }}</span>
                      <button v-if="activeMark" type="button" class="nt-mark-clear" @click="clearMark">
                        {{ t("sessionMarks.newTask.clear") }}
                      </button>
                    </div>
                    <div class="ntc-mark-fields">
                      <SessionMarkFields
                        bare
                        :model-value="effectiveMarkDraft"
                        :used-colors="usedMarkColors"
                        :common="commonMarks"
                        @update:model-value="updateMarkDraft"
                        @problem="(msg) => { markProblem = msg; }"
                      />
                    </div>
                    <p v-if="markProblem || markError" class="nt-error ntc-pop-pad" role="alert">
                      {{ markProblem || markError }}
                    </p>
                    <p class="ntc-pop-note">{{ t("sessionMarks.newTask.hint") }}</p>
                  </div>
                </div>
              </div>

              <div class="ntc-bar-right">
                <button
                  type="button"
                  class="nt-btn nt-btn-launch ntc-send-btn"
                  :disabled="!canLaunch"
                  @click="launch"
                >
                  <span>{{ launching ? t("newTask.launching") : t("newTask.launch") }}</span>
                  <kbd v-if="!launching" class="sc">{{ submitKeyLabel }}</kbd>
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Standalone Floating Command-Palette Overlay (non-sheet tests) -->
    <ProjectPalette
      v-if="!sheetMode"
      :open="paletteOpen"
      :hosts="paletteHosts"
      :browse-host="paletteBrowseHost"
      :selected-host="targetHost"
      :selected-project="selectedProject"
      :projects="paletteDisplayedProjects"
      :todo-counts="todoCounts"
      :pinning-paths="pinningPaths"
      :loading="paletteLoading"
      :error="paletteError"
      @select-host="onPaletteSelectHost"
      @select-project="onPaletteSelectProject"
      @toggle-pin="onPaletteTogglePin"
      @cancel="onPaletteCancel"
    />
  </div>
</template>

<style scoped>
/* Layout and surface styles live in `newtask.css` alongside the shared `.nt-*` rules. */
</style>
