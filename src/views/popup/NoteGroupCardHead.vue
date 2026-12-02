<script setup lang="ts">
// A grouped card shows its kind and time. Only an empty note offers a receipt (H4, S4).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import { noteCardTime } from "./noteGroupText";

const { t } = useI18n();
const props = withDefaults(defineProps<{ kind?: "note" | "ask" }>(), { kind: "note" });
const { createdAtMs, popupTimeAbs, hasAnyContent, submitting, noteGroup, popupRequestId } = usePopupContext();
const time = computed(() => noteCardTime(createdAtMs.value));
// A card with something on it (a reply, a picture, a file, a note on a passage) goes out with the page, so the check
// is only for a card with nothing; and not while the page is being sent, which takes every card with it.
const canAcknowledge = computed(() => props.kind === "note" && !hasAnyContent.value && !submitting.value && !noteGroup?.busy.value);
</script>

<template>
  <header class="ng-head" data-find-skip>
    <span class="note-tag" :class="{ 'question-card-tag': kind === 'ask' }">
      <svg v-if="kind === 'ask'" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M9.2 9.3a2.8 2.8 0 0 1 5.4 1c0 1.9-2.8 2.5-2.8 2.5M12 17.2h.01" /></svg>
      <svg v-else viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>
      {{ t(kind === 'ask' ? 'popup.question.cardTag' : 'popup.note.cardTag') }}
    </span>
    <time v-if="time" class="ng-time" :title="popupTimeAbs">{{ time }}</time>
    <button
      v-if="canAcknowledge"
      class="ng-ico ng-ack"
      type="button"
      :title="t('popup.note.ackOne')"
      :aria-label="t('popup.note.ackOne')"
      @click="noteGroup?.acknowledge(popupRequestId)"
    >
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg>
    </button>
  </header>
</template>
