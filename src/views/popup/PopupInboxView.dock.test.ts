import { flushPromises, mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, expect, it, vi } from "vitest";
import { prepareWindow } from "../../SecondaryApp.vue";
import en from "../../i18n/en";
import type { PopupInboxRequest } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import PopupMember from "./PopupMember.vue";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));

function request(id: string): PopupInboxRequest {
  return { requestId: id, sequence: id.charCodeAt(0), project: "/project", source: "Codex", lang: "en", createdAtMs: 1,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: `Question ${id}`, predefinedOptions: [] }] } } };
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("prepares a hidden successor and docks its editor before and after the earlier request leaves", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  vi.stubGlobal("CSS", { escape: (value: string) => value });
  vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
  const frames: FrameRequestCallback[] = [];
  const raf = vi.fn((callback: FrameRequestCallback) => frames.push(callback));
  vi.stubGlobal("requestAnimationFrame", raf);
  vi.stubGlobal("cancelAnimationFrame", vi.fn());

  const rect = (top: number, height: number) =>
    ({ top, bottom: top + height, left: 0, right: 400, width: 400, height, x: 0, y: top, toJSON() {} }) as DOMRect;
  let homeTop = 290;
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.classList.contains("content")) return rect(0, 300);
    if (this.classList.contains("composer-anchor") || this.classList.contains("input-wrap")) return rect(homeTop, 80);
    if (this.tagName === "TEXTAREA") return rect(homeTop, 60);
    if (this.classList.contains("composer-dock")) return rect(240, 60);
    return rect(0, 0);
  });

  let releaseInit!: () => void;
  const pendingInit = new Promise<void>(resolve => { releaseInit = resolve; });
  const requests = [request("a"), request("b")];
  let terminal!: (event: { payload: { requestId: string; winner: string } }) => void;
  let bLoadingAtMount: Element | null = null;
  mocks.listen.mockImplementation(async (name: string, handler: typeof terminal) => {
    if (name === "popup-inbox-terminal") terminal = handler;
    // Each core subscribes in its mounted hook, before awaiting popup_init.
    if (name === "popup-session-title") bLoadingAtMount = document.querySelector('[data-inbox-request="b"] .popup-status');
    return () => {};
  });
  mocks.invoke.mockImplementation(async (command: string, args?: { requestId?: string }) => {
    if (command === "popup_inbox_init") return { recovered: false, presented: true, requests };
    if (command === "popup_init") {
      const item = requests.find(request => request.requestId === args?.requestId)!;
      if (item.requestId === "b") await pendingInit;
      return { ...item, theme: "light", alwaysOnTop: false, sourceName: "Codex", projectName: "project", language: "en", warm: true };
    }
    if (command === "popup_inbox_layout" || command === "popup_inbox_commit") return { revision: 1, sidebarWidth: 240,
      mainWidth: 560, mainHeight: 620, previewWidth: 0, frame: { width: 806, height: 620 } };
    if (command === "popup_agent_resolved") return {};
    if (command === "todos_list") return [];
    if (command === "popup_update_state") return { available: false, pending: false };
    return false;
  });
  prepareWindow("popup-inbox", new URLSearchParams("theme=light"));
  const wrapper = mount(PopupInboxView, { attachTo: document.body,
    global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
  const pane = (id: string) => wrapper.get(`[data-inbox-request="${id}"]`);
  try {
    await flushPromises();
    expect(wrapper.find('[data-inbox-request="b"]').exists()).toBe(false);
    expect(mocks.invoke).toHaveBeenCalledWith("popup_show_window", { requestId: "a" });
    expect(document.documentElement.hasAttribute("data-motion-paused")).toBe(true);
    await pane("a").get("textarea").setValue("Answer A");
    await pane("a").get(".footer .btn-primary").trigger("click");
    await flushPromises();
    const b = pane("b");
    expect(b.isVisible()).toBe(false);
    expect(b.get(".popup-status").element).toBe(bLoadingAtMount);

    const member = wrapper.findAllComponents(PopupMember).find(member => member.props("scope").requestId === "b")!;
    const scope = member.props("scope");
    const reportReady = scope.ready;
    let contentAtReady: Element | null = null;
    let visibleAtReady = true;
    const ready = vi.spyOn(scope, "ready").mockImplementation(id => {
      contentAtReady = b.element.querySelector(".popup-main .content");
      visibleAtReady = b.isVisible();
      reportReady(id);
    });
    releaseInit();
    await flushPromises();
    expect(ready).toHaveBeenCalledExactlyOnceWith("b");
    expect(contentAtReady).toBe(b.get(".popup-main .content").element);
    expect(visibleAtReady).toBe(false);

    mocks.invoke.mockClear();
    await wrapper.get('[data-inbox-row="b"]').trigger("click");
    await flushPromises();
    expect(mocks.invoke).toHaveBeenCalledWith("popup_show_window", { requestId: "b" });
    expect(pane("a").isVisible()).toBe(false);
    // The real hidden form was ready without running a frame callback.
    hidden.mockReturnValue(false);
    document.dispatchEvent(new Event("visibilitychange"));
    raf.mockImplementation(callback => { queueMicrotask(() => callback(0)); return 1; });
    frames.forEach(callback => callback(0));
    await flushPromises();

    const aTarget = pane("a").get(".composer-dock-target").element;
    const bTarget = b.get(".composer-dock-target").element;
    const editor = b.get("textarea").element;
    const content = b.get(".content").element;
    expect(bTarget.id).not.toBe(aTarget.id);

    async function dock() {
      homeTop = 290;
      content.scrollTop = 120;
      content.dispatchEvent(new Event("scroll"));
      editor.focus();
      editor.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
      editor.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      content.dispatchEvent(new WheelEvent("wheel", { deltaY: -60, bubbles: true }));
      content.scrollTop = 60;
      content.dispatchEvent(new Event("scroll"));
      await flushPromises();
      expect(bTarget.querySelector("textarea")).toBe(editor);
    }

    await dock();
    expect(aTarget.childElementCount).toBe(0);
    homeTop = 110;
    content.dispatchEvent(new Event("scroll"));
    await flushPromises();
    expect(b.get(".composer-anchor textarea").element).toBe(editor);

    terminal({ payload: { requestId: "a", winner: "popup" } });
    await flushPromises();
    expect(wrapper.find('[data-inbox-request="a"]').exists()).toBe(false);
    expect(aTarget.isConnected).toBe(false);
    expect(wrapper.findAllComponents(PopupMember).map(member => member.props("scope").requestId)).toEqual(["b"]);
    await dock();
  } finally {
    wrapper.unmount();
  }
});
