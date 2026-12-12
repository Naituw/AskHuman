<script setup lang="ts">
// The body of a note: its message and the place to reply. A lone note and a card on a note group page are the same component,
// so the field stays one instance (one textarea, one draft, one caret) while a page forms or dissolves around it.
// On a group page the card also wears a head, and its place to reply (docs/specs/agent-note-groups.md H5) is in one of three states
// that say nothing about themselves (G8): quiet (a row, "Reply to this one"), typing (the field, with a "Done" while it holds words)
// and waiting (a dashed bubble with the reply, and the buttons to change or drop it). The press, not the release, opens or drops:
// the field that was open folds when the press moves the focus, and everything under it shifts, so a click would land on whatever
// moved into its place.
import { computed, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import AnswerComposer from "./AnswerComposer.vue";
import MessageSection from "./MessageSection.vue";
import { useWorkspace } from "./inboxWorkspace";
import PageCardHead from "./PageCardHead.vue";
import { usePopupContext } from "./context";

const workspace = useWorkspace();
const props = defineProps<{
  grouped: boolean;
  last: boolean;
  dockTargetId?: string;
  replyIsEntering: (root: HTMLElement | null) => boolean;
}>();
const replyRoot = ref<HTMLElement | null>(null);

const { t } = useI18n();
const { pageLink, popupRequestId: id, noteReplyFilled, noteReplyDisabled, inputByQ, messageText, submitKeyLabel, submissionError, pageCancelCovered, isRemote, dismissingRemote, dismissRemoteLocally } = usePopupContext();

const state = computed(() => {
  if (!props.grouped) return undefined;
  return pageLink!.openId.value === id.value ? "typing" : noteReplyFilled.value ? "waiting" : "quiet";
});
const mixedPage = computed(() => pageLink?.mixedPage.value === true);
// A note on the waiting page owns its drop surfaces even while it keeps its singleton layout.
const memberAttrs = computed(() => props.grouped ? {
  "data-note-member": id.value,
  "data-sent": pageLink!.sent.value.has(id.value) ? "" : undefined,
} : mixedPage.value && pageLink!.onNotePage.value ? { "data-note-drop-member": id.value } : undefined);
const endRow = computed(() => props.grouped && props.last ? "" : undefined);
const toolsEndRow = computed(() => state.value === "quiet" && messageText.value.trim() ? endRow.value : undefined);
const words = computed(() => inputByQ.value[0] ?? "");
const hasWords = computed(() => words.value.trim().length > 0);

watch(() => props.grouped, grouped => {
  if (grouped && mixedPage.value) pageLink!.keepFocusedReply();
});

const open = () => { if (!noteReplyDisabled.value) pageLink!.open(id.value); };
const clear = () => pageLink!.clear(id.value);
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
  if (state.value !== "typing" || event.button !== 0) return;
  if (event.target instanceof Element && !event.target.closest("textarea")) event.preventDefault();
}

// The focus left the field and every control that belongs to it: it folds. A window that lost the focus as a whole (another
// app, a file dialog) leaves the field the one being typed in.
function onFocusOut(event: FocusEvent) {
  if (state.value !== "typing" || pageCancelCovered.value) return;
  const next = event.relatedTarget;
  if (next instanceof Node && (event.currentTarget as HTMLElement).contains(next)) return;
  if (!document.hasFocus()) return;
  pageLink!.leave(id.value);
}
</script>

<template>
  <PageCardHead v-if="grouped" v-bind="memberAttrs" />
  <MessageSection :tools-in-head="workspace && grouped" :member-attrs="memberAttrs" :tools-end-row="toolsEndRow" />
  <div
    ref="replyRoot"
    class="question-pane"
    :class="state && ['ng-reply', `is-${state}`, { 'ng-card-enter': replyIsEntering(replyRoot) }]"
    v-bind="memberAttrs"
    :data-note-end-row="endRow"
    :data-note-reply="grouped ? id : undefined"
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
    <!-- Keeping the composer in one branch preserves its textarea as the page forms or dissolves mid-reply. -->
    <AnswerComposer v-if="state !== 'quiet'" :collapsible="grouped" :q-index="0" :dock-target-id="dockTargetId">
      <template #actions>
        <button v-if="state === 'typing' && (mixedPage ? noteReplyFilled : hasWords)" class="ng-finish" type="button" @mousedown.prevent @click="pageLink!.finish(id)">
          {{ t("popup.note.done") }}
          <kbd v-if="!mixedPage || pageLink!.mixedFinishId.value === id" class="sc">{{ submitKeyLabel }}</kbd>
        </button>
      </template>
    </AnswerComposer>
    <!-- Why this note did not go, when the page stopped at it (H7). -->
    <p v-if="grouped && submissionError" class="status-error ng-error" :class="{ 'has-remote-dismiss': isRemote }" role="alert">
      <span>{{ t("popup.inbox.submitError", { message: submissionError }) }}</span>
      <button
        v-if="isRemote"
        type="button"
        class="remote-dismiss-btn"
        :disabled="dismissingRemote"
        @click="dismissRemoteLocally()"
      >
        {{ t("popup.remote.dismissLocally") }}
      </button>
    </p>
  </div>
</template>
