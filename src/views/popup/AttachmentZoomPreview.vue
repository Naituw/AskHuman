<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { ReadingState } from "./useAttachmentContent";
const props = withDefaults(
  defineProps<{ width: number; height: number; state: ReadingState['image']; fitWidth?: boolean; panEnabled?: boolean }>(),
  { panEnabled: true },
);
const { t } = useI18n();
const viewport = ref<HTMLElement | null>(null);
const box = ref({ width: 1, height: 1 });
const overflowing = ref(false);
const panning = ref(false);
let observer: ResizeObserver | undefined;
const maxZoom = 8;
const factor = computed(() => {
  if (props.state.zoom !== "fit") return props.state.zoom;
  const widthScale = Math.max(1, box.value.width - 32) / props.width;
  return props.fitWidth ? Math.min(maxZoom, widthScale)
    : Math.min(1, widthScale, Math.max(1, box.value.height - 32) / props.height);
});
const contentStyle = computed(() => ({ width: `${Math.max(1, props.width * factor.value)}px`, height: `${Math.max(1, props.height * factor.value)}px` }));
async function measure(restore = false) {
  await nextTick(); const el = viewport.value; if (!el) return;
  overflowing.value = el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1;
  if (restore) { el.scrollLeft = props.state.left; el.scrollTop = props.state.top; }
  if (props.state.zoom === "fit" && !props.fitWidth) { el.scrollLeft = 0; el.scrollTop = 0; }
}
async function zoom(value: "fit" | number) {
  const el = viewport.value; if (!el) return;
  const center = {
    x: (el.scrollLeft + el.clientWidth / 2 - Math.max(16, (el.clientWidth - props.width * factor.value) / 2)) / factor.value,
    y: (el.scrollTop + el.clientHeight / 2 - Math.max(16, (el.clientHeight - props.height * factor.value) / 2)) / factor.value,
  };
  props.state.zoom = typeof value === "number" ? Math.min(maxZoom, Math.max(0.05, value)) : value;
  await measure();
  if (value === "fit") { el.scrollLeft = 0; el.scrollTop = 0; }
  else { el.scrollLeft = Math.max(16, (el.clientWidth - props.width * factor.value) / 2) + center.x * factor.value - el.clientWidth / 2; el.scrollTop = Math.max(16, (el.clientHeight - props.height * factor.value) / 2) + center.y * factor.value - el.clientHeight / 2; }
  saveScroll();
}
function saveScroll() { if (viewport.value) { props.state.left = viewport.value.scrollLeft; props.state.top = viewport.value.scrollTop; } }
function pan(event: PointerEvent) {
  const el = viewport.value; if (!el || !props.panEnabled || !overflowing.value || event.button !== 0) return;
  event.preventDefault(); const target = event.currentTarget as HTMLElement;
  const { clientX, clientY } = event, left = el.scrollLeft, top = el.scrollTop;
  target.setPointerCapture(event.pointerId); panning.value = true;
  const move = (e: PointerEvent) => { el.scrollLeft = left + clientX - e.clientX; el.scrollTop = top + clientY - e.clientY; saveScroll(); };
  const end = () => { panning.value = false; target.removeEventListener("pointermove", move); target.removeEventListener("lostpointercapture", end); };
  target.addEventListener("pointermove", move); target.addEventListener("lostpointercapture", end);
}
onMounted(() => {
  const el = viewport.value; if (!el) return;
  observer = new ResizeObserver(() => { box.value = { width: el.clientWidth, height: el.clientHeight }; void measure(); });
  observer.observe(el); box.value = { width: el.clientWidth, height: el.clientHeight }; void measure(true);
});
onBeforeUnmount(() => { saveScroll(); observer?.disconnect(); });
</script>
<template>
  <div class="attachment-image-preview">
    <div class="attachment-image-controls" data-find-skip data-tauri-drag-region>
      <div class="img-zoom-controls">
        <div class="img-segmented" role="group">
          <button type="button" class="img-seg-btn" :aria-pressed="state.zoom === 'fit'" @click="zoom('fit')">{{ t('popup.preview.fit') }}</button>
          <button type="button" class="img-seg-btn" :aria-pressed="state.zoom === 1" @click="zoom(1)">100%</button>
        </div>
        <div class="img-stepper">
          <button type="button" class="img-icon-btn" :aria-label="t('popup.preview.zoomOut')" :title="t('popup.preview.zoomOut')" @click="zoom(factor / 1.25)">
            <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
              <path d="M3.5 8h9" />
            </svg>
          </button>
          <span class="img-zoom-readout" data-tauri-drag-region>{{ Math.round(factor * 100) }}%</span>
          <button type="button" class="img-icon-btn" :aria-label="t('popup.preview.zoomIn')" :title="t('popup.preview.zoomIn')" @click="zoom(factor * 1.25)">
            <svg viewBox="0 0 16 16" width="13" height="13" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" aria-hidden="true">
              <path d="M8 3.5v9M3.5 8h9" />
            </svg>
          </button>
        </div>
      </div>
      <slot name="controls" />
    </div>
    <div ref="viewport" class="attachment-image-viewport" tabindex="0" @scroll.passive="saveScroll">
      <div class="attachment-image-stage" data-tauri-drag-region :style="{ minWidth: `${width * factor + 32}px`, minHeight: `${height * factor + 32}px` }">
        <div class="attachment-zoom-content" :style="contentStyle" :class="{ pannable: panEnabled && overflowing, panning }" @pointerdown="pan">
          <slot :scale="factor" :can-drag="panEnabled && !overflowing && !panning" :measure="measure" />
        </div>
      </div>
    </div>
  </div>
</template>
