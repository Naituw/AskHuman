<script setup lang="ts">
import { onMounted, ref } from "vue";

defineProps<{ title: string; subtitle?: string; busy: boolean }>();
defineEmits<{ dismiss: [] }>();
const dialog = ref<HTMLDialogElement>();
onMounted(() => dialog.value!.showModal());
</script>

<template>
  <dialog
    ref="dialog"
    class="pref-sheet"
    aria-labelledby="pref-sheet-title"
    :aria-busy="busy"
    @cancel.prevent="!busy && $emit('dismiss')"
    @keydown.esc.stop
  >
    <header>
      <h2 id="pref-sheet-title" tabindex="-1" autofocus>{{ title }}</h2>
      <p v-if="subtitle">{{ subtitle }}</p>
    </header>
    <div class="pref-body" :key="title" :inert="busy">
      <slot />
    </div>
    <footer><slot name="actions" /></footer>
  </dialog>
</template>

<style scoped>
.pref-sheet {
  width: min(550px, calc(100% - 32px));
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
@media (max-width: 480px) {
  footer {
    flex-wrap: wrap;
  }
}
</style>
