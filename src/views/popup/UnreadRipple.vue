<script setup lang="ts">
import { onMounted, ref, watch } from "vue";
import { rippleFrame, rippleRadius } from "./unreadRipple";

const props = defineProps<{ active: boolean }>();
const circle = ref<HTMLElement | null>(null);
let row: HTMLElement | null = null;
let radius = 0;
let epoch = 0;
let visible = false;
let running = false;
let frame: number | null = null;
let rest: ReturnType<typeof setTimeout> | null = null;
let reduced: MediaQueryList | undefined;

function canRun() {
  return props.active && visible && !document.hidden && !reduced?.matches;
}

function stop() {
  running = false;
  if (frame !== null) cancelAnimationFrame(frame);
  if (rest !== null) clearTimeout(rest);
  frame = null;
  rest = null;
  if (circle.value) circle.value.style.opacity = "0";
}

let lastOpaquePercent = -1;

function paint(now: number) {
  const state = rippleFrame(now - epoch, radius);
  const style = circle.value!.style;
  style.transform = `scale(${state.scale})`;
  style.opacity = String(state.opacity);
  // Preserve the progress-dependent feather width while skipping redundant gradient writes.
  const roundedOpaque = Math.round(state.opaquePercent * 10) / 10;
  if (roundedOpaque !== lastOpaquePercent) {
    lastOpaquePercent = roundedOpaque;
    style.backgroundImage = `radial-gradient(circle closest-side, var(--inbox-ripple-color) 0%, var(--inbox-ripple-color) ${state.opaquePercent}%, transparent 100%)`;
  }
  return state.sleepMs;
}

function tick(now: number) {
  frame = null;
  if (!canRun()) { stop(); return; }
  const sleepMs = paint(now);
  if (sleepMs) {
    // No frames are needed during the fully transparent rest interval.
    rest = setTimeout(() => {
      rest = null;
      if (canRun()) frame = requestAnimationFrame(tick);
      else stop();
    }, sleepMs);
  } else frame = requestAnimationFrame(tick);
}

function measure() {
  if (!canRun()) { stop(); return; }
  const dot = row?.querySelector<HTMLElement>(".inbox-dot");
  if (!row || !dot || !circle.value) return;
  const bounds = row.getBoundingClientRect();
  const point = dot.getBoundingClientRect();
  if (!bounds.width || !bounds.height) { stop(); return; }
  const x = point.left + point.width / 2 - bounds.left;
  const y = point.top + point.height / 2 - bounds.top;
  radius = rippleRadius(bounds.width, bounds.height, x, y);
  lastOpaquePercent = -1;
  Object.assign(circle.value.style, {
    width: `${radius * 2}px`, height: `${radius * 2}px`,
    left: `${x - radius}px`, top: `${y - radius}px`,
  });
  if (running) { paint(performance.now()); return; }
  running = true;
  epoch = performance.now();
  tick(epoch);
}

function observe() {
  row = circle.value!.parentElement!;
  let intersection: IntersectionObserver | undefined;
  let resize: ResizeObserver | undefined;
  reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  if (reduced?.addEventListener) reduced.addEventListener("change", measure);
  else reduced?.addListener(measure);
  document.addEventListener("visibilitychange", measure);
  if (typeof IntersectionObserver !== "undefined") {
    intersection = new IntersectionObserver(entries => {
      visible = entries.some(entry => entry.isIntersecting);
      measure();
    });
    intersection.observe(row);
  } else {
    visible = true;
    measure();
  }
  if (typeof ResizeObserver !== "undefined") {
    resize = new ResizeObserver(measure);
    resize.observe(row);
  } else window.addEventListener("resize", measure);
  return () => {
    stop();
    row = null;
    visible = false;
    intersection?.disconnect();
    resize?.disconnect();
    document.removeEventListener("visibilitychange", measure);
    window.removeEventListener("resize", measure);
    if (reduced?.removeEventListener) reduced.removeEventListener("change", measure);
    else reduced?.removeListener(measure);
  };
}

onMounted(() => {
  watch(() => props.active, (active, _, onCleanup) => {
    if (active) onCleanup(observe());
  }, { immediate: true, flush: "post" });
});
</script>

<template><span ref="circle" class="inbox-unread-ripple" :class="{ active }" aria-hidden="true" /></template>

<style scoped>
.inbox-unread-ripple {
  position: absolute;
  z-index: 0;
  pointer-events: none;
  border-radius: 50%;
  opacity: 0;
}
.inbox-unread-ripple.active {
  will-change: transform, opacity;
}
</style>
