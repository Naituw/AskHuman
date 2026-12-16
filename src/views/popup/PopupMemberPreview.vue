<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import type { PreviewLayout } from "./useAttachmentPreview";
import { dividerAt } from "./inboxPreviewLayout";
import { usePreviewDivider } from "./usePreviewDivider";
import AttachmentPreviewPanel from "./AttachmentPreviewPanel.vue";

const props = defineProps<{ layout: Pick<PreviewLayout, "side" | "mainWidth" | "revision" | "previewWidth"> }>();

const { t } = useI18n();
const { find, isConfirm, previewOpen, resizePreview } = usePopupContext();
// Beside the answer the divider is where the answer ends; on a drawer it is the drawer's own left edge.
const divider = computed(() => dividerAt(props.layout));
const { beginDivider } = usePreviewDivider({ mainWidth: () => divider.value, resize: resizePreview });
</script>

<template>
  <div v-if="layout.side !== 'closed'" class="attachment-preview-divider horizontal" role="separator" tabindex="0"
    :aria-label="t('popup.preview.resize')" aria-orientation="vertical"
    @pointerdown.prevent="beginDivider"
    @keydown.left.prevent="resizePreview(divider - 20)"
    @keydown.right.prevent="resizePreview(divider + 20)"
  />
  <AttachmentPreviewPanel v-if="previewOpen && layout.side !== 'closed' && !isConfirm" :find="find" :layout-revision="layout.revision" />
</template>
