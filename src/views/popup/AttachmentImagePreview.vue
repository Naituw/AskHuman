<script setup lang="ts">
import { useI18n } from "vue-i18n";
import type { ImageAnnotationTool } from "../../lib/attachmentAnnotations";
import type { ImageMarkGeometry } from "../../lib/types";
import AttachmentZoomPreview from "./AttachmentZoomPreview.vue";
import ImageAnnotationOverlay from "./ImageAnnotationOverlay.vue";
import type { LocalImageMark } from "./useAttachmentAnnotations";
import type { ReadingState } from "./useAttachmentContent";

const props = withDefaults(
  defineProps<{
    url: string;
    width: number;
    height: number;
    name: string;
    state: ReadingState["image"];
    draggable?: boolean;
    annotatable?: boolean;
    readonlyAnnotations?: boolean;
    marks?: LocalImageMark[];
    tool?: ImageAnnotationTool;
    activeMarkId?: string | null;
    flashMarkId?: string | null;
    canUndo?: boolean;
    canAdd?: boolean;
  }>(),
  {
    draggable: true,
    annotatable: false,
    readonlyAnnotations: false,
    marks: () => [],
    tool: "browse",
    activeMarkId: null,
    flashMarkId: null,
    canUndo: false,
    canAdd: true,
  },
);

const emit = defineEmits<{
  drag: [event: DragEvent];
  error: [];
  "update:tool": [tool: ImageAnnotationTool];
  addMark: [geometry: ImageMarkGeometry];
  updateNote: [markId: string, note: string];
  updateGeometry: [markId: string, geometry: ImageMarkGeometry];
  deleteMark: [markId: string];
  selectMark: [markId: string | null];
  undo: [];
}>();

const { t } = useI18n();
const tools: ImageAnnotationTool[] = ["browse", "box", "arrow", "pin"];
</script>
<template>
  <AttachmentZoomPreview
    :width="width"
    :height="height"
    :state="state"
    :pan-enabled="readonlyAnnotations || !annotatable || tool === 'browse'"
  >
    <template v-if="annotatable && !readonlyAnnotations" #controls>
      <div class="img-an-controls">
        <div class="img-segmented img-an-segmented" role="group" :aria-label="t('popup.imageAnnotate.toolbar')">
          <button
            v-for="item in tools"
            :key="item"
            type="button"
            class="img-seg-btn img-an-tool-btn"
            :class="{ active: tool === item, 'is-markup': item !== 'browse' }"
            :aria-pressed="tool === item"
            :title="t(`popup.imageAnnotate.tool.${item}`)"
            @click="emit('update:tool', item)"
          >
            <svg v-if="item === 'browse'" class="img-an-tool-ico" viewBox="0 0 16 16" width="13.5" height="13.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M4.2 2.4v10.2l2.8-2.6 1.9 3.6 1.5-.8-1.9-3.6h3.5L4.2 2.4Z" />
            </svg>
            <svg v-else-if="item === 'box'" class="img-an-tool-ico" viewBox="0 0 16 16" width="13.5" height="13.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="2.5" y="3.5" width="11" height="9" rx="2" />
            </svg>
            <svg v-else-if="item === 'arrow'" class="img-an-tool-ico" viewBox="0 0 16 16" width="13.5" height="13.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M3.5 12.5 12.5 3.5M7 3.5h5.5V9" />
            </svg>
            <svg v-else class="img-an-tool-ico" viewBox="0 0 16 16" width="13.5" height="13.5" fill="none" stroke="currentColor" stroke-width="1.55" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M8 14s4-3.4 4-6.8a4 4 0 1 0-8 0C4 10.6 8 14 8 14Z" />
              <circle cx="8" cy="7.1" r="1.35" />
            </svg>
            <span class="img-an-tool-label">{{ t(`popup.imageAnnotate.tool.${item}`) }}</span>
          </button>
        </div>
        <button
          type="button"
          class="img-icon-btn img-an-undo-btn"
          :disabled="!canUndo"
          :aria-label="t('popup.imageAnnotate.undo')"
          :title="t('popup.imageAnnotate.undoShortcut')"
          @click="emit('undo')"
        >
          <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M4.2 6.4h5.6a3.4 3.4 0 1 1 0 6.8H7.2M4.2 6.4 6.8 3.8M4.2 6.4 6.8 9" />
          </svg>
        </button>
      </div>
    </template>
    <template #default="{ scale, canDrag, measure }">
      <img
        :src="url"
        :alt="name"
        :draggable="draggable && canDrag"
        @dragstart="draggable && canDrag ? emit('drag', $event) : $event.preventDefault()"
        @load="measure(true)"
        @error="emit('error')"
      />
      <ImageAnnotationOverlay
        v-if="annotatable || marks.length > 0"
        :marks="marks"
        :width="width"
        :height="height"
        :scale="scale"
        :tool="readonlyAnnotations ? 'browse' : tool"
        :active-mark-id="activeMarkId"
        :flash-mark-id="flashMarkId"
        :readonly="readonlyAnnotations || !annotatable"
        :can-add="canAdd"
        @add-mark="emit('addMark', $event)"
        @update-note="(id, note) => emit('updateNote', id, note)"
        @update-geometry="(id, geom) => emit('updateGeometry', id, geom)"
        @delete-mark="emit('deleteMark', $event)"
        @select-mark="emit('selectMark', $event)"
      />
    </template>
  </AttachmentZoomPreview>
</template>
