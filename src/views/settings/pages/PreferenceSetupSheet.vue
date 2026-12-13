<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useTip } from "../shell/useTip";

const props = defineProps<{ title: string; subtitle?: string; busy: boolean }>();
defineEmits<{ dismiss: [] }>();
const dialog = ref<HTMLDialogElement | null>(null);
// A modal sits above the settings window's tooltip.
const bubble = ref<HTMLElement | null>(null);
const { tip, hide, onOver, onOut } = useTip(dialog, bubble);
watch(() => props.title, hide);
onMounted(() => dialog.value!.showModal());
onBeforeUnmount(() => dialog.value?.close());
</script>

<template>
  <dialog
    ref="dialog"
    class="pref-sheet"
    aria-labelledby="pref-sheet-title"
    :aria-busy="busy"
    @cancel.prevent="!busy && $emit('dismiss')"
    @keydown.esc.stop
    @mouseover.stop="onOver"
    @mouseout.stop="onOut"
    @focusin.stop="onOver"
    @focusout.stop="onOut"
    @scroll.capture="hide"
  >
    <header>
      <h2 id="pref-sheet-title" tabindex="-1" autofocus>{{ title }}</h2>
      <p v-if="subtitle">{{ subtitle }}</p>
    </header>
    <div class="pref-body" :key="title" :inert="busy">
      <slot />
    </div>
    <footer><slot name="actions" /></footer>
    <div
      ref="bubble"
      class="sx-tip"
      :class="{ on: tip.on }"
      :style="{ left: tip.left + 'px', top: tip.top + 'px' }"
      role="tooltip"
      aria-hidden="true"
    >{{ tip.text }}</div>
  </dialog>
</template>

<style scoped>
.pref-sheet {
  /* The embedded settings window can have an offscreen sidebar on its left. */
  inset: 0 0 0 var(--inbox-visible-left, 0px);
  width: min(550px, calc(var(--inbox-visible-width, 100%) - 32px));
  max-width: none;
  max-height: calc(100% - 48px);
  margin: auto;
  padding: 0;
  border: 1px solid var(--sx-card-edge);
  border-radius: 15px;
  box-shadow: 0 16px 54px #0003;
  background: var(--surface-overlay);
  color: var(--text-primary);
  font: inherit;
  overflow: hidden;
}
.pref-sheet[open] {
  display: flex;
  flex-direction: column;
}
.pref-sheet::backdrop {
  background: #0004;
}
header,
footer {
  flex: none;
  padding-inline: 20px;
}
header {
  padding-block: 19px 15px;
  border-bottom: var(--hairline) solid var(--sx-line);
}
h2 {
  margin: 0;
  outline: none;
  font-size: 18px;
  font-weight: 600;
  line-height: 1.4;
}
p {
  margin: 4px 0 0;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
  overflow-wrap: anywhere;
}
.pref-body {
  overflow: auto;
  overscroll-behavior: contain;
  padding: 16px 20px 20px;
}
.pref-body :deep(.sx-group) {
  margin-bottom: 18px;
}
.pref-body :deep(.sx-group:last-child) {
  margin-bottom: 0;
}
.pref-body :deep(.sx-group:has(+ .sx-group-footer)) {
  margin-bottom: 0;
}
footer {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding-block: 14px;
  border-top: var(--hairline) solid var(--sx-line);
}
footer :slotted(.btn) {
  min-height: 28px;
  white-space: nowrap;
}
</style>
