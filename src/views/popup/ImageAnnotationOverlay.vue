<script setup lang="ts">
// Vector overlay for Box, Arrow, and Pin image annotations (docs/specs/attachment-annotations.md).
// Renders in the displayed pixel space of `.attachment-zoom-content` (`width * scale x height * scale`)
// while storing normalized `0.0..=1.0` EXIF-upright coordinates for cross-device baking consistency.
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import {
  clampUnit,
  isValidGeometry,
  MAX_ATTACHMENT_NOTE_CHARS,
  type ImageAnnotationTool,
} from "../../lib/attachmentAnnotations";
import type { ImageMarkGeometry } from "../../lib/types";
import type { LocalImageMark } from "./useAttachmentAnnotations";

const props = defineProps<{
  marks: LocalImageMark[];
  width: number;
  height: number;
  scale: number;
  tool: ImageAnnotationTool;
  activeMarkId: string | null;
  flashMarkId: string | null;
  readonly?: boolean;
  canAdd?: boolean;
}>();

const emit = defineEmits<{
  addMark: [geometry: ImageMarkGeometry];
  updateNote: [markId: string, note: string];
  updateGeometry: [markId: string, geometry: ImageMarkGeometry];
  deleteMark: [markId: string];
  selectMark: [markId: string | null];
}>();

const { t } = useI18n();
const overlayRef = ref<HTMLElement | null>(null);
const popoverRef = ref<HTMLElement | null>(null);
const noteInputRef = ref<HTMLTextAreaElement | null>(null);
const noteDraft = ref("");
const hoveredMarkId = ref<string | null>(null);

// In-progress draw gesture (box or arrow).
const drawing = ref<{
  kind: "box" | "arrow";
  startX: number;
  startY: number;
  currX: number;
  currY: number;
} | null>(null);

// In-progress reposition drag of an existing mark.
const dragging = ref<{
  markId: string;
  startX: number;
  startY: number;
  origin: ImageMarkGeometry;
  current: ImageMarkGeometry;
  moved: boolean;
} | null>(null);

const pxW = computed(() => Math.max(1, props.width * props.scale));
const pxH = computed(() => Math.max(1, props.height * props.scale));
const activeMark = computed(() => props.marks.find((m) => m.id === props.activeMarkId) ?? null);
const readonlyTooltipMark = computed(() =>
  props.readonly ? props.marks.find((m) => m.id === (props.activeMarkId ?? hoveredMarkId.value)) ?? null : null,
);

watch(
  () => props.activeMarkId,
  (id) => {
    const hit = props.marks.find((m) => m.id === id);
    noteDraft.value = hit?.note ?? "";
    if (hit && !props.readonly) {
      void nextTick(() => {
        noteInputRef.value?.focus({ preventScroll: true });
      });
    }
  },
  { immediate: true },
);

function normPoint(event: PointerEvent): { x: number; y: number } {
  const rect = overlayRef.value?.getBoundingClientRect();
  if (!rect || rect.width <= 0 || rect.height <= 0) return { x: 0, y: 0 };
  return {
    x: clampUnit((event.clientX - rect.left) / rect.width),
    y: clampUnit((event.clientY - rect.top) / rect.height),
  };
}

function effectiveGeometry(mark: LocalImageMark): ImageMarkGeometry {
  if (dragging.value && dragging.value.markId === mark.id) {
    return dragging.value.current;
  }
  return mark.geometry;
}

function badgeCoords(geom: ImageMarkGeometry): { x: number; y: number } {
  const w = pxW.value;
  const h = pxH.value;
  const r = 12;
  if (geom.kind === "box") {
    const bx = geom.x * w;
    const by = geom.y * h;
    // Keep badge inside canvas bounds when the box touches the top/left edge.
    const cx = bx < r + 4 ? Math.min(w - r - 2, bx + r + 4) : bx;
    const cy = by < r + 4 ? Math.min(h - r - 2, by + r + 4) : by;
    return { x: cx, y: cy };
  }
  if (geom.kind === "arrow") {
    return {
      x: Math.max(r + 2, Math.min(w - r - 2, geom.x1 * w)),
      y: Math.max(r + 2, Math.min(h - r - 2, geom.y1 * h)),
    };
  }
  return {
    x: Math.max(r + 2, Math.min(w - r - 2, geom.x * w)),
    y: Math.max(r + 2, Math.min(h - r - 2, geom.y * h - 18)),
  };
}

function arrowHeadPoints(x1: number, y1: number, x2: number, y2: number, size = 13): string {
  const dx = x2 - x1;
  const dy = y2 - y1;
  const len = Math.hypot(dx, dy);
  if (len < 1) return `${x2},${y2} ${x2},${y2} ${x2},${y2}`;
  const ux = dx / len;
  const uy = dy / len;
  const bx = x2 - ux * size;
  const by = y2 - uy * size;
  const px = -uy * (size * 0.55);
  const py = ux * (size * 0.55);
  return `${x2},${y2} ${bx + px},${by + py} ${bx - px},${by - py}`;
}

function shapeBounds(geom: ImageMarkGeometry): { left: number; top: number; right: number; bottom: number } {
  const w = pxW.value;
  const h = pxH.value;
  const badge = badgeCoords(geom);
  const badgeR = 14;
  if (geom.kind === "box") {
    const left = Math.min(geom.x * w, badge.x - badgeR);
    const top = Math.min(geom.y * h, badge.y - badgeR);
    const right = Math.max((geom.x + geom.w) * w, badge.x + badgeR);
    const bottom = Math.max((geom.y + geom.h) * h, badge.y + badgeR);
    return { left, top, right, bottom };
  }
  if (geom.kind === "arrow") {
    const x1 = geom.x1 * w;
    const y1 = geom.y1 * h;
    const x2 = geom.x2 * w;
    const y2 = geom.y2 * h;
    return {
      left: Math.min(x1, x2, badge.x) - badgeR,
      top: Math.min(y1, y2, badge.y) - badgeR,
      right: Math.max(x1, x2, badge.x) + badgeR,
      bottom: Math.max(y1, y2, badge.y) + badgeR,
    };
  }
  const px = geom.x * w;
  const py = geom.y * h;
  return {
    left: Math.min(px, badge.x) - badgeR,
    top: Math.min(py, badge.y) - badgeR,
    right: Math.max(px, badge.x) + badgeR,
    bottom: Math.max(py, badge.y) + 6,
  };
}

function viewportBounds(): { minX: number; minY: number; maxX: number; maxY: number } {
  const pad = 10;
  const ov = overlayRef.value;
  const vp = ov?.closest<HTMLElement>(".attachment-image-viewport");
  if (ov && vp) {
    const ovRect = ov.getBoundingClientRect();
    const vpRect = vp.getBoundingClientRect();
    if (vpRect.width > 0 && vpRect.height > 0) {
      return {
        minX: vpRect.left - ovRect.left + pad,
        minY: vpRect.top - ovRect.top + pad,
        maxX: vpRect.right - ovRect.left - pad,
        maxY: vpRect.bottom - ovRect.top - pad,
      };
    }
  }
  return { minX: pad, minY: pad, maxX: Math.max(pad + 280, pxW.value - pad), maxY: Math.max(pad + 150, pxH.value - pad) };
}

function popoverStyle(geom: ImageMarkGeometry) {
  const box = shapeBounds(geom);
  const bounds = viewportBounds();
  const popW = popoverRef.value?.offsetWidth || 280;
  const popH = popoverRef.value?.offsetHeight || 152;
  const gap = 10;
  const clampX = (x: number) => Math.max(bounds.minX, Math.min(bounds.maxX - popW, x));
  const clampY = (y: number) => Math.max(bounds.minY, Math.min(bounds.maxY - popH, y));

  // Strictly outside the drawn box / arrow / pin: try below, above, right, then left.
  if (box.bottom + gap + popH <= bounds.maxY) {
    return { left: `${clampX(box.left)}px`, top: `${box.bottom + gap}px` };
  }
  if (box.top - gap - popH >= bounds.minY) {
    return { left: `${clampX(box.left)}px`, top: `${box.top - gap - popH}px` };
  }
  if (box.right + gap + popW <= bounds.maxX) {
    return { left: `${box.right + gap}px`, top: `${clampY(box.top)}px` };
  }
  if (box.left - gap - popW >= bounds.minX) {
    return { left: `${box.left - gap - popW}px`, top: `${clampY(box.top)}px` };
  }

  // Fallback for giant shapes that span nearly the entire viewport: pick the side with the most margin.
  const spaceBelow = bounds.maxY - box.bottom;
  const spaceAbove = box.top - bounds.minY;
  const spaceRight = bounds.maxX - box.right;
  const spaceLeft = box.left - bounds.minX;
  const maxSpace = Math.max(spaceBelow, spaceAbove, spaceRight, spaceLeft);
  if (maxSpace === spaceRight) {
    return { left: `${clampX(box.right + gap)}px`, top: `${clampY(box.top)}px` };
  }
  if (maxSpace === spaceLeft) {
    return { left: `${clampX(box.left - gap - popW)}px`, top: `${clampY(box.top)}px` };
  }
  if (maxSpace === spaceAbove) {
    return { left: `${clampX(box.left)}px`, top: `${clampY(box.top - gap - popH)}px` };
  }
  return { left: `${clampX(box.left)}px`, top: `${clampY(box.bottom + gap)}px` };
}

function previewBoxRect() {
  const d = drawing.value;
  if (!d || d.kind !== "box") return null;
  const x = Math.min(d.startX, d.currX) * pxW.value;
  const y = Math.min(d.startY, d.currY) * pxH.value;
  const w = Math.abs(d.currX - d.startX) * pxW.value;
  const h = Math.abs(d.currY - d.startY) * pxH.value;
  return { x, y, w, h };
}

function onSurfacePointerDown(event: PointerEvent) {
  if (event.button !== 0) return;
  if (props.readonly) {
    if (props.activeMarkId) emit("selectMark", null);
    return;
  }
  // Clicking outside the open note bubble commits and closes it (empty note is valid per spec A3).
  if (props.activeMarkId) {
    commitNote();
    if (props.tool === "browse") return;
  }
  if (props.tool === "browse" || props.canAdd === false) return;

  event.preventDefault();
  event.stopPropagation();
  const pt = normPoint(event);
  if (props.tool === "pin") {
    emit("addMark", { kind: "pin", x: pt.x, y: pt.y });
    return;
  }
  const el = event.currentTarget as HTMLElement;
  el.setPointerCapture(event.pointerId);
  drawing.value = {
    kind: props.tool,
    startX: pt.x,
    startY: pt.y,
    currX: pt.x,
    currY: pt.y,
  };
}

function onSurfacePointerMove(event: PointerEvent) {
  if (drawing.value) {
    const pt = normPoint(event);
    drawing.value = { ...drawing.value, currX: pt.x, currY: pt.y };
    return;
  }
  if (dragging.value) {
    const pt = normPoint(event);
    const dx = pt.x - dragging.value.startX;
    const dy = pt.y - dragging.value.startY;
    if (!dragging.value.moved && Math.hypot(dx, dy) > 0.004) {
      dragging.value.moved = true;
    }
    const orig = dragging.value.origin;
    let next: ImageMarkGeometry;
    if (orig.kind === "box") {
      const nx = clampUnit(Math.min(1 - orig.w, orig.x + dx));
      const ny = clampUnit(Math.min(1 - orig.h, orig.y + dy));
      next = { kind: "box", x: nx, y: ny, w: orig.w, h: orig.h };
    } else if (orig.kind === "arrow") {
      const minX = Math.min(orig.x1, orig.x2);
      const maxX = Math.max(orig.x1, orig.x2);
      const minY = Math.min(orig.y1, orig.y2);
      const maxY = Math.max(orig.y1, orig.y2);
      const cdx = Math.max(-minX, Math.min(1 - maxX, dx));
      const cdy = Math.max(-minY, Math.min(1 - maxY, dy));
      next = {
        kind: "arrow",
        x1: orig.x1 + cdx,
        y1: orig.y1 + cdy,
        x2: orig.x2 + cdx,
        y2: orig.y2 + cdy,
      };
    } else {
      next = { kind: "pin", x: clampUnit(orig.x + dx), y: clampUnit(orig.y + dy) };
    }
    dragging.value = { ...dragging.value, current: next };
  }
}

function onSurfacePointerUp(event: PointerEvent) {
  if (drawing.value) {
    const d = drawing.value;
    drawing.value = null;
    const geom: ImageMarkGeometry =
      d.kind === "box"
        ? {
            kind: "box",
            x: Math.min(d.startX, d.currX),
            y: Math.min(d.startY, d.currY),
            w: Math.abs(d.currX - d.startX),
            h: Math.abs(d.currY - d.startY),
          }
        : {
            kind: "arrow",
            x1: d.startX,
            y1: d.startY,
            x2: d.currX,
            y2: d.currY,
          };
    if (isValidGeometry(geom)) {
      emit("addMark", geom);
    }
    try {
      (event.currentTarget as HTMLElement).releasePointerCapture(event.pointerId);
    } catch {
      /* capture already released */
    }
    return;
  }
  if (dragging.value) {
    const drag = dragging.value;
    dragging.value = null;
    if (drag.moved) {
      emit("updateGeometry", drag.markId, drag.current);
    } else {
      emit("selectMark", props.activeMarkId === drag.markId ? null : drag.markId);
    }
    try {
      (event.currentTarget as HTMLElement).releasePointerCapture(event.pointerId);
    } catch {
      /* capture already released */
    }
  }
}

function onMarkPointerDown(mark: LocalImageMark, event: PointerEvent) {
  if (event.button !== 0) return;
  event.stopPropagation();
  if (props.readonly) {
    emit("selectMark", props.activeMarkId === mark.id ? null : mark.id);
    return;
  }
  event.preventDefault();
  if (props.activeMarkId && props.activeMarkId !== mark.id) {
    commitNote();
  }
  const pt = normPoint(event);
  dragging.value = {
    markId: mark.id,
    startX: pt.x,
    startY: pt.y,
    origin: { ...mark.geometry },
    current: { ...mark.geometry },
    moved: false,
  };
  overlayRef.value?.setPointerCapture(event.pointerId);
}

function commitNote() {
  if (props.readonly || !props.activeMarkId) return;
  emit("updateNote", props.activeMarkId, noteDraft.value);
  emit("selectMark", null);
}

function cancelNote() {
  if (props.readonly || !props.activeMarkId) return;
  noteDraft.value = activeMark.value?.note ?? "";
  emit("selectMark", null);
}

function onNoteKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    event.stopPropagation();
    commitNote();
  } else if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    cancelNote();
  }
}
</script>

<template>
  <div
    ref="overlayRef"
    class="img-an-overlay"
    :class="{
      'is-drawing': !readonly && tool !== 'browse',
      'is-readonly': readonly,
    }"
    @pointerdown="onSurfacePointerDown"
    @pointermove="onSurfacePointerMove"
    @pointerup="onSurfacePointerUp"
  >
    <svg class="img-an-svg" :width="pxW" :height="pxH" :viewBox="`0 0 ${pxW} ${pxH}`">
      <!-- Committed marks -->
      <g
        v-for="mark in marks"
        :key="mark.id"
        class="img-an-mark"
        :class="{
          'is-active': mark.id === activeMarkId,
          'is-flash': mark.id === flashMarkId,
        }"
        :data-mark-number="mark.number"
        @pointerdown="onMarkPointerDown(mark, $event)"
        @mouseenter="hoveredMarkId = mark.id"
        @mouseleave="hoveredMarkId === mark.id && (hoveredMarkId = null)"
      >
        <template v-if="effectiveGeometry(mark).kind === 'box'">
          <rect
            :x="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).x * pxW"
            :y="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).y * pxH"
            :width="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).w * pxW"
            :height="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).h * pxH"
            rx="5"
            class="img-an-halo"
          />
          <rect
            :x="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).x * pxW"
            :y="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).y * pxH"
            :width="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).w * pxW"
            :height="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'box' }>).h * pxH"
            rx="5"
            class="img-an-stroke"
          />
        </template>

        <template v-else-if="effectiveGeometry(mark).kind === 'arrow'">
          <line
            :x1="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).x1 * pxW"
            :y1="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).y1 * pxH"
            :x2="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).x2 * pxW"
            :y2="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).y2 * pxH"
            class="img-an-halo"
            stroke-linecap="round"
          />
          <line
            :x1="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).x1 * pxW"
            :y1="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).y1 * pxH"
            :x2="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).x2 * pxW"
            :y2="(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).y2 * pxH"
            class="img-an-stroke"
            stroke-linecap="round"
          />
          <polygon
            :points="
              arrowHeadPoints(
                (effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).x1 * pxW,
                (effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).y1 * pxH,
                (effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).x2 * pxW,
                (effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'arrow' }>).y2 * pxH,
              )
            "
            class="img-an-arrow-head"
          />
        </template>

        <template v-else>
          <polygon
            :points="`${(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'pin' }>).x * pxW},${(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'pin' }>).y * pxH} ${(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'pin' }>).x * pxW - 6},${badgeCoords(effectiveGeometry(mark)).y + 8} ${(effectiveGeometry(mark) as Extract<ImageMarkGeometry, { kind: 'pin' }>).x * pxW + 6},${badgeCoords(effectiveGeometry(mark)).y + 8}`"
            class="img-an-pin-tip"
          />
        </template>

        <!-- Numbered high-contrast badge -->
        <circle
          :cx="badgeCoords(effectiveGeometry(mark)).x"
          :cy="badgeCoords(effectiveGeometry(mark)).y"
          r="12"
          class="img-an-badge-bg"
        />
        <text
          :x="badgeCoords(effectiveGeometry(mark)).x"
          :y="badgeCoords(effectiveGeometry(mark)).y"
          class="img-an-badge-num"
          dominant-baseline="central"
          text-anchor="middle"
        >{{ mark.number }}</text>
      </g>

      <!-- Live drawing preview -->
      <g v-if="drawing" class="img-an-preview">
        <rect
          v-if="drawing.kind === 'box' && previewBoxRect()"
          :x="previewBoxRect()!.x"
          :y="previewBoxRect()!.y"
          :width="previewBoxRect()!.w"
          :height="previewBoxRect()!.h"
          rx="5"
          class="img-an-stroke img-an-preview-shape"
        />
        <template v-else-if="drawing.kind === 'arrow'">
          <line
            :x1="drawing.startX * pxW"
            :y1="drawing.startY * pxH"
            :x2="drawing.currX * pxW"
            :y2="drawing.currY * pxH"
            class="img-an-stroke img-an-preview-shape"
            stroke-linecap="round"
          />
          <polygon
            :points="arrowHeadPoints(drawing.startX * pxW, drawing.startY * pxH, drawing.currX * pxW, drawing.currY * pxH)"
            class="img-an-arrow-head"
          />
        </template>
      </g>
    </svg>

    <!-- Editable inline note popover (empty note allowed per spec A3) -->
    <div
      v-if="!readonly && activeMark"
      ref="popoverRef"
      class="img-an-popover"
      :style="popoverStyle(effectiveGeometry(activeMark))"
      @pointerdown.stop
      @click.stop
    >
      <div class="img-an-popover-head">
        <span class="img-an-popover-badge">{{ activeMark.number }}</span>
        <span class="img-an-popover-kind">{{ t(`popup.imageAnnotate.kind.${activeMark.geometry.kind}`) }}</span>
      </div>
      <textarea
        ref="noteInputRef"
        v-model="noteDraft"
        class="img-an-popover-input"
        rows="2"
        :maxlength="MAX_ATTACHMENT_NOTE_CHARS"
        :placeholder="t('popup.imageAnnotate.notePlaceholder')"
        @keydown="onNoteKeydown"
      ></textarea>
      <div class="img-an-popover-foot">
        <button
          type="button"
          class="img-an-popover-delete"
          @click="emit('deleteMark', activeMark.id)"
        >{{ t("popup.annotations.delete") }}</button>
        <span class="img-an-popover-spacer"></span>
        <button type="button" class="img-an-popover-cancel" @click="cancelNote">{{ t("popup.annotations.cancel") }}</button>
        <button type="button" class="img-an-popover-save" @click="commitNote">
          <span>{{ t("popup.imageAnnotate.done") }}</span>
          <kbd class="img-an-save-kbd">↵</kbd>
        </button>
      </div>
    </div>

    <!-- Read-only tooltip for History replay -->
    <div
      v-else-if="readonly && readonlyTooltipMark && readonlyTooltipMark.note"
      class="img-an-readonly-tip"
      :style="popoverStyle(readonlyTooltipMark.geometry)"
      @pointerdown.stop
    >
      <span class="img-an-popover-badge">{{ readonlyTooltipMark.number }}</span>
      <span class="img-an-readonly-text">{{ readonlyTooltipMark.note }}</span>
    </div>
  </div>
</template>
