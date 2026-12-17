<script setup lang="ts">
import type { CSSProperties } from "vue";
import { useWorkspace } from "./inboxWorkspace";

const workspace = useWorkspace();

// Folding a note editor on mouse-down would move the choice away before its click.
function keepChoiceInPlace(event: MouseEvent) {
  if (!workspace.value || !(event.target instanceof Element) || !event.target.closest(".option")
      || event.target.closest("button") || event.target.closest("[data-session-history-thread]")) return;
  const editor = document.activeElement;
  if (!(editor instanceof HTMLElement) || !editor.closest(".ng-reply.is-typing")) return;
  if (event.type === "mousedown") event.preventDefault();
  else editor.blur();
}

defineProps<{
  shellStyle: CSSProperties;
  mainTransitionStyle?: CSSProperties;
  flatNotes?: boolean;
  cmdHeld: boolean;
  noteFindInteraction: (event: Event) => void;
  onDrop: (event: DragEvent) => void;
  onBackgroundClick: (event: MouseEvent) => void;
  setContentRef: (el: HTMLElement | null) => void;
  onScroll: (event: Event) => void;
  clearLayoutScroll: () => void;
  onContentKeydown: (event: KeyboardEvent) => void;
  onContentAnimation: (event: AnimationEvent) => void;
  onContentWheel: (event: WheelEvent) => void;
  onMarkdownContentUpdated: (event: Event) => void;
  onFindFrameKey: (event: Event) => void;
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
        :class="{ 'ng-flat': flatNotes }"
        @scroll="onScroll"
        @wheel.passive="onContentWheel"
        @touchstart.passive="clearLayoutScroll"
        @pointerdown.self="clearLayoutScroll"
        @mousedown.left="keepChoiceInPlace"
        @click="keepChoiceInPlace"
        @keydown.capture="onContentKeydown"
        @animationend="onContentAnimation"
        @animationcancel="onContentAnimation"
        @markdown-content-updated="onMarkdownContentUpdated"
        @find-frame-key="onFindFrameKey"
      >
        <slot name="content" />
      </div>
      <slot name="floating" />
      <slot name="composer-dock" />
      <slot name="armed-bar" />
      <slot name="file-input" />
      <slot name="footer" />
    </div>
    <slot name="preview" />
    <slot name="annotation-layer" />
    <slot name="overlays" />
  </div>
</template>
