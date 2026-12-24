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
  remote?: boolean;
  remoteHostName?: string;
  /** The loader of the pictures and the display URLs it has made so far, by path. */
  images: Pick<ReturnType<typeof useLocalImageUrls>, "observe" | "fail">;
  thumbs: Record<string, string>;
}>();
const { t } = useI18n();
const {
  attach: {
    formatBytes,
    selectedFile,
    missing,
    refusedDrag,
    setAttRef,
    selectFile,
    openFile,
    onAttachmentPointerDown,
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

const rows = computed(() => {
  const indexed = props.files.map((file, i) => ({
    file,
    index: props.offset + i,
    gone: !props.remote && missing.value.has(file.path),
  }));
  return [
    { className: "att-image-cards", items: indexed.filter(({ file }) => file.isImage) },
    { className: "att-list", items: indexed.filter(({ file }) => !file.isImage) },
  ].filter(row => row.items.length);
});

function remoteDescription(file: FileAttachment) {
  const key = props.thumbs[file.path] ? "remoteHistoryThumb" : "remoteImageOriginOnly";
  return props.remoteHostName ? t(`common.${key}`, { host: props.remoteHostName }) : t(`common.${key}Plain`);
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
    <div v-for="row in rows" :key="row.className" :class="row.className">
      <div
        v-for="{ file, index, gone } in row.items"
        :key="index"
        :ref="el => !remote && setAttRef(el as Element | null, index)"
        class="attachment"
        :data-attachment-index="index"
        :class="{ selected: !remote && selectedFile === index, missing: gone, 'att-image-card': file.isImage, remote }"
        :tabindex="remote ? undefined : 0"
        :draggable="!remote"
        :title="remote ? file.name : file.path"
        :aria-description="remote ? remoteDescription(file) : undefined"
        @pointerdown.left="!remote && onAttachmentPointerDown($event)"
        @click="!remote && selectFile(index, $event)"
        @dragstart="!remote && onAttachmentDragStart(file, $event)"
        @contextmenu.prevent="!remote && onAttachmentContextMenu(file, index, $event)"
      >
        <span v-if="file.isImage" :ref="el => !remote && images.observe(el, file.path)" class="att-image-thumb">
          <img v-if="thumbs[file.path]" :src="thumbs[file.path]" alt="" loading="lazy" decoding="async" draggable="false" @error="!remote && images.fail(file.path, $event)" />
          <svg v-else viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="4" width="18" height="16" rx="3" />
            <circle cx="9" cy="9" r="1.5" />
            <path d="m3 17 5-4 4 3 5-6 4 5" />
          </svg>
        </span>
        <span v-else class="att-icon">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
            <path d="M14 3v4a1 1 0 0 0 1 1h4" />
            <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
          </svg>
        </span>
        <span class="att-meta">
          <span class="att-name">{{ file.name }}</span>
          <span class="att-size" data-find-skip>{{ gone ? t("popup.preview.missing") : formatBytes(file.size) }}</span>
        </span>
      </div>
    </div>
    <!-- Opening in the browser failed for a file the panel is not showing: say so here, as the popup does. -->
    <div v-if="!remote && browserActionError && browserErrorFile && holdsBrowserError && browserErrorIndex !== selectedFile" class="attachment-browser-error" role="alert" data-find-skip>
      <span>{{ browserErrorFile.name }} — {{ t(`popup.preview.${browserActionError}`) }}</span>
      <button type="button" @click="openFile(browserErrorFile)">{{ t("popup.preview.openOriginal") }}</button>
    </div>
    <!-- A drag of a file that is gone is refused: say why, as the popup does. -->
    <div v-if="!remote && refusedDrag && files.some(file => file.path === refusedDrag!.path)" class="attachment-browser-error" role="alert" data-find-skip>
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
.att-image-cards,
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
.attachment:not(.remote):hover {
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
.attachment.remote {
  box-shadow: none;
}
.att-image-card {
  position: relative;
  width: 116px;
  height: 70px;
  padding: 0;
  border: 0;
  border-radius: 9px;
  overflow: hidden;
}
.att-image-thumb {
  display: grid;
  place-items: center;
  width: 100%;
  height: 100%;
  color: var(--text-secondary);
  background: var(--card-bg);
}
.att-image-thumb svg {
  width: 24px;
  height: 24px;
}
.att-image-card .att-meta {
  position: absolute;
  inset: auto 0 0;
  padding: 12px 6px 4px;
  background: linear-gradient(transparent, rgb(0 0 0 / 75%) 40%);
  opacity: 0;
}
.att-image-card:is(:hover, :focus-visible, .missing) .att-meta {
  opacity: 1;
}
.att-image-card .att-name,
.att-image-card .att-size {
  color: white;
  font-size: 11px;
}
.att-image-thumb img {
  min-height: 0;
  min-width: 0;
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
