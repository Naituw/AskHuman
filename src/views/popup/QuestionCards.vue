<script setup lang="ts">
// 纵向模式（实验开关 + 多题）：所有问题纵向平铺成卡片，scroll-spy 定位当前题。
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
  questions,
  projectPath,
  total,
  viewSource,
  chosenByQ,
  single,
  selectOnly,
  cardOptionHotkey,
  optionHotkey,
  actionQuestionIndex,
  liveTodoOptions,
  todoClaims,
  todoDiscussions,
  isTodoCompleting,
  addedTodoId,
  todoAddRowIndex,
  toggle,
  setActive,
  setCardRef,
  setSentinelRef,
  dropTargetQ,
  dropCardLabel,
} = usePopupContext();

const cards = new Map<number, HTMLElement>();
const sentinels = new Map<number, HTMLElement>();
function bindElement(elements: Map<number, HTMLElement>, bind: typeof setCardRef, index: number, el: HTMLElement | null) {
  const previous = elements.get(index);
  if (el) elements.set(index, el); else elements.delete(index);
  bind(el, index, previous);
}
</script>

<template>
  <div
    v-for="(q, qi) in questions"
    :key="qi"
    :ref="(el) => bindElement(cards, setCardRef, qi, el as HTMLElement | null)"
    class="q-card"
    v-bind="memberAttrs"
    :class="{ 'drop-target': dropTargetQ === qi, 'workspace-numbered': workspace && !!q.message }"
    :role="memberAttrs && selectOnly ? 'region' : undefined"
    :aria-label="memberAttrs && selectOnly ? t('popup.question.indexed', { i: qi + 1, n: total }) : undefined"
    :tabindex="memberAttrs && selectOnly ? -1 : undefined"
    :data-q-index="qi"
    :data-drop-label="dropTargetQ === qi ? dropCardLabel : undefined"
    @mousedown="setActive(qi, false)"
  >
    <!-- 问题头部：问号图标 + 「Question i/n」。每题上方加分割线（与 Message/上一题区隔）。 -->
    <div
      class="q-header with-divider"
    >
      <span v-if="workspace && q.message" class="workspace-index" :class="{active: qi === actionQuestionIndex}"
        :aria-label="t('popup.question.indexed', { i: qi + 1, n: total })">{{ qi + 1 }}</span>
      <svg v-else class="q-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
        <circle cx="12" cy="12" r="9" />
        <path d="M9.2 9.3a2.8 2.8 0 0 1 5.4 1c0 1.9-2.8 2.5-2.8 2.5" />
        <path d="M12 17.2h.01" />
      </svg>
      <span v-if="!workspace || !q.message" class="q-label">{{
        t("popup.question.indexed", { i: qi + 1, n: total })
      }}</span>
    </div>

    <MarkdownContent
      v-if="request?.isMarkdown && !viewSource && q.message"
      :source="q.message"
      :base-directory="projectPath"
      :data-find-seg="`${findPrefix}q-${qi}-msg`"
    />
    <pre
      v-else-if="q.message"
      class="plain-body"
      :data-find-seg="`${findPrefix}q-${qi}-msg`"
    >{{ q.message }}</pre>

    <div v-if="q.predefinedOptions.length" class="options">
      <template v-for="(opt, i) in q.predefinedOptions" :key="i">
        <!-- The fold toggle and add row of a live todo queue sit right after its last todo (docs/specs/todo-list-actions.md D9–D10). -->
        <template v-if="todoAddRowIndex(qi) === i">
          <TodoQueueFoldButton />
          <TodoAddRow />
        </template>
        <div
          class="option"
          :class="{
            selected: (chosenByQ[qi] ?? []).includes(opt.text),
            single,
            'todo-completing': liveTodoOptions && isTodoCompleting(opt.todoId),
            'todo-added': liveTodoOptions && !!opt.todoId && addedTodoId === opt.todoId,
          }"
          :data-todo-id="liveTodoOptions && opt.todoId ? opt.todoId : undefined"
          @click="toggle(qi, opt.text)"
        >
          <span class="check" :class="{ radio: single }" data-find-skip>{{ liveTodoOptions && isTodoCompleting(opt.todoId) ? "✓" : single ? "" : ((chosenByQ[qi] ?? []).includes(opt.text) ? "✓" : "") }}</span>
          <span class="label">
            <TodoClaimBadge v-if="liveTodoOptions && opt.todoId && todoClaims.has(opt.todoId)" :agent="todoClaims.get(opt.todoId)!" />
            <span v-else-if="liveTodoOptions && opt.todoId" class="todo-option-badge" data-find-skip>{{ t("popup.todos.badge") }}</span>
            <span v-if="opt.recommended" class="rec-badge" data-find-skip><span class="rec-badge-pill"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 9V5a3 3 0 0 0-3-3l-4 9v11h11.28a2 2 0 0 0 2-1.7l1.38-9a2 2 0 0 0-2-2.3z"></path><path d="M7 22H4a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2h3"></path></svg>{{ t("popup.recommended") }}</span></span>
            <span class="option-copy">
              <span :data-find-seg="`${findPrefix}q-${qi}-opt-${i}`">{{ optionDisplayText(opt, liveTodoOptions, t("popup.todos.optionPrefix")) }}</span>
              <TodoCounts
                v-if="liveTodoOptions && opt.todoId"
                :attachments="opt.todoAttachments?.length"
                :discussion="todoDiscussions.get(opt.todoId)"
              />
            </span>
          </span>
          <TodoRowActions v-if="liveTodoOptions && opt.todoId" :todo-id="opt.todoId" />
          <kbd v-if="workspace && optionHotkey(i)" class="opt-sc" data-find-skip
            :class="{ 'reserved-key': !cardOptionHotkey(qi, i) }">{{ optionHotkey(i) }}</kbd>
          <kbd v-else-if="cardOptionHotkey(qi, i)" class="opt-sc" data-find-skip>{{ cardOptionHotkey(qi, i) }}</kbd>
        </div>
      </template>
      <template v-if="todoAddRowIndex(qi) >= q.predefinedOptions.length">
        <TodoQueueFoldButton />
        <TodoAddRow />
      </template>
    </div>

    <AnswerComposer v-if="!selectOnly" :q-index="qi" :dock-target-id="dockTargetId" collapsible />

    <!-- 底部哨兵：进视口即「已看到」该题（兼容超长题） -->
    <div
      :ref="(el) => bindElement(sentinels, setSentinelRef, qi, el as HTMLElement | null)"
      class="q-sentinel"
      :data-q-sentinel="qi"
      aria-hidden="true"
    ></div>
  </div>
</template>
