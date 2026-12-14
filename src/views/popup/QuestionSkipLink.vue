<script setup lang="ts">
import { useI18n } from "vue-i18n";

defineEmits<{ activate: [] }>();
const { t } = useI18n();
</script>

<template>
  <button
    class="question-skip note-tag question-card-tag"
    type="button"
    @keydown.enter.stop
    @click="$emit('activate')"
  >{{ t("popup.question.skipTo") }}</button>
</template>

<style scoped>
.question-skip {
  position: absolute;
  align-self: flex-end;
  /* Keep the first header's two 28px tools, their gap and the focus ring clear. */
  margin-inline-end: calc(2 * 28px + 4px + var(--space-2));
  margin-block-start: calc(var(--space-4) + 3px);
  z-index: 2;
  border: 0;
  cursor: pointer;
}
.question-skip:not(:focus-visible) {
  clip-path: inset(50%);
}
.question-skip:focus-visible {
  background: color-mix(in srgb, var(--accent) 13%, var(--surface-overlay));
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}
@container (max-width: 400px) {
  .question-skip:focus-visible {
    position: static;
    align-self: center;
    margin: 0;
  }
}
</style>
