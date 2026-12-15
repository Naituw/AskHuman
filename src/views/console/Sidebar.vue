<script setup lang="ts">
// 控制台边栏（spec gui-agent-console C5/C6/R3）：项目分组会话 + 「最近项目」折叠区 + 「＋」。
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentRecord } from "../../lib/types";
import { recordSelectionKey, type ConsoleHost } from "../../lib/desktopV7";
import BrandBadge from "../setup/BrandBadge.vue";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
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

function workingCount(g: ProjectGroup): number {
  return g.items.filter((a) => a.state === "working").length;
}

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
  <aside class="sidebar">
    <section
      v-for="g in groups"
      :key="g.key"
      class="group"
      :class="{ 'group-offline': g.online === false }"
      :data-host-id="g.hostId || 'local'"
    >
      <div class="proj-head">
        <button class="proj-toggle" @click="toggleCollapse(g.key)">
          <svg class="chevron" :class="{ closed: collapsed.has(g.key) }" viewBox="0 0 12 12">
            <path d="M4 2.5 L8 6 L4 9.5" fill="none" stroke="currentColor" stroke-width="1.6"
              stroke-linecap="round" stroke-linejoin="round" />
          </svg>
          <span class="proj-name" :title="displayProjectPath(g.path) || undefined">{{ g.label }}</span>
          <span
            v-if="showHostHeaders && g.hostName"
            class="host-pill"
            :data-host-status="g.hostStatus || 'online'"
            :title="g.hostStatus === 'paused' ? t('console.macs.receivePaused') : g.hostStatus === 'offline' ? t('console.macs.offline') : g.hostStatus === 'disconnected' ? t('console.macs.brokerDisconnected') : g.hostName"
          ><DeviceIcon :icon="g.hostIcon" fallback="imac" class="host-pill-icon" />{{ g.hostName }}</span>
          <span v-if="workingCount(g)" class="badge badge-working">{{ workingCount(g) }}</span>
          <!-- 待办徽标：钉在组头行内（working 徽标之后），独立可点（打开该项目待办窗口）。
               嵌套在 toggle 按钮内故用 span + click.stop（避免非法嵌套 button）。 -->
          <span
            v-if="(!g.hostId || g.hostId === 'local') && g.key !== UNKNOWN_PROJECT_KEY && todoCount(g)"
            class="badge badge-todo"
            role="button"
            :title="t('agents.openTodos')"
            :aria-label="t('agents.openTodos')"
            @click.stop="emit('todos', g.path)"
          >☑{{ todoCount(g) }}</span>
        </button>
        <button
          v-if="newTaskSupported && g.path && g.online !== false"
          class="plus-btn"
          :title="t('console.newTask')"
          :aria-label="t('console.newTask')"
          @click="emit('plus', g.path, g.hostId)"
        >
          <svg viewBox="0 0 12 12"><path d="M6 2v8M2 6h8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>
        </button>
      </div>
      <ul v-show="visibleItems(g).length || !collapsed.has(g.key)" class="sess-list">
        <li
          v-for="a in visibleItems(g)"
          :key="recordSelectionKey(a)"
          class="sess"
          :class="{ selected: recordSelectionKey(a) === selectedId, ended: a.state === 'ended', offline: g.online === false }"
          @click="emit('select', recordSelectionKey(a))"
          @contextmenu="openMarkMenu($event, a)"
        >
          <span class="sess-avatar" :class="indState(a)" :title="kindLabel(a.kind)">
            <BrandBadge
              :id="resolveAgentBadgeId(a.kind)"
              size="row"
              class="sess-badge"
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
          <span class="sess-main">
            <span class="sess-title">{{ a.title || t("agents.untitled") }}</span>
            <span class="sess-sub">
              <MarkLabelPill :mark="markFor(a)" />
              <span v-if="a.forkedFromSessionId" class="fork-mini">
                {{ t("agents.forkedFrom", { id: forkParentLabel(a) }) }}
              </span>
              <span v-if="a.forkedFromSessionId" aria-hidden="true"> · </span>
              <template v-if="!hasAgentBadge(a.kind)">{{ kindLabel(a.kind) }} · </template>{{ rowTime(a) }}
              <span v-if="a.pendingInterject" class="ij-mini" :title="t('agents.pendingInterject')">✉</span>
            </span>
          </span>
          <!-- Only sessions that were set on their own carry a glyph (spec special-replies D25). -->
          <span
            v-if="awayModes?.[recordSelectionKey(a)]"
            class="away-glyph"
            :class="awayModes[recordSelectionKey(a)]"
            :title="awayModes[recordSelectionKey(a)] === 'away' ? t('console.away.glyphAway') : t('console.away.glyphMute')"
            :aria-label="awayModes[recordSelectionKey(a)] === 'away' ? t('console.away.glyphAway') : t('console.away.glyphMute')"
            :data-glyph="awayModes[recordSelectionKey(a)]"
          >
            <svg v-if="awayModes[recordSelectionKey(a)] === 'away'" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z" /></svg>
            <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8.7 3A6 6 0 0 1 18 8a21.3 21.3 0 0 0 .6 5" /><path d="M17 17H3s3-2 3-9a4.67 4.67 0 0 1 .3-1.7" /><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" /><path d="m2 2 20 20" /></svg>
          </span>
        </li>
        <li
          v-if="!collapsed.has(g.key) && g.items.length === 0"
          class="sess-empty"
        >
          {{ t("console.noSessions") }}
        </li>
      </ul>
    </section>

    <!-- 最近项目折叠区（C5）-->
    <section v-if="newTaskSupported && recent.length" class="group recent">
      <div class="proj-head">
        <button class="proj-toggle" @click="toggleCollapse(RECENT_KEY)">
          <svg class="chevron" :class="{ closed: collapsed.has(RECENT_KEY) }" viewBox="0 0 12 12">
            <path d="M4 2.5 L8 6 L4 9.5" fill="none" stroke="currentColor" stroke-width="1.6"
              stroke-linecap="round" stroke-linejoin="round" />
          </svg>
          <span class="proj-name secondary">{{ t("console.recentProjects") }}</span>
        </button>
      </div>
      <ul v-show="!collapsed.has(RECENT_KEY)" class="sess-list">
        <li v-for="p in recent" :key="p.path" class="recent-row">
          <span class="recent-name" :title="displayProjectPath(p.path)">{{ p.label }}</span>
          <button
            class="plus-btn always"
            :title="t('console.newTask')"
            :aria-label="t('console.newTask')"
            @click="emit('plus', p.path)"
          >
            <svg viewBox="0 0 12 12"><path d="M6 2v8M2 6h8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>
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
  </aside>
</template>

<style scoped>
.sidebar {
  flex: 0 0 248px;
  min-width: 0;
  overflow-y: auto;
  padding: 10px 8px 16px;
  border-right: var(--hairline) solid var(--border);
}
.group {
  margin-bottom: 10px;
}
.group-offline {
  opacity: 0.65;
}
.host-pill {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  font-size: 10px;
  font-weight: 500;
  padding: 0 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  color: var(--accent);
}
.host-pill-icon {
  width: 11px;
  height: 11px;
}
.host-pill[data-host-status="offline"],
.host-pill[data-host-status="disconnected"] {
  background: color-mix(in srgb, var(--text-tertiary) 18%, transparent);
  color: var(--text-secondary);
}
.host-pill[data-host-status="paused"] {
  background: color-mix(in srgb, var(--accent-orange, #ff9f0a) 15%, transparent);
  color: color-mix(in srgb, var(--accent-orange, #ff9f0a) 85%, var(--text-primary));
}
.group.recent {
  margin-top: 18px;
}
.proj-head {
  display: flex;
  align-items: center;
  gap: 2px;
}
.proj-head:hover .plus-btn {
  opacity: 1;
}
.proj-toggle {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 5px;
  border: none;
  background: transparent;
  padding: 3px 4px;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 700;
  color: var(--text-secondary);
  cursor: pointer;
  text-align: left;
}
.proj-toggle:hover {
  background: color-mix(in srgb, var(--text-primary) 6%, transparent);
}
.proj-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.proj-name.secondary {
  text-transform: uppercase;
  letter-spacing: 0.04em;
  font-size: 11px;
}
.chevron {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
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
  padding: 0 4px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
}
.badge-working {
  background: color-mix(in srgb, #30d158 20%, transparent);
  color: #248a3d;
}
/* 待办徽标：组头行内的可点击元素（打开该项目的待办窗口），独立 hover 高亮。 */
.badge-todo {
  cursor: pointer;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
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
  width: 20px;
  height: 20px;
  padding: 0;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
  opacity: 0;
  transition: opacity 0.12s ease;
}
.plus-btn.always,
.recent-row:hover .plus-btn {
  opacity: 1;
}
.plus-btn:hover {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--accent);
}
.plus-btn svg {
  width: 11px;
  height: 11px;
}
.sess-list {
  list-style: none;
  margin: 2px 0 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
}
.sess {
  --sess-cutout: var(--bg, #f5f5f5);
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 5px 8px;
  border-radius: 7px;
  cursor: pointer;
}
.sess:hover {
  background: color-mix(in srgb, var(--text-primary) 6%, transparent);
  --sess-cutout: color-mix(in srgb, var(--text-primary) 6%, var(--bg, #f5f5f5));
}
.sess.selected {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  --sess-cutout: color-mix(in srgb, var(--accent) 14%, var(--bg, #f5f5f5));
}
.sess.ended {
  opacity: 0.55;
}
.sess-avatar {
  --cutout: var(--sess-cutout);
  position: relative;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
/* Gentle bounce on the Agent logo while the session is waiting for a human reply. */
.sess-avatar.waiting .sess-badge {
  animation: agent-wait-bounce 1.3s ease-in-out infinite;
}
/* The corner below the avatar is the mark's (docs/specs/session-marks.md), so the state sits at the top. */
.sess-status-dot {
  position: absolute;
  right: -2.5px;
  top: -2.5px;
  width: 8.5px;
  height: 8.5px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 1.5px solid var(--sess-cutout);
}
.sess-status-dot.working {
  background: var(--ind-working, #30d158);
  box-shadow: 0 0 5px color-mix(in srgb, var(--ind-working, #30d158) 50%, transparent);
  animation: sess-dot-pulse 1.8s ease-in-out infinite;
}
.sess-status-dot.waiting {
  background: var(--accent-orange, #ff9f0a);
  box-shadow: 0 0 5px color-mix(in srgb, var(--accent-orange, #ff9f0a) 55%, transparent);
}
.sess-status-dot.idle {
  background: var(--text-tertiary, #8e8e93);
}
@keyframes agent-wait-bounce {
  0%,
  100% {
    transform: translateY(0);
  }
  50% {
    transform: translateY(-2px);
  }
}
@keyframes sess-dot-pulse {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.58;
  }
}
@media (prefers-reduced-motion: reduce) {
  .sess-avatar.waiting .sess-badge,
  .sess-status-dot.working {
    animation: none;
  }
}
.sess-main {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  flex-direction: column;
}
.sess-title {
  font-size: 12.5px;
  font-weight: 500;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.sess-sub {
  font-size: 11px;
  color: var(--text-tertiary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.fork-mini {
  color: var(--accent);
  font-weight: 600;
}
.sess-sub .mark-pill {
  --pill-h: 14px;
  --pill-fs: 10px;
  margin-right: 6px;
  vertical-align: middle;
}
.ij-mini {
  color: var(--accent);
  margin-left: 4px;
}
.away-glyph {
  flex: none;
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  align-self: center;
  padding-left: 6px;
}
.away-glyph svg {
  width: 13px;
  height: 13px;
}
.away-glyph.away {
  color: var(--accent-orange, #ff9f0a);
}
.away-glyph.mute {
  color: var(--text-tertiary);
}
.sess-empty {
  padding: 4px 8px;
  font-size: 11px;
  color: var(--text-tertiary);
}
.recent-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 8px 4px 20px;
  border-radius: 7px;
  font-size: 12px;
  color: var(--text-secondary);
}
.recent-row:hover {
  background: color-mix(in srgb, var(--text-primary) 5%, transparent);
}
.recent-name {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
