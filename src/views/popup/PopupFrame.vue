<script setup lang="ts">
import type { CSSProperties } from "vue";

defineProps<{
  shellStyle: CSSProperties;
  mainTransitionStyle?: CSSProperties;
  cmdHeld: boolean;
  noteFindInteraction: (event: Event) => void;
  onDrop: (event: DragEvent) => void;
  onBackgroundClick: (event: MouseEvent) => void;
  setContentRef: (el: HTMLElement | null) => void;
  onScroll: (event: Event) => void;
  onContentWheel: (event: WheelEvent) => void;
  onMarkdownContentUpdated: (event: Event) => void;
}>();
</script>

<template>
  <div
    class="popup-shell"
    @pointerdown.capture="noteFindInteraction"
    @wheel.capture.passive="noteFindInteraction"
    @keydown.capture="noteFindInteraction"
    @focusin.capture="noteFindInteraction"
    :style="shellStyle"
    @dragover.prevent
    @drop.prevent="onDrop"
    @click="onBackgroundClick"
  >
    <div class="popup popup-main" :class="{ 'cmd-held': cmdHeld }" :style="mainTransitionStyle">
      <slot name="flash-overlay" />
      <slot name="drop-hint" />
      <slot name="navbar" />
      <slot name="notices" />
      <slot name="find-bar" />
      <slot name="status" />
      <div
        :ref="(el) => setContentRef(el as HTMLElement | null)"
        class="content"
        @scroll="onScroll"
        @wheel.passive="onContentWheel"
        @markdown-content-updated="onMarkdownContentUpdated"
      >
        <slot name="content" />
      </div>
      <slot name="composer-dock" />
      <slot name="armed-bar" />
      <slot name="file-input" />
      <slot name="footer" />
    </div>
    <slot name="preview" />
    <slot name="annotation-layer" />
    <slot name="layer-host" />
    <slot name="overlays" />
  </div>
</template>
