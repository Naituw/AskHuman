<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import type { FileAttachment } from "../lib/types";
import type { useLocalImageUrls } from "../lib/localImageUrls";
import { useHistoryPreviewContext } from "../views/history/useHistoryPreview";

// One list of the files of a history record, wired to the window's single preview controller. The controller counts
// the Agent's files first and the files of a reply to a note after them, so a list says where it starts (`offset`).
const props = defineProps<{
  files: readonly FileAttachment[];
  offset: number;
  /** The loader of the pictures and the display URLs it has made so far, by path. */
  images: Pick<ReturnType<typeof useLocalImageUrls>, "observe" | "fail">;
  thumbs: Record<string, string>;
}>();
const { t } = useI18n();
const {
  attach: {
    selectedFile,
    missing,
    refusedDrag,
    setAttRef,
    selectFile,
    openFile,
    onAttachmentContextMenu,
    onAttachmentDragStart,
    browserActionError,
    browserErrorFile,
    browserErrorIndex,
  },
} = useHistoryPreviewContext();

const holdsBrowserError = computed(() => {
  const index = browserErrorIndex.value;
  return index !== null && index >= props.offset && index < props.offset + props.files.length;
});

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}
</script>

<template>
  <div class="attachments">
    <div class="att-caption" data-find-skip>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
        <path d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48" />
      </svg>
      <span>{{ t("history.attachments", { n: files.length }) }}</span>
    </div>
    <div class="att-list">
      <div
        v-for="(file, i) in files"
        :key="file.path"
        :ref="(el) => setAttRef(el as Element | null, offset + i)"
        class="attachment"
        :data-attachment-index="offset + i"
        :class="{ selected: selectedFile === offset + i, missing: missing.has(file.path) }"
        tabindex="0"
        draggable="true"
        :title="file.path"
        @click="selectFile(offset + i, $event)"
        @dragstart="onAttachmentDragStart(file, $event)"
        @contextmenu="onAttachmentContextMenu(file, offset + i, $event)"
      >
        <span :ref="el => images.observe(el, file.path)" class="att-icon" :class="{ 'is-image': file.isImage && thumbs[file.path] }">
          <img v-if="file.isImage && thumbs[file.path]" :src="thumbs[file.path]" alt="" loading="lazy" decoding="async" draggable="false" @error="images.fail(file.path, $event)" />
          <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
            <path d="M14 3v4a1 1 0 0 0 1 1h4" />
            <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
          </svg>
        </span>
        <span class="att-meta">
          <span class="att-name">{{ file.name }}</span>
          <span class="att-size" data-find-skip>{{ missing.has(file.path) ? t("popup.preview.missing") : formatBytes(file.size) }}</span>
        </span>
      </div>
    </div>
    <!-- Opening in the browser failed for a file the panel is not showing: say so here, as the popup does. -->
    <div v-if="browserActionError && browserErrorFile && holdsBrowserError && browserErrorIndex !== selectedFile" class="attachment-browser-error" role="alert" data-find-skip>
      <span>{{ browserErrorFile.name }} — {{ t(`popup.preview.${browserActionError}`) }}</span>
      <button type="button" @click="openFile(browserErrorFile)">{{ t("popup.preview.openOriginal") }}</button>
    </div>
    <!-- A drag of a file that is gone is refused: say why, as the popup does. -->
    <div v-if="refusedDrag && files.some(file => file.path === refusedDrag!.path)" class="attachment-browser-error" role="alert" data-find-skip>
      <span>{{ refusedDrag.name }} — {{ t("popup.preview.missing") }}</span>
    </div>
  </div>
</template>

<style scoped>
.attachments {
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.att-caption {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.3px;
  color: var(--text-secondary);
}
.att-caption svg {
  width: 13px;
  height: 13px;
}
.att-list {
  display: flex;
  flex-flow: row wrap;
  gap: 8px;
}
.attachment {
  -webkit-user-select: none;
  user-select: none;
  display: inline-flex;
  align-items: center;
  gap: 9px;
  max-width: 100%;
  padding: 5px 12px 5px 5px;
  border: 1px solid transparent;
  border-radius: 999px;
  background: var(--control-bg);
  cursor: default;
  outline: none;
  box-shadow: var(--clickable-shadow);
}
.attachment:hover {
  background: var(--control-hover-bg);
}
.attachment.selected,
.attachment:focus-visible {
  box-shadow: 0 0 0 2px var(--accent);
}
.att-icon {
  flex: 0 0 auto;
  width: 28px;
  height: 28px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--accent);
  border-radius: 50%;
  overflow: hidden;
  background: color-mix(in srgb, var(--accent) 16%, transparent);
}
.att-icon.is-image {
  border-radius: 7px;
  background: var(--card-bg);
}
.att-icon img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}
.att-icon svg {
  width: 15px;
  height: 15px;
}
.att-meta {
  display: inline-flex;
  flex-direction: column;
  min-width: 0;
  gap: 1px;
}
.att-name {
  font-size: 13px;
  color: var(--text-primary);
  max-width: 200px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.att-size {
  font-size: 11px;
  color: var(--text-secondary);
}
</style>
