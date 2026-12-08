<script setup lang="ts">
// Expand/collapse toggle for a live todo queue (What's next / Stop), matching iOS TodoQueueRows.
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";

const { t } = useI18n();
const {
  liveTodosCanFold,
  liveTodosExpanded,
  liveTodosCount,
  toggleLiveTodosExpanded,
  submitting,
} = usePopupContext();
</script>

<template>
  <button
    v-if="liveTodosCanFold"
    class="todo-show-all"
    type="button"
    :aria-expanded="liveTodosExpanded"
    :disabled="submitting"
    data-find-skip
    @click="toggleLiveTodosExpanded()"
  >
    <span>{{
      liveTodosExpanded
        ? t("popup.todos.showLess")
        : t("popup.todos.showAll", { n: liveTodosCount })
    }}</span>
    <svg
      class="todo-show-all-chevron"
      :class="{ open: liveTodosExpanded }"
      viewBox="0 0 12 12"
      width="11"
      height="11"
      aria-hidden="true"
    >
      <path
        d="M2.5 4.25 6 7.75l3.5-3.5"
        fill="none"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="round"
        stroke-linejoin="round"
      />
    </svg>
  </button>
</template>
