<script setup lang="ts">
import { onMounted, ref, watch } from "vue";
import { windowHidden } from "../../lib/windowVisibility";
import { rippleRadius } from "./unreadRipple";

const props = defineProps<{ active: boolean }>();
const circle = ref<HTMLElement | null>(null);

function observe(el: HTMLElement) {
  const row = el.parentElement!;
  const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  let visible = false;
  let intersection: IntersectionObserver | undefined;
  let resize: ResizeObserver | undefined;

  function measure() {
    if (!visible || reduced?.matches) {
      el.removeAttribute("data-running");
      return;
    }
    const dot = row.querySelector<HTMLElement>(".inbox-dot");
    const bounds = row.getBoundingClientRect();
    if (!dot || !bounds.width || !bounds.height) {
      el.removeAttribute("data-running");
      return;
    }
    const point = dot.getBoundingClientRect();
    const x = point.left + point.width / 2 - bounds.left;
    const y = point.top + point.height / 2 - bounds.top;
    const radius = rippleRadius(bounds.width, bounds.height, x, y);
    Object.assign(el.style, {
      width: `${radius * 2}px`, height: `${radius * 2}px`,
      left: `${x - radius}px`, top: `${y - radius}px`,
    });
    el.style.setProperty("--ripple-start", String(5 / radius));
    el.toggleAttribute("data-running", true);
  }

  if (reduced?.addEventListener) reduced.addEventListener("change", measure);
  else reduced?.addListener(measure);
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
    visible = false;
    el.removeAttribute("data-running");
    intersection?.disconnect();
    resize?.disconnect();
    window.removeEventListener("resize", measure);
    if (reduced?.removeEventListener) reduced.removeEventListener("change", measure);
    else reduced?.removeListener(measure);
  };
}

onMounted(() => {
  watch(() => props.active && !windowHidden.value, (active, _, onCleanup) => {
    if (active) onCleanup(observe(circle.value!));
  }, { immediate: true, flush: "post" });
});
</script>

<template><span ref="circle" class="inbox-unread-ripple" data-drag-decoration aria-hidden="true" /></template>

<style scoped>
.inbox-unread-ripple {
  position: absolute;
  z-index: 0;
  pointer-events: none;
  opacity: 0;
}
/* Expand for 2s, fade from 800ms to 2300ms, then rest for 1s. */
.inbox-unread-ripple[data-running] {
  --expand: 3300ms cubic-bezier(.684, 0, .74, 0) infinite;
  animation: ripple-expand var(--expand), ripple-fade 3300ms linear infinite;
}
/* Crossfade a sharp disk and a fixed feather as the disk grows. */
.inbox-unread-ripple[data-running]::before,
.inbox-unread-ripple[data-running]::after {
  content: "";
  position: absolute;
  inset: 0;
  border-radius: 50%;
}
.inbox-unread-ripple[data-running]::before {
  background: var(--inbox-ripple-color);
  animation: ripple-sharp var(--expand);
}
.inbox-unread-ripple[data-running]::after {
  background: radial-gradient(circle closest-side, var(--inbox-ripple-color) calc(100% - 100px), transparent 100%);
  animation: ripple-soft var(--expand);
}
@keyframes ripple-expand {
  0% { transform: scale(var(--ripple-start)); }
  60.606%, 100% { transform: scale(1); }
}
@keyframes ripple-fade {
  0%, 24.242% { opacity: 1; }
  69.697%, 100% { opacity: 0; }
}
@keyframes ripple-sharp {
  0% { opacity: 1; }
  60.606%, 100% { opacity: 0; }
}
@keyframes ripple-soft {
  0% { opacity: 0; }
  60.606%, 100% { opacity: 1; }
}
</style>
