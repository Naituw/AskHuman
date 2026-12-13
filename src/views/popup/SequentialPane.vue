<script setup lang="ts">
// 旧版（顺序模式）：单题 / 实验开关关时——一次显示一个问题，上一步/下一步左右滑动切换。
import MarkdownContent from "../../components/MarkdownContent.vue";
import { usePopupContext } from "./context";
import { useWorkspace } from "./inboxWorkspace";
import AnswerComposer from "./AnswerComposer.vue";
import QuestionOptions from "./QuestionOptions.vue";

import type { NoteMemberAttrs } from "./pageMemberLink";

defineProps<{ memberAttrs?: NoteMemberAttrs; dockTargetId?: string }>();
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
  selectOnly,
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

      <QuestionOptions v-if="currentQuestion?.predefinedOptions.length" :q-index="current" :options="currentQuestion.predefinedOptions" />

      <AnswerComposer v-if="!selectOnly" :q-index="current" :dock-target-id="dockTargetId" />
    </div>
  </Transition>
</template>
