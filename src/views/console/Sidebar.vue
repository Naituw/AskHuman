<script setup lang="ts">
// The session list of the Agent sidebar (spec gui-agent-console C5/C6/R3): sessions grouped by project, plus a folding
// "recent projects" section. With more than one Mac the projects are grouped once more, by the Mac they run on, under a head
// of its own. The title bar row, the new task row and the filter above it are `SidebarHead`.
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentRecord } from "../../lib/types";
import { canStartRemoteTask, recordSelectionKey, type ConsoleHost } from "../../lib/desktopV7";
import BrandBadge from "../setup/BrandBadge.vue";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import StatusInd from "./StatusInd.vue";
import ChildDirectory from "./ChildDirectory.vue";
import SessionMarkMenuItems from "../../components/SessionMarkMenuItems.vue";
import InboxRowMenu from "../popup/InboxRowMenu.vue";
import SessionToolMenuItems from "../popup/SessionToolMenuItems.vue";
import { consoleSessionTools, type SessionTool } from "../popup/sessionTools";
import { useSessionMarks } from "../../lib/useSessionMarks";
import { markBlockOf } from "../../lib/sessionMarkHosts";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";
import { displayProjectPath, isInProject } from "../../lib/projectPath";
import { indState, stateWeight, type ConsoleFilter, type ProjectGroup, UNKNOWN_PROJECT_KEY } from "./model";
import { buildSessionTreeEntries, MAX_VISUAL_DEPTH, withAncestors, type SessionTreeEntry, type TreeFoldRow } from "./tree";
import type { MacOption } from "./sidebarTypes";

const { t } = useI18n();

const props = defineProps<{
  groups: ProjectGroup[];
  /** 无活跃会话的最近项目（workspace 索引）。 */
  recent: { path: string; label: string }[];
  selectedId: string | null;
  locateRequest?: { key?: string; hostId?: string; seq: number } | null;
  /** Whether this computer has a local task launcher. */
  newTaskSupported: boolean;
  /** 项目 key（git 根）→ 待办数。 */
  todoCounts: Record<string, number>;
  /** 相对时间重算锚点（父级 1s 心跳）。 */
  nowMs: number;
  /** Sessions that were set on their own to away or "stop using AskHuman", by session id (glyph at the row's end). */
  awayModes?: Record<string, "away" | "mute">;
  /** Paired remote Mac hosts (their capabilities decide what a session's menu can do). */
  remoteHosts?: readonly ConsoleHost[];
  /** The Macs of the window, this one first; the head of a Mac says its name, icon and state. */
  macs?: readonly MacOption[];
  /** Whether the projects are grouped under a head per Mac (true in the multi-Mac aggregate view). */
  showHostHeaders?: boolean;
  /** Active state filter from SidebarHead (`all` enables Option A+ inactive child folding). */
  filter?: ConsoleFilter;
}>();

const emit = defineEmits<{
  select: [sessionKey: string];
  plus: [projectPath: string, hostId?: string];
  /** The plus of a Mac's head: a new task whose project is still to be chosen, on that Mac. */
  plusHost: [hostId: string];
  /** 点击项目头待办徽标：打开该项目的待办窗口（待办是项目级的）。 */
  todos: [projectPath: string];
  /** The mark editor was asked for from a row's menu (docs/specs/session-marks.md); the page hosts it. */
  editMark: [record: AgentRecord, at: { x: number; y: number }];
  /** A general session action chosen from a row's right-click menu (aligned with D128). */
  rowTool: [tool: SessionTool, record: AgentRecord];
}>();

// The mark of a session: a chip on its avatar, its label under the title, and a right-click menu. A session of another Mac
// wears the mark that Mac sent, and that Mac applies a change to it, so the menu says why it cannot while that Mac is
// offline or too old. A session that has not reported its id yet cannot carry one; the menu says so.
const { markOf } = useSessionMarks();
const isLocal = (a: AgentRecord) => !a.hostId || a.hostId === "local";
const markFor = (a: AgentRecord) => (a.sessionId ? markOf(a.kind, a.sessionId, isLocal(a) ? null : a.hostId) : null);
const markMenu = ref<{ record: AgentRecord; x: number; y: number } | null>(null);
function openMarkMenu(event: MouseEvent, a: AgentRecord): void {
  event.preventDefault();
  markMenu.value = { record: a, x: event.clientX, y: event.clientY };
}
const markMenuBlocked = computed(() => {
  const record = markMenu.value?.record;
  if (!record || isLocal(record)) return undefined;
  const block = markBlockOf(props.remoteHosts?.find((host) => host.hostId === record.hostId));
  return block ? t(`sessionMarks.remote.${block}`, { mac: record.hostName || record.hostId }) : undefined;
});
const markMenuTools = computed<SessionTool[]>(() => {
  const record = markMenu.value?.record;
  if (!record) return [];
  return consoleSessionTools({
    sessionId: record.sessionId,
    cwd: record.cwd,
    isRemote: !isLocal(record),
    unknownProjectKey: UNKNOWN_PROJECT_KEY,
  });
});
function chooseRowTool(tool: SessionTool): void {
  const open = markMenu.value;
  markMenu.value = null;
  if (open) emit("rowTool", tool, open.record);
}
function editMark(): void {
  const open = markMenu.value;
  markMenu.value = null;
  if (open) emit("editMark", open.record, { x: open.x, y: open.y });
}

// 分组折叠（localStorage 持久化；key = 分组 key）。
const COLLAPSE_KEY = "askhuman.console.collapsed";
const FOLD_KEY = "askhuman.console.foldedSessions";
function loadCollapsed(storageKey: string): Set<string> {
  try {
    const v = localStorage.getItem(storageKey);
    if (v) return new Set(JSON.parse(v) as string[]);
  } catch {
    /* 忽略 */
  }
  return new Set();
}
const collapsed = ref<Set<string>>(loadCollapsed(COLLAPSE_KEY));
const folded = ref(loadCollapsed(FOLD_KEY));
const expandedFolds = ref<Set<string>>(new Set());
function toggleInactiveFold(parentKey: string): void {
  const next = new Set(expandedFolds.value);
  if (next.has(parentKey)) next.delete(parentKey);
  else next.add(parentKey);
  expandedFolds.value = next;
}
function toggleCollapse(key: string, session = false): void {
  const target = session ? folded : collapsed;
  const next = new Set(target.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  saveCollapsed(next, session);
}
function saveCollapsed(next: Set<string>, session = false): void {
  if (session) folded.value = next;
  else collapsed.value = next;
  try {
    localStorage.setItem(session ? FOLD_KEY : COLLAPSE_KEY, JSON.stringify([...next]));
  } catch {
    /* 忽略持久化失败 */
  }
}

const nav = ref<HTMLElement | null>(null);
const locatedKey = ref<string | null>(null);
let locateTimer: number | undefined;
onBeforeUnmount(() => window.clearTimeout(locateTimer));

watch(() => props.locateRequest?.seq, async () => {
  const seq = props.locateRequest?.seq;
  const key = props.locateRequest?.key;
  const hostId = props.locateRequest?.hostId;
  window.clearTimeout(locateTimer);
  locatedKey.value = null;
  if (seq == null || (!key && !hostId)) return;
  if (!key) {
    const hostKey = `host:${hostId}`;
    if (collapsed.value.has(hostKey)) {
      const next = new Set(collapsed.value);
      next.delete(hostKey);
      saveCollapsed(next);
    }
    return;
  }
  const group = props.groups.find(g => g.items.some(item => recordSelectionKey(item) === key));
  if (!group) return;
  const next = new Set(collapsed.value);
  next.delete(group.key);
  next.delete(`host:${group.hostId || "local"}`);
  if (next.size !== collapsed.value.size) saveCollapsed(next);
  const ancestorKeys = new Set(
    withAncestors(group.items, item => recordSelectionKey(item) === key)
      .map(recordSelectionKey)
      .filter(ancestorKey => ancestorKey !== key),
  );
  if (folded.value.size && ancestorKeys.size) {
    const nextFolded = new Set(folded.value);
    for (const ancestorKey of ancestorKeys) nextFolded.delete(ancestorKey);
    if (nextFolded.size !== folded.value.size) saveCollapsed(nextFolded, true);
  }
  if (ancestorKeys.size && props.filter !== "idle") {
    const entries = buildSessionTreeEntries(group.items, folded.value, expandedFolds.value, { foldInactive: true });
    if (!entries.some(entry => entry.kind === "session" && entry.key === key)) {
      const blocker = entries.find(
        entry => entry.kind === "disclosure" && !entry.row.isExpanded && ancestorKeys.has(entry.row.parentKey),
      );
      if (blocker?.kind === "disclosure") {
        const nextExpanded = new Set(expandedFolds.value);
        nextExpanded.add(blocker.row.parentKey);
        expandedFolds.value = nextExpanded;
      }
    }
  }

  await nextTick();
  if (props.locateRequest?.seq !== seq) return;
  const row = Array.from(nav.value?.querySelectorAll<HTMLElement>(".sess") ?? [])
    .find(el => el.dataset.sessionKey === key);
  if (!row) return;
  const prefersReducedMotion = Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
  row.scrollIntoView?.({ block: "center", behavior: prefersReducedMotion ? "auto" : "smooth" });
  locatedKey.value = key;
  locateTimer = window.setTimeout(() => {
    locatedKey.value = null;
  }, 1200);
}, { immediate: true });

const RECENT_KEY = "__recent__";

const rowsByGroup = computed(() => new Map(props.groups.map(group => {
  const visible = collapsed.value.has(group.key)
    ? withAncestors(group.items, a => stateWeight(a) === 0)
    : group.items;
  return [
    group.key,
    buildSessionTreeEntries(visible, folded.value, expandedFolds.value, { foldInactive: props.filter !== "idle" }),
  ];
})));

/** The head of a Mac when the window shows more than one: who it is, how it is, and what runs on it. */
interface DeviceHead {
  /** What the head folds under; no project key looks like it. */
  key: string;
  id: string;
  name: string;
  icon?: string | null;
  status: MacOption["status"];
  /** Whether the Mac answers; one that does not cannot take a task. */
  online: boolean;
  isLocal: boolean;
  /** Sessions that work, and those that wait for an answer; a folded Mac still tells of them. */
  working: number;
  waiting: number;
}
/** A run of the list: the groups of one Mac under its head, or all the groups when there is no head. */
interface Section {
  device: DeviceHead | null;
  groups: ProjectGroup[];
  /** Whether the recent projects close this run (they are of this Mac). */
  recent: boolean;
}

const sections = computed<Section[]>(() => {
  if (!props.showHostHeaders) return [{ device: null, groups: props.groups, recent: true }];
  const groupsOf = new Map<string, ProjectGroup[]>();
  for (const group of props.groups) {
    const id = group.hostId || "local";
    groupsOf.set(id, [...(groupsOf.get(id) ?? []), group]);
  }
  const known = new Map<string, Omit<DeviceHead, "key" | "working" | "waiting">>();
  for (const mac of props.macs ?? []) {
    known.set(mac.id, {
      id: mac.id,
      name: mac.label,
      icon: mac.icon,
      status: mac.status,
      online: mac.online !== false,
      isLocal: mac.id === "local",
    });
  }
  // A group of a Mac that the list does not know is named as the group says.
  for (const [id, groups] of groupsOf) {
    if (known.has(id)) continue;
    const [first] = groups;
    known.set(id, {
      id,
      name: first.hostName || id,
      icon: first.hostIcon,
      status: first.hostStatus ?? (first.online === false ? "offline" : "online"),
      online: first.online !== false,
      isLocal: id === "local",
    });
  }
  const ordered = [...known.values()].sort((x, y) =>
    x.isLocal !== y.isLocal ? (x.isLocal ? -1 : 1) : x.name.localeCompare(y.name) || x.id.localeCompare(y.id),
  );
  const result: Section[] = [];
  for (const base of ordered) {
    const groups = groupsOf.get(base.id) ?? [];
    const recent = base.isLocal;
    if (!groups.length && !(recent && props.recent.length)) continue;
    const states = groups.flatMap((group) => group.items.map(indState));
    result.push({
      device: {
        ...base,
        key: `host:${base.id}`,
        working: states.filter((state) => state === "working").length,
        waiting: states.filter((state) => state === "waiting").length,
      },
      groups,
      recent,
    });
  }
  return result;
});

const visibleKeys = computed(() => sections.value.flatMap(section =>
  section.device && collapsed.value.has(section.device.key) ? [] :
    section.groups.flatMap(group =>
      rowsByGroup.value.get(group.key)!
        .filter((entry): entry is Extract<SessionTreeEntry, { kind: "session" }> => entry.kind === "session")
        .map(entry => entry.key),
    ),
));
defineExpose({ visibleKeys });

/** What the head calls a Mac. This one is "this Mac", as in Rex, however its owner named it; its own name is in the tooltip. */
function deviceLabel(device: DeviceHead): string {
  return device.isLocal ? t("console.macs.thisMac") : device.name;
}
/** The short word on the head of a Mac that is not fully there; the full explanation is its tooltip. */
function deviceNote(device: DeviceHead): string {
  if (device.status === "offline") return t("console.macs.offline");
  if (device.status === "paused") return t("console.macs.pausedShort");
  if (device.status === "disconnected") return t("console.macs.disconnectedShort");
  return "";
}
function deviceNoteTitle(device: DeviceHead): string {
  if (device.status === "offline") return t("console.macs.offline");
  if (device.status === "paused") return t("console.macs.receivePaused");
  if (device.status === "disconnected") return t("console.macs.brokerDisconnected");
  return device.name;
}
function deviceCanLaunch(hostId?: string): boolean {
  if (!hostId || hostId === "local") return props.newTaskSupported;
  return canStartRemoteTask(props.remoteHosts?.find((host) => host.hostId === hostId));
}

/** 项目待办数（组 key 为 cwd，可能是 git 根的子目录：前缀匹配兜底）。 */
function todoCount(g: ProjectGroup): number {
  if (props.todoCounts[g.key] !== undefined) return props.todoCounts[g.key];
  for (const [key, count] of Object.entries(props.todoCounts)) {
    if (isInProject(g.key, key)) return count;
  }
  return 0;
}

function kindLabel(kind: string): string {
  return t(`agents.kind.${kind}`);
}

function relativeTime(secs?: number | null): string {
  if (!secs) return "";
  const diff = Math.max(0, Math.floor(props.nowMs / 1000) - secs);
  if (diff < 5) return t("agents.time.justNow");
  if (diff < 60) return t("agents.time.secondsAgo", { n: diff });
  const min = Math.floor(diff / 60);
  if (min < 60) return t("agents.time.minutesAgo", { n: min });
  const hr = Math.floor(min / 60);
  if (hr < 24) return t("agents.time.hoursAgo", { n: hr });
  return t("agents.time.daysAgo", { n: Math.floor(hr / 24) });
}

function rowTime(a: AgentRecord): string {
  return relativeTime(a.state === "ended" ? a.endedAt : a.lastActivity);
}

function rowState(a: AgentRecord) {
  const state = indState(a);
  if (state === "waiting" || state === "ended") return state;
  if (a.waitingSupervisor || a.quiescence === "waitingSupervisor") return "supervisor";
  if (a.quiescence === "waitingChildren" || a.quiescence === "parkedOnBackground") return a.quiescence;
  return state;
}

/** The word under a title: what the session is doing, in the colour of its status dot. */
function stateText(a: AgentRecord): string {
  const state = rowState(a);
  if (state === "supervisor") return t("console.tree.waitingSupervisor");
  if (state === "waitingChildren" || state === "parkedOnBackground") return t(`console.tree.${state}`);
  return state === "waiting" ? t("console.state.waiting") : t(`agents.state.${state}`);
}

/** The tooltip of a row's state: the word, the time of the last word, and how long the session has worked in all. */
function stateTitle(a: AgentRecord): string {
  const parts = [stateText(a)];
  const time = rowTime(a);
  if (time) parts.push(time);
  const worked = Math.floor(a.activeElapsedSecs ?? 0);
  if (worked >= 60) parts.push(t("console.elapsed", { t: formatWorked(worked) }));
  return parts.join(" · ");
}
function formatWorked(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  return h > 0 ? t("console.durationHM", { h, m }) : t("console.durationM", { m });
}

function foldSummary(row: TreeFoldRow): string {
  if (row.idleCount > 0 && row.endedCount > 0) {
    return t("console.tree.foldMixed", { total: row.totalCount, idle: row.idleCount, ended: row.endedCount });
  }
  if ((row.parentState === "ended" && row.idleCount === 0) || (row.parentState === "idle" && row.endedCount === 0)) {
    return t("console.tree.foldAll", row.totalCount);
  }
  if (row.endedCount === 0) return t("console.tree.foldIdle", row.idleCount);
  return t("console.tree.foldEnded", row.endedCount);
}

function forkParentLabel(a: AgentRecord): string {
  const parentId = a.forkedFromSessionId;
  if (!parentId) return "";
  const parent = props.groups
    .flatMap((group) => group.items)
    .find((candidate) => candidate.sessionId === parentId);
  return parent?.seq ? `#${parent.seq}` : parentId.slice(0, 8);
}
</script>
<template>
  <nav ref="nav" class="ws-list sidebar" :class="{ grouped: sections.some((section) => section.device) }" data-tauri-drag-region :aria-label="t('agents.title')">
    <section
      v-for="section in sections"
      :key="section.device?.key ?? 'all'"
      class="dev"
      :class="{ plain: !section.device, 'dev-offline': section.device && !section.device.online }"
      :data-host-id="section.device?.id"
      :data-host-status="section.device?.status"
    >
      <div v-if="section.device" class="dev-head" :class="{ folded: collapsed.has(section.device.key) }">
        <button
          class="dev-toggle"
          type="button"
          :aria-expanded="!collapsed.has(section.device.key)"
          :title="deviceNoteTitle(section.device)"
          @click="toggleCollapse(section.device.key)"
        >
          <DeviceIcon :icon="section.device.icon" class="dev-icon" />
          <span class="dev-name">{{ deviceLabel(section.device) }}</span>
        </button>
        <span v-if="deviceNote(section.device)" class="dev-note" :data-host-status="section.device.status">{{ deviceNote(section.device) }}</span>
        <!-- A folded Mac hides its sessions, so what it would show of them is said on its head. -->
        <span v-if="collapsed.has(section.device.key) && (section.device.waiting || section.device.working)" class="dev-tally">
          <span v-if="section.device.waiting" class="dev-count" data-tally="waiting" :title="t('console.state.waiting')">
            <StatusInd state="waiting" /><small v-if="section.device.waiting > 1">{{ section.device.waiting }}</small>
          </span>
          <span v-if="section.device.working" class="dev-count" data-tally="working" :title="t('agents.state.working')">
            <StatusInd state="working" /><small v-if="section.device.working > 1">{{ section.device.working }}</small>
          </span>
        </span>
        <button
          v-if="deviceCanLaunch(section.device.id)"
          class="plus-btn"
          type="button"
          :title="t('console.sidebar.newTaskOnMac', { mac: deviceLabel(section.device) })"
          :aria-label="t('console.sidebar.newTaskOnMac', { mac: deviceLabel(section.device) })"
          @click="emit('plusHost', section.device.id)"
        >
          <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2v8M2 6h8" /></svg>
        </button>
        <!-- The fold control at the end of the head, as in Rex. The name beside it is the button that assistive technology
             and the keyboard use; this one is only a second place for the pointer to press. -->
        <span class="dev-fold" aria-hidden="true" @click="toggleCollapse(section.device.key)">
          <svg class="chevron" :class="{ closed: collapsed.has(section.device.key) }" viewBox="0 0 12 12">
            <path d="M4 2.5 L8 6 L4 9.5" />
          </svg>
        </span>
      </div>
      <div v-show="!section.device || !collapsed.has(section.device.key)" class="dev-body">
        <section
          v-for="g in section.groups"
          :key="g.key"
          class="group"
          :class="{ 'group-offline': g.online === false }"
          :data-host-id="g.hostId || 'local'"
        >
          <div class="proj-head">
            <button class="proj-toggle" type="button" :aria-expanded="!collapsed.has(g.key)" @click="toggleCollapse(g.key)">
              <svg class="chevron" :class="{ closed: collapsed.has(g.key) }" viewBox="0 0 12 12" aria-hidden="true">
                <path d="M4 2.5 L8 6 L4 9.5" />
              </svg>
              <span class="proj-name" :title="displayProjectPath(g.path) || undefined">{{ g.label }}</span>
              <!-- The todo count sits in the head and opens that project's todos. It is a span inside the toggle, since a
                   button may not hold a button. -->
              <span
                v-if="(!g.hostId || g.hostId === 'local') && g.key !== UNKNOWN_PROJECT_KEY && todoCount(g)"
                class="badge badge-todo"
                role="button"
                :title="t('agents.openTodos')"
                :aria-label="t('agents.openTodos')"
                @click.stop="emit('todos', g.path)"
              ><svg class="tree-icon" viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="4" /><path d="m7 12 3 3 7-7" /></svg>{{ todoCount(g) }}</span>
            </button>
            <button
              v-if="g.path && deviceCanLaunch(g.hostId)"
              class="plus-btn"
              type="button"
              :title="t('console.newTask')"
              :aria-label="t('console.newTask')"
              @click="emit('plus', g.path, g.hostId)"
            >
              <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2v8M2 6h8" /></svg>
            </button>
          </div>
          <ul v-show="rowsByGroup.get(g.key)?.length || !collapsed.has(g.key)" class="sess-list">
            <li
              v-for="entry in rowsByGroup.get(g.key)"
              :key="entry.key"
              class="sess-item"
              :class="{ 'fold-item': entry.kind === 'disclosure' }"
              :style="entry.row.visualDepth ? { marginLeft: entry.row.visualDepth * 14 + 'px' } : undefined"
            >
              <template v-if="entry.row.depth">
                <template v-for="(show, i) in entry.row.ancestorGuides.slice(0, 2)" :key="i">
                  <span v-if="show" class="tree-guide" :style="{ left: (i - entry.row.visualDepth) * 14 + 7 + 'px' }" aria-hidden="true" />
                </template>
                <span
                  class="tree-guide edge"
                  :class="{
                    adopted: entry.kind === 'session' && entry.row.isAdoptedEdge,
                    last: !entry.row.edgeContinuesDown,
                  }"
                  aria-hidden="true"
                />
              </template>
              <template v-if="entry.kind === 'disclosure'">
                <button
                  class="fold-row"
                  type="button"
                  :data-fold-parent="entry.row.parentKey"
                  :aria-expanded="entry.row.isExpanded"
                  :aria-label="t('console.tree.foldAria', { title: entry.row.parentTitle || t('agents.untitled'), summary: foldSummary(entry.row) })"
                  :title="foldSummary(entry.row)"
                  @click="toggleInactiveFold(entry.row.parentKey)"
                >
                  <svg class="tree-icon chevron" :class="{ closed: !entry.row.isExpanded }" viewBox="0 0 12 12" aria-hidden="true">
                    <path d="m4 2.5 4 3.5-4 3.5" />
                  </svg>
                  <span v-if="entry.row.previewAgents.length" class="fold-logos" aria-hidden="true">
                    <span
                      v-for="(kind, idx) in entry.row.previewAgents"
                      :key="`${kind}-${idx}`"
                      class="fold-logo"
                      :style="{ zIndex: entry.row.previewAgents.length - idx }"
                    >
                      <BrandBadge :id="resolveAgentBadgeId(kind)" size="mini" />
                    </span>
                  </span>
                  <span class="fold-label">{{ foldSummary(entry.row) }}</span>
                </button>
              </template>
              <template v-else>
                <button
                  v-if="entry.row.hasChildren"
                  class="tree-toggle"
                  type="button"
                  :aria-expanded="!entry.row.folded"
                  :aria-label="t(entry.row.folded ? 'console.tree.expand' : 'console.tree.collapse', { title: entry.row.record.title || t('agents.untitled') })"
                  @click="toggleCollapse(entry.key, true)"
                >
                  <svg class="tree-icon chevron" :class="{ closed: entry.row.folded }" viewBox="0 0 12 12" aria-hidden="true"><path d="m4 2.5 4 3.5-4 3.5" /></svg>
                </button>
                <button
                  class="sess"
                  type="button"
                  :data-session-key="entry.key"
                  :class="{ selected: entry.key === selectedId, located: entry.key === locatedKey, ended: entry.row.record.state === 'ended', offline: g.online === false }"
                  :aria-current="entry.key === selectedId ? 'true' : undefined"
                  @click="emit('select', entry.key)"
                  @contextmenu="openMarkMenu($event, entry.row.record)"
                >
                  <span class="sess-avatar" :class="rowState(entry.row.record)" :title="kindLabel(entry.row.record.kind)">
                    <BrandBadge
                      :id="resolveAgentBadgeId(entry.row.record.kind)"
                      size="compact"
                      :mark="markFor(entry.row.record)"
                    />
                    <span
                      v-if="indState(entry.row.record) !== 'ended'"
                      class="sess-status-dot"
                      :class="rowState(entry.row.record)"
                      :data-status="rowState(entry.row.record)"
                      aria-hidden="true"
                    />
                  </span>
                  <span class="sess-title">{{ entry.row.record.title || t("agents.untitled") }}</span>
                  <ChildDirectory v-if="entry.row.childDirectory" :path="entry.row.childDirectory" />
                  <span v-if="entry.row.record.silent" class="tree-tag silent" :title="entry.row.record.spawnLabel || t('console.tree.silent')">
                    <svg class="tree-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 3l18 18M9.5 4.5A6 6 0 0 1 18 10q0 3 1 5M6.5 6.5Q6 8 6 10q0 5-3 7h14M10 20a2.5 2.5 0 0 0 4 0" /></svg>
                    <span>{{ entry.row.record.spawnLabel || t("console.tree.silent") }}</span>
                  </span>
                  <span v-else-if="entry.row.isDetachedFromParent" class="tree-tag detached">
                    <svg class="tree-icon" viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="5" r="2.5" /><circle cx="18" cy="18" r="2.5" /><path d="M6 7.5V21m0-12c0 6 12 0 12 6.5" /></svg>
                    {{ t("console.tree.detached") }}
                  </span>
                  <span v-if="entry.row.isAdoptedEdge || entry.row.isCrossProjectSupervised" class="tree-tag supervised">{{ t("console.tree.supervised") }}</span>
                  <span v-if="entry.row.folded" class="tree-tag tally">
                    {{ t("console.tree.tally", { total: entry.row.descendantCount, active: entry.row.activeDescendantCount }) }}
                  </span>
                  <span v-if="entry.row.record.pendingInboxCount && entry.row.record.pendingInboxCount > 0" class="tree-tag inbox" :title="t('console.tree.inbox', { n: entry.row.record.pendingInboxCount })">
                    <svg class="tree-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="m3 13 3-9h12l3 9v7H3zm0 0h5l2 3h4l2-3h5" /></svg>
                    {{ entry.row.record.pendingInboxCount }}
                  </span>
                  <MarkLabelPill :mark="markFor(entry.row.record)" />
                  <span v-if="!hasAgentBadge(entry.row.record.kind)" class="sess-kind">{{ kindLabel(entry.row.record.kind) }}</span>
                  <span
                    v-if="entry.row.record.forkedFromSessionId"
                    class="fork-mini"
                    :title="t('agents.forkedFrom', { id: forkParentLabel(entry.row.record) })"
                    :aria-label="t('agents.forkedFrom', { id: forkParentLabel(entry.row.record) })"
                  >
                    <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="5" r="2.2" /><circle cx="6" cy="19" r="2.2" /><circle cx="18" cy="8" r="2.2" /><path d="M6 7.2v9.6M18 10.2c0 3.6-3.4 4.6-8.4 5.4" /></svg>
                  </span>
                  <span v-if="entry.row.record.pendingInterject" class="ij-mini" :title="t('agents.pendingInterject')"><svg class="tree-icon" viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="5" width="20" height="14" rx="3" /><path d="m3 7 9 6 9-6" /></svg></span>
                  <!-- Only sessions that were set on their own carry a glyph (spec special-replies D25). -->
                  <span
                    v-if="awayModes?.[entry.key]"
                    class="away-glyph"
                    :class="awayModes[entry.key]"
                    :title="awayModes[entry.key] === 'away' ? t('console.away.glyphAway') : t('console.away.glyphMute')"
                    :aria-label="awayModes[entry.key] === 'away' ? t('console.away.glyphAway') : t('console.away.glyphMute')"
                    :data-glyph="awayModes[entry.key]"
                  >
                    <svg v-if="awayModes[entry.key] === 'away'" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" /></svg>
                    <svg v-else viewBox="0 0 24 24" aria-hidden="true"><path d="M8.7 3A6 6 0 0 1 18 8a21.3 21.3 0 0 0 .6 5" /><path d="M17 17H3s3-2 3-9a4.67 4.67 0 0 1 .3-1.7" /><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" /><path d="m2 2 20 20" /></svg>
                  </span>
                  <!-- The end of the line is where the state is shown, as on the rows of Rex: an animation while the session works, a bell
                       while it waits for an answer, and when it is quiet the time of its last word. -->
                  <span class="sess-state" :class="rowState(entry.row.record)" :title="stateTitle(entry.row.record)">
                    <svg v-if="rowState(entry.row.record) === 'supervisor'" class="tree-icon bubble" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M7 4h10a4 4 0 0 1 4 4v6a4 4 0 0 1-4 4h-7l-6 3v-5a4 4 0 0 1-1-2V8a4 4 0 0 1 4-4Z" />
                      <path d="M8 9h8m-8 4h5" />
                    </svg>
                    <StatusInd v-else-if="indState(entry.row.record) === 'working' || indState(entry.row.record) === 'waiting'" :state="indState(entry.row.record)" class="sess-ind" />
                    <time v-else class="sess-time">{{ rowTime(entry.row.record) }}</time>
                    <span class="sr-only">{{ stateText(entry.row.record) }}</span>
                  </span>
                </button>
                <span
                  v-if="entry.row.hasVisibleChildren && entry.row.depth < MAX_VISUAL_DEPTH"
                  class="tree-guide stem"
                  aria-hidden="true"
                />
              </template>
            </li>
            <li
              v-if="!collapsed.has(g.key) && g.items.length === 0"
              class="sess-empty"
            >
              {{ t("console.noSessions") }}
            </li>
          </ul>
        </section>

        <!-- Projects without a live session: the whole row starts a task there. -->
        <section v-if="section.recent && newTaskSupported && recent.length" class="group recent">
          <div class="proj-head">
            <button class="proj-toggle" type="button" :aria-expanded="!collapsed.has(RECENT_KEY)" @click="toggleCollapse(RECENT_KEY)">
              <svg class="chevron" :class="{ closed: collapsed.has(RECENT_KEY) }" viewBox="0 0 12 12" aria-hidden="true">
                <path d="M4 2.5 L8 6 L4 9.5" />
              </svg>
              <span class="proj-name">{{ t("console.recentProjects") }}</span>
            </button>
          </div>
          <ul v-show="!collapsed.has(RECENT_KEY)" class="sess-list">
            <li v-for="p in recent" :key="p.path" class="sess-item">
              <button
                class="recent-row"
                type="button"
                :title="displayProjectPath(p.path)"
                :aria-label="t('console.sidebar.newTaskIn', { name: p.label })"
                @click="emit('plus', p.path)"
              >
                <svg class="recent-folder" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 7.5A2.5 2.5 0 0 1 5.5 5H9l2 2.5h7.5A2.5 2.5 0 0 1 21 10v7.5a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5Z" /></svg>
                <span class="recent-name">{{ p.label }}</span>
                <svg class="recent-plus" viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2v8M2 6h8" /></svg>
              </button>
            </li>
          </ul>
        </section>
      </div>
    </section>
    <InboxRowMenu v-if="markMenu" :x="markMenu.x" :y="markMenu.y" :row-actions="false" @close="markMenu = null">
      <SessionToolMenuItems v-if="markMenuTools.length" :tools="markMenuTools" @choose="chooseRowTool" />
      <div v-if="markMenuTools.length" class="irm-separator" role="separator" />
      <SessionMarkMenuItems
        v-if="markMenu.record.sessionId"
        :agent-kind="markMenu.record.kind"
        :session-id="markMenu.record.sessionId"
        :host-id="isLocal(markMenu.record) ? null : markMenu.record.hostId"
        :blocked="markMenuBlocked"
        @edit="editMark"
        @done="markMenu = null"
      />
      <button v-else class="irm-item" type="button" role="menuitem" disabled data-testid="mark-unavailable">
        {{ t("sessionMarks.menu.noSessionId") }}
      </button>
    </InboxRowMenu>
  </nav>
</template>

<style scoped>
.ws-list {
  flex: 1 1 auto;
  min-width: 0;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 2px 8px 14px;
  scrollbar-width: none;
}
.ws-list::-webkit-scrollbar {
  display: none;
}
.group + .group {
  margin-top: 4px;
}
.group-offline {
  opacity: 0.65;
}

/* A Mac, when the window shows more than one: its own head, larger than those of its projects. The Macs are told apart by the room
   between them, not by a line, and the rhythm of a Mac follows the sidebar of Rex: the head sits closer to its first project than
   one project sits to the next, and a folded Mac takes no more than its head. A Mac that is off dims what it shows as one, not group
   by group. */
.ws-list.grouped {
  padding-top: 0;
}
.dev + .dev {
  margin-top: 20px;
}
.dev:not(.plain) .group + .group {
  margin-top: 0;
}
.dev:not(.plain) .proj-head {
  min-height: 0;
  padding-top: 4px;
}
.dev:not(.plain) .dev-body > .group:first-child > .proj-head {
  padding-top: 2px;
}
.dev:not(.plain) .sess-list {
  margin-top: 3px;
}
/* Under the head of a Mac, the heads of the projects step back, so that the Mac reads as the larger group. */
.dev:not(.plain) .proj-toggle {
  font-size: 11px;
  font-weight: 560;
  color: var(--text-secondary);
}
.dev:not(.plain) .proj-toggle:hover {
  color: var(--text-primary);
}
.dev-offline .dev-body {
  opacity: 0.65;
}
.dev-offline .group-offline {
  opacity: 1;
}
.dev-head {
  display: flex;
  align-items: center;
  gap: 4px;
  height: 25px;
}
/* The icon stands in the column of the avatars of the rows, and the name in the column of their titles. The head paints no plate
   under the pointer, as in Rex: what answers it is the fold control that comes into view at its end. */
.dev-toggle {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
  height: 25px;
  border: none;
  background: transparent;
  padding: 0 0 0 8px;
  border-radius: 7px;
  /* One point smaller than the titles of the rows below it, and semibold, as the heads of the hosts are in Rex. */
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  cursor: pointer;
  text-align: left;
}
.dev-toggle:focus-visible {
  box-shadow: var(--focus-ring);
}
.dev-icon {
  flex: none;
  margin-right: 11px;
  /* The icon is as large as the em of its own box. */
  font-size: 18px;
}
.dev-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.dev-note {
  flex: none;
  font-size: 11px;
  font-weight: 500;
  color: var(--text-tertiary);
}
.dev-note[data-host-status="paused"] {
  color: color-mix(in srgb, var(--accent-orange, #ff9f0a) 85%, var(--text-primary));
}
.dev-tally {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  margin-right: 2px;
}
.dev-count {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}
.dev-count small {
  font-size: 11px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  color: var(--text-tertiary);
}
/* The fold control comes into view with the pointer, and stays while the Mac is folded, since then it is the only sign of what the
   head hides. */
.dev-fold {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  margin-right: 2px;
  border-radius: 6px;
  cursor: pointer;
  opacity: 0;
  transition: opacity 0.12s ease;
}
.dev-head:is(:hover, :focus-within) .dev-fold,
.dev-head.folded .dev-fold {
  opacity: 1;
}
.dev-fold:hover {
  background: var(--ws-hover);
}

/* Project heads: the name of the project, and the tally of what runs in it. */
.proj-head {
  display: flex;
  align-items: center;
  gap: 4px;
  min-height: 30px;
  padding: 7px 0 1px;
}
.proj-toggle {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 6px;
  height: 24px;
  border: none;
  background: transparent;
  padding: 0 6px;
  border-radius: 7px;
  font-size: 12px;
  font-weight: 560;
  color: color-mix(in srgb, var(--text-primary) 76%, transparent);
  cursor: pointer;
  text-align: left;
}
.proj-toggle:hover {
  background: var(--ws-hover);
  color: var(--text-primary);
}
.proj-toggle:focus-visible {
  box-shadow: var(--focus-ring);
}
.proj-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.chevron {
  flex: 0 0 auto;
  width: 10px;
  height: 10px;
  margin-left: -1px;
  fill: none;
  stroke: var(--text-tertiary);
  stroke-width: 1.7;
  stroke-linecap: round;
  stroke-linejoin: round;
  transform: rotate(90deg);
  transition: transform 0.15s ease;
}
.chevron.closed {
  transform: rotate(0deg);
}
@media (prefers-reduced-motion: reduce) {
  .chevron {
    transition: none;
  }
}
.badge {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 16px;
  height: 16px;
  padding: 0 5px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.badge-todo {
  cursor: pointer;
  background: var(--ws-hover);
  color: var(--text-tertiary);
  font-weight: 500;
}
.badge-todo:hover {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}
.plus-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  opacity: 0;
  transition: opacity 0.12s ease;
}
.proj-head:is(:hover, :focus-within) .plus-btn,
.dev-head:is(:hover, :focus-within) .plus-btn {
  opacity: 1;
}
.plus-btn:hover {
  background: var(--ws-hover);
  color: var(--accent);
}
.plus-btn:focus-visible {
  box-shadow: var(--focus-ring);
}
.plus-btn svg,
.recent-plus {
  width: 11px;
  height: 11px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.6;
  stroke-linecap: round;
}

/* Sessions: one line each. The avatar, the title and what is said about it, and at the end of the line the state. */
.sess-list {
  list-style: none;
  margin: 1px 0 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.sess-item {
  position: relative;
  --elbow-y: 16px;
  --tree-indigo: color-mix(in srgb, #7375ef 80%, var(--text-primary));
}
.sess-item.fold-item {
  --elbow-y: 14px;
}
.tree-guide {
  position: absolute;
  top: -1px;
  bottom: 0;
  left: -7px;
  --rail: 1px solid color-mix(in srgb, var(--text-tertiary) 45%, transparent);
  border-left: var(--rail);
  pointer-events: none;
}
.tree-guide.edge::after {
  content: "";
  position: absolute;
  top: var(--elbow-y);
  left: 0;
  width: 7px;
  border-top: var(--rail);
}
.tree-guide.last {
  bottom: auto;
  height: calc(var(--elbow-y) + 1px);
}
.tree-guide.adopted {
  --rail: 1px dashed var(--tree-indigo);
  opacity: 0.68;
}
.tree-guide.stem {
  z-index: 1;
  top: 22px;
  bottom: 0;
  left: 7px;
}
.tree-toggle {
  position: absolute;
  z-index: 1;
  top: 5px;
  left: 0;
  width: 15px;
  height: 22px;
  padding: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-tertiary);
  cursor: pointer;
}
.tree-toggle .chevron {
  margin-left: 0;
}
.tree-toggle:hover { background: var(--ws-hover); }
.fold-row {
  position: relative;
  appearance: none;
  width: 100%;
  height: 28px;
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 0 8px 0 5px;
  border: 0;
  border-radius: var(--ws-radius);
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 500;
  text-align: left;
  cursor: pointer;
}
.fold-row:hover {
  background: var(--ws-hover);
  color: var(--text-primary);
}
.fold-row:active {
  background: var(--ws-selected);
}
.fold-row:focus-visible {
  box-shadow: var(--focus-ring);
}
.fold-row .chevron {
  flex: none;
  width: 11px;
  height: 11px;
  margin-left: 0;
}
.fold-logos {
  flex: none;
  display: inline-flex;
  align-items: center;
  margin: -1px 0 -1px -1px;
}
.fold-logo {
  position: relative;
  display: inline-flex;
  padding: 1px;
}
/* Carve a 1.5px transparent moat around the front neighbor so the cutout reveals the true row
   surface across light, dark, hover, active, and translucent macOS vibrancy materials. */
.fold-logo + .fold-logo {
  margin-left: -5px;
  -webkit-mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 18 18'%3E%3Cdefs%3E%3Cmask id='m'%3E%3Crect width='18' height='18' fill='white'/%3E%3Crect x='-13.5' y='-0.5' width='19' height='19' rx='6.3' fill='black'/%3E%3C/mask%3E%3C/defs%3E%3Crect width='18' height='18' fill='white' mask='url(%23m)'/%3E%3C/svg%3E") 0 0 / 100% 100% no-repeat;
  mask: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 18 18'%3E%3Cdefs%3E%3Cmask id='m'%3E%3Crect width='18' height='18' fill='white'/%3E%3Crect x='-13.5' y='-0.5' width='19' height='19' rx='6.3' fill='black'/%3E%3C/mask%3E%3C/defs%3E%3Crect width='18' height='18' fill='white' mask='url(%23m)'/%3E%3C/svg%3E") 0 0 / 100% 100% no-repeat;
}
.fold-label {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.tree-tag {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-left: 4px;
  font-size: 10px;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
  color: var(--text-secondary);
}
.tree-tag.silent { min-width: 12px; }
.tree-tag.silent .tree-icon { flex: none; }
.tree-tag.silent span {
  max-width: 8em;
  overflow: hidden;
  text-overflow: ellipsis;
}
.tree-tag:is(.tally, .inbox) {
  padding: 1px 4px;
  background: var(--ws-hover);
  border-radius: 5px;
}
.tree-icon {
  width: 12px;
  height: 12px;
  stroke: currentColor;
  stroke-width: 1.75;
  fill: none;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.tree-icon.bubble {
  width: 16px;
  height: 16px;
  color: var(--tree-indigo);
}
.sess-status-dot.supervisor { background: var(--tree-indigo); }
.sess {
  /* The row contains its own screen-reader text (`.sr-only` is absolute). Without a positioned row that text is laid
     out against the sidebar frame, outside the scrolling list, so it is not clipped by the list and makes the whole
     page scrollable: a wheel gesture at the end of the list then moved the window's content. */
  position: relative;
  --sess-cutout: var(--ws-soft);
  appearance: none;
  width: 100%;
  height: 32px;
  display: flex;
  align-items: center;
  padding: 0 9px 0 8px;
  border: 0;
  border-radius: var(--ws-radius);
  background: transparent;
  color: var(--text-primary);
  text-align: left;
  cursor: pointer;
}
.sess.located::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: inherit;
  pointer-events: none;
  background: var(--ws-hover);
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--text-tertiary) 45%, transparent);
  animation: locate-pulse 1.2s ease-out both;
}
@keyframes locate-pulse {
  0%, 100% { opacity: 0; }
  20% { opacity: 1; }
}
@media (prefers-reduced-motion: reduce) {
  .sess.located::after {
    content: none;
    animation: none;
  }
}
.sess:hover {
  background: var(--ws-hover);
  --sess-cutout: color-mix(in srgb, var(--text-primary) 6%, var(--ws-soft));
}
.sess:active {
  background: var(--ws-selected);
  --sess-cutout: color-mix(in srgb, var(--text-primary) 14%, var(--ws-soft));
}
.sess:focus-visible {
  box-shadow: var(--focus-ring);
}
.sess.selected,
.sess.selected:hover {
  --sess-cutout: color-mix(in srgb, var(--text-primary) 14%, var(--ws-soft));
  background: linear-gradient(#ffffff0a, #fff0 40%, #ffffff03), var(--ws-selected);
  box-shadow: var(--ws-rim);
}
.sess.ended {
  opacity: 0.55;
}
.tree-toggle + .sess {
  padding-left: 18px;
}
.material-translucent .sess {
  --sess-cutout: color-mix(in srgb, var(--ws-paper) 16%, var(--ws-soft));
}
.sess-avatar {
  --cutout: var(--sess-cutout);
  position: relative;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  margin-right: 9px;
}
/* The corner below the avatar is the mark's (docs/specs/session-marks.md), so the state sits at the top. */
.sess-status-dot {
  position: absolute;
  right: -2.5px;
  top: -2.5px;
  width: 7px;
  height: 7px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 1.25px solid var(--sess-cutout);
}
.sess-status-dot.working {
  background: var(--ind-working, #30d158);
}
.sess-status-dot.waitingChildren,
.sess-status-dot.parkedOnBackground {
  background: var(--accent);
}
.sess-status-dot.waiting {
  background: var(--accent-orange, #ff9f0a);
}
/* Solid, so that the tile under the dot does not show through it. */
.sess-status-dot.idle {
  background: #8e8e93;
}
.sess-title {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 13px;
  line-height: 18px;
  font-weight: 500;
}
.sess.selected .sess-title {
  font-weight: 600;
}
.sess-kind,
.fork-mini,
.ij-mini,
.away-glyph {
  flex: none;
  margin-left: 6px;
}
.sess-kind {
  font-size: 11.5px;
  color: var(--text-tertiary);
}
.fork-mini {
  display: inline-flex;
  color: var(--text-tertiary);
}
.fork-mini svg {
  width: 12px;
  height: 12px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.9;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.ij-mini {
  font-size: 12px;
  color: var(--accent);
}
.away-glyph {
  display: inline-flex;
  color: var(--text-tertiary);
}
.away-glyph svg {
  width: 12px;
  height: 12px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.9;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.away-glyph.mute {
  color: color-mix(in srgb, var(--accent-orange, #ff9f0a) 80%, var(--text-secondary));
}
:deep(.mark-pill) {
  flex: 0 1 auto;
  margin-left: 6px;
}

/* The state, at the end of the line. */
.sess-state {
  flex: none;
  min-width: 26px;
  margin-left: 8px;
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
}
.sess-ind {
  min-width: 0;
}
.sess-time {
  font-size: 11.5px;
  color: var(--text-tertiary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.sess.selected .sess-time {
  color: var(--text-secondary);
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  padding: 0;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}
.sess-empty {
  padding: 8px 10px;
  font-size: 12px;
  color: var(--text-tertiary);
}

/* Recent projects. */
.group.recent {
  margin-top: 8px;
}
.recent-row {
  appearance: none;
  width: 100%;
  display: flex;
  align-items: center;
  gap: 9px;
  height: 32px;
  padding: 0 10px 0 11px;
  border: 0;
  border-radius: var(--ws-radius);
  background: transparent;
  color: var(--text-secondary);
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}
.recent-row:hover {
  background: var(--ws-hover);
  color: var(--text-primary);
}
.recent-row:active {
  background: var(--ws-selected);
}
.recent-row:focus-visible {
  box-shadow: var(--focus-ring);
}
.recent-folder {
  flex: none;
  width: 15px;
  height: 15px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.6;
  stroke-linejoin: round;
  opacity: 0.8;
}
.recent-name {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.recent-plus {
  flex: none;
  opacity: 0;
}
.recent-row:is(:hover, :focus-visible) .recent-plus {
  opacity: 1;
  color: var(--accent);
}
</style>
