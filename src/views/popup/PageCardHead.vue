<script setup lang="ts">
import MessageTools from "./MessageTools.vue";
import { useWorkspace } from "./inboxWorkspace";
// A single note has its time and receipt in the window chrome.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import { noteCardTime } from "./noteCardText";

const { t } = useI18n();
const props = withDefaults(defineProps<{ kind?: "note" | "ask"; single?: boolean }>(), { kind: "note" });
const { createdAtMs, popupTimeAbs, hasAnyContent, submitting, pageLink, popupRequestId, isAwayReport } = usePopupContext();
const workspace = useWorkspace();
const label = computed(() => {
  if (props.kind === "ask") return "popup.question.cardTag";
  if (props.single) return isAwayReport.value ? "popup.note.awayTag" : "popup.note.tag";
  return isAwayReport.value ? "popup.note.awayCardTag" : "popup.note.cardTag";
});
const time = computed(() => noteCardTime(createdAtMs.value));
// A card with something on it (a reply, a picture, a file, a note on a passage) goes out with the page, so the check
// is only for a card with nothing; and not while the page is being sent, which takes every card with it.
const canAcknowledge = computed(() => !props.single && props.kind === "note" && !hasAnyContent.value && !submitting.value && !pageLink?.busy.value);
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
    <button
      v-if="canAcknowledge"
      class="ng-ico ng-ack"
      type="button"
      :title="t('popup.note.ackOne')"
      :aria-label="t('popup.note.ackOne')"
      @click="pageLink?.acknowledge(popupRequestId)"
    >
      <template v-if="workspace">{{ t("popup.note.ackOne") }}</template>
      <svg v-else viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg>
    </button>
    <MessageTools v-if="kind === 'note' || workspace" />
  </header>
</template>
