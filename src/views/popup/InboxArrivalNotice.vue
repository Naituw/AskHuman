<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import BrandBadge from "../setup/BrandBadge.vue";
import { arrivalAnimator, type ArrivalEnd, type ArrivalFrame, type ArrivalGeometry } from "./inboxArrival";

// Matches the landing scale emitted by arrivalFrame so we can map flight easing cleanly to a 64px -> 22px badge shrink.
const LEGACY_LAND_SCALE = 10 / (88 * 20 / 24);
const BADGE_LAND_SCALE = 22 / 64;

const props = defineProps<{
  measure: (id: string) => ArrivalGeometry | null;
  covered?: (id: string) => Promise<boolean>;
  takeoff?: (id: string) => void;
}>();
const emit = defineEmits<{ settled: [id: string, reason: ArrivalEnd] }>();
const notices = ref<{ id: string; key: number; badgeId: string }[]>([]);
const elements = new Map<string, HTMLElement>();
const rings = new Map<string, HTMLElement>();
let sequence = 0;
let reduced: MediaQueryList | undefined;
let disposed = false;
function settle(id: string, reason: ArrivalEnd) {
  if (!notices.value.some(item => item.id === id)) return;
  notices.value = notices.value.filter(item => item.id !== id);
  elements.delete(id);
  rings.delete(id);
  emit("settled", id, reason);
}
function badgeScaleFor(state: ArrivalFrame): number {
  // During the appear ramp opacity < 1; keep the original appear scale-in intact.
  if (state.directScale || state.opacity < 1 || state.scale >= 1) return state.scale;
  const flightEase = Math.max(0, Math.min(1, (1 - state.scale) / (1 - LEGACY_LAND_SCALE)));
  return 1 + (BADGE_LAND_SCALE - 1) * flightEase;
}
function track(map: Map<string, HTMLElement>, id: string, element: HTMLElement | null) {
  // Removal is owned by settle() so an unmounting key's null ref cannot wipe a re-queued notice with the same id.
  if (element) map.set(id, element);
}
function paint(id: string, state: ArrivalFrame, fade: number) {
  const element = elements.get(id);
  if (!element) return;
  const ring = rings.get(id);
  if (ring) {
    const { ringX, ringY, ringSize = 28, ringScale = 1, ringOpacity = 0 } = state;
    if (ringOpacity > 0 && ringX !== undefined && ringY !== undefined) {
      ring.style.width = ring.style.height = `${ringSize}px`;
      ring.style.transform = `translate3d(${ringX - ringSize / 2}px, ${ringY - ringSize / 2}px, 0) scale(${ringScale})`;
      ring.style.opacity = String(ringOpacity);
    } else {
      ring.style.opacity = "0";
    }
  }
  const scale = badgeScaleFor(state) * (1 - fade) + (2 / 64) * fade;
  element.style.transform = `translate3d(${state.x - 44}px, ${state.y - 44}px, 0) scale(${scale}) rotate(${state.angle}deg)`;
  element.style.opacity = String(state.opacity * (1 - fade));
  element.style.setProperty("--arrival-stretch-x", String(state.stretchX));
  element.style.setProperty("--arrival-stretch-y", String(state.stretchY));
  element.style.setProperty("--arrival-halo", String(state.haloOpacity));
}
const animator = arrivalAnimator({ measure: id => props.measure(id), covered: props.covered, takeoff: props.takeoff, paint, settle });
async function play(id: string, badgeId = "askhuman") {
  if (disposed) return;
  const playing = notices.value.find(item => item.id === id);
  if (playing) {
    playing.badgeId = badgeId;
    return;
  }
  notices.value.push({ id, key: ++sequence, badgeId });
  if (reduced?.matches || document.hidden) { settle(id, "unavailable"); return; }
  await nextTick();
  if (!disposed && elements.has(id)) animator.play(id);
}
function cancel(id: string) { animator.cancel(id); settle(id, "cancelled"); }
function clear() { animator.clear(); for (const item of [...notices.value]) settle(item.id, "cancelled"); }
function accessibilityChanged() { if (document.hidden || reduced?.matches) clear(); }
defineExpose({ play, cancel, clear });
onMounted(() => {
  reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)");
  if (reduced?.addEventListener) reduced.addEventListener("change", accessibilityChanged);
  else reduced?.addListener(accessibilityChanged);
  document.addEventListener("visibilitychange", accessibilityChanged);
});
onBeforeUnmount(() => {
  disposed = true; clear();
  document.removeEventListener("visibilitychange", accessibilityChanged);
  if (reduced?.removeEventListener) reduced.removeEventListener("change", accessibilityChanged);
  else reduced?.removeListener(accessibilityChanged);
});
</script>

<template>
  <div class="inbox-arrival-layer" aria-hidden="true">
    <template v-for="item in notices" :key="item.key">
      <div class="inbox-arrival-ring" :data-arrival-ring="item.id"
        :ref="el => track(rings, item.id, el as HTMLElement | null)" />
      <div class="inbox-arrival-floater" :data-arrival-id="item.id" :data-arrival-badge="item.badgeId"
        :ref="el => track(elements, item.id, el as HTMLElement | null)">
        <div class="inbox-arrival-halo" />
        <div class="inbox-arrival-face">
          <BrandBadge :id="item.badgeId" size="arrival" class="inbox-arrival-badge" />
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.inbox-arrival-layer { position: absolute; inset: 0; z-index: 80; pointer-events: none; }
.inbox-arrival-layer * { pointer-events: none; }
.inbox-arrival-ring {
  position: absolute;
  left: 0;
  top: 0;
  width: 28px;
  height: 28px;
  box-sizing: border-box;
  border-radius: 50%;
  border: 2px solid #4aa3ff;
  box-shadow: 0 0 12px rgba(38, 133, 232, 0.85), inset 0 0 6px rgba(89, 173, 255, 0.35);
  opacity: 0;
  transform-origin: center;
  will-change: transform, opacity;
}
.inbox-arrival-floater { position: absolute; left: 0; top: 0; width: 88px; height: 88px; opacity: 0; transform-origin: center; will-change: transform, opacity; }
.inbox-arrival-halo { position: absolute; inset: -36px; border-radius: 50%; background: radial-gradient(circle, rgba(38,133,232,.22), transparent 68%); opacity: var(--arrival-halo, 1); }
.inbox-arrival-face { position: absolute; inset: 0; display: grid; place-items: center; transform-origin: 50% 88%; transform: scale(var(--arrival-stretch-x, 1), var(--arrival-stretch-y, 1)); }
</style>
