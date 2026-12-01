<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import type { PreviewLayout } from "./useAttachmentPreview";
import { usePreviewDivider } from "./usePreviewDivider";
import AttachmentPreviewPanel from "./AttachmentPreviewPanel.vue";

const props = defineProps<{ layout: Pick<PreviewLayout, "side" | "mainWidth" | "revision"> }>();

const { t } = useI18n();
const { find, isConfirm, previewOpen, resizePreview } = usePopupContext();
const { beginDivider } = usePreviewDivider({ mainWidth: () => props.layout.mainWidth, resize: resizePreview });
</script>

<template>
  <div v-if="layout.side !== 'closed'" class="attachment-preview-divider horizontal" role="separator" tabindex="0"
    :aria-label="t('popup.preview.resize')" aria-orientation="vertical"
    @pointerdown.prevent="beginDivider"
    @keydown.left.prevent="resizePreview(layout.mainWidth - 20)"
    @keydown.right.prevent="resizePreview(layout.mainWidth + 20)"
  />
  <AttachmentPreviewPanel v-if="previewOpen && layout.side !== 'closed' && !isConfirm" :find="find" :layout-revision="layout.revision" />
</template>
