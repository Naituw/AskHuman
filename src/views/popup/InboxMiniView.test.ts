import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { prepareWindow } from "../../SecondaryApp.vue";
import en from "../../i18n/en";
import type { MiniSnapshot, WorkspaceAction } from "./inboxWorkspace";
import { DRAG } from "./inboxDrop";
import InboxMiniView from "./InboxMiniView.vue";

const native = vi.hoisted(() => ({
  workspace: vi.fn(), emit: vi.fn(),
  events: new Map<string, (event?: { payload: boolean }) => void>(),
  drag: vi.fn(),
}));
vi.mock(import("./inboxWorkspace"), async original => ({ ...await original(), workspace: native.workspace }));
vi.mock("@tauri-apps/api/event", () => ({
  emit: native.emit,
  listen: async (name: string, fn: (event?: { payload: boolean }) => void) => {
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
  let list: MiniSnapshot;
  let view: VueWrapper;
  let underPointer: Element;
  const actions = () => native.workspace.mock.calls.map(([action]) => action);
  const flights = () => actions().filter(a => a.kind === "fly").flatMap(a => a.targets);
  const update = () => native.events.get("popup-mini-changed")!();
  const drag = (type: string) => native.drag({ payload: { type, position: { x: 20, y: 55 }, paths: ["/tmp/a.png"] } });
  const row = (id: string) => view.get(`[data-id="${id}"]`);

  beforeEach(async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    vi.clearAllMocks();
    vi.stubGlobal("CSS", { escape: (s: string) => s });
    Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => underPointer });
    HTMLElement.prototype.scrollIntoView = vi.fn();
    list = { style: "list", pending: 2, notes: 1, arrivals: ["n"], rows: ["a", "b"].map(id => ({
      body: "Body " + id, question: "Which?", answers: ["Yes", "No"], arrived: Date.now(), agent: "Codex", agentKind: "codex",
      summary: id, summaryClipped: false, noteCount: id === "a" ? 1 : 0, reportCount: 0,
      sequence: id === "a" ? 1 : 2,
      id, members: id === "a" ? ["a", "n"] : ["b"], title: id, badge: "codex", mark: null, kind: "ask", session: "Editor",
      project: "Workspace", host: null, hostIcon: null, showHost: false, draft: id === "a", unread: true, droppable: id === "a",
    })) };
    native.workspace.mockImplementation(async (action: WorkspaceAction) => {
      if (action.kind !== "read") return;
      const snapshot = list;
      list = { ...list, arrivals: [] };
      return snapshot;
    });
    view = mount(InboxMiniView, { attachTo: document.body, global: {
      plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      stubs: { BrandBadge: true },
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

  it("pauses the independent mini sweep only while its own WebView is hidden", async () => {
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    const sheet = document.createElement("style");
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    sheet.textContent = readFileSync("src/styles/base.css", "utf8");
    document.head.append(sheet);
    try {
      prepareWindow("popup-mini", new URLSearchParams("theme=light"));
      list = { ...list, style: "line" };
      update();
      await flushPromises();
      const shine = view.get(".shine").element;
      expect(document.documentElement.hasAttribute("data-motion-paused")).toBe(true);
      expect(getComputedStyle(shine).animationPlayState).toBe("paused");
      hidden.mockReturnValue(false);
      document.dispatchEvent(new Event("visibilitychange"));
      expect(getComputedStyle(shine).animationPlayState).not.toBe("paused");
      await view.get(".shine").trigger("animationiteration");
      expect(row("a").text()).toContain("a");
    } finally {
      hidden.mockRestore();
      document.dispatchEvent(new Event("visibilitychange"));
      sheet.remove();
    }
  });

  it("draws the mark of a row's session on its icon and the label ahead of the second line", async () => {
    const mark = { glyph: "F", color: "blue", label: "前端" } as const;
    list = { ...list, rows: list.rows.map(item => (item.id === "a" ? { ...item, mark } : item)) };
    update();
    await flushPromises();
    // The icon is stubbed here; what it is given is what counts.
    expect(row("a").findComponent({ name: "BrandBadge" }).props("mark")).toEqual(mark);
    expect(row("b").findComponent({ name: "BrandBadge" }).props("mark")).toBeNull();
    expect(row("a").get("small.with-label .mark-pill").text()).toBe("前端");
    expect(row("a").get("small.with-label > span:last-child").text()).toBe("Editor · Draft");
    // A mark without a label adds nothing to the line.
    expect(row("b").find(".mark-pill").exists()).toBe(false);
    expect(row("b").get("small").classes()).not.toContain("with-label");
  });

  it.each(["card", "line"] as const)("flies every arrival in a burst to the %s icon and respects reduced motion", async style => {
    list = { ...list, style, arrivals: ["a", "b"] };
    update();
    await flushPromises();
    expect(flights().map(a => a.id)).toEqual(["n", "a", "b"]);
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
    list = { ...list, arrivals: ["a"] };
    update();
    await flushPromises();
    expect(flights()).toHaveLength(3);
  });

  it("presents real rows, lands on the owning row once and keeps unread after the highlight", async () => {
    expect(actions().slice(0, 2)).toEqual([{ kind: "read" }, { kind: "present" }]);
    expect(flights()).toEqual([{ id: "n", x: 0, y: 0 }]);
    expect(row("a").classes()).toContain("hot");
    list = { ...list, arrivals: ["b"] };
    update();
    update();
    await flushPromises();
    expect(flights().map(a => a.id)).toEqual(["n", "b"]);
    await vi.advanceTimersByTimeAsync(5001);
    expect(row("a").classes()).not.toContain("hot");
    expect(row("a").find(".unread").exists()).toBe(true);
    await row("b").trigger("click");
    await view.get("header button:first-of-type").trigger("click");
    await view.get("header button:last-of-type").trigger("click");
    expect(actions().slice(-3)).toEqual([{ kind: "select", id: "b" }, { kind: "select", id: "" }, { kind: "hide" }]);
  });

  it.each(["card", "line"] as const)("cycles %s by arrival and freezes the displayed target on hover", async style => {
    list = { ...list, style };
    update();
    await flushPromises();
    const turn = () => view.get(".shine").trigger("animationiteration");
    expect(row("b").text()).toContain("b");
    await turn();
    await view.get(".mini-message").trigger("pointerenter");
    list = { ...list, pending: 3, arrivals: ["c"], rows: [
      { ...list.rows[1], id: "c", title: "New", members: ["c"], sequence: 3 }, ...list.rows,
    ] };
    update();
    await flushPromises();
    await turn();
    expect(view.get(".summary").classes()).toContain("more");
    await row("a").trigger("click");
    expect(actions().slice(-1)[0]).toEqual({ kind: "select", id: "a" });
    await view.get(".mini-message").trigger("pointerleave");
    expect(row("c").text()).toContain("New");
    await view.get(".summary").trigger("click");
    await view.get(".hide").trigger("click");
    expect(actions().slice(-2)).toEqual([{ kind: "select", id: "" }, { kind: "hide" }]);
    native.events.get("popup-mini-hidden")!();
    await flushPromises();
    expect(view.find(".mini-message").exists()).toBe(false);
  });

  it("resumes on native pointer exit after a non-key WebView misses pointerleave", async () => {
    list = { ...list, style: "line" };
    update();
    await flushPromises();
    const nativePointer = native.events.get("popup-mini-pointer")!;
    await view.get(".mini-message").trigger("pointerenter");
    await view.get(".shine").trigger("animationiteration");
    expect(view.get(".hero").attributes("data-id")).toBe("b");
    nativePointer({ payload: false });
    await flushPromises();
    await view.get(".shine").trigger("animationiteration");
    expect(view.get(".hero").attributes("data-id")).toBe("a");
    nativePointer({ payload: true });
    await flushPromises();
    expect(view.get(".mini-message").classes()).toContain("paused");
  });

  it("retires a remotely answered row while hovering without invoking any action", async () => {
    list = { ...list, style: "line" };
    update();
    await flushPromises();
    await view.get(".mini-message").trigger("pointerenter");
    expect(row("b").text()).toContain("b");
    list = { ...list, rows: [list.rows[0]], pending: 1, notes: 0 };
    update();
    await flushPromises();
    expect(row("a").text()).toContain("Editor");
    expect(actions().some(action => action.kind === "select")).toBe(false);
  });

  it.each(["card", "line"] as const)("keeps the same action on both single %s faces, including file drops", async style => {
    list = { ...list, style, pending: 1, notes: 0, rows: [list.rows[0]] };
    update();
    await flushPromises();
    expect(view.get(".headline").text()).toContain(style === "card" ? "Body a" : "Editor");
    await view.get(".shine").trigger("animationiteration");
    expect(view.get(".headline").text()).toContain(style === "card" ? "Yes / No" : "Body a");
    expect(view.find(".summary").exists()).toBe(style === "card");
    underPointer = row("a").element;
    drag("enter");
    await vi.advanceTimersByTimeAsync(DRAG.expandMs);
    await view.get(".shine").trigger("animationiteration");
    expect(native.emit).toHaveBeenCalledWith("popup-mini-hover", "a");
    drag("drop");
    expect(native.emit).toHaveBeenCalledWith("popup-mini-drop", { id: "a", paths: ["/tmp/a.png"] });
    expect(actions().filter(a => a.kind === "select")).toHaveLength(0);
    await row("a").trigger("click");
    expect(actions().slice(-1)[0]).toEqual({ kind: "select", id: "a" });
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
