<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import type { AgentRecord } from "../../lib/types";
import { useSessionMarks } from "../../lib/useSessionMarks";
import StatusInd from "../console/StatusInd.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import {
  agentDurationMinutes, formatAgentAction, formatAgentProject, type AgentTreeNode, type PopupAgentStatusSummary,
} from "./agentStatusModel";
import type { AgentDurationAnchors } from "./usePopupAgentStatus";

const props = defineProps<{
  anchor: HTMLElement;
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
  pointerEnter: [];
  pointerLeave: [];
}>();
const { t } = useI18n();
const { markOf } = useSessionMarks();
const markFor = (a: AgentRecord) => markOf(a.kind, a.sessionId, a.hostId);
const prefix = "popup.workspace.agentStatus.";
const panel = ref<HTMLElement>();
const position = ref({});
function place() {
  const { left, top } = props.anchor.getBoundingClientRect();
  const width = Math.min(348, window.innerWidth - 16);
  position.value = {
    left: Math.max(8, Math.min(left, window.innerWidth - width - 8)) + "px",
    bottom: window.innerHeight - top + 8 + "px",
    maxHeight: Math.min(414, Math.max(160, top - 16)) + "px",
  };
}
function duration(node: AgentTreeNode) {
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
function flatten(nodes: AgentTreeNode[]): AgentTreeNode[] {
  return nodes.flatMap(node => [node, ...flatten(node.children)]);
}
const sections = computed(() => [
  { id: "running", count: props.summary.runningCount, nodes: props.summary.runningNodes },
  { id: "waiting", count: props.summary.waitingCount, nodes: props.summary.waitingNodes },
].filter(section => section.nodes.length).map(section => ({
  ...section,
  rows: flatten(section.nodes).map(node => ({
    node, a: node.record, action: formatAgentAction(node.record), time: duration(node),
    label: node.sameProjectAsParent && node.record.spawnLabel,
  })),
})));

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
  const target = event.target as Node;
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
watch([sections, () => props.newTaskSupported], () => {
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
  if (event.isComposing) return;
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
      @pointerleave="$event.pointerType !== 'touch' && emit('pointerLeave')">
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
          <section v-for="section in sections" :key="section.id">
            <h3>{{ t(prefix + section.id) }} <span>{{ section.count }}</span></h3>
            <button v-for="{ node, a, action, label, time } in section.rows" :key="node.key" type="button"
              class="asp-row" :data-session-key="node.key" :data-state="node.quiescence" @click="choose(a)">
              <span v-if="node.edge" class="asp-tree" aria-hidden="true">
                <i v-for="(rail, index) in node.ancestorRails.slice(0, node.visualDepth - 1)" :key="index" :class="rail"/>
                <i class="joint" :class="[node.edge, { last: node.isLast }]"/>
              </span>
              <span class="asp-brand">
                <BrandBadge :size="node.depth ? 'nav' : 'list'" :id="resolveAgentBadgeId(a.kind)" :mark="markFor(a)" />
                <i class="asp-dot" :title="t(prefix + (node.quiescence.startsWith('waiting') ? node.quiescence : 'running'))"/>
              </span>
              <span class="asp-copy">
                <span class="asp-line">
                  <strong class="asp-title">{{ a.title || t("agents.untitled") }}</strong>
                  <MarkLabelPill :mark="markFor(a)" />
                  <span v-if="node.inboxCount" class="asp-tag inbox" :title="t(prefix + 'inboxBadge', { n: node.inboxCount })">
                    <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M3 13l4-9h10l4 9v6H3zM3 13h5l2 3h4l2-3h5"/></svg>
                    {{ node.inboxCount }}
                  </span>
                  <span v-if="node.edge === 'adopted'" class="asp-tag managed">{{ t(prefix + "adoptedTag") }}</span>
                  <span v-if="a.detached && !a.supervisorSessionId" class="asp-tag">
                    <svg class="asp-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M6 3v18M6 15c8 0 12-3 12-11m-4 4 4-4 4 4"/></svg>
                    {{ t(prefix + "detachedTag") }}
                  </span>
                  <span class="asp-state">
                    <svg v-if="node.quiescence === 'waitingSupervisor'" class="asp-icon bubble" viewBox="0 0 24 24" aria-hidden="true">
                      <path d="M6 4h12a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3h-7l-6 3v-3a3 3 0 0 1-2-3V7a3 3 0 0 1 3-3ZM8 10h8m-8 4h4"/>
                    </svg>
                    <StatusInd v-else :state="node.quiescence === 'waitingHuman' ? 'waiting' : 'working'" />
                    <time :title="t(prefix + (section.id === 'waiting' ? 'waitingTitle' : 'elapsedTitle'), { time })">{{ time }}</time>
                  </span>
                </span>
                <span class="asp-line asp-detail">
                  <span class="asp-project" :class="{ 'asp-tag': label }">{{ label || formatAgentProject(a, t("popup.inbox.unknownProject")) }}</span>
                  <template v-if="action">· <span class="asp-action">{{ action }}</span></template>
                  <span v-if="a.hostId && a.hostId !== 'local'" class="asp-tag asp-host"><DeviceIcon :icon="a.hostIcon" /><span>{{ a.hostName }}</span></span>
                </span>
              </span>
            </button>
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
</template>

<style scoped>
.asp-popover {
  --accent-indigo:#5856d6;
  --cutout:var(--ws-group);
  --tree-rail:color-mix(in srgb,var(--text-primary) 21%,transparent);
  --tree-rail-dashed:color-mix(in srgb,var(--accent-indigo) 55%,transparent);
  position:fixed; z-index:90; display:flex; flex-direction:column; width:min(348px,calc(100vw - 16px));
  background:var(--ws-group); color:var(--text-primary); border-radius:14px;
  box-shadow:0 0 0 1px var(--ws-rule),0 4px 10px #0001,0 14px 36px #0002;
  font-size:12px; font-variant-numeric:tabular-nums; user-select:none; -webkit-user-select:none;
}
:global(.theme-dark .asp-popover) { --accent-indigo:#8d8bff; }
@media (prefers-color-scheme: dark) {
  :global(:root:not(.theme-light) .asp-popover) { --accent-indigo:#8d8bff; }
}
.asp-popover::after { content:""; position:absolute; inset:100% 0 auto; height:8px; }
header, .asp-empty, button, .asp-line, .asp-state, .asp-tag { display:flex; align-items:center; }
header { flex:none; justify-content:space-between; padding:12px 14px; border-bottom:1px solid var(--ws-rule); }
header strong { font-size:13px; font-weight:650; }
header span, h3, .asp-detail, .asp-state { font-size:11px; color:var(--text-secondary); }
.asp-body { overflow:auto; overscroll-behavior:contain; padding:0 6px 6px; }
h3 { margin:10px 8px 3px; font-weight:600; }
h3 span { margin-left:3px; }
button { appearance:none; width:100%; font:inherit; color:inherit; background:none; border:0; cursor:pointer; }
button:hover, button:focus-visible { background:var(--bg-elevated); --cutout:color-mix(in srgb,var(--text-primary) 5%,var(--ws-group)); }
button:focus-visible { outline:2px solid var(--accent); outline-offset:-2px; }
.asp-row { text-align:left; height:44px; padding:0 8px; border-radius:8px; white-space:nowrap; }
.asp-tree { display:flex; height:100%; flex:none; margin-left:5px; margin-right:-5px; }
.asp-tree i { position:relative; width:14px; box-sizing:border-box; }
.spawned, .adopted { border-left:1px solid var(--tree-rail); }
.adopted { border-left:1px dashed var(--tree-rail-dashed); }
.joint.last { height:50%; }
.joint::after { content:""; position:absolute; bottom:50%; width:9px; border-bottom:1px solid var(--tree-rail); }
.joint.last::after { bottom:0; }
.adopted::after { border-bottom:1px dashed var(--tree-rail-dashed); }
.asp-brand { position:relative; display:flex; flex:none; margin-right:9px; }
.asp-dot { position:absolute; right:-2px; top:-2px; width:7px; height:7px; border-radius:50%; background:var(--ind-working); box-shadow:0 0 0 1.5px var(--cutout); }
[data-state="waitingChildren"] .asp-dot { background:var(--accent); }
[data-state="waitingSupervisor"] .asp-dot { background:var(--accent-indigo); }
[data-state="waitingHuman"] .asp-dot { background:var(--accent-orange); }
.asp-copy { min-width:0; flex:1; }
.asp-line, .asp-state { gap:4px; line-height:16px; }
.asp-title, .asp-project, .asp-action, .asp-host span { overflow:hidden; text-overflow:ellipsis; }
.asp-title { font-weight:600; }
.asp-project { max-width:50%; }
.asp-detail { margin-top:1px; }
.asp-state, .asp-host { margin-left:auto; flex:none; }
.asp-tag { gap:2px; font-size:10px; line-height:14px; padding:0 4px; border-radius:4px; background:var(--bg-elevated); }
.asp-tag.asp-project { display:block; }
.asp-host { max-width:36%; }
.asp-host svg { width:12px; height:12px; flex:none; }
.inbox, .managed, .bubble { color:var(--accent-indigo); }
.inbox { background:color-mix(in srgb,var(--accent-indigo) 11%,transparent); }
.managed { background:none; border:1px dashed var(--tree-rail-dashed); }
.asp-icon { width:14px; height:14px; fill:none; stroke:currentColor; stroke-width:1.8; stroke-linecap:round; stroke-linejoin:round; }
.asp-tag .asp-icon { width:11px; height:11px; }
.asp-empty { flex-direction:column; padding:21px 12px 17px; gap:7px; color:var(--text-secondary); }
.asp-empty .asp-icon { width:26px; height:26px; stroke-width:1.5; }
.asp-footer-bar { flex:none; display:flex; border-top:1px solid var(--ws-rule); }
.asp-footer { flex:1; min-width:0; height:38px; padding:0 10px; justify-content:center; gap:6px; font-weight:550; white-space:nowrap; border-radius:0 0 14px 14px; }
.asp-footer-bar.split .asp-footer:first-child { border-radius:0 0 0 14px; }
.asp-footer-bar.split .asp-footer:last-child { border-radius:0 0 14px 0; border-left:1px solid var(--ws-rule); }
.asp-footer span { overflow:hidden; text-overflow:ellipsis; }
.asp-footer .asp-icon { flex:none; }
</style>
