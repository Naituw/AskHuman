<script setup lang="ts">
// 共享 Message 区（描述 + AI→人附件 + 复制/源码工具条），顶部常驻、不随题切换。
import { useI18n } from "vue-i18n";
import MessageTools from "./MessageTools.vue";
import MarkdownContent from "../../components/MarkdownContent.vue";
import { usePopupContext } from "./context";
import type { NoteMemberAttrs } from "./pageMemberLink";

defineProps<{
  memberAttrs?: NoteMemberAttrs | { "data-note-drop-member": string };
  toolsEndRow?: string;
  toolsInHead?: boolean;
}>();

const { t } = useI18n();
const ctx = usePopupContext();
const {
  request,
  isRemote,
  isNote,
  isAwayReport,
  showDescription,
  questionAsMessage,
  currentQuestion,
  annotationTarget,
  vAnnotationRoot,
  messageText,
  projectPath,
  viewSource,
  attachments,
  selectedFile,
  thumbs,
  missing,
  refusedDrag,
  setAttRef,
  selectFile,
  openFile,
  browserActionError,
  browserErrorFile,
  browserErrorIndex,
  onAttachmentDragStart,
  onAttachmentContextMenu,
  formatBytes,
  findPrefix,
  attachmentAnnotations,
} = ctx;
</script>

<template>
  <!-- On a note group page the card's head says it. -->
  <div v-if="isNote && !(memberAttrs && 'data-note-member' in memberAttrs)" class="note-tag" :data-away-report="isAwayReport || undefined" data-find-skip v-bind="memberAttrs">
    <svg v-if="isAwayReport" viewBox="0 0 24 24" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" /></svg>
    <svg v-else viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>
    {{ t(isAwayReport ? "popup.note.awayTag" : "popup.note.tag") }}
  </div>
  <!-- 共享 Message 区（描述 + 附件），仅在有内容时展示，顶部常驻 -->
  <template v-if="showDescription">
    <MarkdownContent
      v-if="messageText && request?.isMarkdown && !viewSource"
      v-annotation-root="annotationTarget === 'message'"
      :source="messageText"
      :base-directory="projectPath"
      :class="{ 'note-message': isNote }"
      :data-away-report="isAwayReport || undefined"
      v-bind="memberAttrs"
      :data-find-seg="`${findPrefix}message`"
      :data-annotation-root="annotationTarget === 'message' ? '' : undefined"
    />
    <pre
      v-else-if="messageText"
      v-annotation-root="annotationTarget === 'message'"
      class="plain-body"
      :class="{ 'note-message': isNote }"
      :data-away-report="isAwayReport || undefined"
      v-bind="memberAttrs"
      :data-find-seg="`${findPrefix}message`"
      :data-annotation-root="annotationTarget === 'message' ? '' : undefined"
    >{{ messageText }}</pre>
    <!-- A lone question with files and no Message text is the Message: its text comes first, the files right after it
         (docs/specs/message-annotations.md D20). SequentialPane leaves the text out of the question pane. -->
    <template v-else-if="questionAsMessage">
      <MarkdownContent
        v-if="request?.isMarkdown && !viewSource"
        v-annotation-root="annotationTarget === 'question'"
        :source="currentQuestion?.message ?? ''"
        :base-directory="projectPath"
        v-bind="memberAttrs"
        :data-find-seg="`${findPrefix}q-0-msg`"
        :data-annotation-root="annotationTarget === 'question' ? '' : undefined"
      />
      <pre
        v-else
        v-annotation-root="annotationTarget === 'question'"
        class="plain-body"
        v-bind="memberAttrs"
        :data-find-seg="`${findPrefix}q-0-msg`"
        :data-annotation-root="annotationTarget === 'question' ? '' : undefined"
      >{{ currentQuestion?.message }}</pre>
    </template>

    <div v-if="attachments.length" class="attachments" v-bind="memberAttrs">
      <div class="att-caption" data-find-skip>
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
          <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
        </svg>
        <span>{{ t("popup.attachments", { n: attachments.length }) }}</span>
      </div>
      <div class="att-list">
        <div
          v-for="(file, i) in attachments"
          :key="i"
          :ref="(el) => setAttRef(el as Element | null, i)"
          class="attachment"
          :data-attachment-index="i"
          :class="{ selected: selectedFile === i, missing: missing.has(file.path) }"
          tabindex="0"
          :draggable="!isRemote"
          :title="isRemote ? file.name : file.path"
          @click="selectFile(i, $event)"
          @dragstart="onAttachmentDragStart(file, $event)"
          @contextmenu="onAttachmentContextMenu(file, i, $event)"
        >
          <span class="att-icon" :class="{ 'is-image': thumbs[file.path] }" data-find-skip>
            <img v-if="thumbs[file.path]" :src="thumbs[file.path]" alt="" />
            <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
              <path d="M14 3v4a1 1 0 0 0 1 1h4" />
              <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
            </svg>
          </span>
          <span class="att-meta">
            <span class="att-name" :data-find-seg="`${findPrefix}att-${i}`">{{ file.name }}</span>
            <span class="att-size" data-find-skip>{{ missing.has(file.path) ? t("popup.preview.missing") : formatBytes(file.size) }}</span>
          </span>
          <span
            v-if="attachmentAnnotations && attachmentAnnotations.countForAttachment(i, file.path) > 0"
            class="att-an-badge"
            data-find-skip
            :title="t('popup.annotations.listTitle', { n: attachmentAnnotations.countForAttachment(i, file.path) })"
          >
            {{ attachmentAnnotations.countForAttachment(i, file.path) }}
          </span>
        </div>
      </div>
      <div v-if="browserActionError && browserErrorFile && browserErrorIndex !== selectedFile" class="attachment-browser-error" role="alert">
        <span>{{ browserErrorFile.name }} — {{ t(`popup.preview.${browserActionError}`) }}</span>
        <button type="button" @click="openFile(browserErrorFile)">{{ t('popup.preview.openOriginal') }}</button>
      </div>
      <!-- A drag of a file that is gone is refused (the system would start nothing); say why instead of staying silent. -->
      <div v-if="refusedDrag" class="attachment-browser-error" role="alert">
        <span>{{ refusedDrag.name }} — {{ t("popup.preview.missing") }}</span>
      </div>
    </div>
  </template>

  <!-- message 下方右对齐工具条：复制 Message + Markdown/源码切换（切换作用于整篇）。
       仅在有共享 Message 时显示——直接提问（无 message）不显示复制/源码按钮。 -->
  <MessageTools v-if="!toolsInHead" :class="{ 'ask-tools': !isNote && memberAttrs }" v-bind="memberAttrs" :data-note-end-row="toolsEndRow" />
</template>
