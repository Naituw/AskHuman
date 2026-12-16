<script setup lang="ts">
// The session list of the Agent sidebar (spec gui-agent-console C5/C6/R3): sessions grouped by project, plus a folding
// "recent projects" section. The title bar row, the new task row and the filter above it are `SidebarHead`.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentRecord } from "../../lib/types";
import { recordSelectionKey, type ConsoleHost } from "../../lib/desktopV7";
import BrandBadge from "../setup/BrandBadge.vue";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import StatusInd from "./StatusInd.vue";
import SessionMarkMenuItems from "../../components/SessionMarkMenuItems.vue";
import InboxRowMenu from "../popup/InboxRowMenu.vue";
import { useSessionMarks } from "../../lib/useSessionMarks";
import { markBlockOf } from "../../lib/sessionMarkHosts";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";
import { displayProjectPath, isInProject } from "../../lib/projectPath";
import { indState, type ProjectGroup, UNKNOWN_PROJECT_KEY } from "./model";

const { t } = useI18n();

const props = defineProps<{
  groups: ProjectGroup[];
  /** 无活跃会话的最近项目（workspace 索引）。 */
  recent: { path: string; label: string }[];
  selectedId: string | null;
  /** Whether a supported platform terminal is available for the plus entry. */
  newTaskSupported: boolean;
  /** 项目 key（git 根）→ 待办数。 */
  todoCounts: Record<string, number>;
  /** 相对时间重算锚点（父级 1s 心跳）。 */
  nowMs: number;
  /** Sessions that were set on their own to away or "stop using AskHuman", by session id (glyph at the row's end). */
  awayModes?: Record<string, "away" | "mute">;
  /** Paired remote Mac hosts (for rendering offline/disconnected status banners in multi-Mac view). */
  remoteHosts?: readonly ConsoleHost[];
  /** Whether Mac badges should be shown on groups (true in multi-Mac aggregate view). */
  showHostHeaders?: boolean;
}>();

const emit = defineEmits<{
  select: [sessionKey: string];
  plus: [projectPath: string, hostId?: string];
  /** 点击项目头待办徽标：打开该项目的待办窗口（待办是项目级的）。 */
  todos: [projectPath: string];
  /** The mark editor was asked for from a row's menu (docs/specs/session-marks.md); the page hosts it. */
  editMark: [record: AgentRecord, at: { x: number; y: number }];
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
function editMark(): void {
  const open = markMenu.value;
  markMenu.value = null;
  if (open) emit("editMark", open.record, { x: open.x, y: open.y });
}

// 分组折叠（localStorage 持久化；key = 分组 key）。
const COLLAPSE_KEY = "askhuman.console.collapsed";
function loadCollapsed(): Set<string> {
  try {
    const v = localStorage.getItem(COLLAPSE_KEY);
    if (v) return new Set(JSON.parse(v) as string[]);
  } catch {
    /* 忽略 */
  }
  return new Set();
}
const collapsed = ref<Set<string>>(loadCollapsed());
function toggleCollapse(key: string): void {
  const next = new Set(collapsed.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  collapsed.value = next;
  try {
    localStorage.setItem(COLLAPSE_KEY, JSON.stringify([...next]));
  } catch {
    /* 忽略持久化失败 */
  }
}

const RECENT_KEY = "__recent__";

/** 组收起时仍显示工作中的会话（含等待回答；用户定案）——只收起安静的。 */
function visibleItems(g: ProjectGroup): AgentRecord[] {
  if (!collapsed.value.has(g.key)) return g.items;
  return g.items.filter((a) => a.state === "working");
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

/** The word under a title: what the session is doing, in the colour of its status dot. */
function stateText(a: AgentRecord): string {
  const state = indState(a);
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
  <nav class="ws-list sidebar" data-tauri-drag-region :aria-label="t('agents.title')">
    <section
      v-for="g in groups"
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
          >☑{{ todoCount(g) }}</span>
        </button>
        <!-- The Mac is named on the groups of the other Macs; the groups without a name are this Mac's. -->
        <span
          v-if="showHostHeaders && g.hostName && g.hostId && g.hostId !== 'local'"
          class="host-pill"
          :data-host-status="g.hostStatus || 'online'"
          :title="g.hostStatus === 'paused' ? t('console.macs.receivePaused') : g.hostStatus === 'offline' ? t('console.macs.offline') : g.hostStatus === 'disconnected' ? t('console.macs.brokerDisconnected') : g.hostName"
        ><DeviceIcon :icon="g.hostIcon" fallback="imac" class="host-pill-icon" />{{ g.hostName }}</span>
        <button
          v-if="newTaskSupported && g.path && g.online !== false"
          class="plus-btn"
          type="button"
          :title="t('console.newTask')"
          :aria-label="t('console.newTask')"
          @click="emit('plus', g.path, g.hostId)"
        >
          <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M6 2v8M2 6h8" /></svg>
        </button>
      </div>
      <ul v-show="visibleItems(g).length || !collapsed.has(g.key)" class="sess-list">
        <li v-for="a in visibleItems(g)" :key="recordSelectionKey(a)" class="sess-item">
          <button
            class="sess"
            type="button"
            :class="{ selected: recordSelectionKey(a) === selectedId, ended: a.state === 'ended', offline: g.online === false }"
            :aria-current="recordSelectionKey(a) === selectedId ? 'true' : undefined"
            @click="emit('select', recordSelectionKey(a))"
            @contextmenu="openMarkMenu($event, a)"
          >
            <span class="sess-avatar" :class="indState(a)" :title="kindLabel(a.kind)">
              <BrandBadge
                :id="resolveAgentBadgeId(a.kind)"
                size="compact"
                :mark="markFor(a)"
              />
              <span
                v-if="indState(a) !== 'ended'"
                class="sess-status-dot"
                :class="indState(a)"
                :data-status="indState(a)"
                aria-hidden="true"
              />
            </span>
            <span class="sess-title">{{ a.title || t("agents.untitled") }}</span>
            <MarkLabelPill :mark="markFor(a)" />
            <span v-if="!hasAgentBadge(a.kind)" class="sess-kind">{{ kindLabel(a.kind) }}</span>
            <span
              v-if="a.forkedFromSessionId"
              class="fork-mini"
              :title="t('agents.forkedFrom', { id: forkParentLabel(a) })"
              :aria-label="t('agents.forkedFrom', { id: forkParentLabel(a) })"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="6" cy="5" r="2.2" /><circle cx="6" cy="19" r="2.2" /><circle cx="18" cy="8" r="2.2" /><path d="M6 7.2v9.6M18 10.2c0 3.6-3.4 4.6-8.4 5.4" /></svg>
            </span>
            <span v-if="a.pendingInterject" class="ij-mini" :title="t('agents.pendingInterject')">✉</span>
            <!-- Only sessions that were set on their own carry a glyph (spec special-replies D25). -->
            <span
              v-if="awayModes?.[recordSelectionKey(a)]"
              class="away-glyph"
              :class="awayModes[recordSelectionKey(a)]"
              :title="awayModes[recordSelectionKey(a)] === 'away' ? t('console.away.glyphAway') : t('console.away.glyphMute')"
              :aria-label="awayModes[recordSelectionKey(a)] === 'away' ? t('console.away.glyphAway') : t('console.away.glyphMute')"
              :data-glyph="awayModes[recordSelectionKey(a)]"
            >
              <svg v-if="awayModes[recordSelectionKey(a)] === 'away'" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" /></svg>
              <svg v-else viewBox="0 0 24 24" aria-hidden="true"><path d="M8.7 3A6 6 0 0 1 18 8a21.3 21.3 0 0 0 .6 5" /><path d="M17 17H3s3-2 3-9a4.67 4.67 0 0 1 .3-1.7" /><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" /><path d="m2 2 20 20" /></svg>
            </span>
            <!-- The end of the line is where the state is shown, as on the rows of Rex: an animation while the session works, a bell
                 while it waits for an answer, and when it is quiet the time of its last word. -->
            <span class="sess-state" :class="indState(a)" :title="stateTitle(a)">
              <StatusInd v-if="indState(a) === 'working' || indState(a) === 'waiting'" :state="indState(a)" class="sess-ind" />
              <time v-else class="sess-time">{{ rowTime(a) }}</time>
              <span class="sr-only">{{ stateText(a) }}</span>
            </span>
          </button>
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
    <section v-if="newTaskSupported && recent.length" class="group recent">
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
    <InboxRowMenu v-if="markMenu" :x="markMenu.x" :y="markMenu.y" :row-actions="false" @close="markMenu = null">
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

/* Project heads: the name of the project, the tally of what runs in it, and the Mac it is on. */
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
.host-pill {
  flex: 0 1 auto;
  min-width: 0;
  max-width: 46%;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
  font-size: 11px;
  color: var(--text-secondary);
}
.host-pill-icon {
  flex: none;
  width: 12px;
  height: 12px;
}
.host-pill[data-host-status="offline"],
.host-pill[data-host-status="disconnected"] {
  color: var(--text-tertiary);
}
.host-pill[data-host-status="paused"] {
  color: color-mix(in srgb, var(--accent-orange, #ff9f0a) 85%, var(--text-primary));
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
.proj-head:is(:hover, :focus-within) .plus-btn {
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
  display: block;
}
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
