import { defineComponent, h, ref } from "vue";
import { mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { prepareWindow } from "../../SecondaryApp.vue";
import { mountMacTitlebarDrag } from "../../lib/macTitlebarDrag";
import UnreadRipple from "./UnreadRipple.vue";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

describe("unread ripple lifecycle", () => {
  let wrapper: VueWrapper;
  let now: number;
  let width: number;
  let hidden: boolean;
  let visible: (value: boolean) => void;
  let resize: () => void;
  let motionChange: () => void;
  let media: { matches: boolean; addListener: ReturnType<typeof vi.fn>; removeListener: ReturnType<typeof vi.fn> };
  let frames: Map<number, FrameRequestCallback>;
  const active = ref(true);
  const observeIntersection = vi.fn();
  const observeResize = vi.fn();
  const disconnectIntersection = vi.fn();
  const disconnectResize = vi.fn();

  beforeEach(() => {
    now = 0; width = 224; hidden = false; active.value = true;
    frames = new Map();
    let frameId = 0;
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
    prepareWindow("popup-inbox", new URLSearchParams("theme=light"));
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (this.classList.contains("inbox-row")) return { left: 20, top: 40, width, height: 57 } as DOMRect;
      if (this.classList.contains("inbox-dot")) return { left: 28, top: 55, width: 6, height: 6 } as DOMRect;
      return {} as DOMRect;
    });
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.set(++frameId, callback); return frameId; });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
    media = { matches: false, addListener: vi.fn(callback => { motionChange = callback; }), removeListener: vi.fn() };
    vi.stubGlobal("matchMedia", () => media);
    observeIntersection.mockClear(); observeResize.mockClear();
    disconnectIntersection.mockClear(); disconnectResize.mockClear();
    vi.stubGlobal("IntersectionObserver", class {
      constructor(callback: IntersectionObserverCallback) {
        visible = value => callback([{ isIntersecting: value } as IntersectionObserverEntry], {} as IntersectionObserver);
      }
      observe = observeIntersection;
      disconnect = disconnectIntersection;
    });
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { resize = callback; }
      observe = observeResize;
      disconnect = disconnectResize;
    });
  });
  afterEach(() => {
    wrapper?.unmount(); document.body.innerHTML = ""; vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals();
  });
  function start() {
    wrapper = mount(defineComponent({ setup: () => () => h("button", { class: "inbox-row" }, [
      h(UnreadRipple, { active: active.value }), h("span", { class: "inbox-dot" }),
    ]) }), { attachTo: document.body });
  }
  function advance(time: number) {
    now = time;
    const pending = [...frames.values()]; frames.clear(); pending.forEach(callback => callback(now));
  }
  const running = () => wrapper.get(".inbox-unread-ripple").element.hasAttribute("data-running");
  const style = () => (wrapper.find(".inbox-unread-ripple").element as HTMLElement).style;

  it("does no observer, listener or measurement work on read rows and detaches on every read", async () => {
    active.value = false;
    const listen = vi.spyOn(document, "addEventListener");
    start();
    expect(observeIntersection).not.toHaveBeenCalled();
    expect(observeResize).not.toHaveBeenCalled();
    expect(media.addListener).not.toHaveBeenCalled();
    expect(listen.mock.calls.some(([type]) => type === "visibilitychange")).toBe(false);
    expect(HTMLElement.prototype.getBoundingClientRect).not.toHaveBeenCalled();
    for (const cycle of [1, 2]) {
      active.value = true;
      await wrapper.vm.$nextTick();
      expect(observeIntersection).toHaveBeenCalledTimes(cycle);
      expect(observeResize).toHaveBeenCalledTimes(cycle);
      expect(frames.size).toBe(0);
      visible(true);
      expect(running()).toBe(true);
      expect(frames.size).toBe(0);
      active.value = false;
      await wrapper.vm.$nextTick();
      expect(frames.size).toBe(0);
      expect(disconnectIntersection).toHaveBeenCalledTimes(cycle);
      expect(disconnectResize).toHaveBeenCalledTimes(cycle);
      expect(media.removeListener).toHaveBeenCalledTimes(cycle);
      expect(running()).toBe(false);
      expect(listen.mock.calls.some(([type]) => type === "visibilitychange")).toBe(false);
    }
  });

  it("never wakes titlebar geometry during a ripple or a resize of its texture", async () => {
    const header = document.createElement("header");
    header.setAttribute("data-tauri-drag-region", "");
    const measure = vi.fn(() => new DOMRect(0, 0, 800, 60));
    header.getBoundingClientRect = measure;
    document.body.append(header);
    start();
    const resizeRow = resize;
    const drag = mountMacTitlebarDrag({ send: async () => {} });
    try {
      advance(0);
      expect(measure).toHaveBeenCalled();
      measure.mockClear();
      visible(true);
      for (const time of [100, 500, 900, 1500, 2100, 2300]) {
        await Promise.resolve();
        advance(time);
      }
      await Promise.resolve();
      advance(2400);
      expect(measure).not.toHaveBeenCalled();
      width = 320;
      resizeRow();
      await Promise.resolve();
      expect(frames.size).toBe(0);
    } finally {
      drag.dispose();
    }
  });

  it("anchors both static layers to the dot and keeps the same animation on resize", () => {
    start(); visible(true);
    const initialRadius = Number.parseFloat(style().width) / 2;
    expect(Number.parseFloat(style().left) + initialRadius).toBeCloseTo(11);
    expect(Number.parseFloat(style().top) + initialRadius).toBeCloseTo(18);
    expect(Number(style().getPropertyValue("--ripple-start")) * initialRadius).toBeCloseTo(5);
    const mutations = new MutationObserver(() => {});
    mutations.observe(wrapper.get(".inbox-unread-ripple").element, { attributes: true });
    width = 320; resize();
    expect(Number.parseFloat(style().width)).toBeGreaterThan(initialRadius * 2);
    expect(Number(style().getPropertyValue("--ripple-start")) * parseFloat(style().width) / 2).toBeCloseTo(5);
    expect(mutations.takeRecords().every(record => record.attributeName === "style")).toBe(true);
    mutations.disconnect();
    expect(running()).toBe(true);
  });

  it("runs without a JS frame or rest timer and releases observers on unmount", () => {
    start(); visible(true);
    expect(frames.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
    expect(running()).toBe(true);
    wrapper.unmount();
    expect(frames.size).toBe(0); expect(vi.getTimerCount()).toBe(0);
    expect(disconnectIntersection).toHaveBeenCalledOnce();
    expect(disconnectResize).toHaveBeenCalledOnce();
    expect(media.removeListener).toHaveBeenCalledWith(motionChange);
  });

  it("does no geometry work outside the list or in a hidden document", async () => {
    start(); resize();
    expect(HTMLElement.prototype.getBoundingClientRect).not.toHaveBeenCalled();
    visible(true); expect(running()).toBe(true);
    visible(false); expect(running()).toBe(false);
    visible(true); hidden = true; document.dispatchEvent(new Event("visibilitychange"));
    await wrapper.vm.$nextTick();
    expect(running()).toBe(false);
    vi.mocked(HTMLElement.prototype.getBoundingClientRect).mockClear();
    resize();
    expect(HTMLElement.prototype.getBoundingClientRect).not.toHaveBeenCalled();
    hidden = false; document.dispatchEvent(new Event("visibilitychange"));
    await wrapper.vm.$nextTick();
    visible(true);
    expect(running()).toBe(true);
    expect(frames.size).toBe(0);
  });

  it("respects reduced motion, including Safari's legacy media listeners", () => {
    media.matches = true; start(); visible(true);
    expect(running()).toBe(false);
    expect(HTMLElement.prototype.getBoundingClientRect).not.toHaveBeenCalled();
    media.matches = false; motionChange(); expect(running()).toBe(true);
    media.matches = true; motionChange(); expect(running()).toBe(false);
    expect(frames.size).toBe(0);
  });
});
