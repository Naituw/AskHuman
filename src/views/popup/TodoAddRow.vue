<script setup lang="ts">
// An unfinished todo stays in its editor until the write succeeds. The queue owns
// the success feedback, including when a keyboard add keeps this editor open.
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import { useNestedFileDrop } from "../../lib/useFileDropZone";
import { usePopupContext } from "./context";
import { resizeTextareaToContent } from "./textareaAutosize";

defineProps<{ standalone?: boolean }>();
const { t } = useI18n();
const {
  todoAddOpen,
  todoAdding,
  closeTodoAdd,
  todoDraft,
  todoAddError,
  todoAddInputEl,
  todoAttachments,
  todoAddCanAttach,
  submitKeyLabel,
  submitting,
  openTodoAdd,
  submitTodoAdd,
} = usePopupContext();

const editorEl = ref<HTMLElement | null>(null);
const { isDragOver } = useNestedFileDrop(editorEl, {
  enabled: () =>
    todoAddOpen.value &&
    todoAddCanAttach.value &&
    !todoAdding.value &&
    !submitting.value &&
    !todoAttachments.busy.value,
  onDrop: (paths) => todoAttachments.appendPaths(paths),
});

function onTodoAddPaste(event: ClipboardEvent): void {
  if (!todoAddCanAttach.value || todoAdding.value || submitting.value || todoAttachments.busy.value) return;
  void todoAttachments.onPaste(event);
}

function onBlur(): void {
  if (!todoDraft.value.trim() && !todoAttachments.hasAttachments.value) {
    closeTodoAdd();
  }
}

/** The input stops growing at about five lines. */
const INPUT_MAX_HEIGHT = 112;

const inputEl = ref<HTMLTextAreaElement | null>(null);

function resizeInput() {
  const el = inputEl.value;
  resizeTextareaToContent(el, true, true, INPUT_MAX_HEIGHT);
  // A growing input must not slide under the footer: keep the whole row on the page while the caret is in it.
  if (el && document.activeElement === el) {
    el.closest<HTMLElement>(".todo-add-wrap")?.scrollIntoView?.({ block: "nearest" });
  }
}

// The composable puts the caret in the input through this reference when the row opens (and `null` comes back when
// the input goes away).
function setInput(el: unknown) {
  const textarea = el instanceof HTMLTextAreaElement ? el : null;
  inputEl.value = textarea;
  todoAddInputEl.value = textarea;
}

// A restored draft can reflow when the sidebar or a remote desktop changes width.
// Ignore height changes from the measurement itself.
watch(inputEl, (el, _, onCleanup) => {
  if (!el) return;
  resizeInput();
  if (typeof ResizeObserver === "undefined") return;
  let width = el.clientWidth;
  const observer = new ResizeObserver(() => {
    if (el.clientWidth === width) return;
    width = el.clientWidth;
    resizeInput();
  });
  observer.observe(el);
  onCleanup(() => observer.disconnect());
}, { flush: "post" });
watch(todoDraft, resizeInput, { flush: "post" });
</script>

<template>
  <div class="todo-add-wrap" :class="{ standalone }" data-find-skip>
    <span class="todo-add-ico">
      <svg viewBox="0 0 12 12" width="11" height="11" aria-hidden="true">
        <path d="M6 2v8M2 6h8" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
      </svg>
    </span>
    <button
      v-if="!todoAddOpen"
      :class="standalone ? 'todo-toggle todo-entry' : 'todo-add'"
      type="button"
      :disabled="submitting"
      @click="openTodoAdd()"
    >
      <span class="todo-add-label">{{ t(todoDraft.trim() || todoAttachments.hasAttachments.value ? "popup.todos.resumeDraft" : "popup.todos.add") }}</span>
    </button>
    <!-- A paste here belongs to the todo editor: stop propagation so the popup answer does not take clipboard images. -->
    <div
      v-else
      ref="editorEl"
      class="todo-add editing"
      :class="{ 'is-drop-target': isDragOver }"
      :data-todo-add-drop="todoAddCanAttach ? '1' : undefined"
      :aria-busy="todoAdding"
      @paste.stop="onTodoAddPaste"
    >
      <span class="todo-add-field">
        <textarea
          :ref="setInput"
          v-model="todoDraft"
          :readonly="todoAdding"
          :aria-invalid="!!(todoAddError || todoAttachments.error.value)"
          @input="todoAddError = ''"
          @blur="onBlur"
          class="todo-add-input"
          rows="1"
          :placeholder="t('popup.todos.addPlaceholder')"
          :aria-label="t('popup.todos.add')"
        ></textarea>
      </span>
      <button
        v-if="todoAddCanAttach"
        type="button"
        class="todo-add-attach"
        data-testid="todo-add-attach"
        :title="t('popup.todos.addAttachment')"
        :aria-label="t('popup.todos.addAttachment')"
        :disabled="todoAdding || submitting || todoAttachments.busy.value"
        @mousedown.prevent
        @click="todoAttachments.chooseFiles"
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m21 11.5-8.6 8.6a5.5 5.5 0 0 1-7.8-7.8l8.6-8.6a3.7 3.7 0 0 1 5.2 5.2l-8.7 8.6a1.8 1.8 0 0 1-2.6-2.6l8-8" />
        </svg>
      </button>
      <span v-if="!todoAdding" class="todo-add-hint">
        <kbd>{{ submitKeyLabel }}</kbd>
        <span v-if="(todoDraft.trim() || todoAttachments.hasAttachments.value) && !todoAddError" class="todo-draft-label">{{ t("popup.inbox.draft") }}</span>
      </span>
      <button
        type="button"
        class="todo-add-submit"
        :disabled="!todoDraft.trim() || todoAdding || submitting || todoAttachments.busy.value"
        @click="submitTodoAdd()"
      >{{ t(todoAdding ? "popup.todos.adding" : todoAddError ? "popup.todos.retryAdd" : "popup.todos.addAction") }}</button>
      <ComposerAttachments
        v-if="todoAttachments.hasAttachments.value"
        class="todo-add-attachments"
        :images="todoAttachments.composerImages.value"
        :files="todoAttachments.composerFiles.value"
        @image-error="todoAttachments.onComposerImageError"
        @remove-image="(index) => !todoAdding && todoAttachments.removeComposerImage(index)"
        @remove-file="(index) => !todoAdding && todoAttachments.removeComposerFile(index)"
      />
    </div>
    <p v-if="todoAddError || todoAttachments.error.value" class="todo-add-error" role="alert">
      {{ todoAddError || todoAttachments.error.value }}
    </p>
  </div>
</template>
