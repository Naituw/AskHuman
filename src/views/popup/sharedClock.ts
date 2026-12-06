import { ref, type Ref } from "vue";

// Shared 1Hz clock across all mounted popup cores in the window so N inbox members
// never run N separate setInterval timers, and ticking pauses while the document is hidden.
const sharedNowMs = ref(Date.now());
let subscribers = 0;
let timer: ReturnType<typeof setInterval> | null = null;
let listeningVisibility = false;

function startTicker() {
  if (timer !== null || subscribers <= 0) return;
  if (typeof document !== "undefined" && document.hidden) return;
  sharedNowMs.value = Date.now();
  timer = window.setInterval(() => {
    sharedNowMs.value = Date.now();
  }, 1000);
}

function stopTicker() {
  if (timer !== null) {
    window.clearInterval(timer);
    timer = null;
  }
}

function onVisibilityChange() {
  if (typeof document === "undefined") return;
  if (document.hidden) {
    stopTicker();
  } else {
    sharedNowMs.value = Date.now();
    startTicker();
  }
}

export function acquireSharedClock(): { nowMs: Ref<number>; release: () => void } {
  subscribers += 1;
  if (!listeningVisibility && typeof document !== "undefined") {
    document.addEventListener("visibilitychange", onVisibilityChange);
    listeningVisibility = true;
  }
  startTicker();
  let released = false;
  return {
    nowMs: sharedNowMs,
    release() {
      if (released) return;
      released = true;
      subscribers = Math.max(0, subscribers - 1);
      if (subscribers === 0) {
        stopTicker();
        if (listeningVisibility && typeof document !== "undefined") {
          document.removeEventListener("visibilitychange", onVisibilityChange);
          listeningVisibility = false;
        }
      }
    },
  };
}
