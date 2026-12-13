<script setup lang="ts">
import { useI18n } from "vue-i18n";

defineProps<{ attachments?: number; discussion?: number }>();
const { t } = useI18n();
</script>

<template>
  <span v-if="attachments || discussion" class="todo-counts" data-find-skip>
    <span v-if="attachments" role="img" :title="t('popup.attachments', { n: attachments })"
      :aria-label="t('popup.attachments', { n: attachments })">
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M20.4 11.4 12 19.8a6.1 6.1 0 1 1-8.6-8.6l9.1-9.1a4 4 0 0 1 5.6 5.6L9 16.8a1.9 1.9 0 0 1-2.7-2.7l8.4-8.4" />
      </svg>{{ attachments }}
    </span>
    <span v-if="discussion" role="img" :title="t('popup.todos.discussionCount', { n: discussion })"
      :aria-label="t('popup.todos.discussionCount', { n: discussion })">
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
      </svg>{{ discussion }}
    </span>
  </span>
</template>

<style scoped>
.todo-counts {
  display: inline-flex;
  vertical-align: middle;
  gap: 10px;
  margin: 0 0 1px 9px;
  white-space: nowrap;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 16px;
  font-variant-numeric: tabular-nums;
}
.todo-counts > span {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}
.todo-counts svg {
  width: 13px;
  height: 13px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}
</style>
