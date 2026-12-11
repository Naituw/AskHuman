<script setup lang="ts">
// The stretch of one session's time the window was opened onto, as a removable tag under the search row: the requests
// sent while one of the session's titles was in force (docs/specs/session-title-sync.md §7.1).
import { useI18n } from "vue-i18n";

defineProps<{
  /** When the stretch began and ended, already worded. */
  label: string;
  /** The title in force during it; empty when unknown. */
  title: string;
}>();
defineEmits<{ remove: [] }>();

const { t } = useI18n();
</script>

<template>
  <div class="period-chips" role="group" :aria-label="t('history.titleHistory.periodActive')">
    <span class="period-chip" data-testid="history-period-chip">
      <svg
        class="period-chip-icon"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      ><circle cx="12" cy="12" r="9" /><path d="M12 7v5l3 2" /></svg>
      <span v-if="title" class="period-chip-title">{{ title }}</span>
      <span class="period-chip-label">{{ label }}</span>
      <button
        type="button"
        class="period-chip-x"
        :aria-label="t('history.titleHistory.periodRemove')"
        :title="t('history.titleHistory.periodRemove')"
        @click="$emit('remove')"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18M6 6l12 12" /></svg>
      </button>
    </span>
  </div>
</template>

<style scoped>
.period-chips {
  flex: 0 0 auto;
  display: flex;
  padding: 0 14px 9px;
}
.period-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  max-width: 100%;
  height: 22px;
  padding: 0 3px 0 8px;
  border: var(--hairline) solid color-mix(in srgb, var(--accent) 32%, transparent);
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent) 12%, transparent);
  color: var(--text-primary);
  font-size: 12px;
}
.period-chip-icon {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
  color: var(--accent);
}
.period-chip-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-weight: 600;
}
.period-chip-label {
  flex: 0 0 auto;
  white-space: nowrap;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}
.period-chip-x {
  flex: 0 0 auto;
  display: inline-grid;
  place-items: center;
  width: 16px;
  height: 16px;
  padding: 0;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: var(--text-secondary);
  cursor: pointer;
}
.period-chip-x:hover {
  background: color-mix(in srgb, var(--text-primary) 14%, transparent);
  color: var(--text-primary);
}
.period-chip-x:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.period-chip-x svg {
  width: 10px;
  height: 10px;
}
</style>
