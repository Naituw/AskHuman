<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import DeviceIcon from "../../components/DeviceIcon.vue";
import BrandBadge from "../setup/BrandBadge.vue";
import InboxFadeText from "./InboxFadeText.vue";
import InboxRowStatus from "./InboxRowStatus.vue";
import InboxWorkspacePreview from "./InboxWorkspacePreview.vue";
import { workspace, type PeekRow } from "./inboxWorkspace";
import "./inboxRow.css";
import "./workspace.css";

interface PeekState { id: string; phase: "hidden" | "waiting" | "caught"; row: PeekRow; clipTop?: number }
const { t } = useI18n();
const slot = Number(new URLSearchParams(location.search).get("slot"));
const state = ref<PeekState>();
const row = computed(() => state.value?.row);
const caught = computed(() => state.value?.phase === "caught");
const hovered = ref(false);
const fading = ref(false);
const fadeMs = 400;
let timer: ReturnType<typeof setTimeout>;
let remaining = 0;
let started = 0;

function agentLabel({ agentKind, agent }: PeekRow) {
  return agentKind ? t(`agents.kind.${agentKind}`, agentKind) : agent;
}
function dwell() {
  clearTimeout(timer);
  started = performance.now();
  timer = setTimeout(() => {
    fading.value = true;
    started = performance.now();
    timer = setTimeout(() => {
      if (state.value) void workspace({ kind: "peekEnded", id: state.value.id });
    }, fadeMs);
  }, remaining);
}
function pointer(inside: boolean) {
  if (!state.value || inside === hovered.value) return;
  hovered.value = inside;
  if (!caught.value) return;
  const elapsed = performance.now() - started;
  if (fading.value) {
    if (!inside || elapsed >= 160) return;
    clearTimeout(timer);
    fading.value = false;
    remaining = 900;
  } else if (inside) {
    clearTimeout(timer);
    remaining = Math.max(0, remaining - elapsed);
  } else {
    dwell();
  }
}
function clear() {
  clearTimeout(timer);
  state.value = undefined;
  hovered.value = fading.value = false;
}
function update(next: PeekState) {
  if (state.value?.id !== next.id) clear();
  const landed = next.phase === "caught" && !caught.value;
  state.value = next;
  if (landed) {
    remaining = 2000;
    if (!hovered.value) dwell();
  }
}
function select(id: string) {
  clear();
  void workspace({ kind: "select", id });
}
const listeners: UnlistenFn[] = [];
onMounted(async () => {
  // Scope listeners to this slot's window: global listen() registers EventTarget::Any, so emit_to()
  // targeting another peek slot would overwrite this slot's state and cancel its dwell timer.
  const current = getCurrentWebviewWindow();
  listeners.push(...await Promise.all([
    current.listen<PeekState>("popup-peek-state", ({ payload }) => update(payload)),
    current.listen("popup-peek-clear", clear),
    current.listen<boolean>("popup-peek-pointer", ({ payload }) => pointer(payload)),
  ]));
  await workspace({ kind: "peekReady", slot });
});
onBeforeUnmount(() => {
  clear();
  listeners.forEach(off => off());
});
</script>

<template>
  <!-- Hover is driven solely by AppKit NSTrackingArea (popup-peek-pointer): a reused WKWebView
       synthesizes DOM pointerenter at its previous click/hover coordinate when the row remounts. -->
  <div v-if="state && row" class="inbox-peek inbox-workspace" :class="[state.phase, { fading, hovered }]"
    :style="{ '--fade-ms': fadeMs + 'ms' }">
    <div class="inbox-entry" :style="{ top: -(state.clipTop ?? 0) + 'px' }">
      <button class="inbox-row" :class="{ flash: caught }" :title="row.title" @click="select(row.id)">
        <span class="inbox-avatar-slot has-meta">
          <span class="inbox-avatar" :class="{ arriving: !caught }">
            <BrandBadge :id="row.badge" size="list" :mark="row.mark" />
            <span class="inbox-dot" :class="{ unread: caught && row.unread }" />
          </span>
        </span>
        <span class="inbox-row-content">
          <span class="inbox-row-meta">
            <span v-if="row.showHost && row.host" class="inbox-row-host">
              <DeviceIcon :icon="row.hostIcon" fallback="imac" class="inbox-device-icon" />{{ row.host }}
            </span>
            <InboxFadeText class="inbox-session-title" :text="row.session || agentLabel(row)" />
            <InboxRowStatus :notes="row.kind === 'ask' ? row.noteCount : 0" :reports="row.kind === 'ask' ? row.reportCount : 0"
              :draft="row.draft" :arrived="row.arrived" />
          </span>
          <InboxWorkspacePreview :row="row" :mark="row.mark" />
        </span>
      </button>
    </div>
  </div>
</template>

<style scoped>
.inbox-peek {
  position: relative; width: 100vw; height: 100vh; box-sizing: border-box; overflow: hidden;
  background: var(--ws-soft); border-radius: var(--ws-radius);
}
.inbox-peek::after {
  content: ""; position: absolute; inset: 0; border-radius: inherit; pointer-events: none;
  box-shadow: inset 0 0 0 var(--hairline) var(--ws-rule); z-index: 4;
}
.inbox-peek.hidden { opacity: 0; }
.inbox-peek.waiting { animation: peek-in 340ms ease-out; }
.inbox-peek.fading { opacity: 0; transition: opacity var(--fade-ms) ease-in-out; }
@keyframes peek-in { from { opacity: 0; } to { opacity: 1; } }
.inbox-entry { position: absolute; inset: 0; }
.inbox-row { height: 100%; }
.inbox-peek:not(.hovered) .inbox-row:not(.selected):hover {
  background: transparent;
  --inbox-cutout: var(--ws-soft);
}
.inbox-peek.hovered .inbox-row,
.inbox-peek.hovered .inbox-row:not(.selected):hover {
  background: color-mix(in srgb, #2685e8 12%, transparent);
  --inbox-cutout: color-mix(in srgb, #2685e8 12%, var(--ws-soft));
}
.inbox-peek .inbox-avatar .brand-badge { transition: none; }
.inbox-peek .inbox-dot { transform: none; transition: none; }
</style>
