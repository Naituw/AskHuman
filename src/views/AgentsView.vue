<script setup lang="ts">
// The Agent workspace (spec gui-agent-console), laid out like the persistent inbox window: a translucent sidebar (new
// task, Mac and state filters, sessions by project, the other windows) beside a paper column (the selected session, or the
// page of a new task). Data: the daemon snapshot subscription (agents-updated) plus the detail frame of the focused session
// (agent-detail, pushed when its signature changes).
import { computed, defineAsyncComponent, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useWindowListeners } from "./console/useWindowListeners";
import { useVisibleClock } from "../lib/windowVisibility";
import "../styles/workspace-shared.css";
import "./console/shell.css";
import { displayProjectPath, isInProject } from "../lib/projectPath";
import {
  type AgentMessageReceipt,
  agentForceIdle,
  awayApply,
  awayCached,
  collabAdoptSession,
  collabCloseSession,
  collabDetachSession,
  collabPromoteSupervisedRequest,
  collabReadSupervisorInbox,
  codexDesktop,
  agentsFocus,
  agentsInit,
  agentsStartSubscription,
  focusAgentTerminal,
  focusRequest,
  interjectAppend,
  openHistoryChannel,
  openHistorySession,
  openPath,
  openTerminalPath,
  interjectClear,
  interjectPeek,
  newTaskProjects,
  openTodos,
  openForkTask,
  todosProjects,
} from "../lib/ipc";
import { isFocusableTerminal } from "../lib/terminals";
import { copyToClipboard } from "../lib/clipboard";
import { desktopPlatform } from "../lib/platform";
import { useSessionMarks } from "../lib/useSessionMarks";
import { markBlockOf } from "../lib/sessionMarkHosts";
import { useSessionTitleTimeline } from "../lib/useSessionTitleTimeline";
import DeviceIcon from "../components/DeviceIcon.vue";
import MarkLabelPill from "../components/MarkLabelPill.vue";
import TitleHistoryMenu from "../components/TitleHistoryMenu.vue";
import type {
  AgentDetailFrame,
  AgentKind,
  AgentRecord,
  SupervisorInboxItem,
  AwaySessionSetting,
  AwaySnapshot,
  ImageAttachment,
} from "../lib/types";
import { buildSessionTreeEntries, sessionCollaboration, sessionProjects } from "./console/tree";
import Sidebar from "./console/Sidebar.vue";
import SidebarHead from "./console/SidebarHead.vue";
import type { MacOption } from "./console/sidebarTypes";
import { SIDEBAR_MIN, useSidebarWidth } from "./console/useSidebarWidth";
import InboxRowMenu from "./popup/InboxRowMenu.vue";
import { SESSION_TOOL_ICONS, type SessionTool } from "./popup/sessionTools";
import BrandBadge from "./setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "./setup/brandBadges";
import AdoptModal from "./console/AdoptModal.vue";
import CloseSessionModal, { type CloseTarget } from "./console/CloseSessionModal.vue";
import SupervisorInboxCard from "./console/SupervisorInboxCard.vue";
import WatchPane from "./console/WatchPane.vue";
import DiffBar from "./console/DiffBar.vue";
import InteractSlot, { type ComposerSendState, type RemoteSendResult } from "./console/InteractSlot.vue";
import AwayBanner from "./console/AwayBanner.vue";
import {
  canStartRemoteTask,
  connectDesktopV7,
  extractRemoteAgents,
  recordSelectionKey,
  REVIEW_REQUIRED_REMOTE_REASONS,
  UNRESOLVED_REMOTE_REASONS,
  sessionSelectionKey,
  watchFrameToDetail,
  type AwayResult,
  type ConsoleHost,
  type DesktopV7Client,
  type DesktopV7Event,
  type RemoteTranscriptPage,
} from "../lib/desktopV7";
import { awayMacs, emptyAway, glyphModes, ownMode, sessionChoices, sidKey } from "./console/away";
import {
  compareProjectGroups,
  stateWeight,
  type ConsoleFilter,
  type ProjectGroup,
} from "./console/model";

const { t } = useI18n();

// Keep the body at its final size and leave the header controls usable while a pane loads.
const paneAttempt = ref(0);
const editorAttempt = ref(0);
const paneFallback = {
  delay: 0,
  loadingComponent: () => h("div", { class: "ws-place", "aria-busy": true }, h("span", { class: "ws-spinner" })),
  errorComponent: () => h("div", { class: "ws-place" }, [
    h("button", { class: "ws-btn", onClick: () => paneAttempt.value++ }, t("newTask.retryOptions")),
  ]),
};
const TranscriptPane = defineAsyncComponent({ loader: () => import("./console/TranscriptPane.vue"), ...paneFallback });
const NewTaskPane = defineAsyncComponent({ loader: () => import("./console/NewTaskPane.vue"), ...paneFallback });
const SessionMarkEditor = defineAsyncComponent({
  loader: () => import("../components/SessionMarkEditor.vue"),
  delay: 0,
  loadingComponent: {
    setup() {
      const cancel = () => { editingMark.value = null; };
      document.addEventListener("focusin", cancel, true);
      onBeforeUnmount(() => document.removeEventListener("focusin", cancel, true));
      return () => null;
    },
  },
  errorComponent: () => h("button", {
    class: "ws-btn",
    style: { position: "fixed", left: editingMark.value?.x + "px", top: editingMark.value?.y + "px" },
    onClick: () => editorAttempt.value++,
  }, t("newTask.retryOptions")),
});

const agents = shallowRef<AgentRecord[]>([]);
const remoteHosts = shallowRef<ConsoleHost[]>([]);

// Snapshots contain plain JSON, including nested tool, desktop and interjection state.
function sameFields(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every(key =>
    key in b && sameFields((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key]));
}

function reconcileAgents(previous: AgentRecord[], next: AgentRecord[]): AgentRecord[] {
  const byKey = new Map(previous.map(a => [recordSelectionKey(a), a]));
  const rows = next.map(a => {
    const old = byKey.get(recordSelectionKey(a));
    return old && sameFields(old, a) ? old : a;
  });
  return rows.length === previous.length && rows.every((row, i) => row === previous[i]) ? previous : rows;
}

const localHostName = ref("");
const localHostIcon = ref<string | null>(null);
const newTaskSupported = ref(false);
const hostFilter = ref<string>("all");
const hasRemoteHosts = computed(() => remoteHosts.value.length > 0);
const allHosts = computed<ConsoleHost[]>(() => {
  if (!hasRemoteHosts.value) return [];
  return [
    {
      hostId: "local",
      hostName: localHostName.value || t("console.macs.thisMac"),
      hostIcon: localHostIcon.value,
      online: true,
      receivePaused: false,
      brokerConnected: remoteHosts.value.some((h) => h.brokerConnected),
      caps: { newTask: newTaskSupported.value },
      recentProjects: [],
      agents: [],
    },
    ...remoteHosts.value,
  ];
});
const remoteAgents = computed<AgentRecord[]>((previous) =>
  reconcileAgents(previous ?? [], remoteHosts.value.flatMap(extractRemoteAgents)),
);
const allAgents = computed<AgentRecord[]>(() => [...agents.value, ...remoteAgents.value]);
const hostById = computed(() => {
  const map = new Map<string, ConsoleHost>();
  for (const h of remoteHosts.value) map.set(h.hostId, h);
  return map;
});
function hostStatusOf(host: ConsoleHost): "online" | "paused" | "offline" | "disconnected" {
  if (!host.brokerConnected) return "disconnected";
  if (!host.online) return "offline";
  return host.receivePaused ? "paused" : "online";
}
// 是否已收到首帧快照（在此之前显示 Loading，而非"暂无 Agent"，避免误导）。
const loaded = ref(false);
const hostsSettled = ref(false);
// 每秒重算一次相对时间与累计时长（与数据推送解耦）。
const nowMs = useVisibleClock();
const defaultTaskHost = computed(() =>
  newTaskSupported.value ? "local" : remoteHosts.value.find(canStartRemoteTask)?.hostId ?? "",
);
const sidebarTaskHost = computed(() => {
  const host = hostFilter.value;
  if (host === "all") return defaultTaskHost.value;
  if (host === "local") return newTaskSupported.value ? host : undefined;
  return canStartRemoteTask(hostById.value.get(host)) ? host : undefined;
});
const submitBareEnter = ref(false);

// Desktop IPC v7 control stream (multi-Mac Console, Watch, Transcript, Interject, Away).
let v7Client: DesktopV7Client | null = null;
let v7Off: (() => void) | null = null;
let v7ReconnectTimer: number | null = null;
let v7ReconnectAttempt = 0;
let unmounted = false;
let focusGeneration = 0;
const transcriptWaiters = new Map<string, (page: RemoteTranscriptPage) => void>();
type InterjectResult = { ok: boolean; error?: string; body?: Record<string, unknown>; authoritative?: boolean };
const interjectWaiters = new Map<string, (result: InterjectResult) => void>();
const awayWaiters = new Map<string, (results: Record<string, AwayResult>) => void>();
const sendStateByKey = reactive<Record<string, ComposerSendState>>({});
const pendingRemoteSends = reactive(new Map<string, { sig: string; opId: string; files: string[]; timedOut?: boolean }>());

function hasUnresolvedSend(key: string): boolean {
  const saved = sendStateByKey[key];
  return (
    pendingRemoteSends.has(key) ||
    Boolean(saved?.busy || saved?.remoteUnknown || saved?.localPending || saved?.direct || saved?.pending)
  );
}

function onSendStateChange(key: string, state: ComposerSendState | null) {
  if (state) sendStateByKey[key] = state;
  else delete sendStateByKey[key];
}

// ===== Away mode (docs/specs/special-replies.md D25) =====
// The picture arrives with every snapshot frame (`away-updated`); the cached value covers the time
// before the first frame.
const away = ref<AwaySnapshot>(emptyAway());
const awayGlyphs = computed(() => glyphModes(away.value));
const selOwnMode = computed(() => (sel.value && !isRemoteSel.value ? ownMode(away.value, sel.value.sessionId) : null));
// The per-session AskHuman setting is made in the header's menu; the list row says when it is not the usual one.
const canSetAway = computed(() => !!sel.value && !isRemoteSel.value && sel.value.state !== "ended");
const selAwayChoices = computed(() => sessionChoices(selOwnMode.value, !!away.value.global && !away.value.global.muteAll));
const crossAwayScope = ref<string>("local");
const crossAwayBusy = ref<string | null>(null);
const crossAwayNote = ref("");
const crossAwayMenuOpen = ref(false);
const confirmMode = ref<"mute" | "away" | null>(null);

let awayMutationGen = 0;
// The other paired Macs that are in away mode, offline ones included (they keep their switch).
const awayMacList = computed(() => awayMacs(remoteHosts.value));

watch(remoteHosts, (hosts) => {
  const scope = crossAwayScope.value;
  if (scope === "local" || (scope === "allOnline" ? hosts.length : hosts.some(h => h.hostId === scope && h.online))) return;
  crossAwayScope.value = "local";
  confirmMode.value = null;
});

function toggleModeMenu(): void {
  confirmMode.value = null;
  crossAwayMenuOpen.value = !crossAwayMenuOpen.value;
}

function chooseMode(mode: "away" | "mute"): void {
  const scope = crossAwayScope.value;
  const includes = (id: string) => scope === "allOnline" || id === scope;
  const local = includes("local") ? away.value.global : null;
  const switching = mode === "away"
    ? local?.muteAll || remoteHosts.value.some((h) => h.online && includes(h.hostId) && h.away?.muteAll)
    : (local && !local.muteAll) || awayMacList.value.some((m) => m.online && includes(m.hostId));
  if (switching) confirmMode.value = mode;
  else void applyCrossMacAway(mode);
}

function formatAwayResults(results: Record<string, AwayResult>, ending = false): string {
  const applied: string[] = [];
  const offline: string[] = [];
  const failed: string[] = [];
  const labelFor = (id: string) =>
    id === "local" ? t("console.macs.thisMac") : hostById.value.get(id)?.hostName || id;
  for (const [id, res] of Object.entries(results)) {
    if (res.status === "applied") applied.push(labelFor(id));
    else if (res.status === "offline") offline.push(labelFor(id));
    else failed.push(`${labelFor(id)} (${res.state})`);
  }
  const parts: string[] = [];
  if (applied.length) parts.push(t("console.away.mixedApplied", { applied: applied.join(", ") }));
  if (offline.length) {
    // Ending: an offline Mac is not an error; it is still away and says so in the banner.
    const key = ending ? "console.away.mixedOfflineStill" : "console.away.mixedOffline";
    parts.push(t(key, { offline: offline.join(", ") }));
  }
  if (failed.length) parts.push(t("console.away.mixedFailed", { failed: failed.join(", ") }));
  return parts.join(" · ");
}

async function applyCrossMacAway(mode: "away" | "mute" | "off", scopeOverride?: string): Promise<void> {
  crossAwayMenuOpen.value = false;
  const scopeId = scopeOverride ?? crossAwayScope.value;
  if (!v7Client) {
    if (scopeId === "allAway") await onAwayEnd();
    else {
      try {
        away.value = await awayApply({ op: "setGlobal", mode, note: null });
      } catch (err) {
        console.warn("away apply failed", err);
      }
    }
    return;
  }
  const gen = ++awayMutationGen;
  const opId = crypto.randomUUID();
  const scope =
    scopeId === "local"
      ? { kind: "local" }
      : scopeId === "allOnline"
      ? { kind: "allOnline" }
      : scopeId === "allAway"
      ? { kind: "allAway" }
      : { kind: "host", id: scopeId };
  const operation =
    scopeId === "allAway" ? { op: "end" } : { op: "setGlobal", mode, note: null };
  crossAwayBusy.value = opId;
  try {
    const results = await new Promise<Record<string, AwayResult>>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        awayWaiters.delete(opId);
        reject(new Error("away operation timed out"));
      }, 15_000);
      awayWaiters.set(opId, (res) => {
        window.clearTimeout(timer);
        resolve(res);
      });
      v7Client!
        .send({ op: "targetAway", scope, opId, operation })
        .catch((err) => {
          window.clearTimeout(timer);
          awayWaiters.delete(opId);
          reject(err);
        });
    });
    if (crossAwayBusy.value !== opId) return;
    // Ending everywhere only speaks up when a Mac did not apply it; the banner lists the Macs that
    // are still away, so a note about them would say it twice.
    const failedSome = Object.values(results).some((res) => res.status === "failed");
    crossAwayNote.value =
      (scopeId === "allAway" || scopeOverride === "local") && !failedSome ? "" : formatAwayResults(results, scopeId === "allAway");
    const localRes = results.local;
    if (gen === awayMutationGen && localRes?.status === "applied" && localRes.state && typeof localRes.state === "object") {
      away.value = localRes.state as AwaySnapshot;
    }
  } catch (err) {
    if (crossAwayBusy.value === opId) crossAwayNote.value = String(err);
  } finally {
    if (crossAwayBusy.value === opId) crossAwayBusy.value = null;
  }
}

async function onAwaySet(setting: AwaySessionSetting): Promise<void> {
  const a = sel.value;
  if (!a) return;
  const gen = ++awayMutationGen;
  try {
    const next = await awayApply({ op: "session", sessionKey: sidKey(a.sessionId), setting });
    if (gen === awayMutationGen) away.value = next;
  } catch (err) {
    console.warn("away set failed", err);
  }
}

// "End away mode" on the banner ends this Mac and every other Mac that has it on, so another Mac
// is never left away by mistake; the scope menu is where a single Mac is picked.
async function onAwayEnd(): Promise<void> {
  if (v7Client) {
    await applyCrossMacAway("off", "allAway");
    return;
  }
  const gen = ++awayMutationGen;
  try {
    const next = await awayApply({ op: "end" });
    if (gen === awayMutationGen) away.value = next;
  } catch (err) {
    console.warn("away end failed", err);
  }
}

function onAwayRecord(): void {
  openHistoryChannel("away").catch((err) => console.warn("open away record failed", err));
}

// ===== The sidebar can be hidden to give the column its full width; the choice is kept between runs. =====
const SIDEBAR_KEY = "askhuman.console.sidebar";
const sidebarOpen = ref(localStorage.getItem(SIDEBAR_KEY) !== "closed");
watch(sidebarOpen, (open) => {
  try {
    localStorage.setItem(SIDEBAR_KEY, open ? "open" : "closed");
  } catch {
    /* Not kept; the sidebar is open again next time. */
  }
});

// The edge of the sidebar is a handle: dragging it sets the width, which is kept between runs.
const { width: sidebarWidth, max: sidebarMaxWidth, dragging: sidebarDragging, beginDrag: beginSidebarDrag, onKeydown: onSidebarKeydown, reset: resetSidebarWidth } = useSidebarWidth();

// ===== 过滤（C6）=====
const filter = ref<ConsoleFilter>("all");

function passFilter(a: AgentRecord): boolean {
  if (filter.value === "all") return true;
  if (filter.value === "working") return stateWeight(a) === 0;
  return stateWeight(a) === 1;
}

const inHostFilter = (a: AgentRecord): boolean => hostFilter.value === "all" || (a.hostId ?? "local") === hostFilter.value;
/** The sessions under each state filter, within the chosen Mac. */
const filterCounts = computed<Record<ConsoleFilter, number>>(() => {
  const scoped = allAgents.value.filter(inHostFilter);
  return {
    all: scoped.length,
    working: scoped.filter((a) => stateWeight(a) === 0).length,
    idle: scoped.filter((a) => stateWeight(a) === 1).length,
  };
});
/** The Macs of the filter menu; none while this Mac is the only one. */
const macOptions = computed<MacOption[]>(() => {
  if (!hasRemoteHosts.value) return [];
  const countOf = (id: string) => allAgents.value.filter((a) => (a.hostId ?? "local") === id).length;
  return [
    {
      id: "local",
      label: localHostName.value || t("console.macs.thisMac"),
      icon: localHostIcon.value,
      count: countOf("local"),
      status: "online",
      online: true,
    },
    ...remoteHosts.value.map((host) => ({
      id: host.hostId,
      label: host.hostName || host.hostId,
      icon: host.hostIcon,
      count: countOf(host.hostId),
      status: hostStatusOf(host),
      online: host.online,
    })),
  ];
});

// ===== 边栏分组（R3）=====
const groups = computed<ProjectGroup[]>(() => {
  const source = allAgents.value.filter(inHostFilter);
  const result = sessionProjects(source, filter.value === "all" ? undefined : passFilter);
  for (const group of result) {
    const local = group.hostId === "local";
    const host = hostById.value.get(group.hostId);
    if (!group.path) group.label = t("agents.unknownProject");
    group.hostName = local
      ? hasRemoteHosts.value ? t("console.macs.thisMac") : undefined
      : host?.hostName || group.hostName || group.hostId;
    group.hostIcon = local ? localHostIcon.value : host?.hostIcon ?? group.hostIcon ?? null;
    group.online = local || (host?.online ?? false);
    group.hostStatus = local ? "online" : host ? hostStatusOf(host) : "offline";
  }
  return result.sort(compareProjectGroups);
});

// 「最近项目」（C5）：workspace 索引里不在会话分组中的项目。
const recentAll = ref<{ path: string; label: string }[]>([]);
const recent = computed(() => {
  if (hostFilter.value !== "all" && hostFilter.value !== "local") return [];
  const used = new Set(agents.value.map((a) => displayProjectPath(a.cwd || "")));
  return recentAll.value.filter((p) => {
    const key = displayProjectPath(p.path);
    if (used.has(key)) return false;
    used.add(key);
    return true;
  }).slice(0, 8);
});

// Project todo count badges.
const todoCounts = ref<Record<string, number>>({});
let todoCountsSeq = 0;

async function loadRecentProjects(): Promise<void> {
  try {
    const projects = await newTaskProjects();
    recentAll.value = projects
      .filter((p) => p.source === "workspace")
      .map((p) => ({ path: p.path, label: p.label }));
  } catch {
    recentAll.value = [];
  }
}

async function loadTodoCounts(): Promise<void> {
  const seq = ++todoCountsSeq;
  try {
    const infos = await todosProjects();
    if (seq !== todoCountsSeq) return;
    const counts: Record<string, number> = {};
    for (const info of infos) {
      if (info.count > 0) counts[displayProjectPath(info.key)] = info.count;
    }
    todoCounts.value = counts;
  } catch {
    if (seq !== todoCountsSeq) return;
    todoCounts.value = {};
  }
}

// ===== 选中与焦点订阅（C8）=====
const selectedId = ref<string | null>(null);
const sel = computed<AgentRecord | null>(
  () => allAgents.value.find((a) => recordSelectionKey(a) === selectedId.value) ?? null
);
const isRemoteSel = computed(() => !!sel.value?.hostId && sel.value.hostId !== "local");

const collaboration = computed(() => sel.value && sessionCollaboration(sel.value, allAgents.value));

const collaborationEnabled = ref(false);
const canAdopt = computed(() => collaborationEnabled.value && !!sel.value?.sessionId && !isRemoteSel.value &&
  !sel.value.silent && !sel.value.supervisorSessionId && sel.value.state !== "ended");
const adopting = ref(false);
const supervisionError = ref("");
const supervisionBusy = ref(false);
const closeTarget = computed<CloseTarget | null>(() => {
  const a = sel.value;
  if (!a || isRemoteSel.value || a.state === "ended" || !a.closeCapability?.supported) return null;
  return { kind: a.kind, sessionId: a.sessionId, title: a.title, ...a.closeCapability };
});
const closeLabel = computed(() =>
  t(closeTarget.value?.closing ? "console.supervision.closingSession" : "console.supervision.closeSession"),
);
const closeConfirmation = shallowRef<CloseTarget | null>(null);
const inbox = shallowRef<SupervisorInboxItem[]>([]);
const inboxRefresh = ref(0);
const inboxError = ref("");
const supervisorName = computed(() => {
  const id = sel.value?.supervisorSessionId;
  return agents.value.find(a => a.sessionId === id)?.title || id?.slice(0, 8) || t("console.tree.supervisor");
});

watch([selectedId, canAdopt], () => { adopting.value = false; });
watch(selectedId, () => { supervisionError.value = ""; });
watch([selectedId, () => sel.value?.kind, () => sel.value?.pendingInboxCount, inboxRefresh],
  async (_, __, onCleanup) => {
    const a = sel.value;
    inbox.value = [];
    inboxError.value = "";
    if (!a || isRemoteSel.value || !a.pendingInboxCount) return;
    let active = true;
    onCleanup(() => { active = false; });
    try {
      const items = await collabReadSupervisorInbox(a.kind, a.sessionId);
      if (active) inbox.value = items;
    } catch (error) {
      if (active) inboxError.value = String(error);
    }
  });

function selectChild(kind: AgentKind, sessionId: string) {
  const child = agents.value.find(a => a.kind === kind && a.sessionId === sessionId);
  if (child) onUserSelect(recordSelectionKey(child));
}

async function editSupervision(edit: (a: AgentRecord) => Promise<unknown>) {
  const a = sel.value;
  if (!a || isRemoteSel.value || supervisionBusy.value) return;
  supervisionBusy.value = true;
  supervisionError.value = "";
  try {
    await edit(a);
    if (selectedId.value === recordSelectionKey(a)) inboxRefresh.value++;
  } catch (error) {
    if (selectedId.value === recordSelectionKey(a)) supervisionError.value = String(error);
  } finally {
    supervisionBusy.value = false;
  }
}

function detach() {
  return editSupervision(a => collabDetachSession(a.kind, a.sessionId));
}

function requestClose(target: CloseTarget) {
  if (target.needsConfirmation) closeConfirmation.value = target;
  else void closeSession(target);
}

function closeError(code?: string, reason?: string) {
  switch (code) {
    case "sessionChanged": return t("console.supervision.closeErrorChanged");
    case "deliveryInProgress": return t("console.supervision.closeErrorDelivery");
    case "sharedHostProtected": return t("console.supervision.closeErrorSharedHost");
    case "unsupportedByDaemon": return t("console.supervision.closeErrorUnsupported");
    default: return reason || code
      ? t("console.supervision.closeErrorGeneric", { reason: reason || code })
      : t("console.supervision.closeErrorUnknown");
  }
}

async function closeSession(target: CloseTarget) {
  closeConfirmation.value = null;
  supervisionBusy.value = true;
  supervisionError.value = "";
  let failure = "";
  try {
    const result = await collabCloseSession(target.kind, target.sessionId, target.needsConfirmation, target.processGen);
    if (!result.ok) failure = closeError(result.code, result.reason);
    else if (result.partial || (target.closesPane && result.processClosed && result.paneClosed === false)) {
      showConsoleNotice(`${target.title || target.sessionId} · ${t("console.supervision.closePartial")}`, "warn");
    }
  } catch (error) {
    failure = closeError(undefined, String(error));
  } finally {
    supervisionBusy.value = false;
  }
  if (!failure) return;
  if (selectedId.value === target.sessionId && sel.value?.kind === target.kind) supervisionError.value = failure;
  else showConsoleNotice(`${target.title || target.sessionId} · ${failure}`, "warn");
}

function overrideRequest(id: string) {
  return editSupervision(() => collabPromoteSupervisedRequest(id));
}
function openAdopt() {
  headMenu.value = null;
  adopting.value = true;
}
function adopt(supervisor: AgentRecord) {
  adopting.value = false;
  return editSupervision(a => collabAdoptSession(a.kind, a.sessionId, supervisor.kind, supervisor.sessionId));
}

// The mark of the selected session (docs/specs/session-marks.md) and its editor, which a row's menu and the header both open.
const { markOf } = useSessionMarks();
const selMark = computed(() => (sel.value?.sessionId ? markOf(sel.value.kind, sel.value.sessionId, isRemoteSel.value ? sel.value.hostId : null) : null));
const editingMark = ref<{ agentKind: AgentKind; sessionId: string; hostId?: string; hostName?: string; title: string; x: number; y: number } | null>(null);
function onEditMark(record: AgentRecord, at: { x: number; y: number }): void {
  if (!record.sessionId) return;
  const other = !!record.hostId && record.hostId !== "local";
  editingMark.value = {
    agentKind: record.kind,
    sessionId: record.sessionId,
    ...(other ? { hostId: record.hostId, hostName: record.hostName || record.hostId } : {}),
    title: record.title || "",
    ...at,
  };
}
/** The header's "more" menu: what is not needed at every turn. */
const headMenu = ref<{ anchor: HTMLElement; x: number; y: number } | null>(null);
function toggleHeadMenu(event: MouseEvent): void {
  if (headMenu.value) {
    headMenu.value = null;
    return;
  }
  const anchor = event.currentTarget as HTMLElement;
  const { right, bottom } = anchor.getBoundingClientRect();
  headMenu.value = { anchor, x: right, y: bottom + 4 };
}
function onMenuEditMark(): void {
  const anchor = headMenu.value?.anchor;
  headMenu.value = null;
  if (!sel.value || !anchor) return;
  const box = anchor.getBoundingClientRect();
  onEditMark(sel.value, { x: box.right - 340, y: box.bottom + 6 });
}
function onMenuFork(): void {
  headMenu.value = null;
  if (sel.value) void onFork(sel.value);
}
function onMenuTodos(): void {
  headMenu.value = null;
  if (sel.value) void onOpenTodos(sel.value);
}
function onMenuSessionTool(tool: SessionTool): void {
  headMenu.value = null;
  if (sel.value) void onRowTool(tool, sel.value);
}
function onMenuIdle(): void {
  headMenu.value = null;
  confirmIdle.value = true;
}
function onMenuAway(setting: AwaySessionSetting): void {
  headMenu.value = null;
  void onAwaySet(setting);
}
// The titles the selected session has had; another Mac's session has none here (docs/specs/session-title-sync.md §7.4).
const { periods: selTitles, reload: reloadTitles } = useSessionTitleTimeline({
  agentKind: () => sel.value?.kind,
  sessionId: () => sel.value?.sessionId,
  title: () => sel.value?.title,
  enabled: () => !!sel.value && !isRemoteSel.value,
});
const selHost = computed<ConsoleHost | null>(() =>
  sel.value?.hostId && sel.value.hostId !== "local"
    ? hostById.value.get(sel.value.hostId) ?? null
    : null
);
const selHostOnline = computed(() => (isRemoteSel.value ? selHost.value?.online ?? false : true));
// Why the mark and the title of the selected session of another Mac cannot be changed now (that Mac applies the change).
const selMarkBlocked = computed(() => {
  if (!sel.value || !isRemoteSel.value) return "";
  const block = markBlockOf(selHost.value);
  return block ? t(`sessionMarks.remote.${block}`, { mac: sel.value.hostName || sel.value.hostId }) : "";
});
const frame = ref<AgentDetailFrame | null>(null);

/** 详情正文视图：最近动态（默认）/ 完整会话（C14）；切换会话自动回默认。 */
const viewMode = ref<"latest" | "transcript">("latest");

/** diff 状态条刷新信号（C16：帧含编辑步时前沿节流 2s 后递增）。 */
const editTick = ref(0);
let nextDiffAt = 0;
let diffTimer: number | undefined;
let lastWrite: { key: string; at?: number | null } | null = null;

function resetWrites(): void {
  window.clearTimeout(diffTimer);
  diffTimer = undefined;
  nextDiffAt = 0;
  lastWrite = null;
}

function bumpDiff(): void {
  diffTimer = undefined;
  nextDiffAt = Date.now() + 2000;
  editTick.value++;
}

function onDetail(next: AgentDetailFrame): void {
  if (isRemoteSel.value || next.sessionId !== sel.value?.sessionId) return;
  frame.value = next;
  for (let i = next.steps.length - 1; i >= 0; i--) {
    const step = next.steps[i];
    if (step.kind !== "write") continue;
    // Steps are numbered from the last message. Only the tail owns the frame timestamp:
    // subsequent reads advance it while retaining the same write in the window.
    const key = JSON.stringify([next.seq, next.latestText?.id, next.latestText?.revision,
      next.stepsOmitted + i, step.name, step.object, step.state]);
    if (key === lastWrite?.key && (i < next.steps.length - 1 || next.at === lastWrite.at)) return;

    // One trailing refresh covers every edit in the throttle window, even if no more frames arrive.
    if (diffTimer === undefined) {
      const remaining = nextDiffAt - Date.now();
      if (remaining > 0) diffTimer = window.setTimeout(bumpDiff, remaining);
      else bumpDiff();
    }
    lastWrite = { key, at: next.at };
    return;
  }
  lastWrite = null;
}

function selectSession(id: string): void {
  paneMode.value = "detail";
  if (selectedId.value === id) return;
  selectedId.value = id;
  confirmIdle.value = false;
  viewMode.value = "latest";
}

function onUserSelect(id: string): void {
  clearPendingSessionJump();
  selectSession(id);
}

function onManualHostFilter(next: string): void {
  clearPendingSessionJump();
  hostFilter.value = next;
}

let activeRemoteFocus: { hostId: string; agentKey: string; generation: number } | null = null;
watch(() => isRemoteSel.value ? null : sel.value?.cwd, resetWrites);
watch(selectedId, (key) => {
  lastWrite = null;
  frame.value = null;
  const gen = ++focusGeneration;
  if (activeRemoteFocus && v7Client) {
    v7Client
      .send({
        op: "consoleFocus",
        targetHost: activeRemoteFocus.hostId,
        agentKey: null,
        generation: gen,
      })
      .catch(() => {});
    activeRemoteFocus = null;
  }
  const current = key ? allAgents.value.find((a) => recordSelectionKey(a) === key) ?? null : null;
  if (current?.hostId && current.hostId !== "local") {
    agentsFocus(null).catch(() => {});
    const agentKey = current.agentKey || `${current.kind}:${current.sessionId}`;
    activeRemoteFocus = { hostId: current.hostId, agentKey, generation: gen };
    if (v7Client && hostById.value.get(current.hostId)?.online) {
      v7Client
        .send({
          op: "consoleFocus",
          targetHost: current.hostId,
          agentKey,
          generation: gen,
        })
        .catch(() => {});
    }
  } else {
    agentsFocus(current?.sessionId ?? null).catch(() => {});
  }
});

function focusRemote(current: AgentRecord, clearFrame = false): void {
  if (!v7Client || !current.hostId || current.hostId === "local") return;
  const hostId = current.hostId;
  const agentKey = current.agentKey || `${current.kind}:${current.sessionId}`;
  const gen = ++focusGeneration;
  if (clearFrame) frame.value = null;
  activeRemoteFocus = { hostId, agentKey, generation: gen };
  v7Client
    .send({
      op: "consoleFocus",
      targetHost: hostId,
      agentKey,
      generation: gen,
    })
    .catch(() => {});
}

watch(selHostOnline, (online, wasOnline) => {
  if (!online || wasOnline || !isRemoteSel.value || !sel.value || !v7Client) return;
  focusRemote(sel.value, true);
});

// Remote gateways close the watch stream when a session is ended; reopen it when a wake revives the session.
watch(
  () => (isRemoteSel.value && sel.value ? ([recordSelectionKey(sel.value), sel.value.state] as const) : null),
  (next, prev) => {
    if (!next || !prev || !sel.value || !selHostOnline.value) return;
    if (next[0] === prev[0] && prev[1] === "ended" && next[1] !== "ended") {
      focusRemote(sel.value);
    }
  },
);

/** 键盘 ↑↓ 导航的可见会话平铺序（分组渲染序）。 */
const sidebar = ref<InstanceType<typeof Sidebar> | null>(null);
const flatVisible = computed(() => sidebar.value?.visibleKeys ??
  groups.value.flatMap(g => g.items.map(recordSelectionKey))
);

function navigate(delta: number): void {
  const list = flatVisible.value;
  if (list.length === 0) return;
  const idx = list.indexOf(selectedId.value ?? "");
  const next = idx < 0 ? 0 : Math.min(list.length - 1, Math.max(0, idx + delta));
  onUserSelect(list[next]);
}

function onKeydown(e: KeyboardEvent): void {
  if (adopting.value || closeConfirmation.value || paneMode.value === "newtask") return;
  // Until the lazy editor mounts, it has no Escape listener of its own.
  if (editingMark.value && e.key === "Escape") {
    e.preventDefault();
    editingMark.value = null;
    return;
  }
  const target = e.target as HTMLElement | null;
  if (target && (target.tagName === "TEXTAREA" || target.tagName === "INPUT")) return;
  if (e.key === "ArrowDown") {
    e.preventDefault();
    navigate(1);
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    navigate(-1);
  }
}

// ===== 详情头部 =====
function kindLabel(kind: string): string {
  return t(`agents.kind.${kind}`);
}

// macOS Terminal.app/iTerm2 focus requires a live pid; Rex supports pid or registered launch UUID;
// Windows Terminal focus requires a registered launch UUID.
const focusError = ref("");
watch(() => sel.value?.sessionId, () => { focusError.value = ""; });
function canFocusTerminal(a: AgentRecord): boolean {
  if (a.desktop) return true;
  if (a.state === "ended" || !isFocusableTerminal(a.terminal)) return false;
  if (a.terminal === "windows-terminal") return !!a.launchId;
  if (a.terminal === "rex") return !!a.pid || !!a.launchId;
  return !!a.pid;
}

async function onFocusTerminal(a: AgentRecord): Promise<void> {
  if (!a.desktop && !a.pid && !a.launchId) return;
  focusError.value = "";
  try {
    if (a.desktop) await codexDesktop({ op: "open", sessionId: a.sessionId });
    else await focusAgentTerminal(a.pid, a.launchId);
  } catch (err) {
    const msg = String(err);
    if (msg.includes("rex_remote_control_required")) {
      focusError.value = t("agents.rexRemoteControlRequired");
    } else if (a.desktop) {
      focusError.value = msg;
    }
    console.warn("focus terminal failed", err);
  }
}

async function onOpenTodos(a: AgentRecord): Promise<void> {
  if (!a.cwd) return;
  await onOpenTodosPath(a.cwd);
}

async function onFork(a: AgentRecord): Promise<void> {
  if (!a.forkReady) return;
  try {
    await openForkTask(a.sessionId);
  } catch (err) {
    console.warn("open fork task failed", err);
  }
}

function forkParentLabel(a: AgentRecord): string {
  const parentId = a.forkedFromSessionId;
  if (!parentId) return "";
  const parent = agents.value.find((candidate) => candidate.sessionId === parentId);
  return parent?.seq ? `#${parent.seq}` : parentId.slice(0, 8);
}

/** 打开某项目的待办窗口（边栏项目头待办徽标 / 详情头待办按钮共用）。 */
async function onOpenTodosPath(path: string): Promise<void> {
  try {
    await openTodos(path);
  } catch (err) {
    console.warn("open todos failed", err);
  }
}

// Floating transient notice for clipboard and folder/terminal tool actions.
const consoleNotice = ref("");
const consoleNoticeLevel = ref<"info" | "warn">("info");
let consoleNoticeTimer: ReturnType<typeof setTimeout> | null = null;
function showConsoleNotice(text: string, level: "info" | "warn" = "info"): void {
  consoleNotice.value = text;
  consoleNoticeLevel.value = level;
  if (consoleNoticeTimer) clearTimeout(consoleNoticeTimer);
  consoleNoticeTimer = setTimeout(() => {
    consoleNotice.value = "";
    consoleNoticeTimer = null;
  }, 2400);
}

const CONSOLE_TOOL_FAILURE: Partial<Record<SessionTool, string>> = {
  folder: "popup.sessionTools.folderFailed",
  terminal: "sourceInfo.terminalFailed",
  copyId: "popup.sessionTools.copyFailed",
};

async function onRowTool(tool: SessionTool, record: AgentRecord): Promise<void> {
  const sessionId = record.sessionId.trim();
  const cwd = record.cwd?.trim() ?? "";
  const isRemote = !!record.hostId && record.hostId !== "local";
  try {
    if (tool === "history") {
      if (!sessionId) return;
      await openHistorySession(record.kind, sessionId);
    } else if (tool === "todos") {
      if (isRemote || !cwd) return;
      await openTodos(cwd);
    } else if (tool === "folder") {
      if (isRemote || !cwd) return;
      await openPath(cwd);
    } else if (tool === "terminal") {
      if (isRemote || !cwd) return;
      await openTerminalPath(cwd);
    } else if (tool === "copyId") {
      if (!sessionId) return;
      const ok = await copyToClipboard(sessionId);
      showConsoleNotice(
        t(ok ? "popup.sessionTools.copied" : "popup.sessionTools.copyFailed"),
        ok ? "info" : "warn",
      );
    }
  } catch (err) {
    console.warn("console session tool failed", tool, err);
    const failure = CONSOLE_TOOL_FAILURE[tool];
    if (failure) showConsoleNotice(t(failure), "warn");
  }
}

// 手动置空闲（行内二次确认）。
const confirmIdle = ref(false);

async function doForceIdle(a: AgentRecord): Promise<void> {
  confirmIdle.value = false;
  try {
    await agentForceIdle(a.sessionId);
  } catch (err) {
    console.warn("force idle failed", err);
  }
}

// 「去回答」（C7）：聚焦对应提问弹窗。
async function onGoAnswer(a: AgentRecord): Promise<void> {
  if (!a.waitingRequestId) return;
  const target =
    a.hostId && a.hostId !== "local"
      ? `remote-origin:${a.hostId}:${a.waitingRequestId}`
      : a.waitingRequestId;
  try {
    await focusRequest(target);
  } catch (err) {
    console.warn("focus request failed", err);
  }
}

// ===== 插话（C3 追加语义）=====
const pendingText = ref("");
const pendingCount = ref(0);
const pendingAttachmentCount = ref(0);

let pendingGeneration = 0;
function resetPending() {
  // Invalidate any peek that started before the queue was emptied.
  pendingGeneration++;
  pendingText.value = "";
  pendingCount.value = 0;
  pendingAttachmentCount.value = 0;
}

function remoteAgentKey(record: AgentRecord): string {
  return record.agentKey || `${record.kind}:${record.sessionId}`;
}

async function remoteInterject(
  record: AgentRecord,
  operation: { kind: "query" | "clear" } | { kind: "send"; text: string; files: string[] },
  opId: string = crypto.randomUUID(),
): Promise<InterjectResult | undefined> {
  const client = v7Client;
  if (!client) throw new Error("Remote host unavailable");
  let timer: number | undefined;
  try {
    return await new Promise<InterjectResult | undefined>((resolve, reject) => {
      interjectWaiters.set(opId, resolve);
      timer = window.setTimeout(() => resolve(undefined), operation.kind === "send" ? 15_000 : 10_000);
      client.send({
        op: "consoleInterject",
        targetHost: record.hostId,
        agentKey: remoteAgentKey(record),
        opId,
        operation,
      }).catch(reject);
    });
  } finally {
    window.clearTimeout(timer);
    interjectWaiters.delete(opId);
  }
}

async function updateRemotePending(record: AgentRecord, kind: "query" | "clear"): Promise<void> {
  const gen = ++pendingGeneration;
  try {
    const result = await remoteInterject(record, { kind });
    if (gen !== pendingGeneration || selectedId.value !== recordSelectionKey(record)) return;
    if (!result?.ok || !result.body) return;
    const { body } = result;
    const items = Array.isArray(body.items) ? (body.items as Array<{ text?: string; attachments?: number }>) : [];
    pendingCount.value =
      typeof body.pending === "number"
        ? body.pending
        : typeof body.count === "number"
        ? body.count
        : items.length;
    pendingText.value = typeof body.text === "string" ? body.text : items.map((i) => i.text || "").filter(Boolean).join("\n");
    pendingAttachmentCount.value = items.reduce((sum, i) => sum + (i.attachments ?? 0), 0);
  } catch (err) {
    if (kind === "clear") console.warn("remote interject revoke failed", err);
  }
}

async function refreshPending(): Promise<void> {
  const current = sel.value;
  const key = selectedId.value;
  if (!key || !current) return;
  if (current.hostId && current.hostId !== "local") {
    if (!v7Client || !hostById.value.get(current.hostId)?.online) return;
    return updateRemotePending(current, "query");
  }
  const gen = ++pendingGeneration;
  try {
    const pending = await interjectPeek(current.sessionId);
    if (gen === pendingGeneration && selectedId.value === key) {
      pendingText.value = pending.text;
      pendingCount.value = pending.entries;
      pendingAttachmentCount.value = pending.attachments.length;
    }
  } catch {
    /* daemon 不可达：保持现状 */
  }
}

async function fetchRemoteTranscript(cursor: string | null, generation: number): Promise<RemoteTranscriptPage> {
  const current = sel.value;
  if (!current || !current.hostId || current.hostId === "local" || !v7Client) {
    return { agentKey: "", opId: "", events: [], error: "Remote host unavailable" };
  }
  const agentKey = current.agentKey || `${current.kind}:${current.sessionId}`;
  const opId = crypto.randomUUID();
  return await new Promise<RemoteTranscriptPage>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      transcriptWaiters.delete(opId);
      reject(new Error("Transcript request timed out"));
    }, 15_000);
    transcriptWaiters.set(opId, (page) => {
      window.clearTimeout(timer);
      resolve(page);
    });
    v7Client!
      .send({
        op: "transcriptGet",
        targetHost: current.hostId,
        generation,
        agentKey,
        opId,
        cursor,
        limit: 50,
      })
      .catch((err) => {
        window.clearTimeout(timer);
        transcriptWaiters.delete(opId);
        reject(err);
      });
  });
}

function clearRemotePending(key: string) {
  pendingRemoteSends.delete(key);
}

async function onRemoteSend(
  text: string,
  filePaths: string[],
  pastedImages: ImageAttachment[],
): Promise<RemoteSendResult> {
  const a = sel.value;
  if (!a || !a.hostId || a.hostId === "local" || !v7Client) {
    return { ok: false, error: "Remote host unavailable" };
  }
  const key = recordSelectionKey(a);
  const sig = JSON.stringify({
    text,
    filePaths,
    images: pastedImages.map((img) => [img.filename, img.mediaType, img.data]),
  });
  let files: string[];
  let opId: string;
  const cached = pendingRemoteSends.get(key);
  const wasCached = Boolean(cached && cached.sig === sig);
  if (wasCached && cached) {
    files = cached.files;
    opId = cached.opId;
  } else {
    try {
      files = filePaths.length || pastedImages.length
        ? await v7Client.uploadFiles(a.hostId, { agentKey: remoteAgentKey(a) }, filePaths, pastedImages)
        : [];
    } catch (error) {
      return { ok: false, error: String(error) };
    }
    opId = crypto.randomUUID();
    pendingRemoteSends.set(key, { sig, opId, files });
  }
  let result: InterjectResult | undefined;
  try {
    result = await remoteInterject(a, { kind: "send", text, files }, opId);
  } catch (err) {
    if (!wasCached && pendingRemoteSends.get(key)?.opId === opId) pendingRemoteSends.delete(key);
    return { ok: false, error: String(err), unresolved: wasCached, retryable: wasCached };
  }
  if (!result) {
    const entry = pendingRemoteSends.get(key);
    if (entry?.opId === opId) entry.timedOut = true;
    return { ok: false, error: "Interject acknowledgement timed out", unresolved: true, retryable: true };
  }
  // Keep a timed-out operation's ID across subsequent offline/admission errors until Origin settles it.
  const reason = result.ok ? "" : result.error ?? "";
  const reviewRequired = !result.ok && REVIEW_REQUIRED_REMOTE_REASONS.has(reason);
  const retain = !result.ok && (UNRESOLVED_REMOTE_REASONS.has(reason) || (!result.authoritative && wasCached));
  const keepLockedRetry = retain && !reviewRequired && Boolean(pendingRemoteSends.get(key)?.timedOut);
  if (pendingRemoteSends.get(key)?.opId === opId && !retain) {
    pendingRemoteSends.delete(key);
  }
  if (result.ok && selectedId.value === key) {
    if (result.body?.pending === 0) resetPending();
    else void refreshPending();
  }
  return { ...result, unresolved: reviewRequired || keepLockedRetry, retryable: keepLockedRetry };
}

// A switch can change both the key and the pending flag in the same snapshot.
watch(
  [
    () => sel.value && recordSelectionKey(sel.value),
    () => !!sel.value?.pendingInterject,
    selHostOnline,
    () => sel.value?.pendingInterjectCount,
    () => sel.value?.pendingInterjectRevision,
  ],
  ([key, pending, online, count], [previous]) => {
    const empty = !pending && (count ?? 0) === 0;
    if (key !== previous || !online || empty) resetPending();
    if (!online || empty) return;
    void refreshPending();
  }
);

async function onSend(
  sessionId: string,
  text: string,
  filePaths: string[],
  pastedImages: ImageAttachment[],
  operationId?: string,
): Promise<AgentMessageReceipt> {
  const receipt = await interjectAppend(sessionId, text, filePaths, pastedImages, operationId);
  await refreshPending();
  return receipt;
}

async function onRevoke(): Promise<void> {
  const a = sel.value;
  if (!a) return;
  if (hasUnresolvedSend(recordSelectionKey(a))) return;
  if (a.hostId && a.hostId !== "local") {
    return updateRemotePending(a, "clear");
  }
  try {
    await interjectClear(a.sessionId);
    await refreshPending();
  } catch (err) {
    console.warn("interject revoke failed", err);
  }
}

// ===== New task: the sidebar's button opens the page with the project to choose (the selected session's by default); a
// project's plus opens it for that project alone (C4). =====
/** The column shows a session, or the page of a new task. */
const paneMode = ref<"detail" | "newtask">("detail");
const ntProject = ref("");
const ntTodo = ref<string | null>(null);
const ntHost = ref<string>("local");
/** The page of a new task is for `ntProject` alone (a project's plus); otherwise the project is chosen on it. */
const ntLocked = ref(false);
/** Neutral entries open the embedded Step-1 project picker without silently picking the first workspace. */
const ntRequireProjectPick = ref(false);
/** True while Step 2 (or Step 3 error) holds an unsaved draft so clicking the backdrop scrim refuses to discard it. */
const ntScrimGuarded = ref(false);
/** Triggers the subtle macOS guard nudge when the user clicks the scrim while a draft is guarded. */
const ntScrimNudge = ref(false);
let ntScrimNudgeTimer: number | null = null;
/** Selection key of the session matched by `pendingLaunch` while Step 3 progress is on screen. */
const ntLaunchMatchedKey = ref<string | null>(null);
/** Dialog element reference so focus leaves any background composer the moment the Sheet opens. */
const ntSheetEl = ref<HTMLElement | null>(null);
/** Sessions already present when launch started, excluded from heuristic fallback matching. */
let ntLaunchBaselineKeys: Set<string> | null = null;
/** Bumped on explicit New Task openings so retargeting the same project/todo resets the form cleanly. */
const ntOpenNonce = ref(0);
/** Best-effort auto-selection of the launched session by host + (agentKey | kind + cwd + start time). */
let pendingLaunch: {
  hostId: string;
  path: string;
  agentKind?: AgentKind | null;
  agentKey?: string | null;
  opId?: string | null;
  sinceSecs: number;
  existingKeys?: ReadonlySet<string>;
  fromActiveSheet?: boolean;
} | null = null;

watch(paneMode, (mode) => {
  if (mode !== "newtask") return;
  const active = document.activeElement as HTMLElement | null;
  if (active && (!ntSheetEl.value || !ntSheetEl.value.contains(active))) {
    active.blur();
  }
  void nextTick(() => {
    const inside = document.activeElement && ntSheetEl.value?.contains(document.activeElement);
    if (!inside) ntSheetEl.value?.focus({ preventScroll: true });
  });
});

function clearPendingSessionJump(): void {
  pendingSelect.value = null;
  pendingHost.value = null;
  pendingHostUnfolded = false;
  locateRequest.value = null;
}

function clearPendingNavigation(): void {
  pendingLaunch = null;
  ntLaunchBaselineKeys = null;
  ntLaunchMatchedKey.value = null;
  clearPendingSessionJump();
}

function resetNewTaskSheetTransient(): void {
  ntScrimGuarded.value = false;
  ntScrimNudge.value = false;
  ntLaunchBaselineKeys = null;
  ntLaunchMatchedKey.value = null;
  if (ntScrimNudgeTimer !== null) {
    window.clearTimeout(ntScrimNudgeTimer);
    ntScrimNudgeTimer = null;
  }
}

function closeNewTaskSheet(): void {
  paneMode.value = "detail";
  ntScrimGuarded.value = false;
  ntScrimNudge.value = false;
  if (pendingLaunch?.fromActiveSheet) {
    // Keep background auto-selection alive if the user closed Step 3 while waiting for the Agent to appear.
    pendingLaunch.fromActiveSheet = false;
    ntLaunchMatchedKey.value = null;
    trySelectLaunched();
  }
}

function onSheetScrimClick(): void {
  if (ntScrimGuarded.value) {
    ntScrimNudge.value = false;
    if (ntScrimNudgeTimer !== null) window.clearTimeout(ntScrimNudgeTimer);
    window.requestAnimationFrame(() => {
      ntScrimNudge.value = true;
      ntScrimNudgeTimer = window.setTimeout(() => {
        ntScrimNudge.value = false;
        ntScrimNudgeTimer = null;
      }, 260);
    });
    return;
  }
  closeNewTaskSheet();
}

function onPlus(projectPath: string, hostId?: string): void {
  clearPendingNavigation();
  resetNewTaskSheetTransient();
  ntProject.value = projectPath;
  ntTodo.value = null;
  ntHost.value = hostId || "local";
  ntLocked.value = true;
  ntRequireProjectPick.value = false;
  ntOpenNonce.value += 1;
  paneMode.value = "newtask";
}

/** The plus of a Mac's head: a new task on that Mac, with the project to be chosen. */
function onPlusHost(hostId: string): void {
  clearPendingNavigation();
  resetNewTaskSheetTransient();
  ntProject.value = "";
  ntTodo.value = null;
  ntHost.value = hostId;
  ntLocked.value = false;
  ntRequireProjectPick.value = true;
  ntOpenNonce.value += 1;
  paneMode.value = "newtask";
}

function onNewTask(): void {
  openExternalNewTask(null, null, sidebarTaskHost.value);
}

function openExternalNewTask(
  project?: string | null,
  todo?: string | null,
  targetHost?: string | null,
): void {
  // Preserve exact project path (including any trailing spaces); trim only to reject blank values.
  const cleanProject = project && project.trim() ? project : "";
  const cleanTodo = todo?.trim() || null;
  const cleanHost = targetHost?.trim() || "";
  const hasExplicitTarget = Boolean(cleanProject || cleanTodo);
  if (!hasExplicitTarget) {
    clearPendingSessionJump();
    // Neutral external opens (popup popover / tray) always preserve an active New Task draft or Step-3 progress.
    if (paneMode.value === "newtask") return;
    onPlusHost(cleanHost || defaultTaskHost.value);
    return;
  }
  clearPendingNavigation();
  resetNewTaskSheetTransient();
  ntProject.value = cleanProject;
  ntTodo.value = cleanTodo;
  ntHost.value = cleanHost || "local";
  ntLocked.value = false;
  ntRequireProjectPick.value = false;
  ntOpenNonce.value += 1;
  paneMode.value = "newtask";
}

function onLaunchStart(preserveBaseline = false): void {
  // Snapshot existing sessions before the launch RPC runs so heuristic matching never picks an older session,
  // while keeping the original baseline when retrying an unanswered remote create under the same clientMsgId.
  if (preserveBaseline && ntLaunchBaselineKeys) return;
  ntLaunchBaselineKeys = new Set(allAgents.value.map((a) => recordSelectionKey(a)));
}

function onLaunchTracking(info: {
  hostId: string;
  projectPath: string;
  agentKind: AgentKind;
  agentKey: string | null;
  opId: string | null;
  sinceSecs: number;
}): void {
  pendingLaunch = {
    hostId: info.hostId || ntHost.value || "local",
    path: displayProjectPath(info.projectPath || ntProject.value),
    agentKind: info.agentKind,
    agentKey: info.agentKey,
    opId: info.opId,
    sinceSecs: info.sinceSecs,
    existingKeys: ntLaunchBaselineKeys ?? undefined,
    fromActiveSheet: true,
  };
  ntLaunchMatchedKey.value = null;
  trySelectLaunched();
}

function onLaunched(
  targetHost?: string,
  agentKey?: string | null,
  launchOpId?: string | null,
  launchedProject?: string,
): void {
  const hostId = targetHost || ntHost.value || "local";
  const effectiveAgentKey = agentKey || pendingLaunch?.agentKey || null;
  const matchedKey = ntLaunchMatchedKey.value;
  ntLaunchMatchedKey.value = null;
  ntScrimGuarded.value = false;
  ntScrimNudge.value = false;
  paneMode.value = "detail";
  // Prefer an authoritative agentKey from remote `watching` over any earlier heuristic match.
  if (effectiveAgentKey) {
    const exact = allAgents.value.find(
      (a) =>
        (a.hostId ?? "local") === hostId &&
        (a.agentKey === effectiveAgentKey || `${a.kind}:${a.sessionId}` === effectiveAgentKey),
    );
    if (exact) {
      pendingLaunch = null;
      ntLaunchBaselineKeys = null;
      selectSession(recordSelectionKey(exact));
      return;
    }
    pendingLaunch = {
      hostId,
      path: displayProjectPath(launchedProject || ntProject.value),
      agentKind: pendingLaunch?.agentKind ?? null,
      agentKey: effectiveAgentKey,
      opId: launchOpId ?? null,
      sinceSecs: pendingLaunch?.sinceSecs ?? Math.floor(Date.now() / 1000),
      existingKeys: ntLaunchBaselineKeys ?? undefined,
      fromActiveSheet: false,
    };
    trySelectLaunched();
    return;
  }
  if (matchedKey) {
    pendingLaunch = null;
    ntLaunchBaselineKeys = null;
    selectSession(matchedKey);
    return;
  }
  pendingLaunch = {
    hostId,
    path: displayProjectPath(launchedProject || ntProject.value),
    agentKind: pendingLaunch?.agentKind ?? null,
    agentKey: null,
    opId: launchOpId ?? null,
    sinceSecs: pendingLaunch?.sinceSecs ?? Math.floor(Date.now() / 1000),
    existingKeys: ntLaunchBaselineKeys ?? undefined,
    fromActiveSheet: false,
  };
  trySelectLaunched();
}

function findLaunchedMatch(p: NonNullable<typeof pendingLaunch>, now: number): AgentRecord | null {
  if (p.agentKey) {
    return (
      allAgents.value.find(
        (a) =>
          (a.hostId ?? "local") === p.hostId &&
          (a.agentKey === p.agentKey || `${a.kind}:${a.sessionId}` === p.agentKey),
      ) ?? null
    );
  }
  if (p.hostId !== "local" && p.opId && now - p.sinceSecs < 15) {
    return null;
  }
  const candidates = allAgents.value.filter((a) => {
    if ((a.hostId ?? "local") !== p.hostId || a.startedAt < p.sinceSecs - 5 || !a.cwd) return false;
    if (p.agentKind && a.kind !== p.agentKind) return false;
    if (p.existingKeys?.has(recordSelectionKey(a))) return false;
    const cwd = displayProjectPath(a.cwd);
    // Remote agent summaries expose the Git root as cwd even when launched inside a subdirectory workspace.
    return isInProject(cwd, p.path) || (p.hostId !== "local" && isInProject(p.path, cwd));
  });
  if (candidates.length === 0) return null;
  candidates.sort((x, y) => y.startedAt - x.startedAt);
  return candidates[0];
}

/** Consume pendingLaunch when a matching session appears; never interrupt an active New Task draft. */
function trySelectLaunched(): void {
  const p = pendingLaunch;
  if (!p) return;
  const now = Math.floor(Date.now() / 1000);
  if (now - p.sinceSecs > 180) {
    pendingLaunch = null;
    ntLaunchMatchedKey.value = null;
    return;
  }
  if (paneMode.value === "newtask") {
    if (!p.fromActiveSheet || ntLaunchMatchedKey.value) return;
    const matched = findLaunchedMatch(p, now);
    if (matched) {
      ntLaunchMatchedKey.value = recordSelectionKey(matched);
    }
    return;
  }
  const matched = findLaunchedMatch(p, now);
  if (!matched) return;
  pendingLaunch = null;
  selectSession(recordSelectionKey(matched));
}

// ===== 生命周期 =====
// Local and remote snapshots arrive separately. Wait for the requested session or a candidate on the chosen host.
const pendingSelect = ref<string | null>(null);
const pendingHost = ref<string | null>(null);
let pendingHostUnfolded = false;
const waitingRemoteTarget = computed(() =>
  (pendingHost.value !== null && pendingHost.value !== "local") || Boolean(pendingSelect.value?.includes("::"))
);
// Local sessions can render immediately. An empty list or a remote target needs the host snapshot too.
const isLoading = computed(() =>
  !loaded.value || (!hostsSettled.value && hostFilter.value !== "local" &&
    (hostFilter.value !== "all" || waitingRemoteTarget.value || !agents.value.length))
);
const sidebarLoading = computed(() => isLoading.value && (!loaded.value || !recent.value.length));
const isEmpty = computed(
  () => allAgents.value.length === 0 && recent.value.length === 0 && remoteHosts.value.length === 0
);

const { subscribe, followAppearance } = useWindowListeners();
const locateRequest = ref<{ key?: string; hostId?: string; seq: number } | null>(null);
let locateSeq = 0;

function requestLocate(key: string) {
  locateRequest.value = { key, seq: ++locateSeq };
}

function requestUnfoldHost(hostId: string) {
  locateRequest.value = { hostId, seq: ++locateSeq };
}

function firstVisibleSessionKey(hostId?: string): string | null {
  for (const group of groups.value) {
    if (hostId && (group.hostId || "local") !== hostId) continue;
    const entry = buildSessionTreeEntries(group.items, new Set(), undefined, { foldInactive: filter.value !== "idle" })
      .find(item => item.kind === "session" && passFilter(item.row.record));
    if (entry) return entry.key;
  }
  return null;
}

function isHostSnapshotReady(hostId: string): boolean {
  return hostId === "local" ? loaded.value : hostsSettled.value;
}

function selectTargetOrDefault() {
  if (pendingSelect.value) {
    const key = pendingSelect.value;
    const found = allAgents.value.find(a => recordSelectionKey(a) === key);
    if (found) {
      if (!inHostFilter(found)) hostFilter.value = "all";
      if (!passFilter(found)) filter.value = "all";
      pendingSelect.value = null;
      selectSession(key);
      requestLocate(key);
    }
  } else if (pendingHost.value) {
    if (paneMode.value !== "detail") {
      pendingHost.value = null;
      pendingHostUnfolded = false;
      return;
    }
    const host = pendingHost.value;
    if (!isHostSnapshotReady(host)) return;
    const current = sel.value;
    if (current && (current.hostId ?? "local") === host && passFilter(current)) {
      pendingHost.value = null;
      pendingHostUnfolded = false;
      requestLocate(recordSelectionKey(current));
      return;
    }
    const first = firstVisibleSessionKey(host);
    if (first) {
      pendingHost.value = null;
      pendingHostUnfolded = false;
      selectSession(first);
      requestLocate(first);
    } else {
      selectedId.value = null;
      if (!pendingHostUnfolded) {
        pendingHostUnfolded = true;
        requestUnfoldHost(host);
      }
    }
  } else if (!selectedId.value && paneMode.value === "detail") {
    const first = firstVisibleSessionKey();
    if (first) selectSession(first);
  }
}

function gotoAgents(targetHost?: string | null, session?: string | null) {
  const host = targetHost?.trim() || null;
  const sid = session?.trim() || null;
  locateRequest.value = null;
  if (sid) {
    const resolvedHost = host ?? "local";
    if (hostFilter.value !== "all" && hostFilter.value !== resolvedHost) hostFilter.value = "all";
    sidebarOpen.value = true;
    pendingHost.value = null;
    pendingHostUnfolded = false;
    pendingSelect.value = sessionSelectionKey(resolvedHost, sid);
  } else if (host) {
    pendingSelect.value = null;
    hostFilter.value = "all";
    sidebarOpen.value = true;
    if (paneMode.value !== "detail") {
      pendingHost.value = null;
      pendingHostUnfolded = false;
      requestUnfoldHost(host);
      return;
    }
    pendingHost.value = host;
    pendingHostUnfolded = false;
  } else {
    clearPendingSessionJump();
    hostFilter.value = "all";
  }
  selectTargetOrDefault();
}

function clearAwayWaiters(): void {
  crossAwayBusy.value = null;
  for (const finish of awayWaiters.values()) finish({});
  awayWaiters.clear();
}

function handleDesktopV7Event(ev: DesktopV7Event): void {
  switch (ev.event) {
    case "consoleState": {
      const local = ev.hosts.find((h) => h.hostId === "local");
      if (local?.hostName) localHostName.value = local.hostName;
      if (local?.hostIcon !== undefined) localHostIcon.value = local.hostIcon ?? null;
      remoteHosts.value = ev.hosts.filter((h) => h.hostId !== "local");
      // A neutral tray opening can arrive before the first snapshot. Pick its target only once.
      ntHost.value ||= defaultTaskHost.value;
      hostsSettled.value = true;
      if (hostFilter.value !== "all" && hostFilter.value !== "local" && !remoteHosts.value.some((h) => h.hostId === hostFilter.value)) {
        hostFilter.value = "all";
      }
      trySelectLaunched();
      // A v7 host list can precede the local snapshot. Only an explicit target needs early selection.
      if (loaded.value || pendingSelect.value || (pendingHost.value && pendingHost.value !== "local") || hostFilter.value !== "all") selectTargetOrDefault();
      break;
    }
    case "consoleDetail": {
      if (
        !activeRemoteFocus ||
        ev.hostId !== activeRemoteFocus.hostId ||
        ev.agentKey !== activeRemoteFocus.agentKey ||
        ev.generation !== activeRemoteFocus.generation
      ) {
        return;
      }
      const current = sel.value;
      if (!current || (current.hostId ?? "local") !== ev.hostId) return;
      if (!ev.closed) {
        frame.value = watchFrameToDetail(current, ev.frame);
      }
      break;
    }
    case "transcriptPage": {
      const waiter = transcriptWaiters.get(ev.opId);
      if (waiter) {
        transcriptWaiters.delete(ev.opId);
        waiter(ev);
      }
      break;
    }
    case "interjectResult": {
      const waiter = interjectWaiters.get(ev.opId);
      if (waiter) {
        const status = typeof ev.body.status === "string" ? ev.body.status : "ok";
        const ok = status === "queued" || status === "delivered" || status === "ok" || status === "cleared";
        waiter({
          ok,
          error: typeof ev.body.reason === "string" ? ev.body.reason : ok ? undefined : status,
          body: ev.body,
          authoritative: true,
        });
      }
      break;
    }
    case "targetAwayResult": {
      const waiter = awayWaiters.get(ev.opId);
      if (waiter) {
        awayWaiters.delete(ev.opId);
        waiter(ev.resultsByHost);
      }
      break;
    }
    case "targetTaskResult": {
      if (
        pendingLaunch &&
        ev.hostId === pendingLaunch.hostId &&
        pendingLaunch.opId &&
        ev.body.clientMsgId === pendingLaunch.opId &&
        typeof ev.body.agentKey === "string" &&
        ev.body.agentKey
      ) {
        pendingLaunch.agentKey = ev.body.agentKey;
        trySelectLaunched();
      }
      break;
    }
    case "operationError": {
      if (ev.hostId === "__daemon__" && ev.opId === "__disconnected__") {
        v7Off?.();
        v7Off = null;
        v7Client?.close();
        v7Client = null;
        clearAwayWaiters();
        remoteHosts.value = remoteHosts.value.map((h) => ({ ...h, online: false, brokerConnected: false }));
        scheduleV7Reconnect();
        return;
      }
      const tw = transcriptWaiters.get(ev.opId);
      if (tw) {
        transcriptWaiters.delete(ev.opId);
        tw({ agentKey: "", opId: ev.opId, events: [], error: ev.error });
      }
      const iw = interjectWaiters.get(ev.opId);
      if (iw) {
        iw({ ok: false, error: ev.error, authoritative: false });
      }
      const aw = awayWaiters.get(ev.opId);
      if (aw) {
        awayWaiters.delete(ev.opId);
        aw({ [ev.hostId]: { status: "failed", state: ev.error } });
      }
      break;
    }
  }
}

async function connectV7(): Promise<void> {
  if (unmounted) return;
  if (v7ReconnectTimer !== null) {
    window.clearTimeout(v7ReconnectTimer);
    v7ReconnectTimer = null;
  }
  if (ntScrimNudgeTimer !== null) {
    window.clearTimeout(ntScrimNudgeTimer);
    ntScrimNudgeTimer = null;
  }
  const client = await connectDesktopV7().catch(() => null);
  if (unmounted) {
    client?.close();
    return;
  }
  if (!client) {
    scheduleV7Reconnect();
    return;
  }
  v7ReconnectAttempt = 0;
  v7Off?.();
  v7Client?.close();
  v7Client = client;
  v7Off = client.onEvent(handleDesktopV7Event);
  client.send({ op: "consoleSubscribeV7" }).catch(() => {
    if (client === v7Client) settleRemoteHosts();
  });
  if (activeRemoteFocus) {
    const gen = ++focusGeneration;
    activeRemoteFocus.generation = gen;
    client
      .send({
        op: "consoleFocus",
        targetHost: activeRemoteFocus.hostId,
        agentKey: activeRemoteFocus.agentKey,
        generation: gen,
      })
      .catch(() => {});
  }
}

function settleRemoteHosts(): void {
  hostsSettled.value = true;
  if (pendingHost.value && pendingHost.value !== "local") selectTargetOrDefault();
}

function scheduleV7Reconnect(): void {
  if (unmounted || v7ReconnectTimer !== null) return;
  settleRemoteHosts();
  const delay = Math.min(5000, 1000 * Math.pow(2, v7ReconnectAttempt));
  v7ReconnectAttempt = Math.min(v7ReconnectAttempt + 1, 3);
  v7ReconnectTimer = window.setTimeout(() => {
    v7ReconnectTimer = null;
    void connectV7();
  }, delay);
}

onMounted(() => {
  const params = new URLSearchParams(window.location.search);
  if (params.get("newTask") === "1") {
    openExternalNewTask(params.get("project"), params.get("todo"), params.get("targetHost"));
  } else {
    gotoAgents(params.get("targetHost"), params.get("session"));
  }
  window.addEventListener("keydown", onKeydown);

  // Register core snapshot and goto listeners before starting the daemon subscription so buffered
  // agents-goto targets and the initial snapshot frame are never lost during startup.
  void Promise.all([
    subscribe<AgentRecord[]>("agents-updated", ({ payload }) => {
      agents.value = reconcileAgents(agents.value, payload);
      loaded.value = true;
      trySelectLaunched();
      selectTargetOrDefault();
    }),
    subscribe<AwaySnapshot>("away-updated", ({ payload }) => {
      // The local snapshot in a multi-host reply predates the wait for remote acknowledgements.
      ++awayMutationGen;
      away.value = payload ?? emptyAway();
    }),
    subscribe<AgentDetailFrame>("agent-detail", ({ payload }) => onDetail(payload)),
    subscribe<{
      newTask?: boolean;
      project?: string | null;
      todo?: string | null;
      session?: string | null;
      targetHost?: string | null;
    }>("agents-goto", ({ payload }) => {
      if (payload?.newTask) {
        openExternalNewTask(payload.project, payload.todo, payload.targetHost);
      } else {
        gotoAgents(payload?.targetHost, payload?.session);
      }
    }),
  ]).then(() => {
    if (!unmounted) return agentsStartSubscription();
  }).catch(err => console.warn("agents subscription failed", err));

  const init = agentsInit();
  void Promise.all([
    followAppearance(init),
    subscribe("todos-updated", () => {
      void loadTodoCounts();
    }),
    subscribe("history-updated", reloadTitles),
    subscribe("history-titles-updated", reloadTitles),
    subscribe<{ enabled?: boolean }>("agent-collaboration-updated", ({ payload }) => {
      collaborationEnabled.value = Boolean(payload?.enabled);
    }),
  ]).catch(err => console.warn("agents listener failed", err));

  const initialAway = away.value;
  void awayCached().then(snapshot => {
    if (away.value === initialAway) away.value = snapshot ?? emptyAway();
  }).catch(() => {});
  void init.then(settings => {
    if (unmounted) return;
    newTaskSupported.value = settings.newTaskSupported;
    ntHost.value ||= defaultTaskHost.value;
    submitBareEnter.value = settings.popupSubmitKey === "enter";
    collaborationEnabled.value = Boolean(settings.agentCollaborationEnabled);
  }).catch(() => {});
  void connectV7();
  void loadRecentProjects();
  void loadTodoCounts();
});

onBeforeUnmount(() => {
  unmounted = true;
  resetWrites();
  if (consoleNoticeTimer) {
    clearTimeout(consoleNoticeTimer);
    consoleNoticeTimer = null;
  }
  if (v7ReconnectTimer !== null) {
    window.clearTimeout(v7ReconnectTimer);
    v7ReconnectTimer = null;
  }
  if (ntScrimNudgeTimer !== null) {
    window.clearTimeout(ntScrimNudgeTimer);
    ntScrimNudgeTimer = null;
  }
  v7Off?.();
  v7Client?.close();
  v7Client = null;
  clearAwayWaiters();
  window.removeEventListener("keydown", onKeydown);
  agentsFocus(null).catch(() => {});
});
</script>

<template>
  <div
    class="agent-ws"
    :class="{ 'side-hidden': !sidebarOpen, 'side-resizing': sidebarDragging }"
    :style="{ '--ws-side': `${sidebarWidth}px` }"
  >
    <aside
      class="ws-sidebar"
      :aria-hidden="!sidebarOpen || paneMode === 'newtask' ? 'true' : undefined"
      :inert="paneMode === 'newtask'"
    >
      <SidebarHead
        v-model:filter="filter"
        :host-filter="hostFilter"
        :counts="filterCounts"
        :macs="macOptions"
        :new-task-supported="!!sidebarTaskHost"
        :new-task-active="paneMode === 'newtask'"
        @update:host-filter="onManualHostFilter"
        @new-task="onNewTask"
        @toggle="sidebarOpen = false"
        @away-scope="toggleModeMenu"
      />
      <div v-if="crossAwayMenuOpen" class="ws-pop" data-testid="cross-away-menu">
        <label class="ws-pop-label" :for="hasRemoteHosts ? 'cross-away-scope' : undefined">{{ t("console.away.scopeLabel") }}</label>
        <select v-if="hasRemoteHosts" id="cross-away-scope" v-model="crossAwayScope" @change="confirmMode = null" class="ws-pop-select" data-testid="cross-away-scope">
          <option value="allOnline">{{ t("console.away.scopeAllOnline") }}</option>
          <option value="local">{{ t("console.away.scopeLocal") }}</option>
          <option v-for="host in remoteHosts" :key="host.hostId" :value="host.hostId" :disabled="!host.online">
            {{ host.hostName || host.hostId }}{{ host.online ? "" : ` (${t("console.macs.offline")})` }}
            {{ host.away?.muteAll ? " · " + t("console.away.modeMute") : "" }}
          </option>
        </select>
        <template v-if="confirmMode">
          <span class="ws-pop-label" role="status">{{ t(confirmMode === "away" ? "console.away.switchAway" : "console.away.switchPause") }}</span>
          <div class="ws-pop-actions">
            <button type="button" @click="confirmMode = null">{{ t("agents.confirmCancel") }}</button>
            <button type="button" data-testid="mode-confirm" @click="applyCrossMacAway(confirmMode)">{{ t("agents.confirmOk") }}</button>
          </div>
        </template>
        <div v-else class="ws-pop-actions">
          <button type="button" :disabled="!!crossAwayBusy" data-away-action="away" @click="chooseMode('away')">{{ t("console.away.modeAway") }}</button>
          <button type="button" :disabled="!!crossAwayBusy" data-away-action="mute" @click="chooseMode('mute')">{{ t("console.away.modeMute") }}</button>
          <button type="button" :disabled="!!crossAwayBusy" data-away-action="off" @click="applyCrossMacAway('off')">{{ t("console.away.modeOff") }}</button>
        </div>
      </div>
      <div v-if="sidebarLoading" class="ws-list-note"><span class="ws-spinner" /></div>
      <template v-else>
        <Sidebar
          ref="sidebar"
          :groups="groups"
          :filter="filter"
          :locate-request="locateRequest"
          :recent="recent"
          :selected-id="selectedId"
          :new-task-supported="newTaskSupported"
          :todo-counts="todoCounts"
          :now-ms="nowMs"
          :away-modes="awayGlyphs"
          :remote-hosts="remoteHosts"
          :macs="macOptions"
          :show-host-headers="hasRemoteHosts"
          @select="onUserSelect"
          @plus="onPlus"
          @plus-host="onPlusHost"
          @todos="onOpenTodosPath"
          @edit-mark="onEditMark"
          @row-tool="onRowTool"
        />
        <p v-if="!groups.length && !recent.length && !isEmpty" class="ws-list-note">{{ t("console.noSessions") }}</p>
      </template>
    </aside>
    <!-- The edge between the sidebar and the page. It is as wide as a hand can hit and takes no room of its own. -->
    <div
      v-if="sidebarOpen"
      class="ws-resizer"
      :aria-hidden="paneMode === 'newtask' ? 'true' : undefined"
      :inert="paneMode === 'newtask'"
      role="separator"
      aria-orientation="vertical"
      tabindex="0"
      :aria-label="t('console.sidebar.resize')"
      :aria-valuenow="sidebarWidth"
      :aria-valuemin="SIDEBAR_MIN"
      :aria-valuemax="sidebarMaxWidth"
      data-testid="sidebar-resizer"
      @pointerdown="beginSidebarDrag"
      @keydown="onSidebarKeydown"
      @dblclick="resetSidebarWidth"
    ></div>
    <div
      v-if="!sidebarOpen"
      class="ws-reveal"
      :aria-hidden="paneMode === 'newtask' ? 'true' : undefined"
      :inert="paneMode === 'newtask'"
    >
      <button
        class="ws-icon-btn"
        type="button"
        :aria-label="t('console.sidebar.toggle')"
        :title="t('console.sidebar.toggle')"
        data-testid="sidebar-reveal"
        @click="sidebarOpen = true"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" /><path d="M10 4v16" /></svg>
      </button>
      <button
        v-if="sidebarTaskHost"
        class="ws-icon-btn ws-compose"
        :class="{ active: paneMode === 'newtask' }"
        type="button"
        :aria-label="t('console.sidebar.newTask')"
        :title="t('console.sidebar.newTask')"
        :aria-pressed="paneMode === 'newtask'"
        data-testid="new-task-reveal"
        @click="onNewTask"
      >
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" />
          <path d="M18.4 2.6a1.9 1.9 0 0 1 3 3L12.4 14.6a2 2 0 0 1-.85.5l-2.87.84a.5.5 0 0 1-.62-.62l.84-2.87a2 2 0 0 1 .5-.85Z" />
        </svg>
      </button>
    </div>

    <main
      class="ws-main"
      :aria-hidden="paneMode === 'newtask' ? 'true' : undefined"
      :inert="paneMode === 'newtask'"
    >
      <template v-if="!isLoading">
        <AwayBanner
          v-if="away.global || awayMacList.length > 0"
          :global="away.global ?? null"
          :macs="awayMacList"
          :waiting="away.escalatedWaiting"
          :now-ms="nowMs"
          :mixed-note="crossAwayNote"
          @view-record="onAwayRecord"
          @end="onAwayEnd"
          @resume="applyCrossMacAway('off', 'local')"
        />
        <div v-else-if="crossAwayNote" class="ws-notice" role="status" data-testid="cross-away-note">
          <span>{{ crossAwayNote }}</span>
          <button type="button" class="ws-icon-btn small" :aria-label="t('agents.confirmCancel')" @click="crossAwayNote = ''">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
          </button>
        </div>
      </template>

      <div v-if="isLoading" class="ws-place">
        <span class="ws-spinner" />
        <p>{{ t("agents.loading") }}</p>
      </div>

      <div v-else-if="isEmpty" class="ws-place">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" /><path d="m8 10 3 2-3 2m5 0h3" /></svg>
        <h2>{{ t("agents.empty") }}</h2>
        <p>{{ t("agents.emptyHint") }}</p>
      </div>

      <template v-else-if="sel">
        <header class="ws-head" data-tauri-drag-region="deep">
          <BrandBadge
            :id="resolveAgentBadgeId(sel.kind)"
            size="detail"
            class="ws-head-badge"
            :label="kindLabel(sel.kind)"
            :title="kindLabel(sel.kind)"
            :mark="selMark"
          />
          <h1 class="ws-head-title" :title="sel.title || undefined">{{ sel.title || t("agents.untitled") }}</h1>
          <TitleHistoryMenu
            v-if="selTitles.length >= 2 && sel.sessionId"
            :periods="selTitles"
            :agent-kind="sel.kind"
            :session-id="sel.sessionId"
            align="start"
          />
          <MarkLabelPill :mark="selMark" class="dt-mark-label" />
          <span v-if="sel.forkedFromSessionId" class="ws-head-fork" :title="t('agents.forkedFrom', { id: forkParentLabel(sel) })" :aria-label="t('agents.forkedFrom', { id: forkParentLabel(sel) })">
            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="5" r="2.2" /><circle cx="6" cy="19" r="2.2" /><circle cx="18" cy="8" r="2.2" /><path d="M6 7.2v9.6M18 10.2c0 3.6-3.4 4.6-8.4 5.4" /></svg>
          </span>
          <span class="ws-head-meta">
            <span v-if="!hasAgentBadge(sel.kind)" class="ws-meta-kind">{{ kindLabel(sel.kind) }}</span>
            <span v-if="sel.cwd" class="ws-meta-where" :title="displayProjectPath(sel.cwd)">{{ sel.projectName || displayProjectPath(sel.cwd) }}</span>
            <span v-if="isRemoteSel && sel.hostName" class="ws-meta-mac" data-testid="console-detail-mac">
              <DeviceIcon :icon="sel.hostIcon" />{{ sel.hostName }}
            </span>
          </span>
          <div class="ws-head-actions">
            <button
              v-if="!isRemoteSel && canFocusTerminal(sel)"
              class="ws-icon-btn"
              type="button"
              :aria-label="t(sel.desktop ? 'desktop.openSession' : 'agents.focusTerminal')"
              :title="t(sel.desktop ? 'desktop.openSession' : 'agents.focusTerminal')"
              data-testid="console-focus-terminal"
              @click="onFocusTerminal(sel)"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" /><path d="m8 10 3 2-3 2m5 0h3" /></svg>
            </button>
            <button
              class="ws-icon-btn"
              type="button"
              :aria-label="t(viewMode === 'transcript' ? 'console.tx.back' : 'console.tx.open')"
              :title="t(viewMode === 'transcript' ? 'console.tx.back' : 'console.tx.open')"
              :aria-pressed="viewMode === 'transcript'"
              data-testid="console-transcript-toggle"
              @click="viewMode = viewMode === 'transcript' ? 'latest' : 'transcript'"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 6h16M4 12h16M4 18h10" /></svg>
            </button>
            <button
              v-if="closeTarget"
              class="ws-icon-btn"
              type="button"
              :aria-label="closeLabel"
              :title="closeLabel"
              :disabled="closeTarget.closing || supervisionBusy"
              data-testid="console-close-session"
              @click="requestClose(closeTarget)"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="m9 9 6 6m0-6-6 6" /></svg>
            </button>
            <button
              class="ws-icon-btn"
              type="button"
              :aria-label="t('console.header.more')"
              :title="t('console.header.more')"
              aria-haspopup="menu"
              :aria-expanded="!!headMenu"
              data-testid="console-more"
              @click="toggleHeadMenu"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1" /><circle cx="12" cy="12" r="1" /><circle cx="19" cy="12" r="1" /></svg>
            </button>
          </div>
        </header>
        <div v-if="collaboration" class="collab-strip">
          <button
            v-for="link in collaboration.links"
            :key="link.role"
            type="button"
            :title="link.label"
            :disabled="!link.target"
            @click="link.target && gotoAgents(link.target.hostId, link.target.sessionId)"
          >
            <template v-if="link.role === 'parent'">{{ t("console.supervision.parentLink", { title: link.label }) }}</template>
            <template v-else>{{ t("console.tree.supervisor") }} {{ link.label }}</template>
          </button>
          <span v-if="collaboration.placementLabel" class="placement" :title="collaboration.placementLabel">
            <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" /><path d="m8 10 3 2-3 2m5 0h3" /></svg>
            <span>{{ collaboration.placementLabel }}</span>
          </span>
          <span v-if="collaboration.children">{{ t("console.tree.children", collaboration.children) }}</span>
          <button v-if="!isRemoteSel && sel.state !== 'ended' && sel.supervisorSessionId" class="detach" type="button" :disabled="supervisionBusy" @click="detach">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 11l-3 3a4.24 4.24 0 0 0 6 6l3-3m-2-10 3-3a4.24 4.24 0 0 1 6 6l-3 3M7 3v3M3 7h3m11 11v3m1-4h3" /></svg>
            {{ t("console.supervision.detach") }}
          </button>
          <button v-else-if="canAdopt" type="button" :disabled="supervisionBusy" @click="openAdopt">
            {{ t("console.supervision.assign") }}
          </button>
        </div>
        <InboxRowMenu v-if="headMenu" v-bind="headMenu" menu-class="ws-menu" :row-actions="false" @close="headMenu = null">
          <button
            v-if="sel.sessionId"
            class="irm-item"
            type="button"
            role="menuitem"
            :disabled="!!selMarkBlocked"
            :title="selMarkBlocked || undefined"
            data-testid="console-edit-mark"
            @click="onMenuEditMark"
          >
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L3 13V3h10l7.6 7.6a2 2 0 0 1 0 2.8ZM7.5 7.5h.01" /></svg>
            <span>{{ t("sessionMarks.edit") }}</span>
          </button>
          <button v-if="canAdopt" class="irm-item adopt" type="button" role="menuitem" :disabled="supervisionBusy" @click="openAdopt">
            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="9" cy="7" r="4" /><path d="M2 21v-2a7 7 0 0 1 13-3m4-6v8m-4-4h8" /></svg>
            <span>{{ t("console.supervision.adopt") }}</span>
          </button>
          <button v-if="!isRemoteSel && sel.forkReady" class="irm-item" type="button" role="menuitem" data-testid="console-fork" @click="onMenuFork">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 3v6a4 4 0 0 0 4 4h4a4 4 0 0 1 4 4v1M6 3a2 2 0 1 0 0 .01M18 21a2 2 0 1 0 0-.01M6 21v-6" /></svg>
            <span>{{ t("agents.fork") }}</span>
          </button>
          <button v-if="sel.sessionId" class="irm-item" type="button" role="menuitem" data-session-tool="history" @click="onMenuSessionTool('history')">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="SESSION_TOOL_ICONS.history" /></svg>
            <span>{{ t("popup.sessionTools.history") }}</span>
          </button>
          <button v-if="!isRemoteSel && sel.cwd" class="irm-item" type="button" role="menuitem" data-testid="console-todos" @click="onMenuTodos">
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 6l2 2 3-4m4 2h9M3 13l2 2 3-4m4 2h9" /></svg>
            <span>{{ t("agents.openTodos") }}</span>
          </button>
          <template v-if="(!isRemoteSel && sel.cwd) || sel.sessionId">
            <div class="irm-separator" role="separator" />
            <button v-if="!isRemoteSel && sel.cwd" class="irm-item" type="button" role="menuitem" data-session-tool="folder" @click="onMenuSessionTool('folder')">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="SESSION_TOOL_ICONS.folder" /></svg>
              <span>{{ t(`popup.sessionTools.folder.${desktopPlatform}`) }}</span>
            </button>
            <button v-if="!isRemoteSel && sel.cwd" class="irm-item" type="button" role="menuitem" data-session-tool="terminal" @click="onMenuSessionTool('terminal')">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="SESSION_TOOL_ICONS.terminal" /></svg>
              <span>{{ t("popup.sessionTools.terminal") }}</span>
            </button>
            <button v-if="sel.sessionId" class="irm-item" type="button" role="menuitem" data-session-tool="copyId" @click="onMenuSessionTool('copyId')">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="SESSION_TOOL_ICONS.copyId" /></svg>
              <span>{{ t("popup.sessionTools.copyId") }}</span>
            </button>
          </template>
          <template v-if="canSetAway">
            <div class="irm-separator" role="separator" />
            <div class="irm-title">{{ t("console.away.menuLabel") }}</div>
            <button
              v-for="c in selAwayChoices"
              :key="c.setting"
              class="irm-item"
              type="button"
              role="menuitemradio"
              :aria-checked="c.checked"
              :data-setting="c.setting"
              @click="onMenuAway(c.setting)"
            >
              <svg viewBox="0 0 16 16" aria-hidden="true"><path v-if="c.checked" d="M2.5 8.5 6 12 13.5 4.5" /></svg>
              <span>{{ t(`console.away.${c.label}`) }}</span>
            </button>
          </template>
          <template v-if="!isRemoteSel && !sel.desktop && sel.state === 'working'">
            <div class="irm-separator" role="separator" />
            <button class="irm-item danger" type="button" role="menuitem" data-testid="console-mark-idle" @click="onMenuIdle">
              <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M10 9v6m4-6v6" /></svg>
              <span>{{ t("agents.markIdle") }}</span>
            </button>
          </template>
        </InboxRowMenu>

        <AdoptModal v-if="adopting && canAdopt" :target="sel" :candidates="agents" @choose="adopt" @close="adopting = false" />
        <p v-if="supervisionError || inboxError" class="ws-notice warn interact-error" role="alert">{{ supervisionError || inboxError }}</p>
        <div v-if="isRemoteSel && !selHostOnline" class="ws-notice" role="status" data-testid="remote-host-offline-banner">
          <span>{{ t("console.macs.offlineReadOnly", { mac: sel.hostName || sel.hostId }) }}</span>
        </div>
        <div v-if="confirmIdle && sel.state === 'working'" class="ws-notice warn idle-confirm">
          <span>{{ t("agents.markIdleConfirm") }}</span>
          <button class="ws-btn" type="button" @click="confirmIdle = false">{{ t("agents.confirmCancel") }}</button>
          <button class="ws-btn primary" type="button" @click="doForceIdle(sel)">{{ t("agents.confirmOk") }}</button>
        </div>
        <p v-if="focusError" class="ws-notice warn interact-error" role="alert">{{ focusError }}</p>

        <!-- The session waits for an answer (C7): the banner stays over both views of the body. -->
        <div v-if="sel.waitingRequestId" class="ws-wait">
          <span class="ws-wait-icon" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M12 3a6 6 0 0 0-6 6c0 5-2 6-2 7h16c0-1-2-2-2-7a6 6 0 0 0-6-6ZM10 19a2 2 0 0 0 4 0" /></svg></span>
          <span class="ws-wait-main">
            <span class="ws-wait-title">{{ t("console.waitingTitle") }}</span>
            <span v-if="sel.waitingPreview" class="ws-wait-q">{{ sel.waitingPreview }}</span>
          </span>
          <button class="ws-btn primary" type="button" @click="onGoAnswer(sel)">{{ t("console.goAnswer") }}</button>
        </div>

        <div v-else-if="!isRemoteSel && sel.waitingSupervisor && sel.waitingSupervisorRequestId" class="supervisor-wait">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 18l-5 3V7a4 4 0 0 1 4-4h10a4 4 0 0 1 4 4v7a4 4 0 0 1-4 4zM8 9h8m-8 4h5" /></svg>
          <span class="ws-wait-main">
            <span class="ws-wait-title">{{ t("console.supervision.waiting", { name: supervisorName }) }}</span>
            <span v-if="sel.waitingSupervisorPreview" class="ws-wait-q">{{ sel.waitingSupervisorPreview }}</span>
          </span>
          <button class="ws-btn" type="button" :disabled="supervisionBusy" @click="overrideRequest(sel.waitingSupervisorRequestId)">
            {{ t("console.supervision.answer") }}
          </button>
          <button class="ws-btn" type="button" :disabled="supervisionBusy" @click="detach">{{ t("console.supervision.detachAnswer") }}</button>
        </div>

        <div v-if="viewMode === 'latest'" class="ws-body ws-selectable">
          <SupervisorInboxCard v-if="inbox.length" :items="inbox" :busy="supervisionBusy"
            @select-child="selectChild" @override-request="overrideRequest" />
          <WatchPane :frame="frame" :remote="isRemoteSel" :host-id="sel.hostId" />
        </div>
        <TranscriptPane
          v-else
          :key="paneAttempt"
          class="ws-selectable"
          :kind="sel.kind"
          :session-id="sel.sessionId"
          :host-id="sel.hostId"
          :agent-key="sel.agentKey"
          :fetch-remote="isRemoteSel ? fetchRemoteTranscript : undefined"
        />

        <DiffBar v-if="sel.cwd && !isRemoteSel" :project="sel.cwd" :edit-tick="editTick" />

        <InteractSlot :key="recordSelectionKey(sel)"
          :record="sel"
          :submit-bare-enter="submitBareEnter"
          :pending-text="pendingText"
          :pending-count="pendingCount"
          :pending-attachment-count="pendingAttachmentCount"
          :new-task-supported="isRemoteSel ? canStartRemoteTask(selHost) : newTaskSupported"
          :host-online="selHostOnline"
          :saved-send-state="sendStateByKey[recordSelectionKey(sel)]"
          :revoke-disabled="hasUnresolvedSend(recordSelectionKey(sel))"
          :local-send="!isRemoteSel ? onSend.bind(null, sel.sessionId) : undefined"
          :remote-send="isRemoteSel ? onRemoteSend : undefined"
          @clear-remote-review="clearRemotePending"
          @revoke="onRevoke"
          @new-task="(path) => onPlus(path, sel?.hostId)"
          @update:send-state="onSendStateChange"
        />
      </template>

      <div v-else class="ws-place">
        <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" /><path d="m8 10 3 2-3 2m5 0h3" /></svg>
        <template v-if="allAgents.length === 0">
          <h2>{{ t("agents.empty") }}</h2>
          <i18n-t keypath="console.startHint" tag="p">
            <template #icon>
              <svg class="ws-inline-icon" viewBox="0 0 24 24" role="img" :aria-label="t('console.sidebar.newTask')">
                <path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" />
                <path d="M18.4 2.6a1.9 1.9 0 0 1 3 3L12.4 14.6a2 2 0 0 1-.85.5l-2.87.84a.5.5 0 0 1-.62-.62l.84-2.87a2 2 0 0 1 .5-.85Z" />
              </svg>
            </template>
          </i18n-t>
        </template>
        <p v-else>{{ t("console.selectHint") }}</p>
      </div>
    </main>
    <CloseSessionModal v-if="closeConfirmation" :target="closeConfirmation"
      @confirm="closeSession" @cancel="closeConfirmation = null" />
    <Transition name="ntc-sheet-modal" :duration="{ enter: 540, leave: 260 }">
      <div
        v-if="paneMode === 'newtask'"
        class="ntc-sheet-scrim"
        data-testid="nt-sheet-scrim"
        @click="onSheetScrimClick"
      >
        <div
          ref="ntSheetEl"
          class="ntc-sheet"
          :class="{ 'nudge-guard': ntScrimNudge }"
          role="dialog"
          aria-modal="true"
          tabindex="-1"
          :aria-label="t('newTask.sheetTitle')"
          data-testid="nt-sheet"
          @click.stop
        >
          <NewTaskPane
            v-if="ntHost"
            :key="paneAttempt"
            :open-nonce="ntOpenNonce"
            :project="ntProject"
            :todo="ntTodo"
            :locked="ntLocked"
            :require-project-pick="ntRequireProjectPick"
            :host-id="ntHost"
            :hosts="allHosts"
            :todo-counts="todoCounts"
            :sheet-mode="true"
            :track-session-match="true"
            :launch-matched-key="ntLaunchMatchedKey"
            @launch-start="onLaunchStart"
            @launch-tracking="onLaunchTracking"
            @launched="onLaunched"
            @draft-guard-change="(guarded) => { ntScrimGuarded = guarded; }"
            @cancel="closeNewTaskSheet"
          />
          <div v-else class="ws-list-note"><span class="ws-spinner" /></div>
        </div>
      </div>
    </Transition>
    <SessionMarkEditor
      v-if="editingMark"
      :key="`${editorAttempt}:${editingMark.agentKind}:${recordSelectionKey(editingMark)}`"
      v-bind="editingMark"
      @close="editingMark = null"
    />
    <div
      v-if="consoleNotice"
      class="console-toast"
      :data-level="consoleNoticeLevel"
      :role="consoleNoticeLevel === 'warn' ? 'alert' : 'status'"
      data-testid="console-toast"
    >{{ consoleNotice }}</div>
  </div>
</template>

<style scoped>
.supervisor-wait {
  flex: none; display: flex; align-items: center; flex-wrap: wrap; gap: 8px;
  margin: 12px var(--ws-gutter) 6px; padding: 11px 12px; border-radius: var(--ws-radius);
  background: color-mix(in srgb, #7375ef 12%, var(--ws-group));
  color: color-mix(in srgb, #7375ef 65%, var(--text-primary));
}
.supervisor-wait .ws-wait-main { flex: 1 1 140px; }
.supervisor-wait .ws-wait-title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.supervisor-wait svg, .irm-item.adopt svg, .detach svg {
  width: 17px; height: 17px; flex: none; stroke: currentColor; stroke-width: 1.75;
  fill: none; stroke-linecap: round; stroke-linejoin: round;
}
.collab-strip .detach { display: inline-flex; align-items: center; gap: 4px; flex: none; }
.detach svg { width: 13px; height: 13px; }
.collab-strip {
  flex: none;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 var(--ws-gutter) 6px;
  color: var(--text-secondary);
  font-size: 11px;
  white-space: nowrap;
}
.collab-strip button,
.placement span {
  overflow: hidden;
  text-overflow: ellipsis;
}
.collab-strip button,
.placement {
  min-width: 0;
  padding: 3px 6px;
  border: none;
  border-radius: 5px;
  background: var(--ws-hover);
  color: inherit;
  font: inherit;
}
.collab-strip button:enabled { cursor: pointer; }
.collab-strip button:enabled:hover { color: var(--accent); }
.placement {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.placement svg {
  flex: none;
  width: 13px;
  height: 13px;
  stroke: currentColor;
  stroke-width: 1.75;
  fill: none;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.ws-list-note {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  align-items: flex-start;
  justify-content: center;
  margin: 0;
  padding: 22px 16px;
  font-size: 12px;
  color: var(--text-tertiary);
  text-align: center;
}
.ws-pop {
  position: absolute;
  z-index: 20;
  top: calc(var(--ws-heading) - 8px);
  right: 10px;
  width: 236px;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 11px;
  border-radius: 13px;
  border: var(--hairline) solid var(--ws-rule);
  background: var(--surface-overlay);
  box-shadow: 0 6px 24px #0002, 0 1px 4px #0001, inset 0 var(--hairline) #ffffff15;
}
.ws-pop-label {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
}
.ws-pop-select {
  width: 100%;
  height: 28px;
  padding: 0 6px;
  border-radius: 7px;
  border: var(--hairline) solid var(--control-border);
  background: var(--control-bg);
  color: var(--text-primary);
  font-size: 12px;
}
.ws-pop-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.ws-pop-actions button {
  flex: 1 0 auto;
  height: 28px;
  padding: 0 4px;
  border: 0;
  border-radius: 7px;
  background: var(--ws-hover);
  color: var(--text-primary);
  font-size: 11.5px;
  font-weight: 560;
  cursor: pointer;
  white-space: nowrap;
}
.ws-pop-actions button:hover:not(:disabled) {
  background: var(--ws-selected);
}
.ws-pop-actions button:disabled {
  opacity: 0.45;
  cursor: default;
}
.ws-icon-btn.small {
  width: 22px;
  height: 22px;
  padding: 3px;
}
.dt-mark-label {
  --pill-h: 18px;
  --pill-fs: 10.5px;
}
.idle-confirm .ws-btn {
  flex: none;
  height: 26px;
  padding: 0 11px;
  font-size: 12px;
}
.console-toast {
  position: fixed;
  z-index: 110;
  bottom: 24px;
  left: 50%;
  transform: translateX(-50%);
  padding: 8px 14px;
  border-radius: 10px;
  border: var(--hairline) solid var(--ws-rule);
  background: var(--surface-overlay);
  color: var(--text-primary);
  font-size: 12.5px;
  box-shadow: 0 6px 24px rgba(0, 0, 0, 0.22);
  pointer-events: none;
  white-space: nowrap;
}
.console-toast[data-level="warn"] {
  width: max-content;
  max-width: calc(100% - 60px);
  white-space: normal;
  overflow-wrap: anywhere;
  box-shadow: 0 6px 24px rgba(0, 0, 0, 0.22), inset 3px 0 0 var(--accent-orange, #ff9500);
}
</style>
