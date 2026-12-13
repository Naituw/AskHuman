<script setup lang="ts">
// An unfinished todo stays in its editor until the write succeeds. The queue owns
// the success feedback, including when a keyboard add keeps this editor open.
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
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
  submitKeyLabel,
  submitting,
  openTodoAdd,
  submitTodoAdd,
} = usePopupContext();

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
      <span class="todo-add-label">{{ t(todoDraft.trim() ? "popup.todos.resumeDraft" : "popup.todos.add") }}</span>
    </button>
    <!-- A paste here is text for the todo: the page's own paste handler would take clipboard images into the answer. -->
    <div v-else class="todo-add editing" :aria-busy="todoAdding" @paste.stop>
      <span class="todo-add-field">
        <textarea
          :ref="setInput"
          v-model="todoDraft"
          :readonly="todoAdding"
          :aria-invalid="!!todoAddError"
          @input="todoAddError = ''"
          @blur="!todoDraft.trim() && closeTodoAdd()"
          class="todo-add-input"
          rows="1"
          :placeholder="t('popup.todos.addPlaceholder')"
          :aria-label="t('popup.todos.add')"
        ></textarea>
      </span>
      <span v-if="!todoAdding" class="todo-add-hint">
        <kbd>{{ submitKeyLabel }}</kbd>
        <span v-if="todoDraft.trim() && !todoAddError" class="todo-draft-label">{{ t("popup.inbox.draft") }}</span>
      </span>
      <button
        type="button"
        class="todo-add-submit"
        :disabled="!todoDraft.trim() || todoAdding || submitting"
        @click="submitTodoAdd()"
      >{{ t(todoAdding ? "popup.todos.adding" : todoAddError ? "popup.todos.retryAdd" : "popup.todos.addAction") }}</button>
    </div>
    <p v-if="todoAddError" class="todo-add-error" role="alert">{{ todoAddError }}</p>
  </div>
</template>
