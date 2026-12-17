<script setup lang="ts">
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import type { PreviewLayout } from "./useAttachmentPreview";
import { dividerAt } from "./inboxPreviewLayout";
import { usePreviewDivider } from "./usePreviewDivider";
import AttachmentPreviewPanel from "./AttachmentPreviewPanel.vue";

const props = defineProps<{ layout: Pick<PreviewLayout, "side" | "mainWidth" | "revision" | "previewWidth"> }>();

const { t } = useI18n();
const { find, isConfirm, previewOpen, resizePreview, stopPreview, sessionHistory } = usePopupContext();
// Beside the answer the divider is where the answer ends; on a drawer it is the drawer's own left edge.
const divider = computed(() => dividerAt(props.layout));
const { beginDivider } = usePreviewDivider({ mainWidth: () => divider.value, resize: resizePreview });
const floating = computed(() => props.layout.side === "overlay");
// A drawer that is leaving keeps the width it had: the window's layout is already the closed one by then.
const drawerStyle = computed(() => floating.value ? { "--drawer-width": `${props.layout.previewWidth}px` } : undefined);
// A system preview is a native view above everything the page draws, so it stays out of the way while the card slides.
const moving = ref(false);
</script>

<template>
  <!-- What is left of the window around a drawer: a click on it closes the drawer. It belongs to the shell's stacking context so it
       can lie between the answer and the drawer. The strip along the top stays the window's title strip: it moves the window and
       does not close anything. -->
  <Transition name="drawer-scrim" :css="floating">
    <button v-if="floating && previewOpen" class="attachment-preview-scrim" type="button" tabindex="-1"
      :aria-label="t('popup.preview.close')" @click="stopPreview()" />
  </Transition>
  <div v-if="floating && previewOpen" class="attachment-preview-scrim-drag" data-tauri-drag-region aria-hidden="true" />
  <div v-if="layout.side !== 'closed'" class="attachment-preview-divider horizontal" role="separator" tabindex="0"
    :aria-label="t('popup.preview.resize')" aria-orientation="vertical"
    @pointerdown.prevent="beginDivider"
    @keydown.left.prevent="resizePreview(divider - 20)"
    @keydown.right.prevent="resizePreview(divider + 20)"
  />
  <Transition name="drawer-card" :css="floating" @before-enter="moving = true" @after-enter="moving = false" @enter-cancelled="moving = false"
    @before-leave="moving = true" @after-leave="moving = false" @leave-cancelled="moving = false">
    <AttachmentPreviewPanel v-if="previewOpen && layout.side !== 'closed' && (!isConfirm || sessionHistory.previewOpen.value)" :class="{ drawer: floating }" :style="drawerStyle"
      :find="find" :layout-revision="layout.revision" :moving="moving" />
  </Transition>
</template>
