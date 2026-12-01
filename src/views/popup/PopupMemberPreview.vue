<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import { usePreviewDivider } from "./usePreviewDivider";
import AttachmentPreviewPanel from "./AttachmentPreviewPanel.vue";

defineProps<{ layerHost: HTMLElement | null }>();

const { t } = useI18n();
const { find, isConfirm, previewLayout, previewOpen, resizePreview } = usePopupContext();
const { beginDivider } = usePreviewDivider({ mainWidth: () => previewLayout.value.mainWidth, resize: resizePreview });
</script>

<template>
  <!-- Legacy note groups draw a card's panel in the shell's one preview column (H17). -->
  <Teleport :to="layerHost" :disabled="!layerHost">
    <div v-if="previewLayout.side !== 'closed'" class="attachment-preview-divider horizontal" role="separator" tabindex="0"
      :aria-label="t('popup.preview.resize')" aria-orientation="vertical"
      @pointerdown.prevent="beginDivider"
      @keydown.left.prevent="resizePreview(previewLayout.mainWidth - 20)"
      @keydown.right.prevent="resizePreview(previewLayout.mainWidth + 20)"
    />
    <AttachmentPreviewPanel v-if="previewOpen && previewLayout.side !== 'closed' && !isConfirm" :find="find" />
  </Teleport>
</template>
