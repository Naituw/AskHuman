import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { CompactList, WorkspaceAction } from "./inboxWorkspace";
import { DRAG } from "./inboxDrop";
import InboxMiniView from "./InboxMiniView.vue";

const native = vi.hoisted(() => ({
  workspace: vi.fn(), emit: vi.fn(), play: vi.fn(),
  events: new Map<string, () => void>(),
  drag: vi.fn(),
}));
vi.mock("./inboxWorkspace", () => ({ workspace: native.workspace }));
vi.mock("@tauri-apps/api/event", () => ({
  emit: native.emit,
  listen: async (name: string, fn: () => void) => {
    native.events.set(name, fn);
    return () => native.events.delete(name);
  },
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async (listener: typeof native.drag) => {
    native.drag = listener;
    return () => {};
  } }),
}));

describe("persistent inbox notification", () => {
  let list: CompactList;
  let view: VueWrapper;
  let underPointer: Element;
  const actions = () => native.workspace.mock.calls.map(([action]) => action);
  const update = () => native.events.get("popup-mini-changed")!();
  const drag = (type: string) => native.drag({ payload: { type, position: { x: 20, y: 55 }, paths: ["/tmp/a.png"] } });
  const row = (id: string) => view.get(`[data-id="${id}"]`);

  beforeEach(async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    vi.clearAllMocks();
    vi.stubGlobal("CSS", { escape: (s: string) => s });
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => underPointer });
    HTMLElement.prototype.scrollIntoView = vi.fn();
    list = { pending: 2, notes: 1, arrivals: ["n"], rows: ["a", "b"].map(id => ({
      id, members: id === "a" ? ["a", "n"] : ["b"], title: id, badge: "codex", kind: "ask", session: "Editor",
      project: "Workspace", host: null, draft: id === "a", unread: true, droppable: id === "a",
    })) };
    native.workspace.mockImplementation(async (action: WorkspaceAction) => {
      if (action.kind !== "read") return;
      const snapshot = list;
      list = { ...list, arrivals: [] };
      return snapshot;
    });
    view = mount(InboxMiniView, { attachTo: document.body, global: {
      plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      stubs: { BrandBadge: true, InboxArrivalNotice: { template: "<div/>", methods: { play: native.play } } },
    } });
    await flushPromises();
    underPointer = row("a").element;
  });
  afterEach(() => {
    view.unmount();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    Reflect.deleteProperty(document, "elementFromPoint");
    Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
  });

  it("presents real rows, lands on the owning row once and keeps unread after the highlight", async () => {
    expect(actions().slice(0, 2)).toEqual([{ kind: "read" }, { kind: "present" }]);
    expect(native.play).toHaveBeenCalledWith("a", "codex");
    expect(row("a").classes()).toContain("hot");
    list = { ...list, arrivals: ["b"] };
    update();
    update();
    await flushPromises();
    expect(native.play.mock.calls.map(([id]) => id)).toEqual(["a", "b"]);
    await vi.advanceTimersByTimeAsync(5001);
    expect(row("a").classes()).not.toContain("hot");
    expect(row("a").find(".unread").exists()).toBe(true);
    await row("b").trigger("click");
    await view.get("header button:first-of-type").trigger("click");
    await view.get("header button:last-of-type").trigger("click");
    expect(actions().slice(-3)).toEqual([{ kind: "select", id: "b" }, { kind: "select", id: "" }, { kind: "hide" }]);
  });

  it("offers dwell only on accepting rows and forwards the exact release target", async () => {
    drag("enter");
    await vi.advanceTimersByTimeAsync(DRAG.expandMs - 1);
    expect(native.emit).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(native.emit).toHaveBeenCalledWith("popup-mini-hover", "a");
    underPointer = row("b").element;
    drag("over");
    await vi.advanceTimersByTimeAsync(DRAG.expandMs);
    expect(native.emit).toHaveBeenCalledTimes(1);
    drag("drop");
    expect(native.emit).toHaveBeenLastCalledWith("popup-mini-drop", { id: "b", paths: ["/tmp/a.png"] });
  });
});
