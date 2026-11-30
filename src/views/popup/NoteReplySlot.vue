<script setup lang="ts">
// A card's place to reply on a note group page (docs/specs/agent-note-groups.md H5). It is in one of three states and says
// nothing about them (G8): quiet (a row, "Reply to this one"), typing (the field, with a "Done" while it holds words) and
// waiting (a dashed bubble with the reply, and the buttons to change or drop it). The press, not the release, opens or drops: the
// field that was open folds when the press moves the focus, and everything under it shifts, so a click would land on whatever
// moved into its place.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import AnswerComposer from "./AnswerComposer.vue";
import { usePopupContext } from "./context";

const { t } = useI18n();
const { noteGroup, popupRequestId: id, noteReplyFilled, noteReplyDisabled, inputByQ, submitKeyLabel, submissionError } = usePopupContext();

const typing = computed(() => noteGroup?.openId.value === id.value);
const state = computed(() => (typing.value ? "typing" : noteReplyFilled.value ? "waiting" : "quiet"));
const words = computed(() => inputByQ.value[0] ?? "");
const hasWords = computed(() => words.value.trim().length > 0);
const root = ref<HTMLElement | null>(null);

const open = () => { if (!noteReplyDisabled.value) noteGroup?.open(id.value); };
const clear = () => noteGroup?.clear(id.value);
/** The press of a button acts at once; a click that is not a press (the keyboard's Enter or Space, which has no click count) does too. */
const press = (action: () => void) => (event: MouseEvent) => {
  if (event.type === "mousedown") {
    if (event.button !== 0) return;
    event.preventDefault();
    action();
  } else if (event.detail === 0) {
    action();
  }
};
const pressOpen = press(open);
const pressClear = press(clear);

// While the field is being typed in, a press on anything of it but the text (its padding, a thumbnail, a button) leaves the focus
// in the text: the field would fold under the press, and the click would be lost.
function keepFocus(event: MouseEvent) {
  if (!typing.value || event.button !== 0) return;
  if (event.target instanceof Element && !event.target.closest("textarea")) event.preventDefault();
}

// The focus left the field and every control that belongs to it: it folds. A window that lost the focus as a whole (another
// app, a file dialog) leaves the field the one being typed in.
function onFocusOut(event: FocusEvent) {
  if (!typing.value) return;
  const next = event.relatedTarget;
  if (next instanceof Node && root.value?.contains(next)) return;
  if (!document.hasFocus()) return;
  noteGroup?.leave(id.value);
}
</script>

<template>
  <div
    ref="root"
    class="ng-reply"
    :class="`is-${state}`"
    :data-note-reply="id"
    :data-reply-state="state"
    @mousedown="keepFocus"
    @focusout="onFocusOut"
  >
    <button
      v-if="state === 'quiet'"
      class="ng-ghost"
      type="button"
      :disabled="noteReplyDisabled"
      aria-expanded="false"
      data-reply-primary
      @mousedown="pressOpen"
      @click="pressOpen"
    >
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg>
      {{ t("popup.note.reply") }}
    </button>
    <div v-else-if="state === 'waiting'" class="ng-bubble-row">
      <svg class="ng-bubble-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg>
      <div class="ng-bubble-text" role="button" tabindex="0" aria-expanded="false" @mousedown="pressOpen" @keydown.enter.prevent="open" @keydown.space.prevent="open">{{ words }}</div>
      <span class="ng-bubble-actions">
        <button
          class="ng-ico"
          type="button"
          :title="t('popup.note.edit')"
          :aria-label="t('popup.note.edit')"
          aria-expanded="false"
          data-reply-primary
          @mousedown="pressOpen"
          @click="pressOpen"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16z" /><path d="m13.5 6.5 4 4" /></svg>
        </button>
        <button
          class="ng-ico"
          type="button"
          :title="t('popup.note.clear')"
          :aria-label="t('popup.note.clear')"
          @mousedown="pressClear"
          @click="pressClear"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg>
        </button>
      </span>
    </div>
    <!-- Kept while the reply waits too, for its pictures and files; the field itself is hidden then. -->
    <AnswerComposer v-if="state !== 'quiet'" collapsible :q-index="0">
      <template #actions>
        <button v-if="typing && hasWords" class="ng-finish" type="button" @mousedown.prevent @click="noteGroup?.finish(id)">
          {{ t("popup.note.done") }}
          <kbd class="sc">{{ submitKeyLabel }}</kbd>
        </button>
      </template>
    </AnswerComposer>
    <!-- Why this note did not go, when the page stopped at it (H7). -->
    <p v-if="submissionError" class="status-error ng-error" role="alert">{{ t("popup.inbox.submitError", { message: submissionError }) }}</p>
  </div>
</template>
