<script setup lang="ts">
// The head of a card on a note group page: the note tag, when the note came, and, on a card that holds nothing, the small check
// that takes just this note as received (docs/specs/agent-note-groups.md H4). Names only; no sentence (G8).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import { noteCardTime } from "./noteGroupText";

const { t } = useI18n();
const { createdAtMs, popupTimeAbs, hasAnyContent, submitting, noteGroup, popupRequestId } = usePopupContext();
const time = computed(() => noteCardTime(createdAtMs.value));
// A card with something on it (a reply, a picture, a file, a note on a passage) goes out with the page, so the check
// is only for a card with nothing; and not while the page is being sent, which takes every card with it.
const canAcknowledge = computed(() => !hasAnyContent.value && !submitting.value && !noteGroup?.busy.value);
</script>

<template>
  <header class="ng-head" :data-note-member="popupRequestId" data-find-skip>
    <span class="note-tag">
      <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>
      {{ t("popup.note.cardTag") }}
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
