// Desktop pull-at-top session history reveal controller.
//
// Driven on macOS by hardware NSEvent scroll-wheel phases (`window.__ahNativeScrollWheel`, installed
// by `src-tauri/swift/PopupScrollPhase.swift`) so Mac trackpads react at 0ms on finger lift, ignore
// system inertia (`momentumPhase`), and track fingers 1:1 bidirectionally; external mice (including
// free-spin wheels like MX Master) use velocity-damped accumulation with detent backlash absorption,
// a 680ms multi-stroke grace window, and a free-spin top-slam anti-flick gate. Non-macOS platforms
// gracefully fall back to DOM WheelEvent.
//
// Short active requests that originally have no scrollbar NEVER flash a scrollbar or drift
// `scrollTop` off 0 during a pull.
import { onBeforeUnmount, ref, watch, type Ref } from "vue";

export type NativeScrollPhase = "none" | "mayBegin" | "began" | "changed" | "ended" | "cancelled";
export type NativeMomentumPhase = "none" | "began" | "changed" | "ended";

export interface NativeScrollWheelEvent {
  phase: NativeScrollPhase;
  momentumPhase: NativeMomentumPhase;
  precise: boolean;
  scrollingDeltaY: number;
  scrollingDeltaX: number;
  deltaY: number;
  x: number;
  y: number;
}

export type PullDevice = "trackpad" | "mouse";

export interface SessionHistoryPullOptions {
  contentEl: Readonly<Ref<HTMLElement | null>>;
  requestId: Readonly<Ref<string>>;
  canOpen: Readonly<Ref<boolean>>;
  isOpen: Readonly<Ref<boolean>>;
  canLoadOlder: Readonly<Ref<boolean>>;
  onOpen: () => void;
  onLoadOlder: () => void;
}

// Locked-in tactile constants calibrated on real Mac Trackpad + MX Master (ratchet & MagSpeed):
export const PULL_TRACKPAD_THRESHOLD = 260;
export const PULL_MOUSE_THRESHOLD = 560;
export const PULL_VISUAL_TARGET_PX = 36;
export const PULL_VISUAL_CEILING_PX = 72;
export const PULL_RAW_DEAD_ZONE = 16;
export const PULL_ARM_HYSTERESIS = 14;
export const PULL_SETTLED_AT_TOP_MS = 180;
export const PULL_WHEEL_BURST_BREAK_MS = 190;
export const PULL_WHEEL_DECAY_MS = 680;
export const PULL_WHEEL_BACKLASH_WINDOW_MS = 280;
export const PULL_WHEEL_BACKLASH_MAX_PX = 48;

/**
 * Taut hyperbolic rubber-band displacement: hits `PULL_VISUAL_TARGET_PX` (36px) right at
 * `raw === threshold`, then stiffens smoothly toward `PULL_VISUAL_CEILING_PX` (72px) on overshoot.
 */
export function computeElasticVisualY(raw: number, threshold: number): number {
  if (raw <= 0 || threshold <= 0) return 0;
  const target = PULL_VISUAL_TARGET_PX;
  const ceiling = PULL_VISUAL_CEILING_PX;
  const k = (target / Math.max(1, ceiling - target)) / threshold;
  return (ceiling * raw * k) / (raw * k + 1);
}

/**
 * Sub-linear velocity damping for external mouse wheels: compresses OS scroll acceleration and
 * smooth-wheel driver bursts without relying on brittle notch counts (supports free-spin wheels).
 */
export function dampMouseWheelDelta(absDeltaY: number): number {
  if (!Number.isFinite(absDeltaY) || absDeltaY <= 0) return 0;
  return Math.min(42, Math.min(absDeltaY, 24) + Math.max(0, absDeltaY - 24) * 0.30);
}

type NativeScrollHandler = (ev: NativeScrollWheelEvent) => void;
const nativeHandlers = new Set<NativeScrollHandler>();
let nativeEventsSeen = false;

function ensureNativeDispatcher() {
  const win = window as Window & { __ahNativeScrollWheel?: NativeScrollHandler };
  if (!win.__ahNativeScrollWheel) {
    win.__ahNativeScrollWheel = (ev: NativeScrollWheelEvent) => {
      nativeEventsSeen = true;
      for (const handler of nativeHandlers) {
        handler(ev);
      }
    };
  }
}

/** Test-only helper to reset the native-event-seen flag between isolated unit tests. */
export function __resetNativeScrollBridgeForTest() {
  nativeEventsSeen = false;
}

export function useSessionHistoryPull(options: SessionHistoryPullOptions) {
  const visible = ref(false);
  const armed = ref(false);
  const progress = ref(0);
  const opacity = ref(0);
  const visualY = ref(0);
  const device = ref<PullDevice>("trackpad");
  const older = ref(false);
  const stageTopPx = ref(48);

  let atTopSince = performance.now();
  let lastWheelAt = 0;
  let hadOverflowAtStart = false;

  // Trackpad hardware phase state
  let tpGestureActive = false;
  let tpStartedAtTop = false;

  // External mouse wheel state
  let wheelBlockedUntilStop = false;
  let lastMouseUpAt = 0;
  let wheelReverseAccum = 0;
  let absorbReverseUntil = 0;

  // Active pull progress
  let rawPull = 0;
  let triggerPending = false;
  let decayTimer: number | null = null;
  let springCleanupTimer: number | null = null;
  let boundScroller: HTMLElement | null = null;

  function clearTimers() {
    if (decayTimer !== null) {
      window.clearTimeout(decayTimer);
      decayTimer = null;
    }
    if (springCleanupTimer !== null) {
      window.clearTimeout(springCleanupTimer);
      springCleanupTimer = null;
    }
  }

  function canEngage(): boolean {
    if (options.isOpen.value) return options.canLoadOlder.value;
    return options.canOpen.value;
  }

  function measureStageTop(scroller: HTMLElement) {
    const main = scroller.closest<HTMLElement>(".popup-main");
    if (!main) return;
    const mainRect = main.getBoundingClientRect();
    const scRect = scroller.getBoundingClientRect();
    const padTop = parseFloat(getComputedStyle(scroller).paddingTop) || 0;
    const top = Math.round(scRect.top - mainRect.top + padTop);
    if (Number.isFinite(top) && top >= 0) {
      stageTopPx.value = top;
    }
  }

  function resetVisuals(spring: boolean, target?: HTMLElement | null) {
    clearTimers();
    const scroller = target ?? boundScroller ?? options.contentEl.value;
    const wasPullActive = rawPull > 0 || Boolean(scroller?.hasAttribute("data-sh-pull-active"));
    rawPull = 0;
    triggerPending = false;
    wheelReverseAccum = 0;
    visible.value = false;
    armed.value = false;
    progress.value = 0;
    opacity.value = 0;
    visualY.value = 0;

    if (!scroller) return;
    if (wasPullActive && !hadOverflowAtStart && scroller.scrollTop > 0) {
      scroller.scrollTop = 0;
    }
    if (spring && scroller.hasAttribute("data-sh-pull-active")) {
      scroller.setAttribute("data-sh-pull-spring", "");
      scroller.style.setProperty("--sh-pull-y", "0px");
      springCleanupTimer = window.setTimeout(() => {
        springCleanupTimer = null;
        if (rawPull === 0) {
          scroller.removeAttribute("data-sh-pull-spring");
          scroller.removeAttribute("data-sh-pull-active");
          scroller.removeAttribute("data-sh-pull-no-bar");
          scroller.style.removeProperty("--sh-pull-y");
        }
      }, 340);
    } else {
      scroller.removeAttribute("data-sh-pull-spring");
      scroller.removeAttribute("data-sh-pull-active");
      scroller.removeAttribute("data-sh-pull-no-bar");
      scroller.style.removeProperty("--sh-pull-y");
    }
  }

  function triggerAction() {
    const scroller = boundScroller ?? options.contentEl.value;
    if (options.isOpen.value) {
      resetVisuals(false, scroller);
      if (options.canLoadOlder.value) options.onLoadOlder();
      return;
    }
    if (options.canOpen.value) {
      // Trigger open BEFORE removing `--sh-pull-y` so SessionHistoryThread's synchronous anchor
      // capture measures the pulled viewport Y and glides smoothly onward with zero snap-back.
      options.onOpen();
    }
    resetVisuals(false, scroller);
  }

  function renderPull(scroller: HTMLElement, dev: PullDevice) {
    if (springCleanupTimer !== null) {
      window.clearTimeout(springCleanupTimer);
      springCleanupTimer = null;
    }
    const threshold = dev === "mouse" ? PULL_MOUSE_THRESHOLD : PULL_TRACKPAD_THRESHOLD;
    const nextVisualY = computeElasticVisualY(rawPull, threshold);
    const nextProgress = Math.min(
      1,
      Math.max(0, (rawPull - PULL_RAW_DEAD_ZONE) / Math.max(1, threshold - PULL_RAW_DEAD_ZONE)),
    );
    const fullSightRaw = PULL_RAW_DEAD_ZONE + Math.min(72, (threshold - PULL_RAW_DEAD_ZONE) * 0.35);
    const nextOpacity = Math.min(
      1,
      Math.max(0, (rawPull - PULL_RAW_DEAD_ZONE) / Math.max(1, fullSightRaw - PULL_RAW_DEAD_ZONE)),
    );
    const nextVisible = rawPull > PULL_RAW_DEAD_ZONE;

    if (armed.value) {
      if (rawPull < threshold - PULL_ARM_HYSTERESIS) armed.value = false;
    } else if (rawPull >= threshold) {
      armed.value = true;
    }

    device.value = dev;
    older.value = options.isOpen.value;
    visible.value = nextVisible;
    progress.value = nextProgress;
    opacity.value = nextOpacity;
    visualY.value = nextVisualY;

    scroller.removeAttribute("data-sh-pull-spring");
    scroller.setAttribute("data-sh-pull-active", "");
    if (!hadOverflowAtStart) {
      scroller.setAttribute("data-sh-pull-no-bar", "");
    }
    scroller.style.setProperty("--sh-pull-y", `${nextVisualY.toFixed(1)}px`);
  }

  function processMouseWheelUp(scroller: HTMLElement, absDeltaY: number) {
    const nowMs = performance.now();
    const gapMs = nowMs - lastWheelAt;
    lastWheelAt = nowMs;
    const isNewBurst = gapMs > PULL_WHEEL_BURST_BREAK_MS;

    if (scroller.scrollTop > 1) {
      wheelBlockedUntilStop = true;
      return;
    }
    if (wheelBlockedUntilStop) {
      if (isNewBurst && atTopSince > 0 && nowMs - atTopSince >= PULL_SETTLED_AT_TOP_MS) {
        wheelBlockedUntilStop = false;
        hadOverflowAtStart = scroller.scrollHeight > scroller.clientHeight + 1;
        measureStageTop(scroller);
      } else {
        return;
      }
    } else if (isNewBurst) {
      if (atTopSince > 0 && nowMs - atTopSince < PULL_SETTLED_AT_TOP_MS) {
        wheelBlockedUntilStop = true;
        return;
      }
      if (rawPull === 0) {
        hadOverflowAtStart = scroller.scrollHeight > scroller.clientHeight + 1;
        measureStageTop(scroller);
      }
    }

    if (triggerPending) return;

    lastMouseUpAt = nowMs;
    wheelReverseAccum = 0;
    const damped = dampMouseWheelDelta(absDeltaY);
    rawPull = Math.min(PULL_MOUSE_THRESHOLD + 80, rawPull + damped);
    renderPull(scroller, "mouse");

    if (armed.value) {
      triggerPending = true;
      if (decayTimer !== null) window.clearTimeout(decayTimer);
      decayTimer = window.setTimeout(() => triggerAction(), 85);
    } else {
      if (decayTimer !== null) window.clearTimeout(decayTimer);
      decayTimer = window.setTimeout(() => {
        resetVisuals(true, scroller);
      }, PULL_WHEEL_DECAY_MS);
    }
  }

  function processMouseWheelDown(scroller: HTMLElement, absDeltaY: number) {
    const nowMs = performance.now();
    wheelBlockedUntilStop = false;
    if (rawPull > 0) {
      wheelReverseAccum += absDeltaY;
      // Absorb tiny MX Master magnetic-detent micro-backlash right after an upward stroke so the
      // 680ms grace window stays steady for a second wheel stroke.
      if (
        nowMs - lastMouseUpAt < PULL_WHEEL_BACKLASH_WINDOW_MS &&
        wheelReverseAccum < PULL_WHEEL_BACKLASH_MAX_PX
      ) {
        return;
      }
      absorbReverseUntil = nowMs + 140;
      if (scroller.scrollTop > 0) scroller.scrollTop = 0;
      resetVisuals(true, scroller);
    }
  }

  function isScrollerVisible(scroller: HTMLElement): boolean {
    if (!scroller.isConnected) return false;
    const rect = scroller.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return false;
    const pane = scroller.closest<HTMLElement>(".inbox-request");
    if (pane && getComputedStyle(pane).display === "none") return false;
    return true;
  }

  const onNativeScrollWheel: NativeScrollHandler = (ev) => {
    const scroller = boundScroller;
    if (!scroller || !isScrollerVisible(scroller)) return;

    const rect = scroller.getBoundingClientRect();
    const inside = ev.x >= rect.left && ev.x <= rect.right && ev.y >= rect.top && ev.y <= rect.bottom;
    const isTouchSurface = ev.phase !== "none" || ev.momentumPhase !== "none";

    // Always allow an active trackpad pull to finish cleanly even if cursor drifted slightly.
    if (!inside && !(isTouchSurface && tpGestureActive && (ev.phase === "ended" || ev.phase === "cancelled"))) {
      return;
    }

    if (isTouchSurface) {
      // Hardware inertia tail: 100% ignored so fast short swipes never creep upward.
      if (ev.momentumPhase !== "none") return;

      if (ev.phase === "mayBegin") {
        if (!canEngage()) return;
        tpGestureActive = true;
        tpStartedAtTop = scroller.scrollTop <= 1;
        hadOverflowAtStart = scroller.scrollHeight > scroller.clientHeight + 1;
        measureStageTop(scroller);
        return;
      }

      if (ev.phase === "began") {
        if (!canEngage()) return;
        if (!tpGestureActive) {
          tpGestureActive = true;
          tpStartedAtTop = scroller.scrollTop <= 1;
          hadOverflowAtStart = scroller.scrollHeight > scroller.clientHeight + 1;
          measureStageTop(scroller);
        }
        if (scroller.scrollTop > 1) tpStartedAtTop = false;
      }

      if (ev.phase === "began" || ev.phase === "changed") {
        if (!canEngage()) return;
        if (!tpGestureActive) {
          tpGestureActive = true;
          tpStartedAtTop = scroller.scrollTop <= 1;
          hadOverflowAtStart = scroller.scrollHeight > scroller.clientHeight + 1;
          measureStageTop(scroller);
        }
        if (rawPull === 0 && Math.abs(ev.scrollingDeltaX) > Math.abs(ev.scrollingDeltaY) * 1.35) {
          return;
        }
        if (!tpStartedAtTop) return;
        if (scroller.scrollTop > 1) {
          if (rawPull > 0) resetVisuals(false, scroller);
          tpStartedAtTop = false;
          return;
        }
        const nextRaw = Math.max(0, rawPull + ev.scrollingDeltaY);
        rawPull = nextRaw;
        if (nextRaw <= 0.5) {
          resetVisuals(false, scroller);
        } else {
          renderPull(scroller, "trackpad");
        }
        return;
      }

      if (ev.phase === "ended" || ev.phase === "cancelled") {
        const wasArmed = armed.value;
        const hadPull = rawPull > 0;
        tpGestureActive = false;
        tpStartedAtTop = false;
        if (ev.phase === "ended" && wasArmed && canEngage()) {
          triggerAction();
        } else if (hadPull) {
          // 0ms instant elastic snap-back the exact millisecond fingers lift off the trackpad.
          resetVisuals(true, scroller);
        }
        return;
      }
      return;
    }

    // External mouse wheel (phase == none && momentumPhase == none)
    if (!canEngage()) return;
    if (ev.scrollingDeltaY < 0) {
      processMouseWheelDown(scroller, Math.abs(ev.scrollingDeltaY));
    } else if (ev.scrollingDeltaY > 0) {
      processMouseWheelUp(scroller, ev.scrollingDeltaY);
    }
  };

  function onScroll() {
    const scroller = boundScroller;
    if (!scroller) return;
    const nowMs = performance.now();
    if (scroller.scrollTop <= 1) {
      if (atTopSince === 0) atTopSince = nowMs;
    } else if (rawPull > 0 || nowMs < absorbReverseUntil) {
      // Lock scrollTop to 0 while a pull or backlash absorption is active so neither wheel
      // backlash nor temporary transform overflow can leave the pane drifted off top.
      scroller.scrollTop = 0;
    } else {
      atTopSince = 0;
    }
  }

  function onWheel(e: WheelEvent) {
    const scroller = boundScroller;
    if (!scroller || !canEngage()) return;
    const nowMs = performance.now();
    const shouldLockTop =
      rawPull > 0 ||
      nowMs < absorbReverseUntil ||
      (scroller.scrollTop <= 1 && e.deltaY < 0);
    if (shouldLockTop && e.cancelable) {
      e.preventDefault();
    }
    if (nativeEventsSeen) return;
    if (e.deltaY > 0) {
      const rawDelta = Math.abs(e.deltaY) * (e.deltaMode === 1 ? 18 : 1);
      processMouseWheelDown(scroller, rawDelta);
      return;
    }
    if (e.deltaY >= 0) return;
    const rawDelta = Math.abs(e.deltaY) * (e.deltaMode === 1 ? 18 : 1);
    processMouseWheelUp(scroller, rawDelta);
  }

  function unbind(el: HTMLElement | null) {
    if (!el) return;
    resetVisuals(false, el);
    el.removeEventListener("scroll", onScroll);
    el.removeEventListener("wheel", onWheel);
  }

  ensureNativeDispatcher();
  nativeHandlers.add(onNativeScrollWheel);

  watch(
    () => options.contentEl.value,
    (next, prev) => {
      if (prev && prev !== next) unbind(prev);
      boundScroller = next;
      if (next) {
        atTopSince = next.scrollTop <= 1 ? performance.now() : 0;
        next.addEventListener("scroll", onScroll, { passive: true });
        next.addEventListener("wheel", onWheel, { passive: false });
      }
    },
    { immediate: true },
  );

  watch(
    () => [options.requestId.value, options.isOpen.value] as const,
    () => {
      tpGestureActive = false;
      tpStartedAtTop = false;
      wheelBlockedUntilStop = false;
      resetVisuals(false);
    },
  );

  onBeforeUnmount(() => {
    nativeHandlers.delete(onNativeScrollWheel);
    unbind(boundScroller);
    boundScroller = null;
  });

  return {
    visible,
    armed,
    progress,
    opacity,
    visualY,
    device,
    older,
    stageTopPx,
  };
}
