<script setup lang="ts">
import MessageTools from "./MessageTools.vue";
import { useWorkspace } from "./inboxWorkspace";
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import { noteCardTime } from "./noteCardText";

const { t } = useI18n();
const props = withDefaults(defineProps<{ kind?: "note" | "ask"; single?: boolean }>(), { kind: "note" });
const { createdAtMs, popupTimeAbs, isAwayReport } = usePopupContext();
const workspace = useWorkspace();
const label = computed(() => {
  if (props.kind === "ask") return "popup.question.cardTag";
  if (props.single) return isAwayReport.value ? "popup.note.awayTag" : "popup.note.tag";
  return isAwayReport.value ? "popup.note.awayCardTag" : "popup.note.cardTag";
});
const time = computed(() => noteCardTime(createdAtMs.value));
</script>

<template>
  <header :class="single ? 'note-head' : 'ng-head'" :data-away-report="isAwayReport || undefined" data-find-skip>
    <span class="note-tag" :class="{ 'question-card-tag': kind === 'ask' }">
      <svg v-if="kind === 'ask'" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M9.2 9.3a2.8 2.8 0 0 1 5.4 1c0 1.9-2.8 2.5-2.8 2.5M12 17.2h.01" /></svg>
      <svg v-else-if="isAwayReport" viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>
      <svg v-else viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>
      {{ t(label) }}
    </span>
    <time v-if="!single && time" class="ng-time" :title="popupTimeAbs">{{ time }}</time>
    <MessageTools v-if="kind === 'note' || workspace" />
  </header>
</template>
