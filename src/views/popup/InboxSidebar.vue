<script setup lang="ts">
// The inbox Sidebar: the pending requests grouped by project. It only presents what the page hands it; the page
// owns the state (which request is open, unread marks, drafts, the answer transition) and acts on the events.
// It doubles as the small window's list: the window is this column alone (docs/specs/popup-inbox-collapse.md §2.4).
// Its look in each window form is driven by the page's data attributes on `.inbox-root` (see the styles below).
import DeviceIcon from "../../components/DeviceIcon.vue";
import SessionIcon from "../../components/SessionIcon.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import SessionMarkEditor from "../../components/SessionMarkEditor.vue";
import SessionMarkMenuItems from "../../components/SessionMarkMenuItems.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";
import { computed, onBeforeUnmount, onMounted, ref, watch, watchEffect } from "vue";
import { useI18n } from "vue-i18n";
import { isMac } from "../../lib/platform";
import AgentStatusPopover from "./AgentStatusPopover.vue";
import type { PopupAgentStatusSummary } from "./agentStatusModel";
import type { AgentDurationAnchors } from "./usePopupAgentStatus";
import InboxCounts from "./InboxCounts.vue";
import InboxFadeText from "./InboxFadeText.vue";
import InboxWorkspacePreview from "./InboxWorkspacePreview.vue";
import InboxRowMenu from "./InboxRowMenu.vue";
import SessionToolMenuItems from "./SessionToolMenuItems.vue";
import UnreadRipple from "./UnreadRipple.vue";
import type { AgentKind, PopupInboxRequest } from "../../lib/types";
import { useSessionMarks } from "../../lib/useSessionMarks";
import { inboxKind, inboxTitle, isAwayReport } from "./inboxQueue";
import { pageCounts, type PageRow, type ProjectRows } from "./requestPageProjection";
import { rowSessionTools, type SessionTool } from "./sessionTools";
import type { InboxMotion, ListEmptyPhase } from "./inboxTransition";

export interface MacFilterOption {
  id: string;
  label: string;
  icon?: string | null;
  count: number;
}
export type DeviceAction = "agents" | "pause" | "resume" | "settings";

const props = defineProps<{
  persistent?: boolean;
  agentStatus?: PopupAgentStatusSummary | null;
  agentNowMs?: number;
  agentAnchors?: AgentDurationAnchors;
  listEmptyPhase?: ListEmptyPhase | null;
  arrivingGroup?: string | null;
  filterDots?: Set<string>;
  projects: readonly ProjectRows[];
  selectedId: string | null;
  arriving: ReadonlySet<string>;
  flashed: ReadonlySet<string>;
  blocked: boolean;
  motion: InboxMotion | null;
  /** The project whose group is folding away because its last request just ended. */
  collapsingGroup: string | null;
  /** Files are dragged over the window: the requests that can take them, the row under the pointer, and the row that a wait opens. */
  droppable?: ReadonlySet<string>;
  dropTarget?: string | null;
  dwell?: { id: string; ms: number } | null;
  /** Available sources including the unfiltered list. */
  macFilters?: readonly MacFilterOption[];
  macFilter?: string;
  macReceivePaused?: Readonly<Record<string, boolean>>;
}>();
const emit = defineEmits<{
  toggle: [];
  openAgent: [hostId: string, sessionId: string];
  openAgentsWindow: [];
  agentPopoverToggle: [open: boolean];
  tool: [tool: typeof tools[number]];
  closeWorkspace: [];
  cancelAll: [];
  choose: [id: string];
  remember: [];
  mark: [id: string];
  unmark: [id: string];
  /** "All received" on a folded row: the id is the row's. */
  acknowledge: [id: string];
  /** A general action chosen in the right-click menu of a row (the persistent window's): the id is the row's. */
  rowTool: [tool: SessionTool, id: string];
  /** The small window's way back to the expanded one. */
  expand: [];
  /** A peek's way back to the small window. */
  shrink: [];
  /** Change which sources the list displays. */
  filterMac: [id: string];
  deviceAction: [action: DeviceAction, hostId: string, label: string];
  deviceMenuOpen: [hostId: string];
}>();
const { t, locale } = useI18n();
const scope = computed(() => props.macFilter && props.macFilter !== "all"
  ? props.macFilters?.find(m => m.id === props.macFilter)
  : undefined);
const devices = computed(() => !!scope.value || (props.macFilters?.length ?? 0) > 2);
const mixedHostGroups = computed(() => new Set(props.projects.filter(({ rows }) =>
  rows.some(row => row.hostName !== rows[0].hostName))));
const deviceLabel = (group: ProjectRows) => group.hostName || t("popup.inbox.thisMac");
const showDeviceSource = (group: ProjectRows) => !scope.value && (devices.value || Boolean(group.hostName))
  && group.rows.every(row => row.hostId === group.hostId);
const deviceMenu = ref<{
  anchor: HTMLElement; x: number; y: number; groupPath: string; hostId: string; label: string; icon: string | null;
  viaKeyboard: boolean;
} | null>(null);
const deviceMenuCount = computed(() => props.macFilters?.find(m => m.id === deviceMenu.value?.hostId)?.count);
const isPaused = computed(() => deviceMenu.value ? props.macReceivePaused?.[deviceMenu.value.hostId] : undefined);
watchEffect(() => {
  const open = deviceMenu.value;
  if (!open) return;
  const group = props.projects.find(group => group.path === open.groupPath);
  if (props.blocked || !props.persistent || !group || !showDeviceSource(group)) deviceMenu.value = null;
});
watch(() => props.projects, () => {
  const open = deviceMenu.value;
  if (!open) return;
  const { right, bottom, width, height } = open.anchor.getBoundingClientRect();
  if (width > 0 || height > 0) {
    open.x = right;
    open.y = bottom + 4;
  }
}, { flush: "post" });
function toggleDeviceMenu(event: MouseEvent, group: ProjectRows) {
  if (deviceMenu.value?.groupPath === group.path) {
    deviceMenu.value = null;
    return;
  }
  const anchor = event.currentTarget as HTMLElement;
  const { right, bottom } = anchor.getBoundingClientRect();
  const hostId = group.hostId ?? "local";
  deviceMenu.value = {
    anchor, x: right, y: bottom + 4, groupPath: group.path, hostId, label: deviceLabel(group), icon: group.hostIcon,
    viaKeyboard: event.detail === 0,
  };
  emit("deviceMenuOpen", hostId);
}
function chooseDeviceAction(action: DeviceAction | "filter") {
  const { hostId, label } = deviceMenu.value!;
  deviceMenu.value = null;
  if (action === "filter") emit("filterMac", hostId);
  else emit("deviceAction", action, hostId, label);
}
const summary = computed(() => props.listEmptyPhase === "in" ? { pending: 0, notes: 0 } : pageCounts(props.projects));
const hasRequests = computed(() => props.projects.length > 0 || !!scope.value);
const showListEmpty = computed(() => Boolean(props.persistent) && !scope.value
  && (!hasRequests.value || props.listEmptyPhase === "in" || props.listEmptyPhase === "out"));
// The counts stand under the wordmark on a Mac. Elsewhere the system's title already names the window, so they lead the row
// of the window controls and the header has no wordmark row (D133).
const countsProps = computed(() => ({
  devices: devices.value, scope: scope.value, pending: summary.value.pending, notes: summary.value.notes,
  macFilters: props.macFilters, macFilter: props.macFilter, filterDots: props.filterDots,
}));
const actions = ref<{ anchor: HTMLElement; x: number; y: number } | null>(null);
function onMenuFocus(event: FocusEvent) {
  // WebKit can focus the first button before the window is shown. Space must not open an unchosen menu.
  if (!document.hasFocus()) (event.currentTarget as HTMLButtonElement).blur();
}
// WebKit can keep the old :hover fill across app switches. Only movement or a press in this visit counts.
const pointed = ref<"menu" | "toggle" | null>(null);
function clearPointed() { pointed.value = null; }
function onWindowBlur() { clearPointed(); cancelAgentTimer(); }
onMounted(() => window.addEventListener("blur", onWindowBlur));
onBeforeUnmount(() => window.removeEventListener("blur", onWindowBlur));
function titleButton(id: "menu" | "toggle") {
  return {
    class: { "is-pointed": pointed.value === id },
    onPointermove(event: PointerEvent) {
      if (document.hasFocus() && (event.movementX || event.movementY)) pointed.value = id;
    },
    onPointerdown() { pointed.value = id; },
    onPointerleave: clearPointed,
  };
}
function toggleActions(event: MouseEvent) {
  const anchor = event.currentTarget as HTMLElement;
  const { right, bottom } = anchor.getBoundingClientRect();
  actions.value = actions.value ? null : { anchor, x: right, y: bottom + 4 };
}
const tools = ["agents", "todos", "history", "settings"] as const;
const runningAgentCount = computed(() => props.agentStatus?.runningCount ?? 0);
const agentAnchor = ref<HTMLElement | null>(null);
const agentPopoverOpen = ref(false);
const agentAutoFocus = ref(false);
let agentTimer: number | undefined;

function cancelAgentTimer() {
  window.clearTimeout(agentTimer);
}
function closeAgentPopover(restoreFocus = false) {
  cancelAgentTimer();
  if (agentPopoverOpen.value) {
    agentPopoverOpen.value = false;
    emit("agentPopoverToggle", false);
  }
  if (restoreFocus) agentAnchor.value?.focus();
}
function enterAgent(event: PointerEvent | KeyboardEvent) {
  if (props.blocked || !props.agentStatus || ("pointerType" in event && event.pointerType === "touch")) return;
  cancelAgentTimer();
  const keyboard = event instanceof KeyboardEvent;
  if (keyboard) event.preventDefault();
  agentAnchor.value = event.currentTarget as HTMLElement;
  if (agentPopoverOpen.value) {
    if (keyboard) agentAutoFocus.value = true;
    return;
  }
  function open() {
    agentAutoFocus.value = keyboard;
    agentPopoverOpen.value = true;
    emit("agentPopoverToggle", true);
  }
  if (keyboard) open();
  else agentTimer = window.setTimeout(open, 150);
}
function leaveAgent(event?: PointerEvent) {
  if (event?.pointerType === "touch") return;
  cancelAgentTimer();
  if (agentPopoverOpen.value) agentTimer = window.setTimeout(closeAgentPopover, 200);
}
function clickTool(tool: typeof tools[number]) {
  closeAgentPopover();
  emit("tool", tool);
}
watch(() => props.blocked || !props.persistent || !props.agentStatus, blocked => {
  if (blocked) closeAgentPopover();
});
onBeforeUnmount(closeAgentPopover);
defineExpose({ agentPopoverOpen, closeAgentPopover });

const toolIcons = {
  agents: "M4 6h16a1 1 0 011 1v11a1 1 0 01-1 1H4a1 1 0 01-1-1V7a1 1 0 011-1ZM12 6V3M8 11v2m8-2v2M1 11v4m22-4v4",
  todos: "M3 6l2 2 3-4m4 2h9M3 13l2 2 3-4m4 2h9M3 20l2 2 3-4m4 2h9",
  history: "M2.75 8.75a9.8 9.8 0 1 1 .82 8.25M2.75 4.5v4.25H7M12 7.5V12l3.25 2",
  settings: "M3 7h9m4 0h5M3 17h4m4 0h10M16 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0ZM11 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z",
};
function timeLabel(ms: number) {
  return ms ? new Date(ms).toLocaleTimeString([], {hour: "2-digit", minute: "2-digit", hour12: false}) : "";
}
const heading = computed(() => t(!summary.value.pending && summary.value.notes ? "popup.inbox.notes" : "popup.inbox.pending"));

function agentLabel(request: PopupInboxRequest) {
  const kind = request.agentKind;
  if (!kind) return request.source;
  const key = `agents.kind.${kind}`;
  const label = t(key);
  return label === key ? kind : label;
}
function hasKnownAgent(request: PopupInboxRequest) {
  return hasAgentBadge(request.agentKind);
}
// A question that came with notes keeps what came with it on this line, so it has the line even when nothing else would.
function showRowMeta(row: PageRow) {
  return props.persistent || !hasKnownAgent(row.face) || Boolean(row.sessionTitle) || row.hasDraft || isMixed(row);
}
function projectName(path: string) { return path.split(/[\\/]/).filter(Boolean).slice(-1)[0] || t("popup.inbox.unknownProject"); }

const isFolded = (row: PageRow) => row.memberIds.length > 1;
const isMixed = (row: PageRow) => row.askId !== null && row.noteCount > 0;
// A question with notes keeps its question preview. Count ordinary notes and away reports separately.
const plainNotes = (row: PageRow) => row.noteCount - row.reportCount;
const reportTag = (row: PageRow) => isMixed(row)
  ? t("popup.inbox.reportWithAsk", { n: row.reportCount })
  : row.reportCount === 1 ? t("popup.inbox.kind.report") : t("popup.inbox.reportGroup", { n: row.reportCount });
const noteTag = (row: PageRow) => isMixed(row)
  ? t("popup.inbox.noteGroupWithAsk", { n: plainNotes(row) })
  : plainNotes(row) === 1 && row.reportCount > 0 ? t("popup.inbox.kind.note") : t("popup.inbox.noteGroup", { n: plainNotes(row) });
// What a screen reader gets in place of the tags: the count in words for a plain group, the tags themselves with a report.
const foldedLabel = (row: PageRow) => row.reportCount > 0
  ? [reportTag(row), plainNotes(row) > 0 ? noteTag(row) : ""].filter(Boolean).join(" ") + ": "
  : t(isMixed(row) ? "popup.inbox.noteGroupWithAskLabel" : "popup.inbox.noteGroupLabel", { n: row.noteCount });
const singleKind = (row: PageRow) => isAwayReport(row.face) ? "report" : inboxKind(row.face);
const isSelected = (row: PageRow) => props.selectedId !== null && row.memberIds.includes(props.selectedId);
const isArriving = (row: PageRow) => row.memberIds.some(id => props.arriving.has(id));
const isFlashed = (row: PageRow) => row.memberIds.some(id => props.flashed.has(id));
const canDrop = (row: PageRow) => row.memberIds.some(id => props.droppable?.has(id) === true);

const { markOf } = useSessionMarks();
// A session can carry a mark (docs/specs/session-marks.md): the chip on its avatar and the label under its title. The mark
// of a session of another Mac is the copy that Mac sent, and that Mac applies a change to it.
function markTarget(row: PageRow): { agentKind: AgentKind; sessionId: string; hostId?: string; hostName?: string } | null {
  const sessionId = row.face.agentSessionId?.trim();
  if (!hasKnownAgent(row.face) || !sessionId) return null;
  return { agentKind: row.face.agentKind as AgentKind, sessionId, ...(row.hostId ? { hostId: row.hostId, hostName: row.hostName ?? undefined } : {}) };
}
const rowMark = (row: PageRow) => {
  const target = markTarget(row);
  return target ? markOf(target.agentKind, target.sessionId, target.hostId) : null;
};
// A folded row has a right-click menu with the actions of its hover icons (H3), and a row of a session has the menu of its mark.
// The persistent window's menu begins with the general actions of the session (sessionTools.ts), the page's own tools for any
// row. A row with no mark to set still answers, with the reason, rather than doing nothing.
const hasRowActions = (row: PageRow) => isFolded(row) && (!props.persistent || row.canAcknowledgeAll);
const menu = ref<{ key: string; x: number; y: number } | null>(null);
const menuRow = computed(() => props.projects.flatMap(group => group.rows).find(row => row.rowKey === menu.value?.key));
const menuTarget = computed(() => (menuRow.value ? markTarget(menuRow.value) : null));
const menuTools = computed(() => (props.persistent && menuRow.value ? rowSessionTools(menuRow.value.face, menuRow.value.hostId) : []));
function openMenu(event: MouseEvent, row: PageRow) {
  if (props.blocked) return;
  event.preventDefault();
  menu.value = { key: row.rowKey, x: event.clientX, y: event.clientY };
}
// The editor of a mark opens where the menu did and outlives it.
const editing = ref<{ agentKind: AgentKind; sessionId: string; hostId?: string; hostName?: string; title: string; x: number; y: number } | null>(null);
function editMark() {
  const row = menuRow.value, target = menuTarget.value, at = menu.value;
  menu.value = null;
  if (row && target && at) editing.value = { ...target, title: row.sessionTitle, x: at.x, y: at.y };
}
// The menu belongs to the row it opened on: when the row goes (all received, one note left) or the window is busy, it goes too.
watch([menuRow, () => props.blocked], ([row, blocked]) => { if (!row || blocked) menu.value = null; });
function chooseFromMenu(act: (row: PageRow) => void) {
  const row = menuRow.value;
  menu.value = null;
  if (row) act(row);
}
// WebKit targets the nav itself for scrollbar presses. Keep them out of
// Tauri's document-level window drag handler while leaving blank space draggable.
function onNavigationMouseDown(event: MouseEvent) {
  const nav = event.currentTarget as HTMLElement;
  if (!props.persistent || nav.scrollHeight <= nav.clientHeight) return;
  const x = event.offsetX - nav.clientLeft;
  if (x < 0 || x >= nav.clientWidth) event.stopPropagation();
}
</script>

<template>
  <aside class="inbox-sidebar" :inert="blocked" :aria-label="heading">
    <div class="sb-lift">
      <header v-if="persistent" class="workspace-list-head" data-tauri-drag-region="deep">
        <div class="workspace-chrome" :class="{ 'with-counts': !isMac }" data-tauri-drag-region="deep">
          <!-- The counts come before the buttons in the DOM too, so that the focus order is the reading order of the row. -->
          <div v-if="!isMac" class="workspace-chrome-start" data-tauri-drag-region="deep">
            <InboxCounts v-bind="countsProps" @filter-mac="emit('filterMac', $event)" />
          </div>
          <button v-bind="titleButton('menu')" type="button" :aria-label="t('popup.workspace.menu')" aria-haspopup="menu"
            :aria-expanded="!!actions" @focus="onMenuFocus" @click="toggleActions">
            <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/></svg>
          </button>
          <button v-bind="titleButton('toggle')" type="button" :aria-label="t('popup.workspace.toggle')" @click="emit('toggle')">
            <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3"/><path d="M10 4v16"/></svg>
          </button>
          <InboxRowMenu v-if="actions" v-bind="actions" persistent @close="actions = null">
            <button class="irm-item" type="button" role="menuitem" @click="actions = null; emit('closeWorkspace')">
              <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3"/><path d="M7 11h6m-3-3 3 3-3 3"/></svg>
              {{ t('popup.workspace.collapse') }}
            </button>
            <button v-if="hasRequests" class="irm-item danger" type="button" role="menuitem" @click="actions = null; emit('cancelAll')">
              <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m9 9 6 6m0-6-6 6"/></svg>
              {{ t('popup.workspace.cancel') }}
            </button>
          </InboxRowMenu>
        </div>
        <div v-if="isMac" class="workspace-wordmark" data-tauri-drag-region="deep">
          <div class="workspace-brand" data-tauri-drag-region="deep">
            <strong data-tauri-drag-region="deep">Ask<span>Human</span></strong>
          </div>
          <InboxCounts v-bind="countsProps" @filter-mac="emit('filterMac', $event)" />
        </div>
      </header>
      <header v-else class="inbox-heading" data-tauri-drag-region>
        <span data-tauri-drag-region>
          {{ heading }} <span class="inbox-count" data-tauri-drag-region>{{ summary.pending || summary.notes }}</span>
          <span v-if="summary.pending && summary.notes" class="inbox-note-count" data-tauri-drag-region>{{ " · " }}{{ t('popup.inbox.notes') }} {{ summary.notes }}</span>
        </span>
        <!-- One slot, two icons: "expand" in the small window, "shrink" in a peek (expanded with nothing left to answer). -->
        <button class="mini-expand" type="button" :aria-label="t('popup.inbox.expand')" :title="t('popup.inbox.expand')" @click="emit('expand')">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7" /></svg>
        </button>
        <button class="mini-shrink" type="button" :aria-label="t('popup.inbox.shrink')" :title="t('popup.inbox.shrink')" @click="emit('shrink')">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 14h6v6M20 10h-6V4M14 10l7-7M3 21l7-7" /></svg>
        </button>
      </header>
      <div v-if="!persistent && macFilters && macFilters.length > 1" class="inbox-mac-filters" role="tablist" :aria-label="t('popup.inbox.filterByMac')">
        <button
          v-for="pill in macFilters"
          :key="pill.id"
          type="button"
          role="tab"
          class="inbox-mac-pill"
          :data-mac-filter="pill.id"
          :class="{ active: (macFilter ?? 'all') === pill.id }"
          :aria-selected="(macFilter ?? 'all') === pill.id"
          @click="emit('filterMac', pill.id)"
        >
          <DeviceIcon v-if="pill.id !== 'all'" :icon="pill.icon" fallback="imac" class="inbox-device-icon" />
          <span class="inbox-mac-pill-label">{{ pill.label }}</span>
          <span class="inbox-mac-pill-count">{{ pill.count }}</span>
        </button>
      </div>
      <div v-if="showListEmpty" class="workspace-list-empty" :data-empty-phase="listEmptyPhase ?? undefined"
        :aria-hidden="listEmptyPhase === 'out' ? 'true' : undefined" data-tauri-drag-region="deep">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 13h5l1.5 3h5L16 13h5"/><path d="M5.6 5h12.8a1 1 0 0 1 .95.68L21 13v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6l1.65-7.32A1 1 0 0 1 5.6 5Z"/></svg>
        <p>{{ t("popup.workspace.listEmpty") }}</p>
      </div>
      <nav class="inbox-navigation" data-tauri-drag-region @pointerdown.capture="emit('remember')" @mousedown.self.left="onNavigationMouseDown">
        <section v-for="group in projects" :key="group.path" class="inbox-group" :class="{
          'inbox-group-collapse': collapsingGroup === group.path,
          'inbox-group-batch-clear': Boolean(motion?.batch && motion.phase !== 'waiting' && !motion.reduced),
          'inbox-group-arrive': Boolean(persistent && arrivingGroup === group.path),
        }" :style="motion?.group === group.path ? { '--completion-group-height': `${motion.groupHeight}px` } : undefined">
          <h2 :title="group.hostName ? `${group.hostName} · ${group.displayProject || projectName(group.path)}` : group.path">
            <template v-if="persistent">
              <b>{{ group.displayProject || projectName(group.path) }}</b>
              <button v-if="showDeviceSource(group)" type="button" class="device-source"
                aria-haspopup="menu" :aria-expanded="deviceMenu?.groupPath === group.path"
                :title="t('popup.workspace.deviceMenu', { name: deviceLabel(group) })"
                @click="toggleDeviceMenu($event, group)">
                <DeviceIcon :icon="group.hostIcon" fallback="imac" class="inbox-device-icon" />
                {{ deviceLabel(group) }}
              </button>
            </template>
            <template v-else>
              {{ group.displayProject || projectName(group.path) }}
              <em v-if="group.hostName" class="inbox-host-badge"><DeviceIcon :icon="group.hostIcon" fallback="imac" class="inbox-device-icon" />{{ group.hostName }}</em>
              <span>{{ group.rows.length }}</span>
            </template>
          </h2>
          <div v-for="row in group.rows" :key="row.rowKey" class="inbox-entry" :class="{ 'inbox-entry-collapse': !motion?.batch && motion?.from === row.representativeId && motion.phase !== 'waiting' && !motion.reduced, 'is-group': isFolded(row), 'is-selected': isSelected(row) }" :style="motion?.from === row.representativeId ? { '--completion-row-height': `${motion.rowHeight}px` } : undefined" :data-note-group="isFolded(row) ? row.memberIds.length : undefined" @contextmenu="openMenu($event, row)">
            <button class="inbox-row" :data-inbox-row="row.representativeId" :class="{ selected: isSelected(row), secondary: row.allLater, flash: isFlashed(row) && motion?.from !== row.representativeId, unread: row.unread, 'can-drop': canDrop(row), 'drop-target': dropTarget === row.representativeId, dwelling: dwell?.id === row.representativeId }" :style="dwell?.id === row.representativeId ? { '--dwell-ms': `${dwell.ms}ms` } : undefined" :aria-current="isSelected(row) ? 'true' : undefined" :title="inboxTitle(row.face)" @click="emit('choose', row.representativeId)">
              <UnreadRipple :active="row.unread && !isArriving(row) && !isFlashed(row)" />
              <span class="inbox-avatar-slot" :class="{ 'has-meta': showRowMeta(row) }">
                <span class="inbox-avatar" :class="{ arriving: !isFolded(row) && isArriving(row) }">
                  <BrandBadge
                    :id="resolveAgentBadgeId(row.face.agentKind)"
                    size="list"
                    :title="agentLabel(row.face)"
                    :mark="rowMark(row)"
                  />
                  <span class="inbox-dot" :class="{ unread: row.unread && !isArriving(row) }" :aria-label="row.unread ? t('popup.inbox.unread') : undefined"></span>
                </span>
              </span>
              <span class="inbox-row-content">
                <strong v-if="!persistent"><span v-if="row.hostName" class="inbox-row-host" data-testid="inbox-row-host"><DeviceIcon :icon="row.hostIcon" fallback="imac" class="inbox-device-icon" />{{ row.hostName }}</span><template v-if="isFolded(row)"><template v-if="!isMixed(row)"><span v-if="row.reportCount" class="inbox-kind" data-kind="report" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>{{ reportTag(row) }}</span><span v-if="plainNotes(row)" class="inbox-kind" data-kind="note" aria-hidden="true">{{ noteTag(row) }}</span></template><span class="inbox-sr-only">{{ foldedLabel(row) }}</span></template><span v-else-if="singleKind(row) !== 'ask'" class="inbox-kind" :data-kind="singleKind(row)"><svg v-if="singleKind(row) === 'report'" viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>{{ t(`popup.inbox.kind.${singleKind(row)}`) }}</span>{{ inboxTitle(row.face) || t('popup.inbox.untitled') }}</strong>
                <span v-if="showRowMeta(row)" class="inbox-row-meta" :class="{ 'has-session': !!row.sessionTitle }">
                  <template v-if="persistent">
                    <span v-if="row.hostName && mixedHostGroups.has(group)"
                      class="inbox-row-host" data-testid="inbox-row-host"><DeviceIcon :icon="row.hostIcon" fallback="imac" class="inbox-device-icon" />{{ row.hostName }}</span>
                    <InboxFadeText class="inbox-session-title" :text="row.sessionTitle || agentLabel(row.face)"
                      :title="row.sessionTitle || agentLabel(row.face)" />
                    <span v-if="isFolded(row)" class="inbox-sr-only">{{ foldedLabel(row) }}</span>
                  </template>
                  <template v-else>
                    <span v-if="!hasKnownAgent(row.face)" class="inbox-row-agent" :title="agentLabel(row.face)">{{ agentLabel(row.face) }}</span>
                    <template v-if="row.sessionTitle">
                      <span v-if="!hasKnownAgent(row.face)" class="inbox-source-separator" aria-hidden="true">/</span>
                      <span class="inbox-session" :title="row.sessionTitle">
                        <SessionIcon />
                        <span class="inbox-session-title" :title="row.sessionTitle">{{ row.sessionTitle }}</span>
                      </span>
                    </template>
                  </template>
                  <!-- What came with a question: the notes and away reports as counts. The words are in the title's screen reader text. -->
                  <span v-if="isMixed(row)" class="inbox-row-counts" aria-hidden="true">
                    <span v-if="row.reportCount" class="inbox-row-count" data-kind="report" :title="reportTag(row)"><svg viewBox="0 0 24 24"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>{{ row.reportCount }}</span>
                    <span v-if="plainNotes(row)" class="inbox-row-count" data-kind="note" :title="noteTag(row)"><svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>{{ plainNotes(row) }}</span>
                  </span>
                  <template v-if="persistent">
                    <span v-if="isMixed(row) && row.reportCount && plainNotes(row)" class="inbox-combined-count"
                      aria-hidden="true" :title="foldedLabel(row)">+{{ row.noteCount }}</span>
                    <span v-if="row.hasDraft" class="inbox-draft" role="img"
                      :aria-label="t('popup.inbox.draft')" :title="t('popup.inbox.draft')">
                      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m2 14 1-3.9L11.2 2a1.52 1.52 0 0 1 2.1 0l.65.65a1.5 1.5 0 0 1 0 2.12L5.9 13Z"/><path d="m10 3.5 2.6 2.6"/></svg>
                    </span>
                    <time>{{ timeLabel(row.faceTime) }}</time>
                  </template>
                  <em v-else-if="row.hasDraft">{{ t('popup.inbox.draft') }}</em>
                </span>
                <InboxWorkspacePreview v-if="persistent" :row="row" :mark="rowMark(row)" />
              </span>
            </button>
            <div class="row-flags">
              <!-- A folded row can be cleared in one go, unless one of its notes already holds a reply, an annotation or a file. -->
              <button v-if="row.canAcknowledgeAll" class="row-flag flag-ack" type="button" :aria-label="t('popup.inbox.ackAll')" :title="t('popup.inbox.ackAll')" @click="emit('acknowledge', row.representativeId)">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M18 6 7 17l-5-5" /><path d="m22 10-7.5 7.5L13 16" /></svg>
              </button>
              <!-- An archive box at the end of the title with three looks: an icon on hover (answer later), the "later"
                   label on a row that is set aside, and "undo" instead of the label while that row is hovered. -->
              <button v-if="!persistent" class="row-flag flag-archive" type="button" :class="{ 'is-secondary': row.allLater }"
                :aria-label="row.allLater ? t('popup.inbox.undoLater') : t('popup.inbox.later')"
                :title="row.allLater ? t('popup.inbox.undoLaterHint') : t(isFolded(row) && !isMixed(row) ? 'popup.inbox.laterHintGroup' : 'popup.inbox.laterHint')"
                @click="row.allLater ? emit('unmark', row.representativeId) : emit('mark', row.representativeId)">
                <span class="fa-stack">
                  <span class="fa-put"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="3" width="20" height="5" rx="1" /><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8" /><path d="M10 12h4" /></svg></span>
                  <span class="fa-state"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="3" width="20" height="5" rx="1" /><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8" /><path d="M10 12h4" /></svg>{{ t('popup.inbox.laterLabel') }}</span>
                  <span class="fa-undo"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="3" width="20" height="5" rx="1" /><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8" /><path d="m9 15 3-3 3 3" /><path d="M12 12v9" /></svg>{{ t('popup.inbox.undoLater') }}</span>
                </span>
              </button>
            </div>
          </div>
        </section>
        <div v-if="persistent && !projects.length && hasRequests" class="workspace-filtered">
          <p>{{ t("popup.workspace.filtered") }}</p>
          <button class="btn" @click="emit('filterMac','all')">{{ t("popup.workspace.all") }}</button>
        </div>
      </nav>
      <div v-if="persistent" class="workspace-bottom">
        <slot />
        <div class="workspace-tools" :lang="locale" :aria-label="t('popup.workspace.tools')" @pointerdown.capture="emit('remember')">
          <button v-for="tool in tools" :key="tool" type="button" @click="clickTool(tool)"
            :aria-haspopup="tool === 'agents' ? 'dialog' : undefined"
            :aria-expanded="tool === 'agents' ? agentPopoverOpen : undefined"
            :aria-label="tool === 'agents' && runningAgentCount ? t('popup.workspace.agentStatus.ariaButtonCount', { n: runningAgentCount }) : undefined"
            @pointerenter="tool === 'agents' && enterAgent($event)" @pointerleave="tool === 'agents' && leaveAgent($event)"
            @keydown.up.down="tool === 'agents' && enterAgent($event)">
            <span class="ws-tool-icon">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="toolIcons[tool]" /></svg>
              <span v-if="tool === 'agents' && runningAgentCount > 0" class="ws-agent-badge" aria-hidden="true">{{ runningAgentCount > 99 ? '99+' : runningAgentCount }}</span>
            </span>
            {{ t("popup.workspace." + tool) }}
          </button>
        </div>
      </div>
    </div>
    <AgentStatusPopover v-if="persistent && agentPopoverOpen && agentAnchor && props.agentStatus"
      :anchor="agentAnchor" :summary="props.agentStatus" :now-ms="agentNowMs ?? Date.now()" :anchors="agentAnchors" :auto-focus="agentAutoFocus"
      @pointer-enter="cancelAgentTimer" @pointer-leave="leaveAgent" @close="closeAgentPopover"
      @open-agent="(hostId, sessionId) => emit('openAgent', hostId, sessionId)" @open-window="emit('openAgentsWindow')" />
    <InboxRowMenu v-if="deviceMenu" :key="deviceMenu.groupPath" :anchor="deviceMenu.anchor" :x="deviceMenu.x" :y="deviceMenu.y"
      menu-class="ws-menu device-group-menu" persistent modal :row-actions="false" :auto-focus-item="deviceMenu.viaKeyboard"
      @close="deviceMenu = null">
      <div class="irm-title device-group-menu-title">
        <DeviceIcon :icon="deviceMenu.icon" fallback="imac" class="inbox-device-icon" />
        <span>{{ deviceMenu.label }}</span>
      </div>
      <button v-if="devices && !scope" class="irm-item" type="button" role="menuitem" data-device-action="filter"
        @click="chooseDeviceAction('filter')">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 4h18l-7 8v6l-4 2v-8Z" /></svg>
        <span>{{ t("popup.workspace.deviceOnly", { name: deviceMenu.label }) }}</span>
        <small v-if="deviceMenuCount != null">{{ deviceMenuCount }}</small>
      </button>
      <div v-if="devices && !scope" class="irm-separator" role="separator" />
      <button class="irm-item" type="button" role="menuitem" data-device-action="agents" @click="chooseDeviceAction('agents')">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="toolIcons.agents" /></svg>
        <span>{{ t("popup.workspace.viewInAgents") }}</span>
      </button>
      <button v-if="deviceMenu.hostId !== 'local' && typeof isPaused === 'boolean'" class="irm-item" type="button"
        role="menuitem" data-device-action="toggleReceivePaused" @click="chooseDeviceAction(isPaused ? 'resume' : 'pause')">
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path v-if="isPaused" d="M6 4l13 8-13 8Z" />
          <path v-else d="M6 5h4v14H6zM14 5h4v14h-4z" />
        </svg>
        <span>{{ isPaused ? t("popup.workspace.resumeDevice") : t("popup.workspace.pauseDevice") }}</span>
      </button>
      <button class="irm-item" type="button" role="menuitem" data-device-action="settings" @click="chooseDeviceAction('settings')">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="toolIcons.settings" /></svg>
        <span>{{ t("popup.workspace.deviceSettings") }}</span>
      </button>
    </InboxRowMenu>
    <InboxRowMenu :persistent="persistent" v-if="menu && menuRow" :x="menu.x" :y="menu.y" :secondary="menuRow.allLater" :can-acknowledge="menuRow.canAcknowledgeAll" :row-actions="hasRowActions(menuRow)"
      @close="menu = null" @later="chooseFromMenu(row => row.allLater ? emit('unmark', row.representativeId) : emit('mark', row.representativeId))" @acknowledge="chooseFromMenu(row => emit('acknowledge', row.representativeId))">
      <SessionToolMenuItems v-if="menuTools.length" :tools="menuTools" @choose="tool => chooseFromMenu(row => emit('rowTool', tool, row.representativeId))" />
      <div v-if="menuTools.length && (menuTarget || !hasRowActions(menuRow))" class="irm-separator" role="separator" />
      <SessionMarkMenuItems v-if="menuTarget" :agent-kind="menuTarget.agentKind" :session-id="menuTarget.sessionId" :host-id="menuTarget.hostId" @edit="editMark" @done="menu = null" />
      <button v-else-if="!hasRowActions(menuRow)" class="irm-item" type="button" role="menuitem" disabled data-testid="mark-unavailable">
        {{ t("sessionMarks.menu.unavailable") }}
      </button>
    </InboxRowMenu>
    <SessionMarkEditor v-if="editing" v-bind="editing" @close="editing = null" />
  </aside>
</template>

<style>
.inbox-sidebar {
  display: flex; flex-direction: column; min-width: 0; min-height: 0; background: color-mix(in srgb, var(--bg, #f5f5f5) 72%, transparent);
  transition: opacity calc(var(--ms) * .4) var(--inbox-ease-out) 0ms, visibility 0s linear 0ms;
}
/* A single request has no Sidebar column: its list is laid out hidden, to be measured, and shows only in the small window. */
.inbox-root[data-view="expanded"][data-sidebar="off"] .inbox-sidebar {
  opacity: 0; visibility: hidden;
  transition: opacity calc(var(--ms) * .3) var(--inbox-ease-in) 0ms, visibility 0s linear calc(var(--ms) * .3);
}
/* The list fades in under the leaving body. */
.inbox-root[data-view="collapsed"] .inbox-sidebar {
  transition: opacity calc(var(--ms) * .45) var(--inbox-ease-out) calc(var(--ms) * .2), visibility 0s linear 0ms;
}
/* The small window has no traffic lights, so its content moves up into their place. */
.sb-lift { flex: 1; min-height: 0; display: flex; flex-direction: column; transition: transform var(--ms) var(--inbox-ease); }
.inbox-root[data-lights="hide"]:is([data-view="collapsed"], [data-measure]) .sb-lift { transform: translateY(calc(var(--inbox-lift) * -1)); }
.inbox-heading { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 30px 16px 14px; font-size: 13px; font-weight: 600; user-select: none; }
.inbox-heading .inbox-count, .inbox-group h2 span { font-variant-numeric: tabular-nums; opacity: .6; }
.inbox-heading .inbox-count { transition: all calc(var(--ms) * .5) var(--inbox-ease); }
.inbox-note-count { font-weight: 500; font-size: 12px; color: var(--note-ink); }
.inbox-root[data-view="collapsed"] .inbox-note-count { color: var(--accent); opacity: .8; }
.mini-expand, .mini-shrink {
  display: none; align-items: center; justify-content: center; width: 24px; height: 24px; margin: -4px -6px -4px auto;
  padding: 0; border: 0; border-radius: 7px; background: transparent; color: var(--text-secondary); cursor: pointer;
}
.mini-expand:hover, .mini-shrink:hover { background: var(--card-bg); color: var(--text-primary); }
.mini-expand svg, .mini-shrink svg, .row-flag svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
.inbox-root[data-view="collapsed"] .mini-expand { display: inline-flex; }
/* A peek: expanded and nothing is left to answer, so nothing else holds the window open. */
.inbox-root[data-view="expanded"][data-primary="no"][data-sidebar="on"] .mini-shrink { display: inline-flex; }
/* The small window: the same column, in the accent colour, with the count as a pill. */
.inbox-root[data-view="collapsed"] .inbox-heading { color: var(--accent); }
/* The pill is part of what the small window's height is measured from, so the measuring pass lays it out too. */
.inbox-root:is([data-view="collapsed"], [data-measure]) .inbox-heading .inbox-count { opacity: 1; color: #fff; background: var(--accent); padding: 1px 7px; border-radius: 9px; font-size: 12px; }
.inbox-navigation { position: relative; flex: 1; min-height: 0; overflow: auto; padding: 0 8px 16px; }
/* Settled in the small window: the list is as tall as its rows and scrolls inside the window. */
.inbox-root[data-settled="yes"] .inbox-navigation { flex: none; height: var(--mini-nav-h); }
.inbox-group h2 { display: flex; justify-content: space-between; align-items: center; gap: 6px; font-size: 11px; font-weight: 600; opacity: .6; padding: 16px 12px 7px; margin: 0; overflow: hidden; }
.inbox-host-badge {
  flex: none; display: inline-flex; align-items: center; gap: 3px; font-style: normal; font-size: 9px; font-weight: 500; line-height: 1.3; padding: 0 5px; border-radius: 4px;
  margin-right: auto; color: var(--accent); background: color-mix(in srgb, var(--accent) 14%, transparent); opacity: 1;
}
.inbox-row-host {
  display: inline-flex; align-items: center; gap: 3px; vertical-align: 1px; font-size: 9px; line-height: 1.4; font-weight: 500;
  padding: 1px 4px; border-radius: 3px; margin-right: 5px;
  color: var(--accent); background: color-mix(in srgb, var(--accent) 12%, transparent);
}
.inbox-device-icon {
  width: 11px; height: 11px; flex-shrink: 0;
}
.inbox-mac-filters {
  display: flex; align-items: center; gap: 4px; padding: 0 12px 8px; overflow-x: auto; scrollbar-width: none;
}
.inbox-mac-filters::-webkit-scrollbar { display: none; }
.inbox-mac-pill {
  flex: none; display: inline-flex; align-items: center; gap: 4px; padding: 3px 8px; border-radius: 999px;
  border: 1px solid var(--border); background: transparent; color: var(--text-secondary); font-size: 11px; cursor: pointer;
}
.inbox-mac-pill.active {
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent) 45%, transparent);
  color: var(--accent); font-weight: 500;
}
.inbox-mac-pill-count { font-size: 10px; opacity: .75; font-variant-numeric: tabular-nums; }
.inbox-root:is([data-view="collapsed"], [data-measure]) .inbox-mac-filters { display: none; }
.inbox-entry { position: relative; }
.inbox-entry-collapse { overflow: hidden; animation: inbox-entry-complete 300ms cubic-bezier(.2, 0, .2, 1) both; }
.inbox-group-collapse { overflow: hidden; animation: inbox-group-complete 300ms cubic-bezier(.2, 0, .2, 1) both; }
.inbox-group-collapse > h2 { animation: inbox-group-heading-complete 300ms cubic-bezier(.2, 0, .2, 1) both; }
@keyframes inbox-entry-complete { from { height: var(--completion-row-height); opacity: 1; } to { height: 0; opacity: 0; } }
@keyframes inbox-group-complete { from { height: var(--completion-group-height); } to { height: 0; } }
@keyframes inbox-group-heading-complete { to { opacity: 0; } }
.inbox-row { --inbox-ripple-color: rgba(38, 133, 232, .18); --inbox-cutout: var(--bg, #f5f5f5); position: relative; isolation: isolate; overflow: hidden; display: flex; align-items: flex-start; gap: 9px; width: 100%; padding: 10px 8px; border: 0; border-radius: 8px; text-align: left; background: transparent; color: inherit; cursor: pointer; }
.theme-dark .inbox-row { --inbox-ripple-color: rgba(38, 133, 232, .252); }
@media (prefers-color-scheme: dark) { :root:not(.theme-light) .inbox-row { --inbox-ripple-color: rgba(38, 133, 232, .252); } }
.inbox-row.selected { background: color-mix(in srgb, #2685e8 12%, transparent); --inbox-cutout: color-mix(in srgb, #2685e8 12%, var(--bg, #f5f5f5)); }
.inbox-row:hover { background: color-mix(in srgb, #2685e8 8%, transparent); --inbox-cutout: color-mix(in srgb, #2685e8 8%, var(--bg, #f5f5f5)); }
.inbox-row.selected:hover { background: color-mix(in srgb, #2685e8 14%, transparent); --inbox-cutout: color-mix(in srgb, #2685e8 14%, var(--bg, #f5f5f5)); }
/* Files dragged over the window (docs/specs/popup-inbox-collapse.md C28): every row that takes them reads as a target, and
   the one under the pointer is lit. The row that a wait is about to open (C31) fills a bar along its bottom edge. */
.inbox-root[data-dragging="yes"] .inbox-row.can-drop { box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent) 30%, transparent); }
.inbox-root[data-dragging="yes"] .inbox-row.drop-target { background: color-mix(in srgb, var(--accent) 18%, transparent); box-shadow: inset 0 0 0 2px var(--accent); }
.inbox-row.dwelling::after {
  content: ""; position: absolute; z-index: 2; left: 8px; bottom: 0; height: 3px; border-radius: 3px; background: var(--accent);
  animation: inbox-dwell var(--dwell-ms) linear forwards;
}
@keyframes inbox-dwell { from { width: 0; } to { width: calc(100% - 16px); } }
.inbox-row.flash { animation: inbox-row-arrival 640ms cubic-bezier(.22, 0, .22, 1); }
/* The avatar and the title are level with each other: both hang from the top of the row beside a second line, and both sit at the
   middle of it in the small window, where the title is all a row has. Each stands in a column as tall as the row, between two
   spacers that share the room it leaves free. Moving a share from one spacer to the other is what animates, so the avatar and
   the title glide to the middle and never jump. None of this changes the size of a row, so the small window's measuring pass
   does not need it. */
.inbox-avatar-slot, .inbox-row-content { align-self: stretch; display: flex; flex-direction: column; }
.inbox-avatar-slot { flex: none; }
.inbox-avatar-slot::before, .inbox-avatar-slot::after, .inbox-row-content::before, .inbox-row-content::after { content: ""; flex-grow: 0; flex-basis: 0; }
.inbox-avatar-slot::before, .inbox-row-content::before { transition: flex-grow calc(var(--ms) * .3) var(--inbox-ease); }
.inbox-avatar-slot::after, .inbox-row-content::after { flex-grow: 1; }
.inbox-root[data-view="collapsed"] .inbox-avatar-slot::before, .inbox-root[data-view="collapsed"] .inbox-row-content::before { flex-grow: 1; transition-duration: calc(var(--ms) * .5); }
/* Beside a second line that is going, the room around the avatar is still shrinking, and an avatar that moved at once would
   dip toward the middle of the taller row and rise again. It waits for most of the line to go. The title needs no wait: the room
   around it only appears as that line goes. */
.inbox-root[data-view="collapsed"] .inbox-avatar-slot.has-meta::before { transition-delay: calc(var(--ms) * .3); }
.inbox-avatar { --cutout: var(--inbox-cutout); position: relative; z-index: 1; flex: 0 0 auto; display: inline-flex; margin-top: 1px; border-radius: 6px; }
.inbox-avatar .brand-badge { transition: opacity 140ms ease; }
/* Soft rounded placeholder socket while the incoming Agent logo is still bouncing/flying in. */
.inbox-avatar.arriving {
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  box-shadow: inset 0 0 0 0.5px color-mix(in srgb, var(--text-primary) 12%, transparent);
}
.inbox-avatar.arriving .brand-badge { opacity: 0; }
.inbox-dot {
  position: absolute; right: -3px; top: -3px; z-index: 2;
  width: 9px; height: 9px; box-sizing: border-box; border-radius: 50%;
  pointer-events: none; opacity: 0; transform: scale(0.4);
  transition: opacity 160ms ease, transform 180ms cubic-bezier(.22, 1, .36, 1);
}
.inbox-dot.unread {
  opacity: 1; transform: scale(1);
  background: #2685e8; border: 1.5px solid var(--inbox-cutout);
  box-shadow: 0 0 6px rgba(38, 133, 232, .45);
  animation: inbox-unread-dot 2.8s cubic-bezier(.4, 0, .2, 1) infinite;
}
.inbox-row-content { position: relative; z-index: 1; min-width: 0; flex: 1; transition: opacity 240ms ease; }
.inbox-row strong { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; font-size: 12px; line-height: 1.45; font-weight: 500; padding-right: 18px; }
.inbox-kind { display: inline-block; vertical-align: 1px; font-size: 9px; line-height: 1.4; font-weight: 400; padding: 1px 4px; border: 1px solid var(--border); border-radius: 3px; margin-right: 5px; color: var(--text-secondary); }
.inbox-kind[data-kind="note"] {
  color: var(--note-ink); border-color: color-mix(in srgb, var(--note) 45%, transparent);
  background: color-mix(in srgb, var(--note) 10%, transparent);
}
/* An Agent's away report: the amber of its card, with the card tag's moon. */
.inbox-kind[data-kind="report"] {
  display: inline-flex; align-items: center; gap: 3px;
  color: var(--away-ink); border-color: color-mix(in srgb, var(--away) 45%, transparent);
  background: color-mix(in srgb, var(--away) 10%, transparent);
}
.inbox-kind[data-kind="report"] svg { flex: none; width: 11px; height: 11px; fill: none; stroke: currentColor; stroke-width: 1.9; stroke-linecap: round; stroke-linejoin: round; }
/* What came with a question is a quiet count at the end of the second line, in the colours of the tags above. It is no tag, so
   the row is not taken for a note's, and the small window, which has no second line, shows the question alone. */
.inbox-row-counts { flex: none; margin-left: auto; display: inline-flex; align-items: center; gap: 6px; }
.inbox-row-count { display: inline-flex; align-items: center; gap: 3px; font-weight: 600; font-variant-numeric: tabular-nums; color: var(--note-ink); }
.inbox-row-count[data-kind="report"] { color: var(--away-ink); }
.inbox-row-count svg { flex: none; width: 12px; height: 12px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
.inbox-row-meta {
  display: flex; align-items: center; gap: 5px; min-width: 0; font-size: 10px; line-height: 1.5; color: var(--text-secondary); margin-top: 6px;
  max-height: 20px; overflow: hidden;
  transition: max-height calc(var(--ms) * .8) var(--inbox-ease), margin-top calc(var(--ms) * .8) var(--inbox-ease), opacity calc(var(--ms) * .5) ease;
}
/* Compact in the small window: a row is its title alone. */
.inbox-root:is([data-view="collapsed"], [data-measure]) .inbox-row-meta { max-height: 0; margin-top: 0; opacity: 0; }
.inbox-row-agent { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.inbox-row-meta.has-session .inbox-row-agent { flex: 0 0 auto; max-width: 40%; }
.inbox-source-separator { flex: none; color: var(--text-tertiary); }
.inbox-session { display: flex; align-items: center; gap: 4px; min-width: 0; flex: 1; font-size: 11px; }
.inbox-session svg { flex: none; width: 11px; height: 11px; stroke: currentColor; fill: none; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
.inbox-session-title { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.inbox-row-meta em { flex: none; font-size: 9px; font-style: normal; margin-left: auto; }
.inbox-row-counts ~ em { margin-left: 0; }
/* Set aside rows are only dimmed next to requests that are still waiting; when all are set aside they read normally. */
.inbox-root[data-primary="yes"] .inbox-row.secondary .inbox-row-content { opacity: .5; }
.inbox-root[data-primary="yes"] .inbox-row.secondary:hover .inbox-row-content { opacity: .85; }
/* The label sits over the end of the title: keep the first line clear of it. The small window has no label, and it is
   measured while the root still reads "expanded", so the measuring pass must not leave this room (it would wrap titles
   that fit in the small window and make the window too tall). */
.inbox-root[data-view="expanded"]:not([data-measure]) .inbox-row.secondary strong { padding-right: 90px; }
/* The row's flags sit together at the end of its title; the answer-later box is always the last of them, so it stays put. They are
   level with the title's first line, and in the small window with the middle of the row, where the avatar and the title are. */
.row-flags { position: absolute; right: 6px; top: 7px; z-index: 3; display: flex; align-items: center; gap: 2px; transition: top calc(var(--ms) * .8) var(--inbox-ease); }
.inbox-root[data-view="collapsed"] .row-flags { top: calc(50% - 11px); }
.row-flag {
  position: relative; flex: none; width: 22px; height: 22px; padding: 0; border: 0; border-radius: 6px;
  display: grid; place-items: center; background: transparent; color: var(--text-secondary); cursor: pointer; opacity: 0; transition: opacity 120ms ease;
}
.inbox-entry:hover .row-flag, .row-flag:focus-visible { opacity: 1; }
.row-flag:hover { background: var(--card-bg); color: var(--text-primary); }
/* The three looks share one grid cell, so the button keeps its size while it swaps; a look that does not apply leaves the cell. */
.row-flag.flag-archive { width: auto; min-width: 22px; height: 22px; padding: 0 5px; }
.flag-archive .fa-stack { display: grid; }
.flag-archive .fa-stack > span {
  grid-area: 1 / 1; display: inline-flex; align-items: center; justify-content: center; gap: 4px;
  font-size: 10px; line-height: 20px; white-space: nowrap; transition: opacity 140ms ease, color 140ms ease;
}
.flag-archive svg { width: 13px; height: 13px; }
.flag-archive .fa-state, .flag-archive .fa-undo { opacity: 0; }
.row-flag.flag-archive:not(.is-secondary) .fa-state, .row-flag.flag-archive:not(.is-secondary) .fa-undo { display: none; }
.row-flag.flag-archive.is-secondary .fa-put { display: none; }
/* A set aside row keeps its label visible (a quiet pill) and turns it into the undo button while hovered or focused. */
.row-flag.flag-archive.is-secondary { opacity: 1; background: var(--card-bg); }
.flag-archive.is-secondary .fa-state { opacity: 1; }
/* The undo button's fill is opaque (tokens.css: translucent washes let what is underneath show through): the small window keeps
   no room for it, so there it is drawn over the end of the title, and the title fades into it rather than running through it. */
.inbox-entry:hover .flag-archive.is-secondary, .flag-archive.is-secondary:focus-visible { background: color-mix(in srgb, var(--accent) 14%, var(--surface-overlay)); color: var(--accent); }
.inbox-root[data-view="collapsed"] .row-flag.flag-archive.is-secondary::before {
  content: ""; position: absolute; right: 100%; top: 0; bottom: 0; width: 16px; pointer-events: none;
  background: linear-gradient(to right, transparent, color-mix(in srgb, var(--accent) 14%, var(--surface-overlay)));
}
.inbox-entry:hover .flag-archive.is-secondary .fa-state, .flag-archive.is-secondary:focus-visible .fa-state { opacity: 0; }
.inbox-entry:hover .flag-archive.is-secondary .fa-undo, .flag-archive.is-secondary:focus-visible .fa-undo { opacity: 1; }
/* The small window lists set aside rows only: no standing label there, just the undo button on hover (or keyboard focus).
   These rules are more specific than the hover look above, so the button's fill has to be restated here. */
.inbox-root[data-view="collapsed"] .row-flag.flag-archive.is-secondary { opacity: 0; background: transparent; }
.inbox-root[data-view="collapsed"] .inbox-entry:hover .row-flag.flag-archive.is-secondary,
.inbox-root[data-view="collapsed"] .row-flag.flag-archive.is-secondary:focus-visible { opacity: 1; background: color-mix(in srgb, var(--accent) 14%, var(--surface-overlay)); }
/* Folded note rows rely on their count badge (e.g. "Notes ×2") rather than stacked card edges underneath.
   A screen reader gets the count in words instead of "×3". */
.inbox-entry.is-group .inbox-kind { font-weight: 600; letter-spacing: .01em; }
.inbox-sr-only {
  position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; border: 0;
  overflow: hidden; clip-path: inset(50%); white-space: nowrap;
}
/* Two icons share the end of the title, and a set aside row's label stands next to them. */
.inbox-entry.is-group .inbox-row strong { padding-right: 46px; }
.inbox-root[data-view="expanded"]:not([data-measure]) .inbox-entry.is-group .inbox-row.secondary strong { padding-right: 114px; }
/* "All received" lies over the small window's title end like the undo button does: it is filled the same way, and above the fade. */
.row-flag.flag-ack { z-index: 1; }
.inbox-root[data-view="collapsed"] .row-flag.flag-ack { background: color-mix(in srgb, var(--accent) 14%, var(--surface-overlay)); color: var(--accent); }
.inbox-sidebar[inert] { pointer-events: none; }
@keyframes inbox-row-arrival {
  0%, 100% { box-shadow: inset 0 0 0 100px #2685e800; }
  28% { box-shadow: inset 0 0 0 100px rgba(38, 133, 232, .17); }
  58% { box-shadow: inset 0 0 0 100px rgba(38, 133, 232, .09); }
}
@keyframes inbox-unread-dot { 0%, 100% { background: #2685e8; } 45% { background: #006dff; } 70% { background: #2685e8; } }
@media (prefers-reduced-motion: reduce) {
  .inbox-row.flash, .inbox-dot.unread { animation: none; }
  .inbox-avatar.arriving { background: transparent; box-shadow: none; }
  .inbox-avatar.arriving .brand-badge { opacity: 1; }
  .inbox-row.unread { box-shadow: inset 0 0 0 100px rgba(38, 133, 232, .08); }
}
</style>
