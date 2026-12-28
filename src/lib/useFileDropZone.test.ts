import { defineComponent, h } from "vue";
import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { elementMatchingDropSelector, useFileDropZone } from "./useFileDropZone";
import { isWindows } from "./platform";

type DragHandler = (event: {
  payload:
    | { type: "enter" | "over" | "drop"; position: { x: number; y: number }; paths: string[] }
    | { type: "leave" };
}) => void;

const webview = vi.hoisted(() => ({
  handler: null as DragHandler | null,
  unlisten: vi.fn(),
  defer: null as ((stop: () => void) => void) | null,
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn((handler: DragHandler) => {
      webview.handler = handler;
      if (webview.defer) {
        return new Promise<() => void>((resolve) => {
          webview.defer = resolve;
        });
      }
      return Promise.resolve(webview.unlisten);
    }),
  }),
}));

describe("useFileDropZone", () => {
  const origElementFromPoint = document.elementFromPoint;

  beforeEach(() => {
    vi.clearAllMocks();
    webview.handler = null;
    webview.defer = null;
  });

  afterEach(() => {
    document.elementFromPoint = origElementFromPoint;
  });

  it("tracks drag-over highlight and delivers drops only inside the matching selector when enabled", async () => {
    const onDrop = vi.fn();
    let enabled = true;
    const Host = defineComponent({
      setup() {
        const { isDragOver } = useFileDropZone({
          selector: "[data-test-drop]",
          enabled: () => enabled,
          onDrop,
        });
        return () =>
          h("div", { class: "root" }, [
            h("div", { class: ["zone", { over: isDragOver.value }], "data-test-drop": "1" }),
            h("div", { class: "outside" }),
          ]);
      },
    });
    const wrapper = mount(Host, { attachTo: document.body });
    await flushPromises();

    const zone = wrapper.get(".zone");
    const outside = wrapper.get(".outside");
    document.elementFromPoint = vi.fn((x: number) => (x < 100 ? zone.element : outside.element));

    webview.handler?.({ payload: { type: "enter", position: { x: 20, y: 20 }, paths: ["/a.txt"] } });
    await flushPromises();
    expect(zone.classes()).toContain("over");

    webview.handler?.({ payload: { type: "over", position: { x: 200, y: 20 }, paths: [] } });
    await flushPromises();
    expect(zone.classes()).not.toContain("over");

    webview.handler?.({ payload: { type: "drop", position: { x: 200, y: 20 }, paths: ["/outside.txt"] } });
    expect(onDrop).not.toHaveBeenCalled();

    webview.handler?.({ payload: { type: "drop", position: { x: 20, y: 20 }, paths: ["/inside.txt"] } });
    expect(onDrop).toHaveBeenCalledExactlyOnceWith(["/inside.txt"]);

    enabled = false;
    webview.handler?.({ payload: { type: "enter", position: { x: 20, y: 20 }, paths: ["/a.txt"] } });
    webview.handler?.({ payload: { type: "drop", position: { x: 20, y: 20 }, paths: ["/blocked.txt"] } });
    await flushPromises();
    expect(zone.classes()).not.toContain("over");
    expect(onDrop).toHaveBeenCalledTimes(1);

    wrapper.unmount();
    expect(webview.unlisten).toHaveBeenCalledOnce();
  });

  it("cleans up the native listener if unmounted before registration resolves", async () => {
    const stop = vi.fn();
    webview.defer = () => {};
    const Host = defineComponent({
      setup() {
        useFileDropZone({ selector: null, onDrop: vi.fn() });
        return () => h("div");
      },
    });
    const wrapper = mount(Host);
    const resolve = webview.defer!;
    wrapper.unmount();
    resolve(stop);
    await flushPromises();
    expect(stop).toHaveBeenCalledOnce();
  });

  it("does not fall back to wrong-scale coordinates when the primary coordinate hits a valid non-matching element", () => {
    const root = document.createElement("div");
    const row = document.createElement("div");
    const thread = document.createElement("div");
    thread.setAttribute("data-todo-thread-drop", "1");
    root.append(row, thread);
    document.body.append(root);

    const origDpr = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", { value: 1.5, configurable: true });
    const primaryX = isWindows ? 400 : 600;
    const fallbackX = isWindows ? 600 : 400;
    document.elementFromPoint = vi.fn((x: number) => {
      if (Math.abs(x - primaryX) < 1) return row;
      if (Math.abs(x - fallbackX) < 1) return thread;
      return null;
    });
    try {
      expect(elementMatchingDropSelector(600, 120, "[data-todo-thread-drop]")).toBeNull();
    } finally {
      Object.defineProperty(window, "devicePixelRatio", { value: origDpr, configurable: true });
      root.remove();
    }
  });
});
