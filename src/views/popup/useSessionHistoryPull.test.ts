// @vitest-environment jsdom
import { describe, expect, it, vi, beforeEach, afterEach } from "vitest";
import { defineComponent, h, nextTick, ref } from "vue";
import { mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import enPopup from "../../i18n/en.popup";
import SessionHistoryPullHeader from "./SessionHistoryPullHeader.vue";
import {
  __resetNativeScrollBridgeForTest,
  computeElasticVisualY,
  dampMouseWheelDelta,
  PULL_MOUSE_THRESHOLD,
  PULL_TRACKPAD_THRESHOLD,
  PULL_VISUAL_TARGET_PX,
  PULL_WHEEL_DECAY_MS,
  useSessionHistoryPull,
  type NativeScrollWheelEvent,
} from "./useSessionHistoryPull";

function dispatchNative(ev: Partial<NativeScrollWheelEvent>) {
  const win = window as Window & { __ahNativeScrollWheel?: (e: NativeScrollWheelEvent) => void };
  win.__ahNativeScrollWheel?.({
    phase: "none",
    momentumPhase: "none",
    precise: true,
    scrollingDeltaY: 0,
    scrollingDeltaX: 0,
    deltaY: 0,
    x: 200,
    y: 200,
    ...ev,
  });
}

describe("useSessionHistoryPull & SessionHistoryPullHeader", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    vi.useFakeTimers();
    __resetNativeScrollBridgeForTest();
  });

  afterEach(() => {
    while (wrappers.length) wrappers.pop()?.unmount();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  function mountPullHarness(opts?: {
    overflow?: boolean;
    canOpen?: boolean;
    isOpen?: boolean;
    canLoadOlder?: boolean;
  }) {
    const main = document.createElement("div");
    main.className = "popup-main";
    main.getBoundingClientRect = () => new DOMRect(0, 0, 560, 660);

    const scroller = document.createElement("div");
    scroller.className = "content";
    scroller.style.paddingTop = "48px";
    Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 660 });
    Object.defineProperty(scroller, "scrollHeight", {
      configurable: true,
      value: opts?.overflow ? 1400 : 660,
    });
    scroller.getBoundingClientRect = () => new DOMRect(0, 0, 560, 660);
    main.appendChild(scroller);
    document.body.appendChild(main);

    const contentEl = ref<HTMLElement | null>(scroller);
    const requestId = ref("req-1");
    const canOpen = ref(opts?.canOpen ?? true);
    const isOpen = ref(opts?.isOpen ?? false);
    const canLoadOlder = ref(opts?.canLoadOlder ?? false);
    const onOpen = vi.fn();
    const onLoadOlder = vi.fn();
    let pull!: ReturnType<typeof useSessionHistoryPull>;

    const Host = defineComponent({
      setup() {
        pull = useSessionHistoryPull({
          contentEl,
          requestId,
          canOpen,
          isOpen,
          canLoadOlder,
          onOpen,
          onLoadOlder,
        });
        return () =>
          h(SessionHistoryPullHeader, {
            visible: pull.visible.value,
            armed: pull.armed.value,
            progress: pull.progress.value,
            opacity: pull.opacity.value,
            visualY: pull.visualY.value,
            device: pull.device.value,
            older: pull.older.value,
            stageTopPx: pull.stageTopPx.value,
          });
      },
    });

    const wrapper = mount(Host, {
      attachTo: main,
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en: enPopup } })],
      },
    });
    wrappers.push(wrapper);
    // Advance past SETTLED_AT_TOP_MS so the scroller starts cleanly settled at top.
    vi.advanceTimersByTime(250);
    return { wrapper, main, scroller, pull, isOpen, canLoadOlder, onOpen, onLoadOlder };
  }

  it("calibrates taut rubber-band displacement to exactly 36px at threshold and compresses accelerated wheel spikes", () => {
    expect(computeElasticVisualY(0, PULL_TRACKPAD_THRESHOLD)).toBe(0);
    expect(computeElasticVisualY(PULL_TRACKPAD_THRESHOLD, PULL_TRACKPAD_THRESHOLD)).toBeCloseTo(
      PULL_VISUAL_TARGET_PX,
      5,
    );
    expect(computeElasticVisualY(PULL_MOUSE_THRESHOLD, PULL_MOUSE_THRESHOLD)).toBeCloseTo(
      PULL_VISUAL_TARGET_PX,
      5,
    );
    expect(computeElasticVisualY(PULL_TRACKPAD_THRESHOLD * 2, PULL_TRACKPAD_THRESHOLD)).toBeLessThan(72);

    expect(dampMouseWheelDelta(12)).toBe(12);
    expect(dampMouseWheelDelta(120)).toBe(42);
    expect(dampMouseWheelDelta(400)).toBe(42);
  });

  it("tracks Mac trackpad 1:1, snaps back at 0ms on early lift, ignores momentum tails, hides scrollbar on short bodies, and triggers open before clearing pull offset", async () => {
    const h = mountPullHarness({ overflow: false });
    let pullActiveDuringOpen = false;
    let pullYDuringOpen = "";
    h.onOpen.mockImplementation(() => {
      pullActiveDuringOpen = h.scroller.hasAttribute("data-sh-pull-active");
      pullYDuringOpen = h.scroller.style.getPropertyValue("--sh-pull-y");
    });

    // Short flick + momentum: 0ms snap-back and 100% momentum rejection.
    dispatchNative({ phase: "began", scrollingDeltaY: 40 });
    dispatchNative({ phase: "changed", scrollingDeltaY: 80 });
    await nextTick();
    expect(h.pull.visible.value).toBe(true);
    expect(h.pull.armed.value).toBe(false);
    expect(h.scroller.hasAttribute("data-sh-pull-no-bar")).toBe(true);
    expect(parseFloat(h.scroller.style.getPropertyValue("--sh-pull-y"))).toBeGreaterThan(15);

    dispatchNative({ phase: "ended", scrollingDeltaY: 0 });
    await nextTick();
    expect(h.onOpen).not.toHaveBeenCalled();
    expect(h.pull.visible.value).toBe(false);
    expect(h.scroller.style.getPropertyValue("--sh-pull-y")).toBe("0px");

    // System inertia right after finger lift must be completely ignored.
    dispatchNative({ phase: "none", momentumPhase: "began", scrollingDeltaY: 160 });
    dispatchNative({ phase: "none", momentumPhase: "changed", scrollingDeltaY: 160 });
    await nextTick();
    expect(h.pull.visible.value).toBe(false);
    expect(h.onOpen).not.toHaveBeenCalled();

    // Wait for spring cleanup to remove temporary attributes.
    vi.advanceTimersByTime(360);
    expect(h.scroller.hasAttribute("data-sh-pull-active")).toBe(false);
    expect(h.scroller.hasAttribute("data-sh-pull-no-bar")).toBe(false);

    // Bidirectional trackpad pull -> arm -> unwind -> re-arm -> release triggers open seamlessly.
    dispatchNative({ phase: "began", scrollingDeltaY: 120 });
    dispatchNative({ phase: "changed", scrollingDeltaY: 150 });
    await nextTick();
    expect(h.pull.armed.value).toBe(true);
    expect(h.wrapper.find(".sh-pull-indicator").classes()).toContain("is-armed");
    expect(h.onOpen).not.toHaveBeenCalled();

    // Unwind back past hysteresis disarms cleanly.
    dispatchNative({ phase: "changed", scrollingDeltaY: -40 });
    await nextTick();
    expect(h.pull.armed.value).toBe(false);

    // Push past threshold again and lift fingers -> opens immediately BEFORE clearing pull transform.
    dispatchNative({ phase: "changed", scrollingDeltaY: 50 });
    await nextTick();
    expect(h.pull.armed.value).toBe(true);
    dispatchNative({ phase: "ended", scrollingDeltaY: 0 });
    expect(h.onOpen).toHaveBeenCalledTimes(1);
    expect(pullActiveDuringOpen).toBe(true);
    expect(parseFloat(pullYDuringOpen)).toBeGreaterThanOrEqual(35);
    expect(h.scroller.hasAttribute("data-sh-pull-active")).toBe(false);
  });

  it("blocks trackpad pull when gesture began below the top edge, and triggers loadOlder when already open at top", async () => {
    const h = mountPullHarness({ overflow: true });
    h.scroller.scrollTop = 120;
    dispatchNative({ phase: "began", scrollingDeltaY: 60 });
    h.scroller.scrollTop = 0;
    dispatchNative({ phase: "changed", scrollingDeltaY: 320 });
    dispatchNative({ phase: "ended", scrollingDeltaY: 0 });
    expect(h.onOpen).not.toHaveBeenCalled();

    // Now history is already open at top with older pages available.
    h.isOpen.value = true;
    h.canLoadOlder.value = true;
    await nextTick();
    dispatchNative({ phase: "began", scrollingDeltaY: 140 });
    dispatchNative({ phase: "changed", scrollingDeltaY: 150 });
    await nextTick();
    expect(h.pull.older.value).toBe(true);
    expect(h.pull.armed.value).toBe(true);
    dispatchNative({ phase: "ended", scrollingDeltaY: 0 });
    expect(h.onLoadOlder).toHaveBeenCalledTimes(1);
  });

  it("supports multi-stroke MX Master wheel within 680ms grace, absorbs detent backlash while locking scrollTop=0, and blocks free-spin top-slam", async () => {
    const h = mountPullHarness({ overflow: true });

    // Free-spin slam from mid-page into top must NOT engage until pausing > 190ms at top.
    h.scroller.scrollTop = 200;
    dispatchNative({ scrollingDeltaY: 80 });
    h.scroller.scrollTop = 0;
    h.scroller.dispatchEvent(new Event("scroll"));
    for (let i = 0; i < 20; i++) {
      vi.advanceTimersByTime(20);
      dispatchNative({ scrollingDeltaY: 80 });
    }
    expect(h.pull.visible.value).toBe(false);
    expect(h.onOpen).not.toHaveBeenCalled();

    // Settle cleanly at top.
    vi.advanceTimersByTime(300);

    // Stroke 1 on MX Master (~halfway charged).
    for (let i = 0; i < 8; i++) dispatchNative({ scrollingDeltaY: 60 });
    await nextTick();
    expect(h.pull.visible.value).toBe(true);
    expect(h.pull.armed.value).toBe(false);

    // Magnetic detent micro-backlash (-20px) within 280ms must be absorbed and keep scrollTop = 0.
    const wheelEv = new WheelEvent("wheel", { deltaY: 20, bubbles: true, cancelable: true });
    h.scroller.dispatchEvent(wheelEv);
    expect(wheelEv.defaultPrevented).toBe(true);
    dispatchNative({ scrollingDeltaY: -20 });
    await nextTick();
    expect(h.pull.visible.value).toBe(true);
    expect(h.scroller.scrollTop).toBe(0);

    // Reposition finger for 480ms (< 680ms grace window), then Stroke 2 completes and opens!
    vi.advanceTimersByTime(480);
    expect(h.pull.visible.value).toBe(true);
    for (let i = 0; i < 9; i++) dispatchNative({ scrollingDeltaY: 60 });
    await nextTick();
    expect(h.pull.armed.value).toBe(true);
    vi.advanceTimersByTime(100);
    expect(h.onOpen).toHaveBeenCalledTimes(1);

    // Verify grace window cleanly springs back when user stops after Stroke 1 without Stroke 2.
    h.onOpen.mockClear();
    vi.advanceTimersByTime(300);
    for (let i = 0; i < 6; i++) dispatchNative({ scrollingDeltaY: 60 });
    await nextTick();
    expect(h.pull.visible.value).toBe(true);
    vi.advanceTimersByTime(PULL_WHEEL_DECAY_MS + 20);
    await nextTick();
    expect(h.pull.visible.value).toBe(false);
    expect(h.scroller.scrollTop).toBe(0);
  });
});
