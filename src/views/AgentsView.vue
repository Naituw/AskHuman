<script setup lang="ts">
// Agent 控制台（spec gui-agent-console）：双栏布局——边栏（项目分组会话 + 最近项目 + ＋）
// + 详情区（Watch 帧 / 交互区插槽）。数据面：daemon 快照订阅（agents-updated）+ 焦点会话
// 详情帧（agent-detail，签名变化才推）。
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { applyTheme } from "../lib/theme";
import { displayProjectPath, isInProject } from "../lib/projectPath";
import { applyLanguage } from "../i18n";
import {
  agentForceIdle,
  awayApply,
  awayCached,
  codexDesktop,
  agentsFocus,
  agentsInit,
  agentsStartSubscription,
  focusAgentTerminal,
  focusRequest,
  interjectAppend,
  openHistoryChannel,
  interjectClear,
  interjectPeek,
  newTaskProjects,
  openTodos,
  openForkTask,
  todosProjects,
} from "../lib/ipc";
import { isFocusableTerminal } from "../lib/terminals";
import { useSessionMarks } from "../lib/useSessionMarks";
import { markBlockOf } from "../lib/sessionMarkHosts";
import { useSessionTitleTimeline } from "../lib/useSessionTitleTimeline";
import DeviceIcon from "../components/DeviceIcon.vue";
import MarkLabelPill from "../components/MarkLabelPill.vue";
import SessionMarkEditor from "../components/SessionMarkEditor.vue";
import TitleHistoryMenu from "../components/TitleHistoryMenu.vue";
import type {
  AgentDetailFrame,
  AgentKind,
  AgentRecord,
  AwaySessionSetting,
  AwaySnapshot,
  ImageAttachment,
  ThemeMode,
} from "../lib/types";
import Sidebar from "./console/Sidebar.vue";
import StatusInd from "./console/StatusInd.vue";
import BrandBadge from "./setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "./setup/brandBadges";
import WatchPane from "./console/WatchPane.vue";
import TranscriptPane from "./console/TranscriptPane.vue";
import DiffBar from "./console/DiffBar.vue";
import InteractSlot from "./console/InteractSlot.vue";
import NewTaskPane from "./console/NewTaskPane.vue";
import AwayBanner from "./console/AwayBanner.vue";
import AwayMenu from "./console/AwayMenu.vue";
import {
  connectDesktopV7,
  extractRemoteAgents,
  recordSelectionKey,
  sessionSelectionKey,
  watchFrameToDetail,
  type AwayResult,
  type ConsoleHost,
  type DesktopV7Client,
  type DesktopV7Event,
  type RemoteTranscriptPage,
} from "../lib/desktopV7";
import { awayMacs, emptyAway, glyphModes, ownMode, sidKey } from "./console/away";
import {
  anchor,
  basename,
  indState,
  stateWeight,
  type ConsoleFilter,
  type ProjectGroup,
  UNKNOWN_PROJECT_KEY,
} from "./console/model";

const { t } = useI18n();

// ===== 数据 =====
const agents = ref<AgentRecord[]>([]);
const remoteHosts = ref<ConsoleHost[]>([]);
const localHostName = ref("");
const localHostIcon = ref<string | null>(null);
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
      recentProjects: [],
      agents: [],
    },
    ...remoteHosts.value,
  ];
});
const remoteAgents = computed<AgentRecord[]>(() =>
  remoteHosts.value.flatMap((h) => extractRemoteAgents(h)),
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
// 每秒重算一次相对时间与累计时长（与数据推送解耦）。
const nowMs = ref(Date.now());
const newTaskSupported = ref(false);
const submitBareEnter = ref(false);

// Desktop IPC v7 control stream (multi-Mac Console, Watch, Transcript, Interject, Away).
let v7Client: DesktopV7Client | null = null;
let v7Off: (() => void) | null = null;
let v7ReconnectTimer: number | null = null;
let v7ReconnectAttempt = 0;
let unmounted = false;
let focusGeneration = 0;
const transcriptWaiters = new Map<string, (page: RemoteTranscriptPage) => void>();
const interjectWaiters = new Map<string, (result: { ok: boolean; error?: string; body?: Record<string, unknown> }) => void>();
const awayWaiters = new Map<string, (results: Record<string, AwayResult>) => void>();
const draftsByKey = ref<Record<string, string>>({});
let pendingRemoteSend: { key: string; sig: string; opId: string; files: string[] } | null = null;

function onDraftChange(key: string, text: string): void {
  if (!text) {
    if (key in draftsByKey.value) {
      const next = { ...draftsByKey.value };
      delete next[key];
      draftsByKey.value = next;
    }
  } else if (draftsByKey.value[key] !== text) {
    draftsByKey.value = { ...draftsByKey.value, [key]: text };
  }
}

// ===== Away mode (docs/specs/special-replies.md D25) =====
// The picture arrives with every snapshot frame (`away-updated`); the cached value covers the time
// before the first frame.
const away = ref<AwaySnapshot>(emptyAway());
const awayGlyphs = computed(() => glyphModes(away.value));
const selOwnMode = computed(() => (sel.value && !isRemoteSel.value ? ownMode(away.value, sel.value.sessionId) : null));
const crossAwayScope = ref<string>("allOnline");
const crossAwayBusy = ref(false);
const crossAwayNote = ref("");
const crossAwayMenuOpen = ref(false);
let awayMutationGen = 0;
// The other paired Macs that are in away mode, offline ones included (they keep their switch).
const awayMacList = computed(() => awayMacs(remoteHosts.value));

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
    if (mode === "off") await onAwayEnd();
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
    mode === "off" ? { op: "end" } : { op: "setGlobal", mode, note: null };
  crossAwayBusy.value = true;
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
    if (gen !== awayMutationGen) return;
    // Ending everywhere only speaks up when a Mac did not apply it; the banner lists the Macs that
    // are still away, so a note about them would say it twice.
    const failedSome = Object.values(results).some((res) => res.status === "failed");
    crossAwayNote.value =
      scopeId === "allAway" && !failedSome ? "" : formatAwayResults(results, scopeId === "allAway");
    const localRes = results.local;
    if (localRes?.status === "applied" && localRes.state && typeof localRes.state === "object") {
      away.value = localRes.state as AwaySnapshot;
    }
  } catch (err) {
    if (gen === awayMutationGen) crossAwayNote.value = String(err);
  } finally {
    if (gen === awayMutationGen) crossAwayBusy.value = false;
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

// ===== 过滤（C6）=====
const FILTERS: ConsoleFilter[] = ["all", "working", "idle"];
const filter = ref<ConsoleFilter>("all");

function passFilter(a: AgentRecord): boolean {
  if (filter.value === "all") return true;
  if (filter.value === "working") return a.state === "working";
  return a.state === "idle";
}

// ===== 边栏分组（R3）=====
const groups = computed<ProjectGroup[]>(() => {
  const map = new Map<string, { group: ProjectGroup; items: AgentRecord[] }>();
  const source = allAgents.value.filter((a) => {
    const h = a.hostId ?? "local";
    if (hostFilter.value !== "all" && h !== hostFilter.value) return false;
    return passFilter(a);
  });
  for (const a of source) {
    const hostId = a.hostId ?? "local";
    const rawKey = a.cwd || UNKNOWN_PROJECT_KEY;
    const groupKey = hostId === "local" ? displayProjectPath(rawKey) : `${hostId}::${rawKey}`;
    let entry = map.get(groupKey);
    if (!entry) {
      const remoteHost = hostId === "local" ? undefined : hostById.value.get(hostId);
      entry = {
        group: {
          key: groupKey,
          label:
            rawKey === UNKNOWN_PROJECT_KEY
              ? t("agents.unknownProject")
              : a.projectName || basename(rawKey),
          path: rawKey === UNKNOWN_PROJECT_KEY ? "" : rawKey,
          items: [],
          hostId,
          hostName:
            hostId === "local"
              ? hasRemoteHosts.value
                ? t("console.macs.thisMac")
                : undefined
              : remoteHost?.hostName || a.hostName || hostId,
          hostIcon:
            hostId === "local"
              ? localHostIcon.value
              : remoteHost?.hostIcon ?? a.hostIcon ?? null,
          online: hostId === "local" ? true : remoteHost?.online ?? false,
          hostStatus: hostId === "local" ? "online" : remoteHost ? hostStatusOf(remoteHost) : "offline",
        },
        items: [],
      };
      map.set(groupKey, entry);
    }
    entry.items.push(a);
  }
  const result: ProjectGroup[] = [];
  for (const { group, items } of map.values()) {
    items.sort((x, y) => {
      const w = stateWeight(x) - stateWeight(y);
      return w !== 0 ? w : anchor(y) - anchor(x);
    });
    group.items = items;
    result.push(group);
  }
  // Group by Mac (local first, then remote hosts in order) and within each Mac by most recent activity; unknown projects last.
  result.sort((x, y) => {
    const xLocal = !x.hostId || x.hostId === "local";
    const yLocal = !y.hostId || y.hostId === "local";
    if (xLocal !== yLocal) return xLocal ? -1 : 1;
    if ((x.hostId ?? "local") !== (y.hostId ?? "local")) {
      return (x.hostName ?? x.hostId ?? "").localeCompare(y.hostName ?? y.hostId ?? "");
    }
    const xu = x.path === "";
    const yu = y.path === "";
    if (xu !== yu) return xu ? 1 : -1;
    return anchor(y.items[0]) - anchor(x.items[0]);
  });
  return result;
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

// 项目待办数徽标。
const todoCounts = ref<Record<string, number>>({});

async function loadSidebarExtras(): Promise<void> {
  try {
    const projects = await newTaskProjects();
    recentAll.value = projects
      .filter((p) => p.source === "workspace")
      .map((p) => ({ path: p.path, label: p.label }));
  } catch {
    recentAll.value = [];
  }
  try {
    const infos = await todosProjects();
    const counts: Record<string, number> = {};
    for (const info of infos) {
      if (info.count > 0) counts[displayProjectPath(info.key)] = info.count;
    }
    todoCounts.value = counts;
  } catch {
    todoCounts.value = {};
  }
}

// ===== 选中与焦点订阅（C8）=====
const selectedId = ref<string | null>(null);
const sel = computed<AgentRecord | null>(
  () => allAgents.value.find((a) => recordSelectionKey(a) === selectedId.value) ?? null
);
const isRemoteSel = computed(() => !!sel.value?.hostId && sel.value.hostId !== "local");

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
function onEditSelectedMark(event: MouseEvent): void {
  if (!sel.value) return;
  const box = (event.currentTarget as HTMLElement).getBoundingClientRect();
  onEditMark(sel.value, { x: box.right - 340, y: box.bottom + 6 });
}
// The titles the selected session has had; another Mac's session has none here (docs/specs/session-title-sync.md §7.4).
const selTitles = useSessionTitleTimeline({
  agentKind: () => sel.value?.kind,
  sessionId: () => sel.value?.sessionId,
  title: () => sel.value?.title,
  enabled: () => !!sel.value && !isRemoteSel.value,
}).periods;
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
// 收到当前帧的时刻（累计时长本地走秒的基准）。
const frameAtMs = ref(0);

/** 详情正文视图：最近动态（默认）/ 完整会话（C14）；切换会话自动回默认。 */
const viewMode = ref<"latest" | "transcript">("latest");

/** diff 状态条刷新信号（C16：帧含编辑步时前沿节流 2s 后递增）。 */
const editTick = ref(0);
let lastDiffBumpMs = 0;

function selectSession(id: string): void {
  paneMode.value = "detail";
  if (selectedId.value === id) return;
  selectedId.value = id;
  confirmIdle.value = false;
  viewMode.value = "latest";
}

let activeRemoteFocus: { hostId: string; agentKey: string; generation: number } | null = null;
watch(selectedId, (key) => {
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
  void refreshPending();
});

watch(selHostOnline, (online, wasOnline) => {
  if (!online || wasOnline || !isRemoteSel.value || !sel.value || !v7Client) return;
  const current = sel.value;
  const hostId = current.hostId!;
  const agentKey = current.agentKey || `${current.kind}:${current.sessionId}`;
  const gen = ++focusGeneration;
  frame.value = null;
  activeRemoteFocus = { hostId, agentKey, generation: gen };
  v7Client
    .send({
      op: "consoleFocus",
      targetHost: hostId,
      agentKey,
      generation: gen,
    })
    .catch(() => {});
  void refreshPending();
});

/** 键盘 ↑↓ 导航的可见会话平铺序（分组渲染序）。 */
const flatVisible = computed<string[]>(() =>
  groups.value.flatMap((g) => g.items.map((a) => recordSelectionKey(a)))
);

function navigate(delta: number): void {
  const list = flatVisible.value;
  if (list.length === 0) return;
  const idx = list.indexOf(selectedId.value ?? "");
  const next = idx < 0 ? 0 : Math.min(list.length - 1, Math.max(0, idx + delta));
  selectSession(list[next]);
}

function onKeydown(e: KeyboardEvent): void {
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

const detailState = computed(() => (sel.value ? indState(sel.value) : "ended"));

function stateLabel(): string {
  const s = detailState.value;
  if (s === "waiting") return t("console.waitingTitle");
  return t(`agents.state.${s === "ended" ? "ended" : s}`);
}

/** 累计有效工作时长：帧值（回退快照值）为基准，工作中时本地走秒（帧签名不含时长）。 */
const elapsedSecs = computed<number | null>(() => {
  const base = frame.value?.activeElapsedSecs ?? sel.value?.activeElapsedSecs ?? null;
  if (base === null || base === undefined) return null;
  const working = sel.value?.state === "working";
  if (!working || frameAtMs.value === 0) return base;
  return base + Math.max(0, Math.floor((nowMs.value - frameAtMs.value) / 1000));
});

function fmtDuration(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (h > 0) return t("console.durationHM", { h, m });
  if (m > 0) return t("console.durationM", { m });
  return t("console.durationS", { s: secs });
}

// macOS focus requires a live pid; Windows Terminal focus requires a registered launch UUID.
const focusError = ref("");
watch(() => sel.value?.sessionId, () => { focusError.value = ""; });
function canFocusTerminal(a: AgentRecord): boolean {
  return !!a.desktop || (
    (!!a.pid || !!a.launchId) &&
    a.state !== "ended" &&
    isFocusableTerminal(a.terminal)
  );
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

async function refreshPending(): Promise<void> {
  const current = sel.value;
  const key = selectedId.value;
  if (!key || !current) {
    pendingText.value = "";
    pendingCount.value = 0;
    pendingAttachmentCount.value = 0;
    return;
  }
  if (current.hostId && current.hostId !== "local") {
    pendingText.value = "";
    pendingCount.value = 0;
    pendingAttachmentCount.value = 0;
    if (!v7Client || !hostById.value.get(current.hostId)?.online) return;
    const opId = crypto.randomUUID();
    const agentKey = current.agentKey || `${current.kind}:${current.sessionId}`;
    try {
      const res = await new Promise<{ ok: boolean; body?: Record<string, unknown> }>((resolve, reject) => {
        const timer = window.setTimeout(() => {
          interjectWaiters.delete(opId);
          reject(new Error("timeout"));
        }, 10_000);
        interjectWaiters.set(opId, (r) => {
          window.clearTimeout(timer);
          resolve(r);
        });
        v7Client!
          .send({
            op: "consoleInterject",
            targetHost: current.hostId,
            agentKey,
            opId,
            operation: { kind: "query" },
          })
          .catch((err) => {
            window.clearTimeout(timer);
            interjectWaiters.delete(opId);
            reject(err);
          });
      });
      if (selectedId.value === key && res.body) {
        const items = Array.isArray(res.body.items) ? (res.body.items as Array<{ text?: string; attachments?: number }>) : [];
        pendingCount.value =
          typeof res.body.pending === "number"
            ? res.body.pending
            : typeof res.body.count === "number"
            ? res.body.count
            : items.length;
        pendingText.value = typeof res.body.text === "string" ? res.body.text : items.map((i) => i.text || "").filter(Boolean).join("\n");
        pendingAttachmentCount.value = items.reduce((sum, i) => sum + (i.attachments ?? 0), 0);
      }
    } catch {
      /* Remote unreachable; keep empty */
    }
    return;
  }
  try {
    const pending = await interjectPeek(current.sessionId);
    if (selectedId.value === key) {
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

async function onRemoteSend(
  text: string,
  filePaths: string[],
  pastedImages: ImageAttachment[],
): Promise<{ ok: boolean; error?: string }> {
  const a = sel.value;
  if (!a || !a.hostId || a.hostId === "local" || !v7Client) {
    return { ok: false, error: "Remote host unavailable" };
  }
  const key = recordSelectionKey(a);
  const agentKey = a.agentKey || `${a.kind}:${a.sessionId}`;
  const sig = JSON.stringify({
    text,
    filePaths,
    images: pastedImages.map((img) => `${img.filename ?? ""}:${img.data.length}`),
  });
  let files: string[];
  let opId: string;
  if (pendingRemoteSend && pendingRemoteSend.key === key && pendingRemoteSend.sig === sig) {
    files = pendingRemoteSend.files;
    opId = pendingRemoteSend.opId;
  } else {
    files =
      filePaths.length || pastedImages.length
        ? await v7Client.uploadFiles(a.hostId, { agentKey }, filePaths, pastedImages)
        : [];
    opId = crypto.randomUUID();
    pendingRemoteSend = { key, sig, opId, files };
  }
  const result = await new Promise<{ ok: boolean; error?: string }>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      interjectWaiters.delete(opId);
      reject(new Error("Interject acknowledgement timed out"));
    }, 15_000);
    interjectWaiters.set(opId, (r) => {
      window.clearTimeout(timer);
      resolve(r);
    });
    v7Client!
      .send({
        op: "consoleInterject",
        targetHost: a.hostId,
        agentKey,
        opId,
        operation: { kind: "append", text, files },
      })
      .catch((err) => {
        window.clearTimeout(timer);
        interjectWaiters.delete(opId);
        reject(err);
      });
  });
  pendingRemoteSend = null;
  if (result.ok) {
    onDraftChange(key, "");
    window.setTimeout(() => void refreshPending(), 200);
  }
  return result;
}

// 快照里选中会话的 pendingInterject 变化 → 重新取气泡内容。
watch(
  () => sel.value?.pendingInterject ?? false,
  () => {
    void refreshPending();
  }
);

async function onSend(
  text: string,
  filePaths: string[],
  pastedImages: ImageAttachment[],
): Promise<void> {
  const a = sel.value;
  if (!a) return;
  try {
    await interjectAppend(a.sessionId, text, filePaths, pastedImages);
  } catch (err) {
    console.warn("interject append failed", err);
  }
  // daemon 广播快照会触发 refreshPending；这里再直接刷一次兜底（广播先于落队列极罕见）。
  window.setTimeout(() => void refreshPending(), 200);
}

async function onRevoke(): Promise<void> {
  const a = sel.value;
  if (!a) return;
  if (a.hostId && a.hostId !== "local" && v7Client) {
    const agentKey = a.agentKey || `${a.kind}:${a.sessionId}`;
    const opId = crypto.randomUUID();
    try {
      await v7Client.send({
        op: "consoleInterject",
        targetHost: a.hostId,
        agentKey,
        opId,
        operation: { kind: "clear" },
      });
    } catch (err) {
      console.warn("remote interject revoke failed", err);
    }
    window.setTimeout(() => void refreshPending(), 200);
    return;
  }
  try {
    await interjectClear(a.sessionId);
  } catch (err) {
    console.warn("interject revoke failed", err);
  }
  window.setTimeout(() => void refreshPending(), 200);
}

// ===== 「＋」新建任务（C4：内嵌右栏，项目锁定）=====
/** 右栏面板：会话详情 / 内嵌新建任务表单。 */
const paneMode = ref<"detail" | "newtask">("detail");
const ntProject = ref("");
const ntHost = ref<string>("local");
/** 启动成功后 best-effort 自动选中新会话：按 host + (agentKey | cwd + 启动时间) 匹配。 */
let pendingLaunch: { hostId: string; path: string; agentKey?: string | null; opId?: string | null; sinceSecs: number } | null = null;

function onPlus(projectPath: string, hostId?: string): void {
  ntProject.value = projectPath;
  ntHost.value = hostId || "local";
  paneMode.value = "newtask";
}

function onLaunched(targetHost?: string, agentKey?: string | null, launchOpId?: string | null): void {
  pendingLaunch = {
    hostId: targetHost || ntHost.value || "local",
    path: displayProjectPath(ntProject.value),
    agentKey: agentKey ?? null,
    opId: launchOpId ?? null,
    sinceSecs: Math.floor(Date.now() / 1000),
  };
  paneMode.value = "detail";
  trySelectLaunched();
}

/** 快照更新时消费 pendingLaunch：命中即选中新会话并清除。 */
function trySelectLaunched(): void {
  const p = pendingLaunch;
  if (!p) return;
  const now = Math.floor(Date.now() / 1000);
  if (now - p.sinceSecs > 180) {
    pendingLaunch = null;
    return;
  }
  if (p.agentKey) {
    const exact = allAgents.value.find(
      (a) =>
        (a.hostId ?? "local") === p.hostId &&
        (a.agentKey === p.agentKey || `${a.kind}:${a.sessionId}` === p.agentKey),
    );
    if (exact) {
      pendingLaunch = null;
      selectSession(recordSelectionKey(exact));
    }
    // Wait for the exact agentKey rather than selecting an unrelated session in the same project.
    return;
  }
  if (p.hostId !== "local" && p.opId && now - p.sinceSecs < 15) {
    return;
  }
  const candidates = allAgents.value.filter(
    (a) =>
      (a.hostId ?? "local") === p.hostId &&
      a.startedAt >= p.sinceSecs - 5 &&
      !!a.cwd &&
      isInProject(displayProjectPath(a.cwd), p.path)
  );
  if (candidates.length === 0) return;
  candidates.sort((x, y) => y.startedAt - x.startedAt);
  pendingLaunch = null;
  selectSession(recordSelectionKey(candidates[0]));
}

// ===== 生命周期 =====
const isLoading = computed(() => !loaded.value);
const isEmpty = computed(
  () => allAgents.value.length === 0 && recent.value.length === 0 && remoteHosts.value.length === 0
);

let unlistenAgents: UnlistenFn | null = null;
let unlistenAway: UnlistenFn | null = null;
let unlistenDetail: UnlistenFn | null = null;
let unlistenSettings: UnlistenFn | null = null;
let unlistenGoto: UnlistenFn | null = null;
let ticker: number | undefined;
// URL 预选（open_agents(session) 寻址，R4）：首帧快照到达后生效。
let pendingSelect: { session: string; targetHost?: string | null } | null = null;

function handleDesktopV7Event(ev: DesktopV7Event): void {
  switch (ev.event) {
    case "consoleState": {
      const local = ev.hosts.find((h) => h.hostId === "local");
      if (local?.hostName) localHostName.value = local.hostName;
      if (local?.hostIcon !== undefined) localHostIcon.value = local.hostIcon ?? null;
      remoteHosts.value = ev.hosts.filter((h) => h.hostId !== "local");
      loaded.value = true;
      if (hostFilter.value !== "all" && hostFilter.value !== "local" && !remoteHosts.value.some((h) => h.hostId === hostFilter.value)) {
        hostFilter.value = "all";
      }
      trySelectLaunched();
      if (pendingSelect) {
        const key = sessionSelectionKey(pendingSelect.targetHost ?? "local", pendingSelect.session);
        if (allAgents.value.some((a) => recordSelectionKey(a) === key)) {
          selectSession(key);
          pendingSelect = null;
        }
      } else if (!selectedId.value && allAgents.value.length > 0) {
        const sorted = [...allAgents.value].sort(
          (x, y) => stateWeight(x) - stateWeight(y) || anchor(y) - anchor(x),
        );
        selectSession(recordSelectionKey(sorted[0]));
      }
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
        frameAtMs.value = Date.now();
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
        interjectWaiters.delete(ev.opId);
        const status = typeof ev.body.status === "string" ? ev.body.status : "ok";
        const ok = status === "queued" || status === "delivered" || status === "ok";
        waiter({
          ok,
          error: typeof ev.body.reason === "string" ? ev.body.reason : ok ? undefined : status,
          body: ev.body,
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
        interjectWaiters.delete(ev.opId);
        iw({ ok: false, error: ev.error });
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
  const client = await connectDesktopV7();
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
  client.send({ op: "consoleSubscribeV7" }).catch(() => {});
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

function scheduleV7Reconnect(): void {
  if (unmounted || v7ReconnectTimer !== null) return;
  const delay = Math.min(5000, 1000 * Math.pow(2, v7ReconnectAttempt));
  v7ReconnectAttempt = Math.min(v7ReconnectAttempt + 1, 3);
  v7ReconnectTimer = window.setTimeout(() => {
    v7ReconnectTimer = null;
    void connectV7();
  }, delay);
}

onMounted(async () => {
  const params = new URLSearchParams(window.location.search);
  const urlSession = params.get("session");
  const urlHost = params.get("targetHost");
  if (urlSession) pendingSelect = { session: urlSession, targetHost: urlHost };
  if (urlHost && urlHost !== "local") hostFilter.value = urlHost;

  // 先注册监听，再触发后端订阅：daemon 一连上就推首帧立即快照，监听必须先就绪才不丢帧。
  unlistenAgents = await listen<AgentRecord[]>("agents-updated", (e) => {
    agents.value = Array.isArray(e.payload) ? e.payload : [];
    loaded.value = true;
    trySelectLaunched();
    // 预选（URL / goto 事件）或默认选中最近活动的会话。
    if (pendingSelect) {
      const key = sessionSelectionKey(pendingSelect.targetHost ?? "local", pendingSelect.session);
      if (allAgents.value.some((a) => recordSelectionKey(a) === key)) {
        selectSession(key);
        pendingSelect = null;
      }
    } else if (!selectedId.value && allAgents.value.length > 0) {
      const sorted = [...allAgents.value].sort(
        (x, y) => stateWeight(x) - stateWeight(y) || anchor(y) - anchor(x)
      );
      selectSession(recordSelectionKey(sorted[0]));
    }
  });
  unlistenAway = await listen<AwaySnapshot>("away-updated", (e) => {
    away.value = e.payload ?? emptyAway();
  });
  awayCached()
    .then((snapshot) => {
      away.value = snapshot ?? emptyAway();
    })
    .catch(() => {});
  unlistenDetail = await listen<AgentDetailFrame>("agent-detail", (e) => {
    if (!isRemoteSel.value && e.payload?.sessionId === sel.value?.sessionId) {
      frame.value = e.payload;
      frameAtMs.value = Date.now();
      // C16：帧含「编辑/写入」步 → 触发 diff 状态条刷新（2s 前沿节流）。
      if (e.payload.steps?.some((s) => s.kind === "write")) {
        const now = Date.now();
        if (now - lastDiffBumpMs > 2000) {
          lastDiffBumpMs = now;
          editTick.value += 1;
        }
      }
    }
  });
  unlistenGoto = await listen<{ session?: string | null; targetHost?: string | null }>("agents-goto", (e) => {
    const session = e.payload?.session;
    const targetHost = e.payload?.targetHost;
    if (targetHost && targetHost !== "local") hostFilter.value = targetHost;
    if (!session) return;
    const key = sessionSelectionKey(targetHost ?? "local", session);
    if (allAgents.value.some((a) => recordSelectionKey(a) === key)) {
      selectSession(key);
    } else {
      pendingSelect = { session, targetHost };
    }
  });
  try {
    const init = await agentsInit();
    applyTheme(init.theme);
    applyLanguage(init.lang);
    newTaskSupported.value = init.newTaskSupported;
    submitBareEnter.value = init.popupSubmitKey === "enter";
  } catch {
    /* 读取失败：保持兜底外观 */
  }
  unlistenSettings = await listen<{ theme?: ThemeMode; language?: string }>(
    "settings-updated",
    (e) => {
      if (typeof e.payload.theme === "string") applyTheme(e.payload.theme);
      if (typeof e.payload.language === "string") applyLanguage(e.payload.language);
    }
  );
  // 监听已就绪，启动到 daemon 的快照订阅。
  try {
    await agentsStartSubscription();
  } catch {
    /* 订阅启动失败：窗口停留在 Loading，由后端重连逻辑兜底 */
  }
  await connectV7();
  void loadSidebarExtras();
  window.addEventListener("keydown", onKeydown);
  ticker = window.setInterval(() => {
    nowMs.value = Date.now();
  }, 1000);
});

onBeforeUnmount(() => {
  unmounted = true;
  if (v7ReconnectTimer !== null) {
    window.clearTimeout(v7ReconnectTimer);
    v7ReconnectTimer = null;
  }
  unlistenAgents?.();
  unlistenAway?.();
  unlistenDetail?.();
  unlistenSettings?.();
  unlistenGoto?.();
  v7Off?.();
  v7Client?.close();
  v7Client = null;
  window.removeEventListener("keydown", onKeydown);
  if (ticker) window.clearInterval(ticker);
  agentsFocus(null).catch(() => {});
});
</script>

<template>
  <div class="console">
    <header class="con-header" data-tauri-drag-region>
      <span class="con-title" data-tauri-drag-region>{{ t("agents.title") }}</span>
      <div v-if="!isLoading && !isEmpty" class="seg" role="tablist">
        <button
          v-for="f in FILTERS"
          :key="f"
          class="seg-btn"
          :class="{ active: filter === f }"
          role="tab"
          :aria-selected="filter === f"
          @click="filter = f"
        >
          {{ t(`console.filter.${f}`) }}
        </button>
      </div>
      <div v-if="hasRemoteHosts" class="seg host-seg" role="tablist" data-testid="console-host-filter">
        <button
          class="seg-btn"
          :class="{ active: hostFilter === 'all' }"
          role="tab"
          :aria-selected="hostFilter === 'all'"
          data-host-tab="all"
          @click="hostFilter = 'all'"
        >
          {{ t("console.macs.all") }}
        </button>
        <button
          class="seg-btn host-tab"
          :class="{ active: hostFilter === 'local' }"
          role="tab"
          :aria-selected="hostFilter === 'local'"
          data-host-tab="local"
          @click="hostFilter = 'local'"
        >
          <DeviceIcon :icon="localHostIcon" fallback="imac" class="host-tab-icon" />
          {{ t("console.macs.thisMac") }}
        </button>
        <button
          v-for="host in remoteHosts"
          :key="host.hostId"
          class="seg-btn host-tab"
          :class="{ active: hostFilter === host.hostId }"
          role="tab"
          :aria-selected="hostFilter === host.hostId"
          :data-host-tab="host.hostId"
          :data-host-status="hostStatusOf(host)"
          :title="hostStatusOf(host) === 'paused' ? t('console.macs.receivePaused') : hostStatusOf(host) === 'offline' ? t('console.macs.offline') : hostStatusOf(host) === 'disconnected' ? t('console.macs.brokerDisconnected') : host.hostName"
          @click="hostFilter = host.hostId"
        >
          <span class="host-dot" :data-host-status="hostStatusOf(host)" />
          <DeviceIcon :icon="host.hostIcon" fallback="imac" class="host-tab-icon" />
          {{ host.hostName || host.hostId }}
        </button>
      </div>
      <span class="spacer" data-tauri-drag-region />
      <div v-if="hasRemoteHosts" class="cross-away-wrap">
        <button
          type="button"
          class="cross-away-btn"
          data-testid="cross-away-trigger"
          :disabled="crossAwayBusy"
          @click="crossAwayMenuOpen = !crossAwayMenuOpen"
        >
          {{ t("console.away.scopeLabel") }}
        </button>
        <div v-if="crossAwayMenuOpen" class="cross-away-pop" data-testid="cross-away-menu">
          <select v-model="crossAwayScope" class="cross-away-select" data-testid="cross-away-scope">
            <option value="allOnline">{{ t("console.away.scopeAllOnline") }}</option>
            <option value="local">{{ t("console.away.scopeLocal") }}</option>
            <option v-for="host in remoteHosts" :key="host.hostId" :value="host.hostId">
              {{ host.hostName || host.hostId }}{{ host.online ? "" : ` (${t("console.macs.offline")})` }}
            </option>
          </select>
          <div class="cross-away-actions">
            <button type="button" data-away-action="away" @click="applyCrossMacAway('away')">{{ t("console.away.modeAway") }}</button>
            <button type="button" data-away-action="mute" @click="applyCrossMacAway('mute')">{{ t("console.away.modeMute") }}</button>
            <button type="button" data-away-action="off" @click="applyCrossMacAway('off')">{{ t("console.away.modeOff") }}</button>
          </div>
        </div>
      </div>
    </header>

    <div v-if="isLoading" class="empty">
      <span class="spinner" />
      <p class="empty-hint">{{ t("agents.loading") }}</p>
    </div>

    <div v-else-if="isEmpty" class="empty">
      <p class="empty-title">{{ t("agents.empty") }}</p>
      <p class="empty-hint">{{ t("agents.emptyHint") }}</p>
    </div>

    <template v-else>
    <AwayBanner
      v-if="away.global || awayMacList.length > 0"
      :global="away.global ?? null"
      :macs="awayMacList"
      :waiting="away.escalatedWaiting"
      :now-ms="nowMs"
      :mixed-note="crossAwayNote"
      @view-record="onAwayRecord"
      @end="onAwayEnd"
    />
    <div v-else-if="crossAwayNote" class="remote-status-bar" role="status" data-testid="cross-away-note">
      <span>{{ crossAwayNote }}</span>
      <button type="button" class="icon-btn" @click="crossAwayNote = ''">×</button>
    </div>
    <div class="con-body">
      <Sidebar
        :groups="groups"
        :recent="recent"
        :selected-id="selectedId"
        :new-task-supported="newTaskSupported"
        :todo-counts="todoCounts"
        :now-ms="nowMs"
        :away-modes="awayGlyphs"
        :remote-hosts="remoteHosts"
        :show-host-headers="hasRemoteHosts"
        @select="selectSession"
        @plus="onPlus"
        @todos="onOpenTodosPath"
        @edit-mark="onEditMark"
      />
      <SessionMarkEditor v-if="editingMark" v-bind="editingMark" @close="editingMark = null" />

      <main class="detail">
        <NewTaskPane
          v-if="paneMode === 'newtask'"
          :project="ntProject"
          :host-id="ntHost"
          :hosts="allHosts"
          @launched="onLaunched"
          @close="paneMode = 'detail'"
        />
        <template v-else-if="sel">
          <div class="dt-head">
            <div class="dt-title-row">
              <BrandBadge :id="resolveAgentBadgeId(sel.kind)" size="detail" class="dt-agent-badge" :mark="selMark" />
              <span v-if="isRemoteSel && sel.hostName" class="kind-badge mac-badge" data-testid="console-detail-mac"><DeviceIcon :icon="sel.hostIcon" fallback="imac" class="host-tab-icon" />{{ sel.hostName }}</span>
              <span class="kind-badge">{{ kindLabel(sel.kind) }}</span>
              <span class="dt-title">{{ sel.title || t("agents.untitled") }}</span>
              <MarkLabelPill :mark="selMark" class="dt-mark-label" />
              <TitleHistoryMenu
                v-if="selTitles.length >= 2 && sel.sessionId"
                :periods="selTitles"
                :agent-kind="sel.kind"
                :session-id="sel.sessionId"
                align="start"
              />
              <span class="spacer" />
              <button
                v-if="sel.sessionId"
                class="icon-btn"
                :title="selMarkBlocked || t('sessionMarks.edit')"
                :aria-label="t('sessionMarks.edit')"
                :disabled="!!selMarkBlocked"
                data-testid="console-edit-mark"
                @click="onEditSelectedMark"
              >
                <svg viewBox="0 0 16 16"><path d="M10.8 2.8 13.2 5.2 5.6 12.8H3.2v-2.4l7.6-7.6ZM9.2 4.4l2.4 2.4" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>
              </button>
              <button
                v-if="!isRemoteSel && sel.forkReady"
                class="icon-btn"
                :title="t('agents.fork')"
                :aria-label="t('agents.fork')"
                @click="onFork(sel)"
              >
                <svg viewBox="0 0 16 16"><path d="M4 3 V6.2 C4 8 5.5 9 7.2 9 H9.5 M8 4 L11 7 L8 10 M4 6.5 V13" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>
              </button>
              <button
                v-if="!isRemoteSel && canFocusTerminal(sel)"
                class="icon-btn"
                :title="t(sel.desktop ? 'desktop.openSession' : 'agents.focusTerminal')"
                :aria-label="t(sel.desktop ? 'desktop.openSession' : 'agents.focusTerminal')"
                @click="onFocusTerminal(sel)"
              >
                <svg viewBox="0 0 16 16"><rect x="1.5" y="2.5" width="13" height="11" rx="2" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M4 6 L6.5 8 L4 10" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/><path d="M8 10.2 H11.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
              </button>
              <button
                v-if="!isRemoteSel && sel.cwd"
                class="icon-btn"
                :title="t('agents.openTodos')"
                :aria-label="t('agents.openTodos')"
                @click="onOpenTodos(sel)"
              >
                <svg viewBox="0 0 16 16"><rect x="2" y="2.5" width="12" height="11" rx="2" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M4.6 6 L6 7.4 L8.2 5" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.8 6.6 H11.6 M4.8 10.4 H11.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
              </button>
              <button
                v-if="!isRemoteSel && !sel.desktop && sel.state === 'working'"
                class="icon-btn warn"
                :title="t('agents.markIdle')"
                :aria-label="t('agents.markIdle')"
                @click="confirmIdle = true"
              >
                <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="1.3"/><path d="M6 5.6 V10.4 M10 5.6 V10.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
              </button>
            </div>
            <div class="dt-meta">
              <StatusInd v-if="detailState !== 'ended'" :state="detailState" />
              <span class="dt-state" :class="detailState">{{ stateLabel() }}</span>
              <span v-if="elapsedSecs !== null && elapsedSecs >= 60" class="dt-elapsed">
                · {{ t("console.elapsed", { t: fmtDuration(elapsedSecs) }) }}
              </span>
              <span v-if="sel.forkedFromSessionId" class="dt-elapsed">
                · {{ t("agents.forkedFrom", { id: forkParentLabel(sel) }) }}
              </span>
              <AwayMenu
                v-if="!isRemoteSel && sel.state !== 'ended'"
                :own="selOwnMode"
                :global-on="!!away.global"
                @set="onAwaySet"
              />
              <span class="spacer" />
              <span v-if="sel.cwd" class="dt-path" :title="displayProjectPath(sel.cwd)">{{ sel.projectName || displayProjectPath(sel.cwd) }}</span>
            </div>
            <div v-if="isRemoteSel && !selHostOnline" class="remote-status-bar" role="status" data-testid="remote-host-offline-banner">
              {{ t("console.macs.offlineReadOnly", { mac: sel.hostName || sel.hostId }) }}
            </div>
            <div v-if="confirmIdle && sel.state === 'working'" class="idle-confirm">
              <span>{{ t("agents.markIdleConfirm") }}</span>
              <span class="spacer" />
              <button class="ic-btn" @click="confirmIdle = false">
                {{ t("agents.confirmCancel") }}
              </button>
              <button class="ic-btn ic-ok" @click="doForceIdle(sel)">
                {{ t("agents.confirmOk") }}
              </button>
            </div>
          </div>

          <p v-if="focusError" class="interact-error" role="alert">{{ focusError }}</p>

          <!-- 等待回答横幅（C7）：两种正文视图下都常驻。 -->
          <div v-if="sel.waitingRequestId" class="wait-banner">
            <span class="wait-icon">🙋</span>
            <span class="wait-main">
              <span class="wait-title">{{ t("console.waitingTitle") }}</span>
              <span v-if="sel.waitingPreview" class="wait-q">{{ sel.waitingPreview }}</span>
            </span>
            <button class="btn sm primary" @click="onGoAnswer(sel)">
              {{ t("console.goAnswer") }}
            </button>
          </div>

          <div v-if="viewMode === 'latest'" class="dt-body">
            <WatchPane :frame="frame" :remote="isRemoteSel">
              <template #heading-actions>
                <button class="tx-open" @click="viewMode = 'transcript'">
                  <svg viewBox="0 0 14 14"><path d="M2.5 3.5 H11.5 M2.5 7 H11.5 M2.5 10.5 H8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>
                  {{ t("console.tx.open") }}
                </button>
              </template>
            </WatchPane>
          </div>
          <TranscriptPane
            v-else
            :kind="sel.kind"
            :session-id="sel.sessionId"
            :host-id="sel.hostId"
            :agent-key="sel.agentKey"
            :fetch-remote="isRemoteSel ? fetchRemoteTranscript : undefined"
            @close="viewMode = 'latest'"
          />

          <DiffBar v-if="sel.cwd && !isRemoteSel" :project="sel.cwd" :edit-tick="editTick" />

          <InteractSlot :key="recordSelectionKey(sel)"
            :record="sel"
            :submit-bare-enter="submitBareEnter"
            :pending-text="pendingText"
            :pending-count="pendingCount"
            :pending-attachment-count="pendingAttachmentCount"
            :new-task-supported="newTaskSupported"
            :host-online="selHostOnline"
            :saved-draft="draftsByKey[recordSelectionKey(sel)] ?? ''"
            :remote-send="isRemoteSel ? onRemoteSend : undefined"
            @send="onSend"
            @revoke="onRevoke"
            @new-task="(path) => onPlus(path, sel?.hostId)"
            @update:draft="onDraftChange"
          />
        </template>

        <div v-else class="dt-empty">
          <p>{{ t("console.selectHint") }}</p>
        </div>
      </main>
    </div>
    </template>
  </div>
</template>

<style scoped>
.interact-error { margin: 8px 16px; color: var(--danger, #d70015); font-size: 12px; }
.host-seg { margin-left: 6px; }
.host-tab { display: inline-flex; align-items: center; gap: 5px; }
.host-tab-icon { width: 12px; height: 12px; }
.host-dot { width: 6px; height: 6px; border-radius: 50%; background: #34c759; }
.host-dot[data-host-status="paused"] { background: #ff9f0a; }
.host-dot[data-host-status="offline"], .host-dot[data-host-status="disconnected"] { background: var(--text-tertiary); }
.mac-badge { display: inline-flex; align-items: center; gap: 4px; background: color-mix(in srgb, var(--accent) 14%, transparent); color: var(--accent); }
.remote-status-bar { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 6px 14px; font-size: 12px; color: var(--text-secondary); background: color-mix(in srgb, var(--text-tertiary) 10%, transparent); border-bottom: var(--hairline) solid var(--border); }
.cross-away-wrap { position: relative; }
.cross-away-btn { font-size: 12px; padding: 4px 10px; border-radius: 6px; border: 1px solid var(--border); background: transparent; color: var(--text-primary); cursor: pointer; }
.cross-away-pop { position: absolute; right: 0; top: 30px; z-index: 40; width: 220px; padding: 10px; border-radius: 10px; background: var(--surface-overlay, var(--bg)); border: 1px solid var(--border); box-shadow: 0 8px 24px #0003; display: flex; flex-direction: column; gap: 8px; }
.cross-away-select { width: 100%; font-size: 12px; padding: 4px 6px; border-radius: 6px; border: 1px solid var(--border); background: var(--bg); color: var(--text-primary); }
.cross-away-actions { display: flex; gap: 6px; }
.cross-away-actions button { flex: 1; font-size: 11px; padding: 5px 6px; border-radius: 6px; border: 1px solid var(--border); background: transparent; color: var(--text-primary); cursor: pointer; }
.console {
  display: flex;
  flex-direction: column;
  height: 100%;
  color: var(--text-primary);
}
.spacer {
  flex: 1 1 auto;
}
.con-header {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 14px;
  border-bottom: var(--hairline) solid var(--border);
}
.macos .con-header {
  padding-top: 30px;
}
.con-title {
  font-size: 14px;
  font-weight: 600;
  white-space: nowrap;
}
.seg {
  display: inline-flex;
  padding: 2px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
}
.seg-btn {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 500;
  padding: 3px 12px;
  border-radius: 6px;
  cursor: pointer;
  white-space: nowrap;
}
.seg-btn:hover {
  color: var(--text-primary);
}
.seg-btn.active {
  background: var(--bg-elevated);
  color: var(--text-primary);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.18);
}
.empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 6px;
  flex: 1 1 auto;
  text-align: center;
}
.empty-title {
  font-size: 14px;
  font-weight: 600;
  margin: 0;
}
.empty-hint {
  font-size: 12px;
  color: var(--text-secondary);
  margin: 0;
  max-width: 320px;
}
.spinner {
  width: 20px;
  height: 20px;
  border-radius: 50%;
  border: 2px solid color-mix(in srgb, var(--text-primary) 18%, transparent);
  border-top-color: var(--text-secondary);
  animation: ag-spin 0.7s linear infinite;
}
@keyframes ag-spin {
  to {
    transform: rotate(360deg);
  }
}
.con-body {
  flex: 1 1 auto;
  display: flex;
  min-height: 0;
}
.detail {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.dt-head {
  flex: 0 0 auto;
  padding: 12px 16px 10px;
  border-bottom: var(--hairline) solid var(--border);
}
.dt-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.kind-badge {
  flex: 0 0 auto;
  padding: 1px 8px;
  border-radius: 5px;
  font-size: 10.5px;
  font-weight: 600;
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
  white-space: nowrap;
}
.dt-title {
  min-width: 0;
  font-size: 14px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.dt-mark-label {
  --pill-h: 18px;
  --pill-fs: 10.5px;
}
.icon-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  padding: 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.icon-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-primary) 10%, transparent);
  color: var(--text-primary);
}
.icon-btn:disabled {
  opacity: 0.45;
  cursor: default;
}
.icon-btn.warn:hover {
  background: color-mix(in srgb, #ff9f0a 18%, transparent);
  color: #c77700;
}
.icon-btn svg {
  width: 15px;
  height: 15px;
}
.dt-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 7px;
  font-size: 12px;
}
.dt-state {
  font-weight: 600;
}
.dt-state.working {
  color: var(--ind-working);
}
.dt-state.waiting {
  color: var(--accent);
}
.dt-state.idle {
  color: var(--text-secondary);
}
.dt-state.ended {
  color: var(--text-secondary);
}
.dt-elapsed {
  color: var(--text-secondary);
}
.dt-path {
  font-size: 11px;
  color: var(--text-tertiary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 46%;
}
.idle-confirm {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 8px;
  padding: 6px 10px;
  border-radius: 7px;
  font-size: 12px;
  background: color-mix(in srgb, #ff9f0a 12%, transparent);
}
.ic-btn {
  appearance: none;
  border: var(--hairline) solid var(--control-border);
  background: var(--bg-elevated);
  color: var(--text-primary);
  font-size: 11px;
  font-weight: 600;
  padding: 3px 10px;
  border-radius: 6px;
  cursor: pointer;
}
.ic-btn:hover {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
}
.ic-ok {
  border-color: transparent;
  background: #ff9f0a;
  color: #fff;
}
.ic-ok:hover {
  background: #f59300;
}
.dt-body {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 16px;
}
.wait-banner {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 12px;
  margin: 12px 16px 0;
  border-radius: 9px;
  background: color-mix(in srgb, var(--accent) 10%, transparent);
}
.tx-open {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 11.5px;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 6px;
  cursor: pointer;
}
.tx-open:hover {
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-primary);
}
.tx-open svg {
  width: 12px;
  height: 12px;
}
.wait-icon {
  font-size: 17px;
}
.wait-main {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.wait-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--accent);
}
.wait-q {
  font-size: 12px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.btn {
  appearance: none;
  border: var(--hairline) solid var(--control-border);
  background: var(--control-bg);
  box-shadow: var(--clickable-shadow);
  color: var(--text-primary);
  font-size: 12.5px;
  font-weight: 600;
  padding: 5px 14px;
  border-radius: 7px;
  cursor: pointer;
}
.btn.sm {
  font-size: 11.5px;
  padding: 3px 10px;
}
.btn.primary {
  border-color: transparent;
  background: var(--accent);
  color: #fff;
}
.btn.primary:hover {
  background: #0071e3;
}
.dt-empty {
  flex: 1 1 auto;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-tertiary);
  font-size: 13px;
}
</style>
