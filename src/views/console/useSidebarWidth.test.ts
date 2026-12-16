import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { defineComponent, h, nextTick } from "vue";
import { PAGE_MIN, SIDEBAR_DEFAULT, SIDEBAR_MAX, SIDEBAR_MIN, clampSidebarWidth, sidebarMax, useSidebarWidth } from "./useSidebarWidth";

const STORE_KEY = "askhuman.console.sidebarWidth";

describe("the room a sidebar may take", () => {
  it("is the most of it when the window has room, and the page keeps its share when it has not", () => {
    expect(sidebarMax(1600)).toBe(SIDEBAR_MAX);
    expect(sidebarMax(SIDEBAR_MAX + PAGE_MIN)).toBe(SIDEBAR_MAX);
    expect(sidebarMax(700)).toBe(700 - PAGE_MIN);
  });

  it("is never less than the least, however narrow the window", () => {
    expect(sidebarMax(SIDEBAR_MIN + PAGE_MIN - 1)).toBe(SIDEBAR_MIN);
    expect(sidebarMax(100)).toBe(SIDEBAR_MIN);
  });

  it("allows the most when the window has not said how wide it is", () => {
    expect(sidebarMax(0)).toBe(SIDEBAR_MAX);
    expect(sidebarMax(Number.NaN)).toBe(SIDEBAR_MAX);
  });

  it("holds a width between the least and what the window gives, in whole points", () => {
    expect(clampSidebarWidth(10, 1600)).toBe(SIDEBAR_MIN);
    expect(clampSidebarWidth(9000, 1600)).toBe(SIDEBAR_MAX);
    expect(clampSidebarWidth(9000, 700)).toBe(300);
    expect(clampSidebarWidth(300.6, 1600)).toBe(301);
  });
});

describe("the sidebar width of the Agent window", () => {
  /** A bare window around the composable: the edge to drag, and the width it drew. */
  function mountEdge() {
    let api!: ReturnType<typeof useSidebarWidth>;
    const wrapper = mount(
      defineComponent({
        setup() {
          api = useSidebarWidth();
          return () => h("div", { class: "edge", onPointerdown: api.beginDrag });
        },
      }),
      { attachTo: document.body },
    );
    return { wrapper, api, edge: wrapper.get(".edge").element as HTMLElement };
  }
  /** jsdom has no pointer events; the composable reads only the button, the coordinates and the id. */
  const pointer = (type: string, init: { x: number; button?: number }) =>
    Object.assign(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: init.x, button: init.button ?? 0 }), { pointerId: 1 });
  const setWindowWidth = (width: number) => {
    Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
    window.dispatchEvent(new Event("resize"));
  };

  beforeEach(() => {
    localStorage.clear();
    setWindowWidth(1400);
  });
  afterEach(() => {
    document.body.innerHTML = "";
    setWindowWidth(1024);
  });

  it("starts from its own width, or from the one that was kept", () => {
    const first = mountEdge();
    expect(first.api.width.value).toBe(SIDEBAR_DEFAULT);
    first.wrapper.unmount();

    localStorage.setItem(STORE_KEY, "320");
    const second = mountEdge();
    expect(second.api.width.value).toBe(320);
    second.wrapper.unmount();
  });

  it("starts from its own width when what was kept is not a width", () => {
    for (const junk of ["", "wide", "-5", "0", "NaN"]) {
      localStorage.setItem(STORE_KEY, junk);
      const { wrapper, api } = mountEdge();
      expect(api.width.value, junk).toBe(SIDEBAR_DEFAULT);
      wrapper.unmount();
    }
  });

  it("follows the pointer from where the edge was pressed, and keeps the width when it is let go", () => {
    const { wrapper, api, edge } = mountEdge();
    edge.dispatchEvent(pointer("pointerdown", { x: SIDEBAR_DEFAULT }));
    expect(api.dragging.value).toBe(true);
    edge.dispatchEvent(pointer("pointermove", { x: SIDEBAR_DEFAULT + 60 }));
    expect(api.width.value).toBe(SIDEBAR_DEFAULT + 60);
    // A width is kept only once the edge is let go.
    expect(localStorage.getItem(STORE_KEY)).toBeNull();
    edge.dispatchEvent(pointer("pointerup", { x: SIDEBAR_DEFAULT + 60 }));
    expect(api.dragging.value).toBe(false);
    expect(localStorage.getItem(STORE_KEY)).toBe(String(SIDEBAR_DEFAULT + 60));
    // After that the pointer moves the page's cursor, not the sidebar.
    edge.dispatchEvent(pointer("pointermove", { x: 900 }));
    expect(api.width.value).toBe(SIDEBAR_DEFAULT + 60);
    wrapper.unmount();
  });

  it("stops at the least and at the most, and does not lose the edge when the pointer goes past them", () => {
    const { wrapper, api, edge } = mountEdge();
    edge.dispatchEvent(pointer("pointerdown", { x: SIDEBAR_DEFAULT }));
    edge.dispatchEvent(pointer("pointermove", { x: -300 }));
    expect(api.width.value).toBe(SIDEBAR_MIN);
    edge.dispatchEvent(pointer("pointermove", { x: 5000 }));
    expect(api.width.value).toBe(SIDEBAR_MAX);
    // Coming back from past the end, the sidebar follows at once.
    edge.dispatchEvent(pointer("pointermove", { x: SIDEBAR_DEFAULT + 10 }));
    expect(api.width.value).toBe(SIDEBAR_DEFAULT + 10);
    edge.dispatchEvent(pointer("pointerup", { x: 0 }));
    wrapper.unmount();
  });

  it("ends the drag when the pointer is lost, once", () => {
    const { wrapper, api, edge } = mountEdge();
    edge.dispatchEvent(pointer("pointerdown", { x: SIDEBAR_DEFAULT }));
    edge.dispatchEvent(pointer("pointermove", { x: SIDEBAR_DEFAULT + 40 }));
    edge.dispatchEvent(new Event("lostpointercapture"));
    expect(api.dragging.value).toBe(false);
    expect(localStorage.getItem(STORE_KEY)).toBe(String(SIDEBAR_DEFAULT + 40));
    // The pointer that follows the capture is not the drag any more.
    localStorage.removeItem(STORE_KEY);
    edge.dispatchEvent(pointer("pointerup", { x: SIDEBAR_DEFAULT + 40 }));
    expect(localStorage.getItem(STORE_KEY)).toBeNull();
    wrapper.unmount();
  });

  it("is dragged by the main button only", () => {
    const { wrapper, api, edge } = mountEdge();
    const press = pointer("pointerdown", { x: SIDEBAR_DEFAULT, button: 2 });
    edge.dispatchEvent(press);
    expect(api.dragging.value).toBe(false);
    expect(press.defaultPrevented).toBe(false);
    wrapper.unmount();
  });

  it("steps with the arrow keys, further with Shift, and goes to the ends with Home and End", () => {
    const { wrapper, api } = mountEdge();
    const key = (name: string, shiftKey = false) => {
      const event = new KeyboardEvent("keydown", { key: name, shiftKey, cancelable: true });
      api.onKeydown(event);
      return event;
    };
    expect(key("ArrowRight").defaultPrevented).toBe(true);
    expect(api.width.value).toBe(SIDEBAR_DEFAULT + 16);
    key("ArrowLeft");
    key("ArrowLeft");
    expect(api.width.value).toBe(SIDEBAR_DEFAULT - 16);
    key("ArrowRight", true);
    expect(api.width.value).toBe(SIDEBAR_DEFAULT - 16 + 64);
    key("Home");
    expect(api.width.value).toBe(SIDEBAR_MIN);
    key("ArrowLeft", true);
    expect(api.width.value).toBe(SIDEBAR_MIN);
    key("End");
    expect(api.width.value).toBe(SIDEBAR_MAX);
    expect(localStorage.getItem(STORE_KEY)).toBe(String(SIDEBAR_MAX));
    // Other keys belong to the page.
    expect(key("a").defaultPrevented).toBe(false);
    wrapper.unmount();
  });

  it("gives the sidebar its own width back, and keeps that", () => {
    localStorage.setItem(STORE_KEY, "400");
    const { wrapper, api } = mountEdge();
    expect(api.width.value).toBe(400);
    api.reset();
    expect(api.width.value).toBe(SIDEBAR_DEFAULT);
    expect(localStorage.getItem(STORE_KEY)).toBe(String(SIDEBAR_DEFAULT));
    wrapper.unmount();
  });

  it("draws what the window can give, and the asked width again when the window grows", async () => {
    localStorage.setItem(STORE_KEY, "440");
    const { wrapper, api } = mountEdge();
    expect(api.width.value).toBe(440);
    setWindowWidth(700);
    await nextTick();
    expect(api.max.value).toBe(700 - PAGE_MIN);
    expect(api.width.value).toBe(700 - PAGE_MIN);
    setWindowWidth(1400);
    await nextTick();
    expect(api.width.value).toBe(440);
    wrapper.unmount();
  });

  it("no longer listens to the window once it is gone", async () => {
    localStorage.setItem(STORE_KEY, "440");
    const { wrapper, api } = mountEdge();
    wrapper.unmount();
    setWindowWidth(700);
    await nextTick();
    expect(api.width.value).toBe(440);
  });
});
