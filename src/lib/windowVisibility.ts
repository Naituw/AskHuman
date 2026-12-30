import { ref, watchEffect } from "vue";

export const windowHidden = ref(false);

function syncVisibility() {
  windowHidden.value = document.hidden;
  document.documentElement.toggleAttribute("data-motion-paused", windowHidden.value);
}

export function trackWindowVisibility() {
  syncVisibility();
  document.addEventListener("visibilitychange", syncVisibility);
}

export function useVisibleClock(enabled: () => boolean = () => true) {
  const now = ref(Date.now());
  watchEffect(onCleanup => {
    if (windowHidden.value || !enabled()) return;
    now.value = Date.now();
    const timer = window.setInterval(() => { now.value = Date.now(); }, 1000);
    onCleanup(() => window.clearInterval(timer));
  });
  return now;
}
