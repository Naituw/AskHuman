<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import type { AgentRecord } from "../../lib/types";
import { useSessionMarks } from "../../lib/useSessionMarks";
import type { ConsoleHost } from "../../lib/desktopV7";
import { displayProjectPath } from "../../lib/projectPath";
import { isOtherMac } from "../../lib/sessionMarkStore";
import { markBlockOf } from "../../lib/sessionMarkHosts";
import SessionMarkMenuItems from "../../components/SessionMarkMenuItems.vue";
import { UNKNOWN_PROJECT_KEY } from "../console/model";
import { MAX_VISUAL_DEPTH } from "../console/tree";
import InboxRowMenu from "./InboxRowMenu.vue";
import SessionToolMenuItems from "./SessionToolMenuItems.vue";
import { agentPopoverSessionTools, type SessionTool } from "./sessionTools";
import StatusInd from "../console/StatusInd.vue";
import ChildDirectory from "../console/ChildDirectory.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import {
  agentDurationMinutes, formatAgentAction, type AgentPopoverRow, type PopupAgentStatusSummary,
} from "./agentStatusModel";
import type { AgentDurationAnchors } from "./usePopupAgentStatus";

const props = defineProps<{
  anchor: HTMLElement;
  hosts?: readonly ConsoleHost[];
  summary: PopupAgentStatusSummary;
  nowMs: number;
  anchors?: AgentDurationAnchors;
  newTaskSupported?: boolean;
  autoFocus?: boolean;
}>();
const emit = defineEmits<{
  close: [restoreFocus?: boolean];
  openAgent: [hostId: string, sessionId: string];
  openWindow: [];
  openNewTask: [];
  rowTool: [tool: SessionTool, record: AgentRecord];
  editMark: [record: AgentRecord, at: { x: number; y: number }];
  menuOpenChange: [open: boolean];
  pointerEnter: [];
  pointerLeave: [];
}>();
const { t } = useI18n();
const { markOf } = useSessionMarks();
const markFor = (a: AgentRecord) => markOf(a.kind, a.sessionId, isOtherMac(a.hostId) ? a.hostId : null);
const prefix = "popup.workspace.agentStatus.";
const panel = ref<HTMLElement>();
const position = ref({});
function place() {
  const { left, top } = props.anchor.getBoundingClientRect();
  const width = Math.min(400, window.innerWidth - 16);
  position.value = {
    left: Math.max(8, Math.min(left, window.innerWidth - width - 8)) + "px",
    bottom: window.innerHeight - top + 8 + "px",
    maxHeight: Math.min(640, Math.max(160, top - 16)) + "px",
  };
}
function duration(node: AgentPopoverRow) {
  if (!node.active) return "";
  const minutes = agentDurationMinutes(
    node.record,
    props.nowMs,
    props.anchors?.elapsedAtMs.get(node.key) ?? props.nowMs,
    props.anchors?.waitingSinceSecs.get(node.key),
  );
  if (!minutes) return t(prefix + "durationLessMin");
  if (minutes < 60) return t(prefix + "durationMin", { m: minutes });
  return t(prefix + "durationHM", { h: Math.floor(minutes / 60), m: minutes % 60 });
}
type TimedRow = AgentPopoverRow & { time: string };
const devices = computed(() => props.summary.devices.map(device => ({
  ...device,
  projects: device.projects.map(project => ({
    ...project,
    rows: project.rows.map(item => ({ ...item, time: duration(item) })),
  })),
})));
function timeTitle({ quiescence, time }: TimedRow) {
  return t(prefix + (quiescence === "waitingHuman" ? "waitingTitle" : "elapsedTitle"), { time });
}
function rowTooltip({ record, quiescence, time, active }: TimedRow) {
  if (!active) return [record.title || t("agents.untitled"), t("agents.state.idle")].join("\n");
  const stateLabel = t(prefix + (quiescence.startsWith("waiting") || quiescence === "parkedOnBackground" ? quiescence : "running"));
  return [record.title || t("agents.untitled"), `${stateLabel} · ${time}`, formatAgentAction(record)].filter(Boolean).join("\n");
}

const contextMenu = ref<{ key: string; x: number; y: number } | null>(null);
const menuRow = computed(() => {
  const key = contextMenu.value?.key;
  if (!key) return;
  for (const device of props.summary.devices) {
    for (const project of device.projects) {
      const row = project.rows.find(item => item.key === key);
      if (row) return row;
    }
  }
});
watch(menuRow, row => { if (!row) contextMenu.value = null; });
watch(() => Boolean(contextMenu.value), open => emit("menuOpenChange", open));
const menuTools = computed(() => {
  const record = menuRow.value?.record;
  return record ? agentPopoverSessionTools({
    sessionId: record.sessionId, cwd: record.cwd, isRemote: isOtherMac(record.hostId), unknownProjectKey: UNKNOWN_PROJECT_KEY,
  }) : [];
});
const markMenuBlocked = computed(() => {
  const record = menuRow.value?.record;
  if (!record || !isOtherMac(record.hostId)) return;
  const block = markBlockOf(props.hosts?.find(host => host.hostId === record.hostId));
  return block ? t(`sessionMarks.remote.${block}`, { mac: record.hostName || record.hostId }) : undefined;
});
function openContextMenu(event: MouseEvent, item: AgentPopoverRow) {
  event.preventDefault();
  contextMenu.value = { key: item.key, x: event.clientX, y: event.clientY };
}
function closeMenu() {
  const key = contextMenu.value?.key;
  contextMenu.value = null;
  nextTick(() => {
    if (contextMenu.value) return;
    const active = document.activeElement;
    if (key && (!active?.isConnected || active === document.body || active === document.documentElement)) {
      navButtons().find(el => el.dataset.sessionKey === key)?.focus();
    }
  });
}
function chooseTool(tool: SessionTool) {
  const { record } = menuRow.value!;
  closeMenu();
  if (tool !== "copyId") emit("close");
  emit("rowTool", tool, record);
}
function editMark() {
  const { record } = menuRow.value!;
  const { x, y } = contextMenu.value!;
  closeMenu();
  emit("close");
  emit("editMark", record, { x, y });
}

function choose(a?: AgentRecord) {
  emit("close");
  if (a) emit("openAgent", a.hostId ?? "local", a.sessionId);
  else emit("openWindow");
}
function chooseNewTask() {
  emit("close");
  emit("openNewTask");
}
function dismiss() { emit("close"); }
function outside(event: PointerEvent) {
  const target = event.target as Node | null;
  const el = target instanceof Element ? target : target?.parentElement;
  if (el?.closest(".asp-row-menu")) return;
  if (!panel.value?.contains(target) && !props.anchor.contains(target)) dismiss();
}
function visibility() { if (document.hidden) dismiss(); }
const focusedKey = ref<string | null>(null);
function onFocusIn(event: FocusEvent) {
  const el = event.target as HTMLElement | null;
  focusedKey.value = el?.dataset.sessionKey
    ?? (el?.dataset.footerKey ? `__footer__:${el.dataset.footerKey}` : null);
}
function navButtons() {
  return Array.from(panel.value?.querySelectorAll<HTMLButtonElement>(".asp-row, .asp-footer") ?? []);
}
function focusFirst() { navButtons()[0]?.focus(); }
watch([() => props.summary, () => props.newTaskSupported], () => {
  if (!focusedKey.value || !panel.value) return;
  const active = document.activeElement;
  if (active && panel.value.contains(active)) return;
  if (active && active !== document.body && active !== document.documentElement) return;
  const target = focusedKey.value.startsWith("__footer__:")
    ? panel.value.querySelector<HTMLButtonElement>(`.asp-footer[data-footer-key="${focusedKey.value.slice(11)}"]`)
      ?? panel.value.querySelector<HTMLButtonElement>(".asp-footer")
    : navButtons().find(el => el.dataset.sessionKey === focusedKey.value);
  (target ?? navButtons()[0])?.focus();
}, { flush: "post" });
function keydown(event: KeyboardEvent) {
  if (contextMenu.value || event.isComposing) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopImmediatePropagation();
    emit("close", true);
    return;
  }
  const focused = document.activeElement as HTMLButtonElement | null;
  const inside = Boolean(focused && panel.value?.contains(focused));
  if (event.key === "Enter" && inside) {
    event.preventDefault();
    event.stopImmediatePropagation();
    focused!.click();
    return;
  }
  if ((event.key === "ArrowLeft" || event.key === "ArrowRight") && inside && focused?.classList.contains("asp-footer")) {
    const footers = Array.from(panel.value?.querySelectorAll<HTMLButtonElement>(".asp-footer") ?? []);
    if (footers.length > 1) {
      event.preventDefault();
      event.stopImmediatePropagation();
      const index = footers.indexOf(focused);
      const next = (index + (event.key === "ArrowRight" ? 1 : -1) + footers.length) % footers.length;
      footers[next].focus();
    }
    return;
  }
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    const canRecover = !inside && focusedKey.value !== null && (!focused || focused === document.body || focused === document.documentElement);
    if (!inside && !canRecover) return;
    const rows = navButtons();
    if (!rows.length) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    const index = inside ? rows.indexOf(focused!) : -1;
    const next = index < 0
      ? (event.key === "ArrowDown" ? 0 : rows.length - 1)
      : (index + (event.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length;
    rows[next].focus();
  }
}
watch(() => props.autoFocus, enabled => { if (enabled) focusFirst(); });
onMounted(() => {
  place();
  if (props.autoFocus) focusFirst();
  window.addEventListener("keydown", keydown, true);
  window.addEventListener("resize", place);
  window.addEventListener("blur", dismiss);
  document.addEventListener("pointerdown", outside, true);
  document.addEventListener("visibilitychange", visibility);
});
onBeforeUnmount(() => {
  window.removeEventListener("keydown", keydown, true);
  window.removeEventListener("resize", place);
  window.removeEventListener("blur", dismiss);
  document.removeEventListener("pointerdown", outside, true);
  document.removeEventListener("visibilitychange", visibility);
});
</script>

<template>
  <Teleport to="body">
    <div ref="panel" class="asp-popover" :style="position" role="dialog" :aria-label="t(prefix + 'title')"
      @focusin="onFocusIn"
      @pointerenter="$event.pointerType !== 'touch' && emit('pointerEnter')"
      @pointerleave="!contextMenu && $event.pointerType !== 'touch' && emit('pointerLeave')">
      <div v-if="!summary.totalActive" class="asp-empty">
        <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="3" y="6" width="18" height="13" rx="4"/><path d="M12 6V3M8 11v2m8-2v2M1 11v4m22-4v4"/>
        </svg>
        {{ t(prefix + "emptyTitle") }}
      </div>
      <template v-else>
        <header>
          <strong>{{ t(prefix + "title") }}</strong>
          <span>{{ t(prefix + "running") }} {{ summary.runningCount }} · {{ t(prefix + "waiting") }} {{ summary.waitingCount }}</span>
        </header>
        <div class="asp-body">
          <section v-for="device in devices" :key="device.hostId" class="asp-dev" :class="{ plain: !summary.showHostHeaders }">
            <div v-if="summary.showHostHeaders" class="asp-dev-head">
              <DeviceIcon :icon="device.hostIcon" />
              <span>{{ device.isLocal ? t("popup.inbox.thisMac") : device.hostName }}</span>
              <span class="asp-dev-tally">{{ device.count }}</span>
            </div>
            <div v-for="proj in device.projects" :key="proj.key" class="asp-proj">
              <div class="asp-proj-head">
                <span class="asp-proj-name" :title="proj.path ? displayProjectPath(proj.path) : undefined">
                  {{ proj.label || t("popup.inbox.unknownProject") }}
                </span>
              </div>
              <ul class="asp-list">
                <li v-for="item in proj.rows" :key="item.key">
                  <button type="button" class="asp-row" :class="{ 'menu-open': contextMenu?.key === item.key }"
                    :data-session-key="item.key" :data-state="item.quiescence" :title="rowTooltip(item)"
                    @click="choose(item.record)" @contextmenu="openContextMenu($event, item)">
                    <span v-if="item.tree.depth" class="asp-tree" aria-hidden="true">
                      <i v-for="(show, i) in item.tree.ancestorGuides.slice(0, item.tree.visualDepth - 1)" :key="i" :class="{ rail: show }"/>
                      <i class="joint" :class="[item.tree.isAdoptedEdge ? 'adopted' : 'spawned', { last: !item.tree.edgeContinuesDown }]"/>
                    </span>
                    <span class="asp-brand">
                      <BrandBadge size="compact" :id="resolveAgentBadgeId(item.record.kind)" :mark="markFor(item.record)" />
                      <i class="asp-dot" :class="{ idle: !item.active }" />
                      <i v-if="item.tree.hasVisibleChildren && item.tree.depth < MAX_VISUAL_DEPTH" class="asp-stem" aria-hidden="true" />
                    </span>
                    <span class="asp-main">
                      <span class="asp-title">{{ item.record.title || t("agents.untitled") }}</span>
                      <ChildDirectory v-if="item.tree.childDirectory" :path="item.tree.childDirectory" />
                      <MarkLabelPill :mark="markFor(item.record)" />
                      <span v-if="item.inboxCount" class="asp-tag inbox" :title="t(prefix + 'inboxBadge', { n: item.inboxCount })">
                        <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 13l4-9h10l4 9v6H3zM3 13h5l2 3h4l2-3h5"/></svg>
                        {{ item.inboxCount }}
                      </span>
                      <span v-if="item.record.silent" class="asp-tag" :title="item.record.spawnLabel || t(prefix + 'silentTag')">
                        <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 3l18 18M9.5 4.5A6 6 0 0 1 18 10q0 3 1 5M6.5 6.5Q6 8 6 10q0 5-3 7h14M10 20a2.5 2.5 0 0 0 4 0"/></svg>
                        <span>{{ item.record.spawnLabel || t(prefix + "silentTag") }}</span>
                      </span>
                      <span v-else-if="item.tree.isDetachedFromParent || (item.record.detached && !item.record.supervisorSessionId)" class="asp-tag">
                        <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 3v18M6 15c8 0 12-3 12-11m-4 4 4-4 4 4"/></svg>
                        {{ t(prefix + "detachedTag") }}
                      </span>
                      <span v-if="item.tree.isAdoptedEdge || item.tree.isCrossProjectSupervised" class="asp-tag managed">{{ t(prefix + "adoptedTag") }}</span>
                    </span>
                    <span v-if="!item.active" class="asp-right asp-time">{{ t("agents.state.idle") }}</span>
                    <span v-else class="asp-right">
                      <time class="asp-time" :title="timeTitle(item)">{{ item.time }}</time>
                      <span class="asp-ind-slot">
                        <svg v-if="item.quiescence === 'waitingSupervisor'" class="asp-icon bubble" viewBox="0 0 24 24" aria-hidden="true">
                          <path d="M6 4h12a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3h-7l-6 3v-3a3 3 0 0 1-2-3V7a3 3 0 0 1 3-3ZM8 10h8m-8 4h4"/>
                        </svg>
                        <StatusInd v-else :state="item.quiescence === 'waitingHuman' ? 'waiting' : 'working'" />
                      </span>
                    </span>
                  </button>
                </li>
              </ul>
            </div>
          </section>
        </div>
      </template>
      <div class="asp-footer-bar" :class="{ split: newTaskSupported }">
        <button v-if="newTaskSupported" type="button" class="asp-footer" data-footer-key="new-task" @click="chooseNewTask()">
          <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>
          <span>{{ t(prefix + "newTask") }}</span>
        </button>
        <button type="button" class="asp-footer" data-footer-key="open-window" @click="choose()">
          <span>{{ t(prefix + (newTaskSupported ? "openWindowShort" : "openWindow")) }}</span>
          <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 12h16m-7-7 7 7-7 7"/></svg>
        </button>
      </div>
    </div>
  </Teleport>
  <InboxRowMenu v-if="contextMenu && menuRow" :x="contextMenu.x" :y="contextMenu.y"
    menu-class="asp-row-menu" persistent modal :row-actions="false" @close="closeMenu()">
    <SessionToolMenuItems v-if="menuTools.length" :tools="menuTools" @choose="chooseTool" />
    <div v-if="menuTools.length" class="irm-separator" role="separator" />
    <SessionMarkMenuItems v-if="menuRow.record.sessionId" :agent-kind="menuRow.record.kind"
      :session-id="menuRow.record.sessionId" :host-id="isOtherMac(menuRow.record.hostId) ? menuRow.record.hostId : null"
      :blocked="markMenuBlocked" @edit="editMark" @done="closeMenu" />
    <button v-else class="irm-item" type="button" role="menuitem" disabled data-testid="mark-unavailable">
      {{ t("sessionMarks.menu.noSessionId") }}
    </button>
  </InboxRowMenu>
</template>

<style scoped>
:global(.asp-row-menu) { z-index:100; }
.asp-popover {
  --accent-indigo:#5856d6;
  --cutout:var(--ws-group);
  --tree-rail:color-mix(in srgb,var(--text-primary) 21%,transparent);
  --tree-rail-dashed:color-mix(in srgb,var(--accent-indigo) 55%,transparent);
  position:fixed; z-index:90; display:flex; flex-direction:column; height:auto; width:min(400px,calc(100vw - 16px));
  background:var(--ws-group); color:var(--text-primary); border-radius:14px;
  box-shadow:0 0 0 1px var(--ws-rule),0 4px 10px #0001,0 14px 36px #0002;
  font-size:12px; font-variant-numeric:tabular-nums; user-select:none; -webkit-user-select:none;
}
:global(.theme-dark .asp-popover) { --accent-indigo:#8d8bff; }
@media (prefers-color-scheme: dark) {
  :global(:root:not(.theme-light) .asp-popover) { --accent-indigo:#8d8bff; }
}
.asp-popover::after { content:""; position:absolute; inset:100% 0 auto; height:8px; }
header, .asp-empty, .asp-row, .asp-footer, .asp-main, .asp-right, .asp-dev-head, .asp-proj-head, .asp-tag { display:flex; align-items:center; }
header { flex:none; justify-content:space-between; padding:12px 14px; border-bottom:1px solid var(--ws-rule); }
header strong { font-size:13px; font-weight:650; }
header span, .asp-proj-head, .asp-time, .asp-dev-tally { font-size:11px; color:var(--text-secondary); }
.asp-time, .asp-dev-tally { color:var(--text-tertiary); }
.asp-body { overflow:auto; overscroll-behavior:contain; padding:0 6px 6px; }
.asp-dev + .asp-dev { margin-top:6px; border-top:1px solid var(--ws-rule); }
.asp-dev-head { gap:5px; padding:10px 8px 0; font-size:11.5px; font-weight:650; }
.asp-dev-head svg { width:14px; height:14px; flex:none; color:var(--text-secondary); }
.asp-dev-tally { margin-left:auto; font-size:10.5px; font-weight:500; }
.asp-proj-head { margin:8px 8px 2px; font-weight:600; }
.asp-dev:not(.plain) .asp-proj-head { margin:4px 8px 2px 10px; font-size:10.5px; font-weight:560; color:var(--text-tertiary); }
.asp-list { list-style:none; margin:0; padding:0; }
.asp-row, .asp-footer { appearance:none; width:100%; font:inherit; color:inherit; background:none; border:0; cursor:pointer; }
.asp-popover button:hover, .asp-popover button:focus-visible, .asp-row.menu-open { background:var(--bg-elevated); --cutout:color-mix(in srgb,var(--text-primary) 5%,var(--ws-group)); }
.asp-popover button:focus-visible { outline:2px solid var(--accent); outline-offset:-2px; }
.asp-row { text-align:left; height:32px; padding:0 8px; border-radius:8px; white-space:nowrap; }
.asp-tree { display:flex; height:100%; flex:none; margin-left:10px; }
.asp-tree i { position:relative; width:20px; box-sizing:border-box; flex:none; }
.asp-tree i.joint { width:10px; }
.rail, .spawned { border-left:1px solid var(--tree-rail); }
.adopted { border-left:1px dashed var(--tree-rail-dashed); }
.joint.last { height:50%; }
.joint::after { content:""; position:absolute; left:0; bottom:50%; width:7px; border-bottom:1px solid var(--tree-rail); }
.joint.last::after { bottom:0; }
.adopted::after { border-bottom:1px dashed var(--tree-rail-dashed); }
.asp-brand { position:relative; display:flex; flex:none; margin-right:9px; }
.asp-stem { position:absolute; left:10px; top:100%; height:8px; border-left:1px solid var(--tree-rail); pointer-events:none; }
.asp-dot { position:absolute; right:-2px; top:-2px; width:7px; height:7px; border-radius:50%; background:var(--ind-working); box-shadow:0 0 0 1.5px var(--cutout); }
[data-state="waitingChildren"] .asp-dot,
[data-state="parkedOnBackground"] .asp-dot { background:var(--accent); }
[data-state="waitingSupervisor"] .asp-dot { background:var(--accent-indigo); }
[data-state="waitingHuman"] .asp-dot { background:var(--accent-orange); }
.asp-dot.idle { background:var(--text-tertiary); }
.asp-main { min-width:0; flex:1; gap:4px; overflow:hidden; }
.asp-title, .asp-proj-name, .asp-dev-head span, .asp-tag span { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
.asp-title { font-weight:600; }
.asp-right { flex:none; margin-left:8px; gap:6px; }
.asp-ind-slot { display:grid; place-items:center; width:17px; height:17px; }
.asp-tag { gap:2px; font-size:10px; line-height:14px; padding:0 4px; border-radius:4px; background:var(--bg-elevated); }
.inbox, .managed, .bubble { color:var(--accent-indigo); }
.inbox { background:color-mix(in srgb,var(--accent-indigo) 11%,transparent); }
.managed { background:none; border:1px dashed var(--tree-rail-dashed); }
.asp-icon { width:14px; height:14px; fill:none; stroke:currentColor; stroke-width:1.8; stroke-linecap:round; stroke-linejoin:round; }
.asp-tag:has(span) { min-width:0; }
.asp-tag .asp-icon { flex:none; width:11px; height:11px; }
.asp-empty { flex-direction:column; padding:21px 12px 17px; gap:7px; color:var(--text-secondary); }
.asp-empty .asp-icon { width:26px; height:26px; stroke-width:1.5; }
.asp-footer-bar { flex:none; display:flex; border-top:1px solid var(--ws-rule); }
.asp-footer { flex:1; min-width:0; height:38px; padding:0 10px; justify-content:center; gap:6px; font-weight:550; white-space:nowrap; border-radius:0 0 14px 14px; }
.asp-footer-bar.split .asp-footer:first-child { border-radius:0 0 0 14px; }
.asp-footer-bar.split .asp-footer:last-child { border-radius:0 0 14px 0; border-left:1px solid var(--ws-rule); }
.asp-footer span { overflow:hidden; text-overflow:ellipsis; }
.asp-footer .asp-icon { flex:none; }
</style>
