<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { popupAgentInfo, popupProjectInfo, popupOpenTerminal, sessionTitleTimeline } from "../../lib/ipc";
import type { PopupAgentInfo, PopupProjectInfo, SessionTitlePeriod } from "../../lib/types";
import SessionTitleTimeline from "../../components/SessionTitleTimeline.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import { markOf } from "../../lib/sessionMarkStore";
const props = withDefaults(defineProps<{ kind: "agent" | "project"; requestId: string; active: boolean;
  clickOnly?: boolean; canFocusTerminal?: boolean; remote?: string; hostId?: string; receivedAt?: number; enabled?: boolean; label: string; agentKind?: string; sessionId?: string; sessionTitle?: string; project?: string; callerCwd?: string }>(), { enabled: true });
const emit = defineEmits<{ openProject: []; focusTerminal: []; editSession: [at: { x: number; y: number }] }>();
const { t, te } = useI18n();
const sessionCard = computed(() => props.clickOnly && props.kind === "agent");
// The mark and the editor of a session (docs/specs/session-marks.md): the card carries both. A session of another Mac
// needs that Mac's id, since that Mac owns the mark and applies a change to it.
const editable = computed(() => sessionCard.value && (!props.remote || !!props.hostId) && !!props.agentKind && !!props.sessionId?.trim());
const mark = computed(() => (editable.value ? markOf(props.agentKind, props.sessionId, props.remote ? props.hostId : null) : null));
// The card gives way to the editor, which opens where the card was.
function editSession() {
  const box = card.value?.getBoundingClientRect();
  close(true);
  emit("editSession", { x: box?.left ?? 0, y: box?.top ?? 0 });
}
const reasoning = computed(() => {
  const value = agent.value?.reasoning;
  const key = `sourceInfo.efforts.${value}`;
  return sessionCard.value && value && te(key) ? t(key) : value;
});
const anchor = ref<HTMLElement | null>(null), card = ref<HTMLElement | null>(null);
const open = ref(false), agent = ref<PopupAgentInfo | null>(null), git = ref<PopupProjectInfo | null>(null);
// The titles the session has had; the card lists them from the second one on.
const titles = ref<SessionTitlePeriod[]>([]);
const cardStyle = ref<Record<string,string>>({}), error = ref(""), copied = ref("");
let opening: ReturnType<typeof setTimeout> | undefined, closing: ReturnType<typeof setTimeout> | undefined;
let copiedTimer: ReturnType<typeof setTimeout> | undefined;
const owner = Symbol("source-card");
let layoutObserver: ResizeObserver | undefined;
let generation = 0, loadedAt = 0, disposed = false, suppressFocus = false;
// Focus opens the card only when a person just asked for it: Tab / Shift+Tab, or a press on the chip. WebKit also hands the
// first control of a freshly loaded page its focus while the window is still hidden, and focus restores land on the chip
// too; neither is a request, and a card open before the window even shows is what that used to cause.
const INTENT_MS = 400;
let intentAt = -Infinity;
function trigger() { return anchor.value?.querySelector<HTMLElement>(".brand-chip") ?? null; }
function position() {
  const element = trigger(); if (!element || !open.value) return;
  const rect = element.getBoundingClientRect();
  if (props.clickOnly && element.closest(".preview-only")) { close(); return; }
  const main = element.closest(".popup-main")?.getBoundingClientRect();
  const leftLimit = Math.max(12, (main?.left ?? 0) + 12);
  const rightLimit = Math.min(window.innerWidth - 12, (main?.right ?? window.innerWidth) - 12);
  const width = Math.max(120, Math.min(360, rightLimit - leftLimit));
  const left = Math.max(leftLimit, Math.min(rect.left, rightLimit - width));
  const top = rect.bottom + 7;
  cardStyle.value = { left: `${left}px`, top: `${top}px`, width: `${width}px`, maxHeight: `${Math.max(80,window.innerHeight-top-12)}px` };
}
async function show() {
  clearTimeout(opening); clearTimeout(closing);
  if (disposed || !props.active || !props.enabled || !props.requestId) return;
  window.dispatchEvent(new CustomEvent("popup-source-open", { detail: owner }));
  open.value = true; error.value = ""; await nextTick(); position();
  if (props.remote || Date.now() - loadedAt < 2000) return;
  agent.value = null; git.value = null; titles.value = [];
  const token = ++generation, requestId = props.requestId;
  try {
    if (props.kind === "agent") {
      const current = () => !disposed && token === generation && props.requestId === requestId;
      // The history and the Agent's facts come from different sources. Each is drawn when it arrives, so a slow or a
      // failing one neither delays nor hides the other.
      void readTitles().then(periods => { if (current()) titles.value = periods; });
      const value = await popupAgentInfo(requestId);
      if (current()) agent.value = value;
    } else {
      const value = await popupProjectInfo(requestId);
      if (!disposed && token === generation && props.requestId === requestId) git.value = value;
    }
    if (token === generation) loadedAt = Date.now();
  } catch { /* Optional native facts remain absent when their source is unavailable. */ }
  await nextTick(); if (!disposed) position();
}
// The title history is an extra: a failed read must not hide the facts around it.
async function readTitles(): Promise<SessionTitlePeriod[]> {
  if (!props.agentKind || !props.sessionId) return [];
  try {
    const periods = await sessionTitleTimeline(props.agentKind, props.sessionId);
    return Array.isArray(periods) ? periods : [];
  } catch { return []; }
}
function stay() { clearTimeout(closing); }
function enter() { if (props.clickOnly) return; clearTimeout(closing); clearTimeout(opening); opening = setTimeout(() => { void show(); },100); }
function leave() { if (props.clickOnly) return; clearTimeout(opening); clearTimeout(closing); closing = setTimeout(() => {
  if (!card.value?.contains(document.activeElement)) close();
},160); }
function close(restore = false) {
  clearTimeout(opening); clearTimeout(closing); generation++;
  const focused = card.value?.contains(document.activeElement);
  open.value = false;
  if (restore && focused) { suppressFocus = true; trigger()?.focus(); queueMicrotask(() => { suppressFocus = false; }); }
}
function focus(event: FocusEvent) {
  if (suppressFocus || props.clickOnly) return;
  if (Date.now() - intentAt < INTENT_MS) { void show(); return; }
  // A page that owns no focus has not been shown yet, so this is the initial focus nobody chose. Drop it, or the chip wears
  // a focus ring (and, for a terminal Agent, answers Space / Enter) as soon as the window becomes key.
  if (!document.hasFocus() && event.target instanceof HTMLElement) event.target.blur();
}
function key(event: KeyboardEvent) {
  if (event.key === "Tab") intentAt = Date.now();
  if (event.key === "Escape" && open.value) { event.preventDefault(); event.stopImmediatePropagation(); close(true); }
  if (event.key === "ArrowDown" && anchor.value?.contains(document.activeElement) && props.enabled && props.active) {
    event.preventDefault(); event.stopPropagation(); void show().then(() => (card.value?.querySelector<HTMLButtonElement>("button:not(.workspace-source-close)") ?? card.value?.querySelector("button"))?.focus());
  }
}
function outside(event: PointerEvent) {
  if (anchor.value?.contains(event.target as Node)) intentAt = Date.now();
  else if (!card.value?.contains(event.target as Node)) close();
}
function blur() { close(); }
// A hidden window keeps its page, so a card left open there would be the first thing the next pop-up shows.
function hidden() { if (document.visibilityState === "hidden") close(); }
function otherOpen(event: Event) { if ((event as CustomEvent).detail !== owner) close(); }
async function copy(value: string, id: string) {
  try {
    if (navigator.clipboard?.writeText) await navigator.clipboard.writeText(value);
    else {
      const previous = document.activeElement as HTMLElement | null;
      const textarea = document.createElement("textarea"); textarea.value = value;
      textarea.style.cssText = "position:fixed;left:-10000px;top:0"; document.body.append(textarea);
      textarea.select(); const ok = document.execCommand("copy"); textarea.remove(); previous?.focus();
      if (!ok) throw new Error("copy failed");
    }
    copied.value = id; clearTimeout(copiedTimer); copiedTimer = setTimeout(() => { copied.value = ""; },1600);
  } catch { error.value = t("sourceInfo.copyFailed"); }
}
async function terminal(target: "project" | "caller") {
  try { error.value = ""; await popupOpenTerminal(props.requestId,target); }
  catch { error.value = t("sourceInfo.terminalFailed"); }
}
const differentCaller = computed(() => {
  const normalize = (path: string) => {
    let value = path.replace(/\\/g,"/").replace(/\/$/,"");
    if (/^[a-z]:\//i.test(value) || value.startsWith("//")) value = value.toLowerCase();
    return value;
  };
  return props.callerCwd && normalize(props.callerCwd) !== normalize(props.project ?? "") ? props.callerCwd : "";
});
const paths = computed(() => [
  ...(props.project ? [{ key: "project" as const, label: t("sourceInfo.projectPath"), value: props.project }] : []),
  ...(differentCaller.value ? [{ key: "caller" as const, label: t("sourceInfo.callerCwd"), value: differentCaller.value }] : []),
]);
function tokens(value: number) {
  const formatted = value >= 1e6 ? `${(value/1e6).toFixed(1)}M` : value >= 1000 ? `${(value/1000).toFixed(1)}k` : String(value);
  return sessionCard.value ? formatted.replace(".0","") : formatted;
}
const contextText = computed(() => {
  const ctx = agent.value?.context;
  return ctx ? t("sourceInfo.contextValue", { n: Math.round(ctx.remainingPercent), used: tokens(ctx.usedTokens), total: tokens(ctx.windowTokens) }) : "";
});
function sessionTime(ms: number) {
  const date = new Date(ms);
  return sessionCard.value && date.toDateString() === new Date().toDateString() ? date.toLocaleTimeString() : date.toLocaleString();
}
const reported = computed(() => agent.value?.reportedAt ? sessionTime(agent.value.reportedAt*1000) : "");
let openListenersAttached = false;
function setOpenListeners(attached: boolean) {
  if (attached === openListenersAttached) return;
  openListenersAttached = attached;
  if (attached) {
    if (typeof ResizeObserver !== "undefined") {
      layoutObserver = new ResizeObserver(position);
      const main = trigger()?.closest(".popup-main");
      if (main) layoutObserver.observe(main);
    }
    window.addEventListener("popup-source-open", otherOpen);
    window.addEventListener("resize", position);
    window.addEventListener("blur", blur);
    document.addEventListener("visibilitychange", hidden);
  } else {
    layoutObserver?.disconnect();
    layoutObserver = undefined;
    window.removeEventListener("popup-source-open", otherOpen);
    window.removeEventListener("resize", position);
    window.removeEventListener("blur", blur);
    document.removeEventListener("visibilitychange", hidden);
  }
}

let activeListenersAttached = false;
function setActiveListeners(attached: boolean) {
  if (attached === activeListenersAttached) return;
  activeListenersAttached = attached;
  if (attached) {
    window.addEventListener("keydown", key, true);
    window.addEventListener("pointerdown", outside, true);
  } else {
    window.removeEventListener("keydown", key, true);
    window.removeEventListener("pointerdown", outside, true);
  }
}

watch(open, value => setOpenListeners(value));
watch(() => props.active && props.enabled, value => setActiveListeners(value), { immediate: true });
watch(() => props.active, active => { if (!active) close(); });
watch(() => props.requestId, () => { close(); agent.value=null;git.value=null;titles.value=[];loadedAt=0; });
onBeforeUnmount(() => {
  disposed=true; close(); clearTimeout(copiedTimer);
  setOpenListeners(false);
  setActiveListeners(false);
});
</script>

<template>
  <span ref="anchor" class="source-popover-anchor" @click="clickOnly && (open ? close() : show())" @mouseenter="enter" @mouseleave="leave" @focusin="focus" @focusout="leave">
    <slot :open="open" />
  </span>
  <Teleport to="body">
    <section v-if="open" ref="card" class="source-info-card" :class="{ 'session-card': sessionCard }" :style="cardStyle" role="dialog" :aria-label="t(kind === 'agent' ? 'sourceInfo.agentDetails' : 'sourceInfo.projectDetails')"
      @mouseenter="stay" @mouseleave="leave" @focusin="stay" @focusout="leave" @click.stop @pointerdown.stop>
      <button v-if="clickOnly" type="button" class="source-info-action workspace-source-close" :aria-label="t('sourceInfo.close')" @click="close(true)">
        <svg viewBox="0 0 20 20" aria-hidden="true"><path d="m5 5 10 10M15 5 5 15"/></svg>
      </button>
      <button v-if="editable" type="button" class="source-info-action workspace-source-edit" :title="t('sessionMarks.edit')" :aria-label="t('sessionMarks.edit')" @click="editSession">
        <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M13.5 3.5 16.5 6.5 7 16H4v-3l9.5-9.5ZM11.5 5.5l3 3"/></svg>
      </button>
      <template v-if="kind === 'agent'">
        <div class="source-agent-head">
          <BrandBadge :id="resolveAgentBadgeId(agentKind)" size="detail" :mark="mark" />
          <div v-if="sessionCard" class="session-identity">
            <h2>{{ sessionTitle || label }}</h2>
            <div class="session-caption">
              <MarkLabelPill :mark="mark" />
              <span v-if="sessionTitle && sessionTitle !== label">{{ label }}</span>
              <span v-if="remote">{{ remote }}</span>
              <time v-if="receivedAt" :title="new Date(receivedAt).toLocaleString()">{{ t('sourceInfo.received', { time: sessionTime(receivedAt) }) }}</time>
            </div>
          </div>
          <h2 v-else>{{ sessionTitle || label }}</h2>
        </div>
        <button v-if="sessionCard && canFocusTerminal" type="button" class="session-terminal" @click="close(true); emit('focusTerminal')">
          <svg viewBox="0 0 20 20" aria-hidden="true"><rect x="2" y="3" width="16" height="14" rx="3"/><path d="m5 7 3 3-3 3 M10 13h5"/></svg>
          {{ t("sourceInfo.goToTerminal") }}
          <svg viewBox="0 0 20 20" aria-hidden="true"><path d="M5 15 15 5M6 5h9v9"/></svg>
        </button>
        <div v-if="sessionId" class="source-info-row source-session-id">
          <span class="source-info-key">{{ t('sourceInfo.sessionId') }}</span>
          <code :title="sessionId">{{ sessionId }}</code>
          <button type="button" class="source-info-action" :title="copied === 'session' ? t('common.copied') : t('sourceInfo.copySession')" :aria-label="t('sourceInfo.copySession')" @click="copy(sessionId,'session')">
            <svg viewBox="0 0 20 20" aria-hidden="true"><path v-if="copied === 'session'" d="m4 10 4 4 8-9"/><path v-else d="M7 3h9v11H7z M4 6H3v11h9v-1"/></svg>
          </button>
        </div>
        <div v-if="titles.length >= 2 && agentKind && sessionId" class="source-titles" data-testid="source-titles">
          <SessionTitleTimeline :periods="titles" :agent-kind="agentKind" :session-id="sessionId" :limit="3" @opened="close()" />
        </div>
        <div v-if="agent?.model || reasoning" :class="{ 'session-settings': sessionCard }">
        <div v-if="agent?.model" class="source-info-row"><span class="source-info-key">{{ t('sourceInfo.model') }}</span><span class="source-info-value">{{ agent.model }}</span><span v-if="agent.maxMode === true" class="source-max" data-testid="source-max" :title="t('sourceInfo.maxModeHint')">{{ t('sourceInfo.maxMode') }}</span></div>
        <div v-if="reasoning" class="source-info-row"><span class="source-info-key">{{ t('sourceInfo.reasoning') }}</span><span class="source-info-value">{{ reasoning }}</span></div>
        </div>
        <div v-if="contextText" class="source-context">
          <span class="source-info-key">{{ t('sourceInfo.context') }}</span>
          <template v-if="sessionCard && agent?.context">
            <span class="session-tokens">{{ tokens(agent.context.usedTokens) }} / {{ tokens(agent.context.windowTokens) }}</span>
            <span class="session-left">{{ t('sourceInfo.remaining', { n: Math.round(agent.context.remainingPercent) }) }}</span>
          </template>
          <span v-else>{{ contextText }}</span>
          <small v-if="agent?.context?.estimated">{{ t('sourceInfo.estimated') }}</small>
        </div>
        <div v-if="sessionCard && agent?.context" class="session-usage" aria-hidden="true">
          <span :style="{ width: (100 - agent.context.remainingPercent) + '%' }"></span>
        </div>
        <p v-if="reported && (agent?.model || agent?.context)" class="source-info-time" :title="agent?.reportedAt ? new Date(agent.reportedAt*1000).toLocaleString() : undefined">{{ t('sourceInfo.reportedAt', { time: reported }) }}</p>
      </template>
      <template v-else>
        <h2>{{ label }}</h2>
        <div v-if="remote" class="source-info-row">{{ remote }}</div>
        <div v-for="path in paths" :key="path.key" class="source-directory">
          <span class="source-info-key">{{ path.label }}</span>
          <div class="source-directory-value"><span>{{ path.value }}</span><span class="source-directory-actions">
            <button type="button" class="source-info-action" :title="copied === path.key ? t('common.copied') : t('sourceInfo.copyPath')" :aria-label="t('sourceInfo.copyPath')" @click="copy(path.value,path.key)"><svg viewBox="0 0 20 20" aria-hidden="true"><path v-if="copied === path.key" d="m4 10 4 4 8-9"/><path v-else d="M7 3h9v11H7z M4 6H3v11h9v-1"/></svg></button>
            <button v-if="!remote" type="button" class="source-info-action" :title="t('sourceInfo.openTerminal')" :aria-label="t('sourceInfo.openTerminal')" @click="terminal(path.key)"><svg viewBox="0 0 20 20" aria-hidden="true"><rect x="2" y="3" width="16" height="14" rx="2"/><path d="m5 7 3 3-3 3 M10 13h5"/></svg></button>
          </span></div>
        </div>
        <div v-if="git?.branch" class="source-info-row"><span class="source-info-key">{{ t(git.detached ? 'sourceInfo.commit' : 'sourceInfo.branch') }}</span><code class="source-info-value">{{ git.branch }}</code></div>
        <div v-if="git?.worktree" class="source-info-row"><span class="source-info-key">{{ t('sourceInfo.worktree') }}</span><span class="source-info-value">{{ git.worktree }}</span></div>
        <div v-if="git?.changes" class="source-git-summary"><span>{{ t('sourceInfo.changes', { n: git.changes.total }) }}</span><small>{{ t('sourceInfo.changeDetails', { staged: git.changes.staged, unstaged: git.changes.unstaged, untracked: git.changes.untracked }) }}</small></div>
        <button v-if="clickOnly && project && !remote" type="button" class="source-open-project"
          @click="close(true); emit('openProject')">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 7V5a1 1 0 011-1h6l2 3h8a1 1 0 011 1v11H3ZM3 10h18"/></svg>
          {{ t('sourceInfo.openProject') }}
        </button>
      </template>
      <p v-if="error" class="source-info-error" role="alert">{{ error }}</p>
    </section>
  </Teleport>
</template>

<style scoped>
.source-popover-anchor { display: contents; }
.source-info-card { position: fixed; z-index: 250; box-sizing: border-box; padding: 14px; overflow: auto; border: var(--hairline) solid var(--border); border-radius: 10px; background: var(--surface-overlay); color: var(--text-primary); box-shadow: 0 8px 26px #0002, 0 2px 5px #0001; font-family: var(--font-sans); font-size: 12px; line-height: 1.5; user-select: text; -webkit-user-select: text; }
.source-info-card h2 { font-size: 13px; line-height: 1.5; font-weight: 600; margin: 0 0 10px; overflow-wrap: anywhere; }
.source-agent-head { display: flex; align-items: center; gap: 9px; margin: 0 0 10px; min-width: 0; }
.source-agent-head h2 { margin: 0; min-width: 0; flex: 1; }
.source-info-row { display: flex; align-items: center; gap: 10px; margin-top: 6px; min-width: 0; }
.source-info-key { flex: 0 0 auto; color: var(--text-secondary); }
.source-info-value { min-width: 0; overflow-wrap: anywhere; }
/* Max mode is billed at API rates on the request-based plan, so it is shown in the warning color. */
.source-max { flex: 0 0 auto; padding: 0 5px; border-radius: 5px; background: color-mix(in srgb, #ff453a 16%, transparent); color: #ff453a; font-size: 10px; font-weight: 700; line-height: 1.6; }
.source-session-id code { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-secondary); font-size: 11px; }
.source-info-action { display: inline-flex; align-items: center; justify-content: center; flex: 0 0 auto; width: 25px; height: 25px; padding: 4px; background: transparent; color: var(--text-secondary); border: none; border-radius: 5px; cursor: pointer; }
.source-info-action:hover { background: var(--bg-elevated); color: var(--text-primary); }
.source-info-action:focus-visible { outline: 2px solid var(--accent); }
.source-open-project { display: inline-flex; align-items: center; gap: 6px; padding: 6px 10px; margin-top: 12px; background: var(--bg-elevated); color: var(--text-primary); border: 0; border-radius: 7px; cursor: pointer; font: inherit; }
.source-open-project:hover { background: color-mix(in srgb, var(--text-primary) 12%, transparent); }
.source-open-project svg { color: var(--accent); }
.source-info-action svg, .source-open-project svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
.source-titles { margin: 10px -8px 2px; padding-top: 10px; border-top: var(--hairline) solid var(--border); }
.source-directory { margin-top: 10px; }
.source-directory-value { display: flex; gap: 8px; align-items: flex-start; margin-top: 3px; }
.source-directory-value > span:first-child { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.source-directory-actions { display: flex; flex: 0 0 auto; }
.source-context { display: flex; flex-wrap: wrap; gap: 5px 10px; margin-top: 8px; }
.source-context small, .source-git-summary small { color: var(--text-secondary); font-size: 11px; }
.source-info-time { color: var(--text-tertiary); font-size: 11px; margin: 10px 0 0; }
.source-git-summary { display: flex; flex-direction: column; gap: 3px; margin-top: 10px; }
.source-info-error { margin: 8px 0 0; color: var(--accent-orange); }

.session-card { border-radius: 14px; padding: 16px; font-size: 12px; }
.session-card .source-agent-head { gap: 10px; margin-bottom: 0; }
.session-card .brand-badge { --size: 32px; border-radius: 9px; }
.session-card { --cutout: var(--surface-overlay); }
.workspace-source-edit { float: right; margin: -4px 0 0 8px; }
.session-caption { align-items: center; }
.session-caption .mark-pill { --pill-fs: 10.5px; }
.session-caption .mark-pill + *::before { content: none; }
.session-identity { min-width: 0; }
.session-identity h2 { font-size: 14px; line-height: 1.35; }
.session-caption { display: flex; flex-wrap: wrap; color: var(--text-secondary); font-size: 11px; gap: 0 7px; margin-top: 2px; overflow-wrap: anywhere; }
.session-caption > * + *::before { content: "·"; margin-right: 7px; }
.session-terminal {
  width: 100%; display: flex; align-items: center; gap: 8px; margin: 14px 0 6px; padding: 8px 10px;
  color: inherit; background: color-mix(in srgb, currentColor 6%, transparent); border: none; border-radius: 8px;
  font: inherit; font-weight: 500; cursor: pointer;
}
.session-terminal:hover { background: color-mix(in srgb, currentColor 11%, transparent); }
.session-terminal svg { width: 17px; height: 17px; fill: none; stroke: currentColor; stroke-width: 1.5; stroke-linecap: round; stroke-linejoin: round; }
.session-terminal svg:last-child { margin-left: auto; width: 15px; color: var(--text-secondary); }
.session-card .source-session-id { margin: 9px -4px 0 0; }
.session-card .source-session-id code { font-variant-ligatures: none; }
.session-settings { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 6px 16px; border-top: var(--hairline) solid var(--border); margin-top: 10px; padding-top: 12px; }
.session-settings .source-info-row { margin: 0; }
.session-card .source-context { margin-top: 12px; }
.session-tokens { color: var(--text-secondary); font-variant-numeric: tabular-nums; }
.session-left { margin-left: auto; }
.session-usage { margin-top: 6px; height: 4px; background: color-mix(in srgb, currentColor 10%, transparent); border-radius: 3px; overflow: hidden; }
.session-usage span { display: block; height: 100%; background: var(--accent); border-radius: inherit; }
.session-card .source-info-time { margin-top: 7px; }
</style>
