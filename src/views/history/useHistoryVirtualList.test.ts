import { mount } from "@vue/test-utils";
import { defineComponent, h, nextTick, shallowRef, withDirectives } from "vue";
import { afterEach, describe, expect, it, vi } from "vitest";
import { indexAt, rowOffsets, useHistoryVirtualList, visibleRange } from "./useHistoryVirtualList";

const items = Array.from({ length: 100 }, (_, i) => ({ id: String(i) }));

describe("variable height offsets", () => {
  it("keeps fractional measurements with the ID across reordering, only at the measured width", () => {
    const sizes = new Map([
      ["1", { width: 250, height: 52.5 }],
      ["0", { width: 250, height: 102 }],
    ]);
    const offsets = rowOffsets(items.slice(0, 3), sizes, 250);
    expect(offsets).toEqual([6, 108, 160.5, 244.5]);
    expect(indexAt(offsets, 107.9)).toBe(0);
    expect(indexAt(offsets, 108)).toBe(1);
    expect(indexAt(offsets, 160.5)).toBe(2);
    expect(indexAt(offsets, 250)).toBe(3);
    expect(rowOffsets([items[1], items[0]], sizes, 250)).toEqual([6, 58.5, 160.5]);
    expect(rowOffsets([items[1]], sizes, 240)).toEqual([6, 90]);
  });

  it("overscans both sides and preserves the total height through the spacers", () => {
    const offsets = rowOffsets(items, new Map(), 250);
    const { start, end, before, after } = visibleRange(offsets, offsets[50] + 10, 200);
    expect([start, end]).toEqual([40, 63]);
    expect(before + (end - start) * 84 + after).toBe(100 * 84 + 12);
    expect(visibleRange(offsets, 0, 200).start).toBe(0);
    expect(visibleRange(offsets, offsets[99], 200).end).toBe(100);
    expect(visibleRange([6], 0, 200)).toEqual({ start: 0, end: 0, before: 6, after: 6 });
  });
});

function setup(viewport = 200, rowHeight = 84) {
  let measure!: () => void;
  const disconnect = vi.fn();
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { measure = callback; }
    observe() {}
    unobserve() {}
    disconnect = disconnect;
  });
  const sizes = new Map<string, number>();
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { height: sizes.get(this.textContent!) ?? rowHeight } as DOMRect;
  });
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(viewport);
  const width = vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(250);
  const rows = shallowRef(items);
  const snapshot = shallowRef(items);
  let virtual!: ReturnType<typeof useHistoryVirtualList>;
  const wrapper = mount(defineComponent({
    setup() {
      virtual = useHistoryVirtualList(rows, snapshot);
      return () => h("ul", { ref: virtual.list, onScroll: virtual.onScroll }, [
        h("li", { style: { height: virtual.range.value.before + "px" } }),
        ...virtual.visible.value.map(({ id }) => withDirectives(h("li", { key: id }, id), [[virtual.vMeasure, id]])),
        h("li", { style: { height: virtual.range.value.after + "px" } }),
      ]);
    },
  }));
  const list = wrapper.element as HTMLElement;
  async function scroll(top: number) {
    list.scrollTop = top;
    await wrapper.trigger("scroll");
    measure();
    await nextTick();
  }
  return { list, sizes, width, rows, snapshot, virtual, wrapper, measure, scroll, disconnect };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("compensates only for rows strictly above the partial anchor during upward scrolling and resize", async () => {
  const { list, sizes, width, wrapper, measure, scroll, disconnect } = setup();
  await scroll(6 + 60 * 84);
  sizes.set("42", 124);
  sizes.set("50", 130);
  sizes.set("51", 64);
  const partial = 6 + 50 * 84 + 20;
  await scroll(partial);
  expect(list.scrollTop).toBe(partial + 40);
  sizes.set("50", 156);
  sizes.set("51", 140);
  measure();
  await nextTick();
  expect(list.scrollTop).toBe(partial + 40);
  sizes.set("42", 60);
  width.mockReturnValue(210);
  measure();
  await nextTick();
  expect(list.scrollTop).toBe(partial - 24);
  wrapper.unmount();
  expect(disconnect).toHaveBeenCalledOnce();
});

it("scrolls to an unmounted index, keeps visible targets still and anchors an insertion or deletion by ID", async () => {
  const { list, sizes, virtual, rows, wrapper, measure } = setup();
  await nextTick();
  sizes.set("1", 100);
  measure();
  sizes.set("62", 52);
  virtual.scrollToIndex(70);
  await nextTick();
  const start = 6 + 70 * 84 + 16 - 32;
  expect(list.scrollTop).toBe(start);
  expect(virtual.visible.value).toContain(items[70]);
  virtual.scrollToIndex(71);
  await nextTick();
  expect(list.scrollTop).toBe(start);
  virtual.scrollToIndex(72);
  await nextTick();
  expect(list.scrollTop).toBe(start + 52);
  rows.value = [{ id: "new" }, ...items];
  await nextTick();
  await nextTick();
  expect(list.scrollTop).toBe(start + 52 + 84);
  rows.value = items;
  await nextTick();
  await nextTick();
  expect(list.scrollTop).toBe(start + 52);
  virtual.scrollToIndex(0);
  await nextTick();
  expect(list.scrollTop).toBe(0);
  wrapper.unmount();
});

it("keeps End visible after the browser clamps each shorter 64px window and its spacers", async () => {
  const { wrapper, list, measure, virtual } = setup(640, 64);
  let y = 0;
  const extent = () => Array.from(list.children).reduce((sum, node) =>
    sum + (parseFloat((node as HTMLElement).style.height) || node.getBoundingClientRect().height), 0);
  const clamp = (value: number) => Math.max(0, Math.min(value, extent() - list.clientHeight));
  Object.defineProperty(list, "scrollTop", {
    get: () => y = clamp(y),
    set: (value: number) => { y = clamp(value); },
  });
  await nextTick();
  measure();
  await virtual.scrollToIndex(items.length - 1);
  await nextTick();
  measure();
  await nextTick();
  const lastBottom = extent() - virtual.range.value.after;
  expect(virtual.visible.value[virtual.visible.value.length - 1].id).toBe("99");
  expect(lastBottom - list.scrollTop).toBeGreaterThanOrEqual(64);
  expect(lastBottom - list.scrollTop).toBeLessThanOrEqual(640);
  expect(list.scrollTop).toBe(extent() - 640);
  wrapper.unmount();
});

it("follows the target ID when a refresh inserts a row during the jump", async () => {
  const { wrapper, list, rows, virtual } = setup();
  await nextTick();
  const jump = virtual.scrollToIndex(70);
  rows.value = [{ id: "new" }, ...items];
  await jump;
  expect(list.scrollTop).toBe(6 + 71 * 84);
  expect(virtual.visible.value).toContain(items[70]);
  wrapper.unmount();
});

it("prunes measurements only when IDs leave the full snapshot", async () => {
  const { wrapper, sizes, rows, snapshot, measure, scroll, virtual } = setup();
  await nextTick();
  sizes.set("1", 114);
  measure();
  await scroll(6 + 60 * 84 + 30);
  const before = virtual.range.value.before;
  rows.value = items.slice(2);
  await nextTick();
  rows.value = items;
  await nextTick();
  expect(virtual.range.value.before).toBe(before);
  snapshot.value = rows.value = items.slice(2);
  await nextTick();
  snapshot.value = rows.value = items;
  await nextTick();
  expect(virtual.range.value.before).toBe(before - 30);
  wrapper.unmount();
});

it("preserves the reader's position inside the trailing section, including a title-only list", async () => {
  const { wrapper, rows, list, scroll } = setup();
  await scroll(6 + 100 * 84 + 200);
  rows.value = [...items];
  await nextTick();
  await nextTick();
  expect(list.scrollTop).toBe(6 + 100 * 84 + 200);
  rows.value = [];
  await nextTick();
  await nextTick();
  expect(list.scrollTop).toBe(206);
  rows.value = [];
  await nextTick();
  await nextTick();
  expect(list.scrollTop).toBe(206);
  wrapper.unmount();
});
