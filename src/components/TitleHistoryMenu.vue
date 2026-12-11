<script setup lang="ts">
// The button that opens the titles a session has had (docs/specs/session-title-sync.md §7.2, §7.4): a history icon, how
// many titles, a chevron. The popup's title strip (macOS) and the Agents Console's session header carry it; the list is
// the shared SessionTitleTimeline in a panel under the button. The panel closes on a press outside it, on Escape, on
// leaving the window, and after it opens History.
import { nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { SessionTitlePeriod } from "../lib/types";
import SessionTitleTimeline from "./SessionTitleTimeline.vue";

const props = withDefaults(
  defineProps<{
    periods: SessionTitlePeriod[];
    agentKind: string;
    sessionId: string;
    /** Where the panel sits under the button: centered on it, or starting at its left edge. */
    align?: "center" | "start";
  }>(),
  { align: "center" },
);
const { t } = useI18n();

const open = ref(false);
const trigger = ref<HTMLButtonElement | null>(null);
const panel = ref<HTMLElement | null>(null);
const style = ref<Record<string, string>>({});
const MARGIN = 12;
const WIDTH = 410;

function position() {
  const button = trigger.value;
  if (!button || !open.value) return;
  const rect = button.getBoundingClientRect();
  const width = Math.max(220, Math.min(WIDTH, window.innerWidth - MARGIN * 2));
  const wanted = props.align === "center" ? rect.left + rect.width / 2 - width / 2 : rect.left;
  const left = Math.max(MARGIN, Math.min(wanted, window.innerWidth - MARGIN - width));
  const top = rect.bottom + 6;
  style.value = {
    left: `${left}px`,
    top: `${top}px`,
    width: `${width}px`,
    maxHeight: `${Math.max(120, window.innerHeight - top - MARGIN)}px`,
  };
}

function close(restoreFocus = false) {
  if (!open.value) return;
  open.value = false;
  if (restoreFocus) trigger.value?.focus();
}

async function toggle() {
  if (open.value) return close();
  open.value = true;
  await nextTick();
  position();
}

function onPointerDown(event: PointerEvent) {
  const target = event.target as Node | null;
  if (!target || trigger.value?.contains(target) || panel.value?.contains(target)) return;
  close();
}
function onKeyDown(event: KeyboardEvent) {
  if (event.key !== "Escape") return;
  event.preventDefault();
  event.stopImmediatePropagation();
  close(true);
}
function onBlur() {
  close();
}

let attached = false;
function listen(on: boolean) {
  if (on === attached) return;
  attached = on;
  const act = on ? window.addEventListener.bind(window) : window.removeEventListener.bind(window);
  act("pointerdown", onPointerDown as EventListener, true);
  act("keydown", onKeyDown as EventListener, true);
  act("resize", position);
  act("blur", onBlur);
}
watch(open, listen);
// A list that no longer holds a choice has nothing to show.
watch(
  () => props.periods.length < 2,
  (empty) => {
    if (empty) close();
  },
);
watch(
  () => `${props.agentKind}\n${props.sessionId}`,
  () => close(),
);
onBeforeUnmount(() => listen(false));
</script>

<template>
  <button
    ref="trigger"
    type="button"
    class="thm-btn"
    :class="{ open }"
    :title="t('titleHistory.button', { n: periods.length })"
    :aria-label="t('titleHistory.button', { n: periods.length })"
    aria-haspopup="dialog"
    :aria-expanded="open"
    data-testid="title-history-button"
    @click="toggle"
  >
    <svg class="thm-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M2.4 8A5.6 5.6 0 1 0 4 4.05" />
      <path d="M2.2 2.4v2.5h2.5" />
      <path d="M8 5.1V8l1.9 1.2" />
    </svg>
    <span class="thm-count">{{ periods.length }}</span>
    <svg class="thm-chevron" viewBox="0 0 16 16" aria-hidden="true"><path d="m4.5 6.5 3.5 3.5 3.5-3.5" /></svg>
  </button>
  <Teleport to="body">
    <section
      v-if="open"
      ref="panel"
      class="thm-panel"
      role="dialog"
      :aria-label="t('titleHistory.button', { n: periods.length })"
      :style="style"
      data-testid="title-history-panel"
      @click.stop
    >
      <SessionTitleTimeline :periods="periods" :agent-kind="agentKind" :session-id="sessionId" @opened="close()" />
    </section>
  </Teleport>
</template>

<style scoped>
.thm-btn {
  /* The title strip passes pointer events through to the draggable bar; only this button takes them. */
  pointer-events: auto;
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 18px;
  margin-left: 3px;
  padding: 0 5px 0 4px;
  border: none;
  border-radius: 6px;
  background: color-mix(in srgb, var(--text-primary) 8%, transparent);
  color: var(--text-secondary);
  font: inherit;
  font-size: 11px;
  line-height: 16px;
  font-weight: 500;
  cursor: pointer;
}
.thm-btn:hover {
  background: color-mix(in srgb, var(--text-primary) 13%, transparent);
  color: var(--text-primary);
}
.thm-btn.open {
  background: color-mix(in srgb, var(--accent) 16%, transparent);
  color: var(--accent);
}
.thm-btn:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.thm-btn svg {
  width: 12px;
  height: 12px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.5;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.thm-count {
  font-variant-numeric: tabular-nums;
}
.thm-chevron {
  width: 10px;
  height: 10px;
  transition: transform 140ms ease;
}
.thm-btn.open .thm-chevron {
  transform: rotate(180deg);
}
.thm-panel {
  position: fixed;
  z-index: 260;
  box-sizing: border-box;
  padding: 10px 8px 8px;
  overflow: auto;
  border: var(--hairline) solid var(--border);
  border-radius: 10px;
  background: var(--surface-overlay);
  color: var(--text-primary);
  box-shadow: 0 8px 26px #0002, 0 2px 5px #0001;
  user-select: text;
  -webkit-user-select: text;
}
@media (prefers-reduced-motion: reduce) {
  .thm-chevron {
    transition: none;
  }
}
</style>
