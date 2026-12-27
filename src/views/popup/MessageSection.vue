<script setup lang="ts">
// 共享 Message 区（描述 + AI→人附件 + 复制/源码工具条），顶部常驻、不随题切换。
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { desktopPlatform } from "../../lib/platform";
import { attachmentRows } from "./useAttachments";
import MessageTools from "./MessageTools.vue";
import MarkdownContent from "../../components/MarkdownContent.vue";
import { usePopupContext } from "./context";
import type { NoteMemberAttrs } from "./pageMemberLink";

defineProps<{
  memberAttrs?: NoteMemberAttrs;
  toolsInHead?: boolean;
}>();

const { t } = useI18n();
const ctx = usePopupContext();
const {
  request,
  isRemote,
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
  failThumb,
  missing,
  refusedDrag,
  setAttRef,
  selectFile,
  openFile,
  browserActionError,
  browserErrorFile,
  browserErrorIndex,
  onAttachmentPointerDown,
  onAttachmentDragStart,
  onAttachmentContextMenu,
  remoteAttachmentState,
  fetchRemoteAttachment,
  remoteSaved,
  remoteSavedBannerIndex,
  remoteErrors,
  remoteErrorBannerIndex,
  revealRemoteSaved,
  dismissRemoteSavedNotice,
  dismissRemoteErrorNotice,
  fileAt,
  formatBytes,
  findPrefix,
  attachmentAnnotations,
} = ctx;

const rows = computed(() => attachmentRows(attachments.value));
const offPreviewSavedNotice = computed(() => {
  if (!isRemoteMode()) return null;
  const idx = remoteSavedBannerIndex?.value ?? null;
  if (idx === null || idx === selectedFile.value) return null;
  const info = remoteSaved?.value?.[idx];
  return info ? { index: idx, info } : null;
});

const offPreviewErrorNotice = computed(() => {
  if (!isRemoteMode()) return null;
  const idx = remoteErrorBannerIndex?.value ?? null;
  if (idx === null || idx === selectedFile.value) return null;
  const reason = remoteErrors?.value?.[idx];
  if (!reason) return null;
  const name = fileAt?.(idx)?.name ?? attachments.value[idx]?.name ?? "";
  return { index: idx, name, reason };
});

function isRemoteMode(): boolean {
  return Boolean(isRemote?.value);
}

function isRemotePending(index: number): boolean {
  if (!isRemoteMode()) return false;
  const state = remoteAttachmentState(index);
  return state === "remote" || state === "loading";
}

function isRemoteLoading(index: number): boolean {
  return isRemoteMode() && remoteAttachmentState(index) === "loading";
}

function isRemoteTooLarge(index: number): boolean {
  return isRemoteMode() && remoteAttachmentState(index) === "tooLarge";
}

function isAttachmentMissing(file: { path: string }, index: number): boolean {
  return isRemoteMode() ? remoteAttachmentState(index) === "gone" : missing.value.has(file.path);
}

function isAttachmentDraggable(index: number): boolean {
  return !isRemoteMode() || remoteAttachmentState(index) === "ready";
}

function attachmentSizeText(file: { path: string; size: number }, index: number): string {
  if (isAttachmentMissing(file, index)) return t("popup.preview.missing");
  if (isRemoteTooLarge(index)) return `${formatBytes(file.size)} · ${t("popup.preview.tooLargeShort")}`;
  return formatBytes(file.size);
}
</script>

<template>
  <!-- 共享 Message 区（描述 + 附件），仅在有内容时展示，顶部常驻 -->
  <template v-if="showDescription">
    <MarkdownContent
      v-if="messageText && request?.isMarkdown && !viewSource"
      v-annotation-root="annotationTarget === 'message'"
      :source="messageText"
      :base-directory="projectPath"
      v-bind="memberAttrs"
      :data-find-seg="`${findPrefix}message`"
      :data-annotation-root="annotationTarget === 'message' ? '' : undefined"
    />
    <pre
      v-else-if="messageText"
      v-annotation-root="annotationTarget === 'message'"
      class="plain-body"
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
      <div v-for="row in rows" :key="String(row.images)" :class="row.images ? 'att-image-cards' : 'att-list'" @pointerdown.left="onAttachmentPointerDown">
        <div
          v-for="{ file, index: i } in row.items"
          :key="i"
          :ref="(el) => setAttRef(el as Element | null, i)"
          class="attachment"
          :data-attachment-index="i"
          :class="{
            'att-image-card': file.isImage,
            selected: selectedFile === i,
            missing: isAttachmentMissing(file, i),
            'remote-pending': isRemotePending(i),
            'remote-loading': isRemoteLoading(i),
            'remote-too-large': isRemoteTooLarge(i),
          }"
          tabindex="0"
          :draggable="isAttachmentDraggable(i)"
          :title="isRemote ? file.name : file.path"
          @click="selectFile(i, $event)"
          @dragstart="onAttachmentDragStart(file, $event, i)"
          @contextmenu="onAttachmentContextMenu(file, i, $event)"
        >
          <span v-if="file.isImage || isRemotePending(i)" :class="file.isImage ? 'att-card-media' : 'att-file-action'" data-find-skip>
            <img v-if="file.isImage && thumbs[file.path]" :src="thumbs[file.path]" alt="" draggable="false" @error="failThumb(file.path, $event)" />
            <svg v-else-if="file.isImage" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
              <rect x="3" y="5" width="18" height="14" rx="2" />
              <circle cx="9" cy="10" r="1.5" />
              <path d="m21 15-5-5L5 21" />
            </svg>
            <button
              v-if="isRemotePending(i)"
              type="button"
              class="att-icon-action"
              :class="file.isImage ? 'att-card-dl' : 'att-icon'"
              :title="isRemoteLoading(i) ? t('popup.preview.fetching') : t('popup.preview.fetchToLocal')"
              :aria-label="isRemoteLoading(i) ? t('popup.preview.fetching') : t('popup.preview.fetchToLocal')"
              data-find-skip
              @click.stop="fetchRemoteAttachment(i)"
            >
              <svg v-if="isRemoteLoading(i)" class="att-cloud-spin" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <path d="M10 3a7 7 0 1 1-4.95 2.05" />
              </svg>
              <svg v-else class="att-cloud-glyph" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M6.2 13.5H5.3A3.05 3.05 0 0 1 5.05 7.42 4.45 4.45 0 0 1 13.62 6.55 3.15 3.15 0 0 1 14.65 13.5H13.8" />
                <path d="M10 10.1v6.7" />
                <path d="M7.65 14.45 10 16.8l2.35-2.35" />
              </svg>
            </button>
          </span>
          <span v-else class="att-icon" :class="{ 'is-image': thumbs[file.path] }" data-find-skip>
            <img v-if="thumbs[file.path]" :src="thumbs[file.path]" alt="" @error="failThumb(file.path, $event)" />
            <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
              <path d="M14 3v4a1 1 0 0 0 1 1h4" />
              <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
            </svg>
          </span>
          <span :class="file.isImage ? 'att-card-foot' : 'att-meta'">
            <span class="att-name" :data-find-seg="`${findPrefix}att-${i}`">{{ file.name }}</span>
            <span class="att-size" data-find-skip>{{ attachmentSizeText(file, i) }}</span>
          </span>
          <span
            v-if="attachmentAnnotations && attachmentAnnotations.countForAttachment(i, file.path) > 0"
            class="att-an-badge"
            :class="{ 'att-card-an-badge': file.isImage }"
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
    <!-- Off-preview remote save & failure feedback (rendered even for inline-only Markdown messages). -->
    <div v-if="offPreviewSavedNotice" class="attachment-saved-notice" role="status" v-bind="memberAttrs">
      <span>{{ t("popup.preview.savedTo", { name: offPreviewSavedNotice.info.fileName }) }}</span>
      <button type="button" @click="revealRemoteSaved(offPreviewSavedNotice.index)">{{ t(`popup.preview.reveal.${desktopPlatform}`) }}</button>
      <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="dismissRemoteSavedNotice()">×</button>
    </div>
    <div v-if="offPreviewErrorNotice" class="attachment-browser-error" role="alert" v-bind="memberAttrs">
      <span>{{ offPreviewErrorNotice.name ? `${offPreviewErrorNotice.name} — ` : "" }}{{ t(`popup.preview.${offPreviewErrorNotice.reason}`) }}</span>
      <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="dismissRemoteErrorNotice()">×</button>
    </div>
  </template>

  <MessageTools v-if="!toolsInHead" v-bind="memberAttrs" />
</template>
