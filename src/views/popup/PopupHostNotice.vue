<script setup lang="ts">
// What the popup window says about itself rather than about a request: it is being updated, a newer build is installed
// and waits for a reload, the page is reloading, or the answer window was reopened. One capsule serves all four.
//
// On macOS the capsule sits in the title strip the traffic lights leave empty, where the Agent session title is drawn
// (the page hides that title while a notice is up). It is out of flow, so it never pushes the navbar down, and its text
// is part of the drag region, so the strip keeps its grip. Windows and Linux have a native title bar for that and no
// title strip to borrow, so there the capsule takes a thin row at the top of the body instead.
// The words are short on purpose; the full sentence is the hover text and what a screen reader hears.
import { computed } from "vue";
import { useI18n } from "vue-i18n";

export type HostNoticeKind = "updating" | "reloading" | "outdated" | "recovered";

const props = defineProps<{ kind: HostNoticeKind; busy?: boolean }>();
const emit = defineEmits<{ reload: []; dismiss: [] }>();
const { t } = useI18n();

// The sentences that already existed before the capsule; they stay the complete statement of each state.
const SENTENCE = {
  updating: "popup.inbox.updating",
  reloading: "popup.inbox.reloading",
  outdated: "popup.inbox.hostOutdated",
  recovered: "popup.inbox.recovered",
} as const;

const sentence = computed(() => t(SENTENCE[props.kind]));
const headline = computed(() => t(`popup.inbox.notice.${props.kind}`));
const note = computed(() => (props.kind === "updating" || props.kind === "recovered" ? t(`popup.inbox.notice.${props.kind}Note`) : ""));
// Updating and reloading are in progress and offer nothing to press; the other two can be acted on or put away.
const inProgress = computed(() => props.kind === "updating" || props.kind === "reloading");
const dismissible = computed(() => props.kind === "outdated" || props.kind === "recovered");
</script>

<template>
  <div class="host-notice-bar">
    <div
      class="host-notice"
      :data-kind="kind"
      :role="kind === 'recovered' ? 'alert' : 'status'"
      :title="sentence"
      data-tauri-drag-region
    >
      <i v-if="inProgress" class="hn-spin" aria-hidden="true" data-tauri-drag-region></i>
      <i v-else class="hn-dot" aria-hidden="true" data-tauri-drag-region></i>
      <span class="hn-text" aria-hidden="true" data-tauri-drag-region>
        <b class="hn-head" data-tauri-drag-region>{{ headline }}</b><span v-if="note" class="hn-note" data-tauri-drag-region> · {{ note }}</span>
      </span>
      <span class="hn-sr">{{ sentence }}</span>
      <button
        v-if="kind === 'outdated'"
        type="button"
        class="hn-go"
        data-testid="host-notice-reload"
        :disabled="busy"
        @click="emit('reload')"
      >{{ t("popup.inbox.reloadNow") }}</button>
      <button
        v-if="dismissible"
        type="button"
        class="hn-x"
        data-testid="host-notice-dismiss"
        :disabled="busy"
        :aria-label="t('popup.inbox.dismiss')"
        @click="emit('dismiss')"
      >×</button>
    </div>
  </div>
</template>

<style>
/* Windows and Linux: a thin row at the top of the body. */
.host-notice-bar {
  display: flex;
  justify-content: center;
  padding: 6px 12px 0;
}
/* macOS: out of flow, in the same 30px title strip the session title uses. The bar itself lets clicks through to the draggable
   navbar under it; only the capsule takes them. The side padding mirrors the traffic lights so the capsule stays centered. */
.macos .host-notice-bar {
  position: absolute;
  z-index: 6;
  top: 0;
  left: 0;
  right: 0;
  height: 30px;
  box-sizing: border-box;
  align-items: center;
  padding: 0 88px;
  pointer-events: none;
}
/* The navbar spans the main column only, not the attachment preview beside it. */
.macos .inbox-native .host-notice-bar {
  right: auto;
  width: var(--inbox-main);
}
.host-notice {
  pointer-events: auto;
  box-sizing: border-box;
  max-width: 100%;
  height: 22px;
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 0 4px 0 10px;
  border-radius: 11px;
  font-size: 12px;
  line-height: 16px;
  font-weight: 500;
  white-space: nowrap;
  color: var(--text-primary);
  cursor: default;
  user-select: none;
  background: color-mix(in srgb, var(--accent) 15%, var(--surface-overlay, #fff));
  box-shadow:
    inset 0 0 0 var(--hairline, 1px) color-mix(in srgb, var(--accent) 38%, transparent),
    0 1px 6px color-mix(in srgb, #000 16%, transparent);
}
.host-notice[data-kind="updating"],
.host-notice[data-kind="reloading"] {
  padding-right: 11px;
  background: color-mix(in srgb, var(--text-primary) 9%, var(--surface-overlay, #fff));
  box-shadow:
    inset 0 0 0 var(--hairline, 1px) color-mix(in srgb, var(--text-primary) 18%, transparent),
    0 1px 6px color-mix(in srgb, #000 16%, transparent);
}
.host-notice[data-kind="recovered"] {
  background: color-mix(in srgb, var(--accent-orange, #ff9500) 16%, var(--surface-overlay, #fff));
  box-shadow:
    inset 0 0 0 var(--hairline, 1px) color-mix(in srgb, var(--accent-orange, #ff9500) 45%, transparent),
    0 1px 6px color-mix(in srgb, #000 16%, transparent);
}
.hn-dot {
  flex: none;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent) 24%, transparent);
}
.host-notice[data-kind="recovered"] .hn-dot {
  background: var(--accent-orange, #ff9500);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--accent-orange, #ff9500) 24%, transparent);
}
.hn-spin {
  flex: none;
  width: 11px;
  height: 11px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 1.6px solid color-mix(in srgb, var(--text-primary) 25%, transparent);
  border-top-color: var(--text-primary);
  animation: hn-spin 0.9s linear infinite;
}
@keyframes hn-spin {
  to { transform: rotate(360deg); }
}
.hn-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
.hn-head {
  font-weight: 600;
}
.hn-note {
  font-weight: 400;
  color: var(--text-secondary);
}
.hn-sr {
  position: absolute;
  width: 1px;
  height: 1px;
  margin: -1px;
  padding: 0;
  border: 0;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
}
.hn-go {
  flex: none;
  height: 18px;
  padding: 0 9px;
  border: 0;
  border-radius: 9px;
  background: var(--accent);
  color: #fff;
  font: inherit;
  font-size: 11.5px;
  line-height: 18px;
  cursor: pointer;
}
.hn-x {
  flex: none;
  width: 18px;
  height: 18px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: inherit;
  font: inherit;
  font-size: 13px;
  line-height: 18px;
  opacity: 0.6;
  cursor: pointer;
}
.hn-x:hover:not(:disabled) {
  opacity: 1;
}
.hn-go:disabled,
.hn-x:disabled {
  opacity: 0.45;
  cursor: default;
}
.hn-go:focus-visible,
.hn-x:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}
/* The capsule fades in and out, in step with the session title it replaces. */
.host-notice-enter-active,
.host-notice-leave-active {
  transition: opacity 160ms ease;
}
.host-notice-enter-from,
.host-notice-leave-to {
  opacity: 0;
}
@media (prefers-reduced-motion: reduce) {
  .host-notice-enter-active,
  .host-notice-leave-active {
    transition: none;
  }
  .hn-spin {
    animation-duration: 3s;
  }
}
</style>
