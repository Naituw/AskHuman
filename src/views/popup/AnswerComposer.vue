<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import { usePopupContext } from "./context";
import TodoMentionMenu from "./TodoMentionMenu.vue";

const props = defineProps<{
  qIndex: number;
  collapsible?: boolean;
  dockTargetId?: string;
}>();

const { t } = useI18n();
const {
  inputByQ,
  isNote,
  noteReplyDisabled,
  imagesByQ,
  replyFilesByQ,
  expandedQ,
  dockedComposerQ,
  composerDockTargetId,
  setInputRef,
  setComposerAnchorRef,
  setComposerHomeRef,
  composerAnchorStyle,
  setThumbsRef,
  onTextareaFocus,
  onTextareaBlur,
  onComposerInput,
  onComposerKeyup,
  onComposerClick,
  onComposerMouseDown,
  onComposerCompositionStart,
  onComposerCompositionEnd,
  todoMentionListId,
  todoMentionOpen,
  todoMentionQ,
  todoMentionItems,
  todoMentionHidden,
  todoMentionIndex,
  todoMentionField,
  setTodoMentionIndex,
  chooseTodoMention,
  speechSupported,
  listening,
  speechReady,
  speechError,
  speechStatus,
  speechTargetQ,
  speechHotkeyLabel,
  speechErrorText,
  speechStatusText,
  toggleSpeech,
  focusQuestionAction,
  pickFiles,
  removeImage,
  selectReplyImage,
  selectedReplyImage,
  replyPreviewQuestion,
  removeReplyFile,
  attachmentAnnotations,
} = usePopupContext();

const dockTarget = computed(() => `#${props.dockTargetId ?? composerDockTargetId}`);
const isDocked = computed(() => dockedComposerQ.value === props.qIndex);
const isExpanded = computed(
  () => isDocked.value || !props.collapsible || expandedQ(props.qIndex)
);
const ownsSpeech = computed(
  () => listening.value && speechTargetQ.value === props.qIndex
);
const hasText = computed(
  () => (inputByQ.value[props.qIndex] ?? "").trim().length > 0
);
// The todos an `@` in this field offers are listed (docs/specs/todo-collaboration.md D9).
const mentionShown = computed(() => todoMentionOpen.value && todoMentionQ.value === props.qIndex);

function handleSpeech() {
  toggleSpeech(props.qIndex);
}

function handlePickFiles() {
  focusQuestionAction(props.qIndex);
  pickFiles(props.qIndex);
}
</script>

<template>
  <div
    :ref="(el) => setComposerAnchorRef(el as HTMLElement | null, qIndex)"
    class="composer-anchor"
    :class="{ 'is-docked': isDocked }"
    :style="composerAnchorStyle(qIndex)"
  >
    <Teleport defer :to="dockTarget" :disabled="!isDocked">
      <div
        class="answer-composer"
        :class="{ 'is-docked': isDocked, 'is-collapsible': collapsible }"
      >
        <div
          :ref="(el) => setComposerHomeRef(el as HTMLElement | null, qIndex)"
          class="input-wrap"
          :class="{ 'has-text': hasText, 'note-reply-disabled': noteReplyDisabled }"
        >
          <textarea
            :ref="(el) => setInputRef(el as HTMLTextAreaElement | null, qIndex)"
            v-model="inputByQ[qIndex]"
            class="textarea"
            :class="{ collapsed: !isExpanded }"
            :rows="collapsible ? 1 : undefined"
            :placeholder="t(isNote ? 'popup.note.placeholder' : 'popup.inputPlaceholder')"
            :disabled="noteReplyDisabled"
            :aria-autocomplete="mentionShown ? 'list' : undefined"
            :aria-controls="mentionShown ? todoMentionListId : undefined"
            :aria-activedescendant="mentionShown ? `${todoMentionListId}-${todoMentionIndex}` : undefined"
            @input="onComposerInput(qIndex, $event)"
            @focus="onTextareaFocus(qIndex)"
            @blur="onTextareaBlur(qIndex)"
            @compositionstart="onComposerCompositionStart(qIndex)"
            @compositionend="onComposerCompositionEnd(qIndex)"
            @keyup="onComposerKeyup(qIndex, $event)"
            @mousedown="onComposerMouseDown(qIndex)"
            @click="onComposerClick(qIndex)"
          ></textarea>
          <div v-if="isExpanded" class="composer-actions">
            <!-- A note group page puts "Done" here, before the field's own buttons. -->
            <slot name="actions" />
            <button
              v-if="speechSupported"
              class="mic-btn"
              :class="{
                loading: ownsSpeech && !speechReady,
                recording: ownsSpeech && speechReady,
              }"
              type="button"
              :disabled="noteReplyDisabled"
              :title="
                speechReady && listening
                  ? t('popup.speech.stop') +
                    (speechHotkeyLabel ? ' ' + speechHotkeyLabel : '')
                  : listening
                    ? t('popup.speech.preparing')
                    : t('popup.speech.start') +
                      (speechHotkeyLabel ? ' ' + speechHotkeyLabel : '')
              "
              :aria-label="listening ? t('popup.speech.stop') : t('popup.speech.start')"
              @mousedown.prevent
              @click="handleSpeech"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
                <rect x="9" y="2" width="6" height="12" rx="3" />
                <path d="M5 11a7 7 0 0 0 14 0" />
                <path d="M12 18v3" />
              </svg>
            </button>
            <button
              class="img-btn"
              type="button"
              :disabled="noteReplyDisabled"
              :title="t('popup.addImage')"
              :aria-label="t('popup.addImage')"
              @mousedown.prevent
              @click="handlePickFiles"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
                <rect x="3" y="3" width="18" height="18" rx="2" />
                <circle cx="8.5" cy="8.5" r="1.6" />
                <path d="M21 15l-5-5L5 21" />
              </svg>
            </button>
          </div>
        </div>

        <p v-if="speechTargetQ === qIndex && speechError" class="speech-error">
          {{ speechErrorText(speechError) }}
        </p>
        <p
          v-else-if="ownsSpeech && speechStatus"
          class="speech-status"
        >
          {{ speechStatusText(speechStatus) }}
        </p>

        <ComposerAttachments
          :images="imagesByQ[qIndex] ?? []"
          :files="replyFilesByQ[qIndex] ?? []"
          previewable
          :question-index="qIndex"
          :selected-image="replyPreviewQuestion === qIndex ? selectedReplyImage : null"
          :image-annotation-counts="(imagesByQ[qIndex] ?? []).map((_, idx) => attachmentAnnotations?.countForReplyImage(qIndex, idx) ?? 0)"
          @preview-image="(index, event) => selectReplyImage(qIndex, index, event)"
          @remove-image="removeImage(qIndex, $event)"
          @remove-file="removeReplyFile(qIndex, $event)"
          @image-container-ref="setThumbsRef($event, qIndex)"
        />
        <TodoMentionMenu
          v-if="mentionShown"
          :list-id="todoMentionListId"
          :items="todoMentionItems"
          :index="todoMentionIndex"
          :hidden="todoMentionHidden"
          :field="todoMentionField"
          @hover="setTodoMentionIndex"
          @choose="chooseTodoMention(todoMentionItems[$event])"
        />
      </div>
    </Teleport>
  </div>
</template>
