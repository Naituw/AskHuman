<script setup lang="ts">
// 纵向模式（实验开关 + 多题）：所有问题纵向平铺成卡片，scroll-spy 定位当前题。
import { useI18n } from "vue-i18n";
import MarkdownContent from "../../components/MarkdownContent.vue";
import { usePopupContext } from "./context";
import { useWorkspace } from "./inboxWorkspace";
import AnswerComposer from "./AnswerComposer.vue";
import QuestionOptions from "./QuestionOptions.vue";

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
  selectOnly,
  actionQuestionIndex,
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

    <QuestionOptions v-if="q.predefinedOptions.length" :q-index="qi" :options="q.predefinedOptions" />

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
