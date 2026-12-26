<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";

const props = defineProps<{ notes: number; reports: number; draft: boolean; arrived?: number; combinedTitle?: string }>();
const { t } = useI18n();
const plainNotes = computed(() => props.notes - props.reports);
const time = computed(() => props.arrived
  ? new Date(props.arrived).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false }) : "");
</script>

<template>
  <span v-if="notes" class="inbox-row-counts" aria-hidden="true">
    <span v-if="reports" class="inbox-row-count" data-kind="report" :title="t('popup.inbox.reportWithAsk', { n: reports })">
      <svg viewBox="0 0 24 24"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>{{ reports }}
    </span>
    <span v-if="plainNotes" class="inbox-row-count" data-kind="note" :title="t('popup.inbox.noteGroupWithAsk', { n: plainNotes })">
      <svg viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>{{ plainNotes }}
    </span>
  </span>
  <template v-if="arrived !== undefined">
    <span v-if="reports && plainNotes" class="inbox-combined-count" aria-hidden="true" :title="combinedTitle">+{{ notes }}</span>
    <span v-if="draft" class="inbox-draft" role="img" :aria-label="t('popup.inbox.draft')" :title="t('popup.inbox.draft')">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m2 14 1-3.9L11.2 2a1.52 1.52 0 0 1 2.1 0l.65.65a1.5 1.5 0 0 1 0 2.12L5.9 13Z"/><path d="m10 3.5 2.6 2.6"/></svg>
    </span>
    <time>{{ time }}</time>
  </template>
  <em v-else-if="draft">{{ t('popup.inbox.draft') }}</em>
</template>
