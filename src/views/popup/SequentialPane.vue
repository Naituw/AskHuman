<script setup lang="ts">
// 旧版（顺序模式）：单题 / 实验开关关时——一次显示一个问题，上一步/下一步左右滑动切换。
import { useI18n } from "vue-i18n";
import MarkdownContent from "../../components/MarkdownContent.vue";
import { usePopupContext } from "./context";
import { useWorkspace } from "./inboxWorkspace";
import AnswerComposer from "./AnswerComposer.vue";
import TodoAddRow from "./TodoAddRow.vue";
import TodoQueueFoldButton from "./TodoQueueFoldButton.vue";
import TodoCounts from "./TodoCounts.vue";
import TodoClaimBadge from "../todos/TodoClaimBadge.vue";
import TodoRowActions from "./TodoRowActions.vue";
import { optionDisplayText } from "./optionDisplay";

import type { NoteMemberAttrs } from "./pageMemberLink";

defineProps<{ memberAttrs?: NoteMemberAttrs; dockTargetId?: string }>();
const { t } = useI18n();
const workspace = useWorkspace();
const {
  request,
  findPrefix,
  isMulti,
  showQuestionHeader,
  showDescription,
  questionAsMessage,
  annotationTarget,
  vAnnotationRoot,
  questionHeaderLabel,
  qHeaderRef,
  sequentialAnswerRef,
  transitionName,
  onQuestionEntered,
  current,
  currentQuestion,
  projectPath,
  viewSource,
  chosen,
  single,
  selectOnly,
  optionHotkey,
  liveTodoOptions,
  todoClaims,
  todoDiscussions,
  isTodoCompleting,
  addedTodoId,
  todoAddRowIndex,
  toggle,
} = usePopupContext();
</script>

<template>
  <!-- 问题头部：间距 + 分割线 + 问号图标 + 「Question i/n」 -->
  <div
    v-if="showQuestionHeader && (!workspace || isMulti)"
    :ref="(el) => (qHeaderRef = el as HTMLElement | null)"
    class="q-header"
    v-bind="memberAttrs"
    :class="{ 'with-divider': showDescription }"
  >
    <svg class="q-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
      <circle cx="12" cy="12" r="9" />
      <path d="M9.2 9.3a2.8 2.8 0 0 1 5.4 1c0 1.9-2.8 2.5-2.8 2.5" />
      <path d="M12 17.2h.01" />
    </svg>
    <span class="q-label">{{ questionHeaderLabel }}</span>
  </div>

  <!-- 当前问题区（上一个/下一个左右滑动） -->
  <Transition :name="transitionName" mode="out-in" @after-enter="onQuestionEntered">
    <div class="question-pane" :key="current" v-bind="memberAttrs"
      :ref="(el) => (sequentialAnswerRef = el as HTMLElement | null)"
      :role="memberAttrs && selectOnly ? 'region' : undefined"
      :aria-label="memberAttrs && selectOnly ? questionHeaderLabel : undefined"
      :tabindex="memberAttrs && selectOnly ? -1 : undefined">
      <!-- A question that stands in for the Message is drawn by MessageSection, above the files. -->
      <MarkdownContent
        v-if="!questionAsMessage && request?.isMarkdown && !viewSource && currentQuestion?.message"
        v-annotation-root="annotationTarget === 'question'"
        :source="currentQuestion.message"
        :base-directory="projectPath"
        :data-find-seg="`${findPrefix}q-${current}-msg`"
        :data-annotation-root="annotationTarget === 'question' ? '' : undefined"
      />
      <pre
        v-else-if="!questionAsMessage && currentQuestion?.message"
        v-annotation-root="annotationTarget === 'question'"
        class="plain-body"
        :data-find-seg="`${findPrefix}q-${current}-msg`"
        :data-annotation-root="annotationTarget === 'question' ? '' : undefined"
      >{{ currentQuestion?.message }}</pre>

      <div v-if="currentQuestion && currentQuestion.predefinedOptions.length" class="options">
        <template v-for="(opt, i) in currentQuestion.predefinedOptions" :key="i">
          <!-- The fold toggle and add row of a live todo queue sit right after its last todo (docs/specs/todo-list-actions.md D9–D10). -->
          <template v-if="todoAddRowIndex(current) === i">
            <TodoQueueFoldButton />
            <TodoAddRow />
          </template>
          <div
            class="option"
            :class="{
              selected: chosen.includes(opt.text),
              single,
              'todo-completing': liveTodoOptions && isTodoCompleting(opt.todoId),
              'todo-added': liveTodoOptions && !!opt.todoId && addedTodoId === opt.todoId,
            }"
            :data-todo-id="liveTodoOptions && opt.todoId ? opt.todoId : undefined"
            @click="toggle(current, opt.text)"
          >
            <span class="check" :class="{ radio: single }" data-find-skip>{{ liveTodoOptions && isTodoCompleting(opt.todoId) ? "✓" : single ? "" : (chosen.includes(opt.text) ? "✓" : "") }}</span>
            <span class="label">
              <TodoClaimBadge v-if="liveTodoOptions && opt.todoId && todoClaims.has(opt.todoId)" :agent="todoClaims.get(opt.todoId)!" />
              <span v-else-if="liveTodoOptions && opt.todoId" class="todo-option-badge" data-find-skip>{{ t("popup.todos.badge") }}</span>
              <span v-if="opt.recommended" class="rec-badge" data-find-skip><span class="rec-badge-pill"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 9V5a3 3 0 0 0-3-3l-4 9v11h11.28a2 2 0 0 0 2-1.7l1.38-9a2 2 0 0 0-2-2.3z"></path><path d="M7 22H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h3"></path></svg>{{ t("popup.recommended") }}</span></span>
              <span class="option-copy">
                <span :data-find-seg="`${findPrefix}q-${current}-opt-${i}`">{{ optionDisplayText(opt, liveTodoOptions, t("popup.todos.optionPrefix")) }}</span>
                <TodoCounts
                  v-if="liveTodoOptions && opt.todoId"
                  :attachments="opt.todoAttachments?.length"
                  :discussion="todoDiscussions.get(opt.todoId)"
                />
              </span>
            </span>
            <TodoRowActions v-if="liveTodoOptions && opt.todoId" :todo-id="opt.todoId" />
            <kbd v-if="optionHotkey(i)" class="opt-sc" data-find-skip>{{ optionHotkey(i) }}</kbd>
          </div>
        </template>
        <template v-if="todoAddRowIndex(current) >= currentQuestion.predefinedOptions.length">
          <TodoQueueFoldButton />
          <TodoAddRow />
        </template>
      </div>

      <AnswerComposer v-if="!selectOnly" :q-index="current" :dock-target-id="dockTargetId" />
    </div>
  </Transition>
</template>
